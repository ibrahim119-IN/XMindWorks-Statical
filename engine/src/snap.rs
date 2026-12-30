//! OpenCADStudio-style object snap (OSNAP) engine.
//!
//! Implemented modes:
//!   Endpoint, Midpoint, Center, Node, Quadrant, Intersection,
//!   Extension, Insertion, Perpendicular, Nearest, ApparentIntersection, Grid, Tangent

use glam::{DVec3, Mat4};
#[cfg(test)]
use glam::Vec3;
use iced::time::Instant;
use iced::{Point, Rectangle};

use kernel::geom2d::Curve;
use codec::types::Handle;

use crate::command::{DimensionAssociationSource, PerpendicularTarget, TangentObject};
use crate::scene::model::wire_model::{SnapHint, TangentGeom};
#[cfg(test)]
use crate::scene::model::wire_model::WireModel;
use crate::scene::pick::interaction_index::{CandidateWire, WireIter, WireSource};
use crate::scene::pick::screen_map::{
    project_in_front, project_view, sample_projected, screen_map, ScreenMap,
};
use crate::scene::view::camera::ndc_in_front;
use std::sync::atomic::{AtomicBool, Ordering};
/// APERTURE's default, in pixels (AutoCAD's default is 10).
const DEFAULT_OSNAP_RADIUS_PX: f32 = 10.0;
/// A snap point the pointer rests within this many pixels of is the same point.
const DWELL_PX: f32 = 8.0;
/// How long the pointer rests over a snap point before it is acquired as a
/// tracking point (AutoCAD acquires after a short pause). Configurable through
/// [`Snapper::acquire_dwell_ms`].
pub const DEFAULT_ACQUIRE_DWELL_MS: u32 = 500;
/// Most tracking points held at once. Acquiring one more drops the oldest.
pub const MAX_TRACKING_POINTS: usize = 7;

/// The polar increment (POLARANG) a drawing may hold, in degrees. Above zero,
/// up to a full turn. The lower end keeps the number of multiples in a turn
/// finite and representable; a typed value outside it is rejected, not clamped.
pub const POLAR_INCREMENT_DEG_RANGE: std::ops::RangeInclusive<f32> = 1e-9..=360.0;

/// Whether `deg` is a polar increment the snap and polar owners accept.
pub fn valid_polar_increment(deg: f32) -> bool {
    POLAR_INCREMENT_DEG_RANGE.contains(&deg)
}

/// Segment pair tests one snap may spend on intersections inside the aperture.
/// Every crossing a segment pair can make is checked up to this bound. A cluster
/// denser than that is cut short, and the snap reports it through
/// [`Snapper::take_work_limit_notice`] instead of dropping it silently.
const MAX_APERTURE_PAIR_WORK: usize = 4_000_000;

/// Pair tests one snap may spend on the analytic sources of the wires in the
/// aperture, for the exact intersection and apparent-intersection pairs. Each is a
/// kernel query, far dearer than a chord test, so the cap is lower. A denser set
/// is cut short and reported like the sweep.
const MAX_SOURCE_PAIR_WORK: usize = 250_000;

/// Counts the pair tests one intersection sweep has spent.
struct PairBudget {
    left: usize,
    exhausted: bool,
}

impl PairBudget {
    fn new(limit: usize) -> Self {
        Self {
            left: limit,
            exhausted: false,
        }
    }

    /// Spend one pair test. `false` once the budget is gone.
    fn spend(&mut self) -> bool {
        if self.left == 0 {
            self.exhausted = true;
            return false;
        }
        self.left -= 1;
        true
    }
}

// ── Snap type ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrackingKind {
    Generic,
    Extension,
    Perpendicular,
}
/// Every OSNAP mode — mirrors the OpenCADStudio list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SnapType {
    Endpoint,
    Midpoint,
    Center,
    /// Area centroid of a closed polyline (#1369).
    GeometricCenter,
    Node,
    Quadrant,
    Intersection,
    Extension,
    Insertion,
    Perpendicular,
    Tangent,
    Nearest,
    ApparentIntersection,
    Parallel,
    Grid,
    /// Object acquisition (domain-object pick, e.g. network structure) — orange marker.
    ObjectPick,
    /// B-rep corner of a 3D solid. Part of the separate 3D object-snap
    /// system (`Snapper::snap3d_enabled` + `enabled3d`): the 2D master toggle
    /// and mode set never catch it.
    Vertex,
    /// Centre of a 3D solid B-rep edge. Same separate 3D system as `Vertex`.
    EdgeMidpoint,
    /// Centre of a 3D solid B-rep face (loop-vertex average; exact for
    /// planar faces). Same separate 3D system.
    FaceCenter,
    /// NURBS knot location on a spline entity. Same separate 3D system.
    Knot,
    /// Foot of the perpendicular from the command base point onto a solid
    /// face. Same separate 3D system.
    FacePerpendicular,
    /// Nearest point on a solid face to the cursor. Same separate 3D system.
    NearestFace,
}

impl SnapType {
    /// True for the separate 3D object-snap system (F4 master + `enabled3d`
    /// set). The single source of truth — every master-gating check must use
    /// this rather than listing variants, so new 3D modes stay independent.
    pub fn is_3d(self) -> bool {
        matches!(
            self,
            SnapType::Vertex
                | SnapType::EdgeMidpoint
                | SnapType::FaceCenter
                | SnapType::Knot
                | SnapType::FacePerpendicular
                | SnapType::NearestFace
        )
    }
}

/// Ordered list used by the popup and snap engine.
pub const ALL_SNAP_MODES: &[(SnapType, &str, &str)] = &[
    (SnapType::Endpoint, "◻", "Endpoint"),
    (SnapType::Midpoint, "△", "Midpoint"),
    (SnapType::Center, "◯", "Center"),
    (SnapType::GeometricCenter, "⊙", "Geometric Center"),
    (SnapType::Node, "◆", "Node"),
    (SnapType::Quadrant, "◇", "Quadrant"),
    (SnapType::Intersection, "✕", "Intersection"),
    (SnapType::Extension, "—", "Extension"),
    (SnapType::Insertion, "⊾", "Insertion"),
    (SnapType::Perpendicular, "⊥", "Perpendicular"),
    (SnapType::Tangent, "⌒", "Tangent"),
    (SnapType::Nearest, "✧", "Nearest"),
    (SnapType::ApparentIntersection, "✗", "Apparent Intersection"),
    (SnapType::Parallel, "∥", "Parallel"),
    // NOTE: Grid is intentionally NOT an object-snap mode. Grid snap is a
    // separate system (`Snapper::grid_snap_on`) so object snap never catches a
    // grid point; it is toggled on its own and handled directly in `snap()`.
];

/// 3D object-snap modes: solid B-rep features with their own master toggle
/// (`Snapper::snap3d_enabled`, F4) and mode set (`Snapper::enabled3d`),
/// configured on the Drafting Settings "3D Object Snap" tab. Deliberately
/// absent from [`ALL_SNAP_MODES`] so the 2D Select All / Clear All, the snap
/// popup and `$OSMODE` persistence never touch them.
pub const ALL_3D_SNAP_MODES: &[(SnapType, &str, &str)] = &[
    (SnapType::Vertex, "◈", "Vertex"),
    (SnapType::EdgeMidpoint, "▽", "Midpoint on edge"),
    (SnapType::FaceCenter, "◉", "Center of face"),
    (SnapType::Knot, "⬥", "Knot"),
    (SnapType::FacePerpendicular, "⟂", "Perpendicular to face"),
    (SnapType::NearestFace, "✦", "Nearest to face"),
];

// ── Snap result ───────────────────────────────────────────────────────────

/// One path a snap or a path crossing names in its tooltip. `Copy`, so a snap
/// result stays `Copy`; [`SnapTooltip::text`] gives the words.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathTag {
    /// An extension of an acquired point, `distance` from it along `angle_deg`.
    Extension { distance: f64, angle_deg: f64 },
    /// An alignment path from an acquired point of the object snap named `source`.
    Alignment {
        source: &'static str,
        angle_deg: f64,
    },
    /// A polar tracking path from the base point, `distance` along `angle_deg`.
    Polar { distance: f64, angle_deg: f64 },
    /// A real object: the crossing of a path with it names the object as Intersection.
    Object,
}

/// What a snap names in its tooltip: one path, or the crossing of two sources.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SnapTooltip {
    Path(PathTag),
    Crossing(PathTag, PathTag),
}

impl PathTag {
    /// The words of this path, e.g. `Extension: 30.0000 < 0°` or `Endpoint: < 90°`.
    pub fn text(self) -> String {
        match self {
            PathTag::Extension {
                distance,
                angle_deg,
            } => format!("Extension: {distance:.4} < {angle_deg:.0}°"),
            PathTag::Alignment { source, angle_deg } => {
                format!("{source}: < {angle_deg:.0}°")
            }
            PathTag::Polar {
                distance,
                angle_deg,
            } => format!("Polar: {distance:.4} < {angle_deg:.0}°"),
            PathTag::Object => "Intersection".to_string(),
        }
    }
}

impl SnapTooltip {
    /// The tooltip words: one path, or both sources of a crossing, separated by a comma.
    pub fn text(self) -> String {
        match self {
            SnapTooltip::Path(path) => path.text(),
            SnapTooltip::Crossing(a, b) => format!("{}, {}", a.text(), b.text()),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SnapResult {
    pub world: glam::DVec3,
    pub screen: Point,
    pub snap_type: SnapType,
    /// Set when `snap_type == Tangent`; provides entity geometry for TTR/TTT.
    pub tangent_obj: Option<TangentObject>,
    /// Screen position of the endpoint an Extension snap extends from, so the
    /// overlay can draw the dashed extension guide line back to it. `None` for
    /// every other snap type. (#238)
    pub extension_base: Option<Point>,
    /// Second extension-guide base, set only for an extended intersection
    /// (`snap_type == Intersection` where two extension lines cross): the
    /// overlay draws a dashed guide from each base to the crossing so both
    /// contributing extensions stay visible. `None` otherwise. (#247, #259)
    pub extension_base2: Option<Point>,
    /// Acquired endpoint used by the Extension guide and typed distance.
    pub extension_origin: Option<glam::DVec3>,
    /// Source direction paired with `extension_origin`.
    pub extension_dir: Option<glam::DVec3>,
    /// Layout viewport this snap was seen *through*, when the snap ran against
    /// model geometry displayed by a paper-space viewport. `None` for ordinary
    /// model-space / paper-sheet snaps. Filled by the paper-space viewport snap
    /// query, never by the engine itself.
    pub viewport: Option<Handle>,
    /// Owning entity of the geometry the snap landed on, when the engine could
    /// attribute the feature to a wire. Block sub-entities report the top-level
    /// INSERT handle; the block path is resolved later by
    /// [`crate::scene::viewport_ref::SnapSourceRef::block_path`].
    pub source: Option<DimensionAssociationSource>,
    /// Second real object at an intersection, when both objects are known.
    pub secondary_source: Option<DimensionAssociationSource>,
    /// Original model point when `world` has been projected onto a sheet.
    pub model_point: Option<glam::DVec3>,
    /// The object a Perpendicular snap is perpendicular to, on the first point of
    /// a command that defers it (LINE): the start slides along the object once the
    /// next point is known. `None` for every other snap.
    pub perpendicular_obj: Option<PerpendicularTarget>,
    /// The path tooltip the snap names (an Extension, a path crossing), when it
    /// has one. `None` for an ordinary object snap.
    pub tooltip: Option<SnapTooltip>,
}

impl SnapResult {
    /// Handle of the entity the snap landed on, when known.
    pub fn source_handle(&self) -> Option<Handle> {
        self.source.map(|s| s.handle)
    }
}

/// Entity handle carried by a wire (`WireModel::name` is the decimal handle
/// value). Returns `None` for preview / interim wires with a symbolic name.
#[inline]
pub(crate) fn wire_source(wire: &CandidateWire) -> Option<DimensionAssociationSource> {
    wire.source_name()
        .parse::<u64>()
        .ok()
        .map(|v| DimensionAssociationSource::inferred(Handle::new(v)))
}

/// Object-snap-tracking alignment: the cursor projected onto a ray from an
/// acquired tracking point.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct OtrackHit {
    /// Cursor projected onto the tracking ray.
    pub aligned: DVec3,
    /// Unit ray direction toward the cursor side (for typed-distance entry).
    pub dir: DVec3,
    /// The tracking point the ray emanates from.
    pub base: DVec3,
    /// The second ray of an intersection lock, as `(base, outward direction)`.
    /// A crossing is the meeting of two tracking vectors, and the user has to
    /// see both of them to read what the lock means; `base`/`dir` above carry
    /// only the one a typed distance is measured along. `None` for a
    /// single-ray alignment, which has no second vector. (#1313)
    pub cross: Option<(DVec3, DVec3)>,

    pub kind: TrackingKind,
    /// The words of the path, or of the crossing of two paths, for the tooltip.
    pub tooltip: Option<SnapTooltip>,
}

// ── Snapper ───────────────────────────────────────────────────────────────

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

/// A point's edge directions, perpendicular directions and arc extensions, as
/// `tracking_dirs_at` reads them.
type TrackingDirs = (Vec<DVec3>, Vec<DVec3>, Vec<ArcExtension>);

#[cfg(test)]
thread_local! {
    pub(crate) static SNAP_CANDIDATE_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static SNAP_LAST_CANDIDATE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

enum TrackingPiece {
    Line(DVec3, DVec3),
    Curve(TangentGeom),
}

#[derive(Default)]
struct TrackingGeometry {
    pieces: Vec<TrackingPiece>,
}

impl TrackingGeometry {
    fn read_wire(&mut self, wire: &CandidateWire<'_>) {
        if wire.tangent_count() == 0 {
            let round = wire.key_vertex_count() == 0
                && wire
                    .snap_points()
                    .any(|(_, hint)| matches!(hint, SnapHint::Quadrant | SnapHint::Center));
            if !round {
                for index in 0..wire.point_count().saturating_sub(1) {
                    self.pieces.push(TrackingPiece::Line(
                        wp_f64(wire, index),
                        wp_f64(wire, index + 1),
                    ));
                }
            }
        } else {
            let mut cursor = 0;
            for geom in wire.tangent_geoms() {
                match &geom {
                    TangentGeom::Line { p1, p2 } => {
                        let (a, b) = tangent_line_endpoints(wire, *p1, *p2, &mut cursor);
                        self.pieces.push(TrackingPiece::Line(a, b));
                    }
                    TangentGeom::Arc { .. }
                    | TangentGeom::PlanarCurve { .. }
                    | TangentGeom::PlanarEllipse { .. } => {
                        self.pieces.push(TrackingPiece::Curve(geom))
                    }
                    _ => {}
                }
            }
        }
    }
}

enum PreparedRayPiece {
    Source(SourceCurves, Option<DimensionAssociationSource>),
    Segment(DVec3, DVec3, Option<DimensionAssociationSource>),
}

/// What a ray may cross, read into curves only when a ray is tested (as the
/// direct snap path did), not on every pointer move.
#[derive(Clone, Copy)]
enum PreparedRayInput<'a> {
    Wire(CandidateWire<'a>),
    Segment(Option<CandidateWire<'a>>, u32, DVec3, DVec3),
}

struct PreparedRayHits {
    ray: (DVec3, DVec3),
    hits: Vec<(DVec3, Option<DimensionAssociationSource>)>,
}

/// One pointer's drawing work. Tracking changes rerank this pool and cross the
/// prepared source curves. Acquisition reads the retained wire views lazily.
pub(crate) struct PreparedSnap<'a> {
    pool: Vec<(BandKey, SnapResult)>,
    rays_at: Option<usize>,
    extensions_at: Option<usize>,
    ray_inputs: Vec<PreparedRayInput<'a>>,
    ray_geometry: std::cell::RefCell<Option<Vec<PreparedRayPiece>>>,
    ray_hits: std::cell::RefCell<Vec<PreparedRayHits>>,
    tracking_wires: Vec<CandidateWire<'a>>,
    tracking_geometry: std::cell::RefCell<Option<TrackingGeometry>>,
    deferred: Vec<SnapResult>,
    capture_tracking: bool,
    cursor_world: DVec3,
    cursor_screen: Point,
    view_rot: Mat4,
    eye: DVec3,
    bounds: Rectangle,
}

impl<'a> PreparedSnap<'a> {
    pub(crate) fn without_tracking(self) -> PreparedSnap<'static> {
        self.materialize_ray_geometry();
        PreparedSnap {
            pool: self.pool,
            rays_at: self.rays_at,
            extensions_at: self.extensions_at,
            ray_inputs: Vec::new(),
            ray_geometry: self.ray_geometry,
            ray_hits: self.ray_hits,
            tracking_wires: Vec::new(),
            tracking_geometry: std::cell::RefCell::new(None),
            deferred: self.deferred,
            capture_tracking: false,
            cursor_world: self.cursor_world,
            cursor_screen: self.cursor_screen,
            view_rot: self.view_rot,
            eye: self.eye,
            bounds: self.bounds,
        }
    }

    fn tracking_dirs_at(&self, point: DVec3) -> TrackingDirs {
        self.tracking_geometry
            .borrow_mut()
            .get_or_insert_with(|| {
                let mut geometry = TrackingGeometry::default();
                for wire in &self.tracking_wires {
                    geometry.read_wire(wire);
                }
                geometry
            })
            .at(point)
    }

    fn prepare_rays(&self, rays: impl IntoIterator<Item = (DVec3, DVec3)>) {
        let mut cache = self.ray_hits.borrow_mut();
        let first = cache.len();
        for ray in rays {
            if (ray.1 - ray.0).length_squared() <= 1e-18
                || cache.iter().any(|entry| entry.ray == ray)
            {
                continue;
            }
            cache.push(PreparedRayHits {
                ray,
                hits: Vec::new(),
            });
        }
        if first == cache.len() {
            return;
        }
        self.materialize_ray_geometry();
        let geometry = self.ray_geometry.borrow();
        for piece in geometry.iter().flatten() {
            for entry in &mut cache[first..] {
                let (origin, through) = entry.ray;
                match piece {
                    PreparedRayPiece::Source(curves, source) => {
                        entry.hits.extend(
                            source_ray_hits(curves, origin, through)
                                .into_iter()
                                .map(|point| (point, *source)),
                        );
                    }
                    PreparedRayPiece::Segment(a, b, source) => {
                        if let Some(point) = ray_segment_intersect_3d(origin, through, *a, *b) {
                            if (point - origin).length_squared() > 1e-18 {
                                entry.hits.push((point, *source));
                            }
                        }
                    }
                }
            }
        }
    }

    fn read_tracking(&mut self, wire: &CandidateWire<'a>) {
        // Keep views only. Geometry is read when acquisition needs directions
        // or Parallel needs its nearest segment, as in the direct snap path.
        self.tracking_wires.push(*wire);
    }

    fn read_ray_wire(&mut self, wire: &CandidateWire<'a>) {
        self.ray_inputs.push(PreparedRayInput::Wire(*wire));
    }

    /// Reads the ray inputs into curves once, in their recorded order.
    fn materialize_ray_geometry(&self) {
        let mut geometry = self.ray_geometry.borrow_mut();
        if geometry.is_some() {
            return;
        }
        let mut pieces = Vec::new();
        let mut exact: HashMap<u32, bool> = HashMap::default();
        for input in &self.ray_inputs {
            match input {
                PreparedRayInput::Wire(wire) => {
                    let source = wire_source(wire);
                    if let Some(curves) = source_curves(wire) {
                        pieces.push(PreparedRayPiece::Source(curves, source));
                    } else {
                        for index in 0..wire.point_count().saturating_sub(1) {
                            pieces.push(PreparedRayPiece::Segment(
                                wp_f64(wire, index),
                                wp_f64(wire, index + 1),
                                source,
                            ));
                        }
                    }
                }
                PreparedRayInput::Segment(wire, key, a, b) => {
                    let handled = *exact.entry(*key).or_insert_with(|| {
                        let Some(wire) = wire.as_ref() else {
                            return false;
                        };
                        let Some(curves) = source_curves(wire) else {
                            return false;
                        };
                        pieces.push(PreparedRayPiece::Source(curves, wire_source(wire)));
                        true
                    });
                    if !handled {
                        pieces.push(PreparedRayPiece::Segment(
                            *a,
                            *b,
                            wire.as_ref().and_then(wire_source),
                        ));
                    }
                }
            }
        }
        *geometry = Some(pieces);
    }

    fn pool(
        &self,
        snapper: &Snapper,
        construction_ray: Option<(DVec3, DVec3)>,
    ) -> Vec<(BandKey, SnapResult)> {
        let (rays, extensions) = snapper.prepared_tracking_candidates(self, construction_ray);
        let rays_at = self.rays_at.unwrap_or(self.pool.len());
        let extensions_at = self.extensions_at.unwrap_or(self.pool.len());
        self.pool[..rays_at]
            .iter()
            .copied()
            .chain(rays)
            .chain(self.pool[rays_at..extensions_at].iter().copied())
            .chain(extensions)
            .chain(self.pool[extensions_at..].iter().copied())
            .collect()
    }

    pub(crate) fn snap(
        &self,
        snapper: &Snapper,
        construction_ray: Option<(DVec3, DVec3)>,
    ) -> Option<SnapResult> {
        let pool = self.pool(snapper, construction_ray);
        let keys: Vec<_> = pool.iter().map(|(key, _)| *key).collect();
        let mut best = band_best(&keys).map(|index| pool[index].1)?;
        snapper.guide_extension_bases(&mut best, self.view_rot, self.eye, self.bounds);
        Some(best)
    }

    pub(crate) fn snap_pair(
        &self,
        snapper: &Snapper,
        construction_ray: Option<(DVec3, DVec3)>,
        tracking_ray: Option<(DVec3, DVec3)>,
    ) -> (Option<SnapResult>, Option<SnapResult>) {
        if snapper.is_on(SnapType::Intersection) {
            self.prepare_rays(construction_ray.into_iter().chain(tracking_ray));
        }
        let base = self.snap(snapper, construction_ray);
        let tracked = tracking_ray.and_then(|ray| self.snap(snapper, Some(ray)));
        (base, tracked)
    }

    pub(crate) fn candidates(
        &self,
        snapper: &Snapper,
        construction_ray: Option<(DVec3, DVec3)>,
    ) -> Vec<SnapResult> {
        let pool = self.pool(snapper, construction_ray);
        let keys: Vec<_> = pool.iter().map(|(key, _)| *key).collect();
        let Some(index) = band_best(&keys) else {
            return Vec::new();
        };
        let mut found: Vec<_> = pool
            .into_iter()
            .map(|(_, mut hit)| {
                snapper.guide_extension_bases(&mut hit, self.view_rot, self.eye, self.bounds);
                hit
            })
            .collect();
        let best = found.remove(index);
        rank_snap_candidates(best, found, self.cursor_screen)
    }
}

pub struct Snapper {
    /// Global snap on/off toggle.  When false, all snapping is bypassed
    /// but the `enabled` set is preserved so it can be restored.
    pub snap_enabled: bool,
    /// Which snap modes are configured (used when `snap_enabled` is true).
    pub enabled: HashSet<SnapType>,
    /// 3D object-snap master toggle (F4). Independent of the 2D master:
    /// when false, solid B-rep snaps never fire but `enabled3d` is kept.
    pub snap3d_enabled: bool,
    /// Which 3D snap modes are configured (used when `snap3d_enabled`).
    pub enabled3d: HashSet<SnapType>,
    /// Grid snap on/off — a system fully separate from object snap. When on,
    /// `snap()` can pick the nearest grid corner; object snap never does.
    pub grid_snap_on: bool,
    /// World-space grid spacing.
    pub grid_spacing: f32,
    /// User-configurable snap spacing (SNAPUNIT X/Y). Used for grid-snap
    /// positions; kept separate from the adaptive `grid_spacing`, which
    /// tracks the visible grid step and drives tolerances. A double, as
    /// AutoCAD's SNAPUNIT is: a snapped point is `k * spacing` in f64.
    pub snap_spacing_x: f64,
    pub snap_spacing_y: f64,
    /// SNAPBASE: the world point the snap grid starts at. `None` keeps the
    /// drafting grid origin, which is the UCS origin (W20-C).
    pub snap_base: Option<DVec3>,
    /// Pixel-radius snap aperture, shared by OSNAP, tracking, polar and
    /// extension so the catch distance is the same everywhere.
    pub osnap_radius_px: f32,
    /// Object Snap Tracking on/off (F11).
    pub otrack_enabled: bool,
    /// Acquired OST points, world space. Tracking is planar: `tracking_dirs_at`
    /// builds every direction from X/Y with Z zeroed, and the rays follow.
    pub tracking_points: Vec<DVec3>,
    /// Edge directions at each acquired point (parallel to `tracking_points`):
    /// the line direction of every wire segment meeting at that corner, so
    /// OTRACK can offer an alignment ray along a segment's extension, not only
    /// the ortho/polar axes. Pulling the cursor along an acquired corner's edge
    /// then locks to that line (#219). Empty for a point that is not a segment
    /// endpoint (e.g. a midpoint or centre acquisition).
    pub tracking_dirs: Vec<Vec<DVec3>>,
    /// Perpendicular directions through each acquired tracking point.
    ///
    /// Kept separate from `tracking_dirs` because those directions are also
    /// consumed by Extension snap and extended-intersection logic. These rays
    /// belong only to OTRACK when Perpendicular OSNAP is enabled. (#695)
    pub tracking_perp_dirs: Vec<Vec<DVec3>>,
    /// Circular extensions of the arc ends at each acquired point (parallel to
    /// `tracking_points`). An arc continues along its own circle, so its
    /// Extension is a curve rather than a ray. See [`ArcExtension`].
    pub tracking_arcs: Vec<Vec<ArcExtension>>,
    /// The object snap each acquired point was taken from (parallel to
    /// `tracking_points`), so an alignment path can name its source in the tooltip.
    /// A missing entry reads as Endpoint.
    pub tracking_kinds: Vec<SnapType>,
    /// Pause, in milliseconds, over a snap point before it is acquired as a
    /// tracking point, or an acquired one is released. Sweeping across a point
    /// does neither, as in AutoCAD.
    pub acquire_dwell_ms: u32,
    /// The snap kind the current dwell is on (set with `last_snap_world`).
    dwell_kind: SnapType,
    /// The edge directions of the dwell point, read when the dwell starts (while
    /// the pointer is on it), so a pause acquired on the leaving move keeps them.
    dwell_dirs: Option<TrackingDirs>,
    /// Perpendicular direction carried from a point placed by typed distance
    /// along an Extension/OTRACK ray. It survives only until the next point
    /// commit, so the source ray can still drive a perpendicular construction
    /// through the newly placed point.
    post_distance_perp_dir: Option<DVec3>,
    /// Last snap world position (for dwell detection).
    pub last_snap_world: Option<DVec3>,
    /// When the cursor first rested near `last_snap_world`.
    pub dwell_since: Option<Instant>,
    /// Whether the current dwell already acquired/removed a point (fire once).
    pub dwell_acquired: bool,
    /// The point the in-progress command is drawing *from* (the rubber-band
    /// origin), if any. Perpendicular snap drops its foot from here so the new
    /// segment is genuinely perpendicular to the target — without it, perp
    /// would just give the nearest point on the line. Set before each `snap`.
    pub from_point: Option<glam::DVec3>,
    /// Parallel snap: the acquired reference as (unit direction, a point on the
    /// line). When the cursor's direction from the command's start point runs
    /// parallel to this, the point locks onto that parallel line; the point half
    /// marks the reference on screen. Works with only the Parallel object snap
    /// on — independent of OTRACK (#277).
    pub parallel_ref: Option<(DVec3, DVec3)>,
    /// Dwell state for acquiring/removing `parallel_ref`: the candidate line
    /// direction + point under the cursor, when it was first hovered, and
    /// whether this dwell has already fired (so it acquires/toggles once).
    parallel_dwell: Option<(DVec3, DVec3, Instant, bool)>,
    /// One-shot snap override (Shift+RMB menu): the (enabled set, snap on)
    /// pair saved when the override engaged, restored when it is consumed by
    /// the next point pick or cancelled. While `Some`, `enabled` holds only
    /// the override mode and `snap_enabled` is forced on — the override works
    /// even with running osnap off (#337).
    override_saved: Option<(HashSet<SnapType>, bool)>,
    /// Set by a snap whose intersection sweep ran out of its pair-work budget
    /// (see [`MAX_APERTURE_PAIR_WORK`]): some crossings in that cluster were not
    /// checked. Read once by [`Snapper::take_work_limit_notice`] so the user is told.
    work_limited: AtomicBool,
    /// The temporary tracking point (TT): the point the next point aligns to, with
    /// OTRACK's rays, until the next point is accepted. It takes part even with
    /// OTRACK off, and no acquired point does then.
    pub temporary_track: Option<DVec3>,
    /// Whether a Perpendicular snap with no base point offers the first point of a
    /// deferred perpendicular (LINE). The command sets it for each point.
    pub deferred_first_perpendicular: bool,
    /// The direction a polar angle is measured from, when POLARMODE measures it
    /// relative to the last segment (the host sets it per point; `None` for absolute).
    pub polar_reference: Option<DVec3>,
    /// Additional polar angles (POLARADDANG), in degrees, absolute: tracked from
    /// each acquired point and the base point whenever polar tracking is on.
    pub polar_additional_deg: Vec<f64>,
    /// OSNAPZ, OSNAPCOORD, AUTOSNAP, TRACKPATH and OSNAPANGLE as SETVAR holds
    /// them. Kept for the session and read back; the snap engine does not act on
    /// them yet (see the SETVAR arms in `commands/styleprops.rs`).
    pub osnap_z: i32,
    pub osnap_coord: i32,
    pub autosnap: i32,
    pub track_path: i32,
    pub osnap_angle_deg: f64,
}

impl Default for Snapper {
    fn default() -> Self {
        let mut enabled = HashSet::default();
        enabled.insert(SnapType::Endpoint);
        enabled.insert(SnapType::Midpoint);
        enabled.insert(SnapType::Center);
        enabled.insert(SnapType::Node);
        enabled.insert(SnapType::Quadrant);
        enabled.insert(SnapType::Intersection);
        enabled.insert(SnapType::Nearest);
        let mut enabled3d = HashSet::default();
        enabled3d.insert(SnapType::Vertex);
        enabled3d.insert(SnapType::EdgeMidpoint);
        enabled3d.insert(SnapType::FaceCenter);
        enabled3d.insert(SnapType::Knot);
        enabled3d.insert(SnapType::FacePerpendicular);
        // Nearest-to-face stays off by default: on dense curved solids it
        // would catch nearly every cursor position, masking the discrete
        // vertex/edge/face snaps. Opt in via the 3D Object Snap tab.
        Self {
            snap_enabled: true,
            enabled,
            snap3d_enabled: true,
            enabled3d,
            grid_snap_on: false,
            grid_spacing: 1.0,
            snap_spacing_x: 10.0,
            snap_spacing_y: 10.0,
            snap_base: None,
            osnap_radius_px: DEFAULT_OSNAP_RADIUS_PX,
            otrack_enabled: false,
            tracking_points: Vec::new(),
            tracking_dirs: Vec::new(),
            tracking_perp_dirs: Vec::new(),
            tracking_arcs: Vec::new(),
            tracking_kinds: Vec::new(),
            acquire_dwell_ms: DEFAULT_ACQUIRE_DWELL_MS,
            dwell_kind: SnapType::Endpoint,
            dwell_dirs: None,
            post_distance_perp_dir: None,
            last_snap_world: None,
            dwell_since: None,
            dwell_acquired: false,
            from_point: None,
            parallel_ref: None,
            parallel_dwell: None,
            override_saved: None,
            work_limited: AtomicBool::new(false),
            temporary_track: None,
            deferred_first_perpendicular: false,
            polar_reference: None,
            polar_additional_deg: Vec::new(),
            osnap_z: 0,
            osnap_coord: 2,
            autosnap: 55,
            track_path: 0,
            osnap_angle_deg: 0.0,
        }
    }
}

/// Inline stack-allocated collection of the positions of in-range wires (PF1-015 F2): a
/// position is the wire's index in the set's `get` order, and a wire is read from the set
/// when it is used, so the collection holds no copy. Up to 16 positions are inline, the rest
/// on the heap. Avoids heap allocations entirely on the interactive drafting and hover paths.
#[derive(Clone)]
struct InRangeWires {
    stack: [usize; 16],
    heap: Vec<usize>,
    count: usize,
}

impl InRangeWires {
    #[inline(always)]
    fn new() -> Self {
        Self {
            stack: [0; 16],
            heap: Vec::new(),
            count: 0,
        }
    }

    #[inline(always)]
    fn push(&mut self, position: usize) {
        if self.count < 16 {
            self.stack[self.count] = position;
        } else {
            if self.heap.is_empty() {
                self.heap.reserve(16);
                self.heap.extend_from_slice(&self.stack);
            }
            self.heap.push(position);
        }
        self.count += 1;
    }

    #[inline(always)]
    fn is_empty(&self) -> bool {
        self.count == 0
    }

    #[inline(always)]
    fn len(&self) -> usize {
        self.count
    }

    /// The position of the `index`-th in-range wire.
    #[inline(always)]
    fn at(&self, index: usize) -> Option<usize> {
        if index >= self.count {
            None
        } else if self.count <= 16 {
            Some(self.stack[index])
        } else {
            self.heap.get(index).copied()
        }
    }

    /// The in-range wires, each read from `wires` when it is reached.
    fn read<'b, W: WireSource + ?Sized>(
        &self,
        wires: &'b W,
    ) -> impl Iterator<Item = CandidateWire<'b>> {
        let positions: Vec<usize> = (0..self.count).filter_map(|index| self.at(index)).collect();
        positions.into_iter().filter_map(move |position| wires.get(position))
    }

    /// The `index`-th in-range wire, read from `wires`.
    fn wire<'b, W: WireSource + ?Sized>(&self, wires: &'b W, index: usize) -> Option<CandidateWire<'b>> {
        wires.get(self.at(index)?)
    }
}

/// The tooltip path of an extension from an acquired point `origin` out to `at`:
/// the distance along it, and the direction it runs in.
fn extension_tag(origin: DVec3, at: DVec3) -> PathTag {
    let (dx, dy) = (at.x - origin.x, at.y - origin.y);
    PathTag::Extension {
        distance: dx.hypot(dy),
        angle_deg: dy.atan2(dx).to_degrees().rem_euclid(360.0),
    }
}

/// Where a tracking ray comes from, for the name its tooltip gives it.
#[derive(Debug, Clone, Copy)]
enum RaySource {
    /// Drawn from an acquired point taken from this object snap.
    Acquired(SnapType),
    /// A polar angle from the base point.
    Polar,
    /// An ortho axis from the base point.
    Ortho,
    /// From the temporary tracking point (TT).
    Temporary,
}

/// The name an object snap gives itself in a tooltip ("Endpoint", "Midpoint", ...).
fn snap_mode_name(t: SnapType) -> &'static str {
    ALL_SNAP_MODES
        .iter()
        .find(|(mode, _, _)| *mode == t)
        .map_or("Point", |(_, _, name)| name)
}

/// The tooltip path of a tracking ray `dir` from `origin`, read at the point `at`
/// on it: the distance from the origin, and the ray's own direction angle.
fn ray_tag(origin: DVec3, dir: DVec3, kind: TrackingKind, source: RaySource, at: DVec3) -> PathTag {
    let angle_deg = dir.y.atan2(dir.x).to_degrees().rem_euclid(360.0);
    let distance = (at.x - origin.x).hypot(at.y - origin.y);
    match (kind, source) {
        (TrackingKind::Extension, _) => PathTag::Extension {
            distance,
            angle_deg,
        },
        (_, RaySource::Polar) => PathTag::Polar {
            distance,
            angle_deg,
        },
        (_, RaySource::Ortho) => PathTag::Alignment {
            source: "Ortho",
            angle_deg,
        },
        (_, RaySource::Temporary) => PathTag::Alignment {
            source: "Temporary",
            angle_deg,
        },
        (_, RaySource::Acquired(from)) => PathTag::Alignment {
            source: snap_mode_name(from),
            angle_deg,
        },
    }
}

impl Snapper {
    /// True when snap is globally on AND at least one mode is configured.
    pub fn is_active(&self) -> bool {
        self.snap_enabled && !self.enabled.is_empty()
    }

    pub fn is_on(&self, t: SnapType) -> bool {
        self.enabled.contains(&t)
    }

    /// Engage a one-shot snap override (Shift+RMB menu): only `t` snaps, even
    /// with running osnap off, until `clear_override` restores the saved
    /// configuration. Re-picking while active replaces the mode but keeps the
    /// original saved state.
    pub fn set_override(&mut self, t: SnapType) {
        if self.override_saved.is_none() {
            self.override_saved = Some((self.enabled.clone(), self.snap_enabled));
        }
        self.enabled = std::iter::once(t).collect();
        self.snap_enabled = true;
    }

    /// One-shot "None" override (Snap Overrides ▸ None): the next pick takes
    /// the raw cursor point, ignoring every running object snap, after which
    /// `clear_override` restores the saved configuration.
    pub fn set_override_none(&mut self) {
        if self.override_saved.is_none() {
            self.override_saved = Some((self.enabled.clone(), self.snap_enabled));
        }
        self.enabled.clear();
        self.snap_enabled = false;
    }

    /// Restore the pre-override snap configuration. No-op when inactive.
    pub fn clear_override(&mut self) {
        if let Some((enabled, on)) = self.override_saved.take() {
            self.enabled = enabled;
            self.snap_enabled = on;
        }
    }

    /// Whether temporary tracking points are being acquired and drawn: OTRACK
    /// on, or the Extension object snap on. Extension tracks a segment's line
    /// only from an acquired endpoint, and works independently of OTRACK's
    /// on/off state (#262).
    pub fn tracking_active(&self) -> bool {
        self.otrack_enabled || (self.snap_enabled && self.is_on(SnapType::Extension))
    }

    /// Whether an alignment guide may be on screen — tracking (above) OR a
    /// Parallel lock. Used to gate the guide-line projection; Parallel draws its
    /// alignment guide without acquiring tracking points. (#277)
    pub fn alignment_active(&self) -> bool {
        self.tracking_active() || (self.snap_enabled && self.is_on(SnapType::Parallel))
    }

    pub fn toggle_global(&mut self) {
        self.snap_enabled = !self.snap_enabled;
    }

    /// Grid snap on/off — independent of the object-snap master and mode set.
    pub fn grid_snap(&self) -> bool {
        self.grid_snap_on
    }

    pub fn toggle_grid_snap(&mut self) {
        self.grid_snap_on = !self.grid_snap_on;
    }

    /// 3D object snap on/off (F4) — independent of the 2D object-snap master
    /// and mode set. Only gates the solid B-rep snaps (`Vertex`,
    /// `EdgeMidpoint`).
    pub fn snap3d(&self) -> bool {
        self.snap3d_enabled
    }

    pub fn toggle_snap3d(&mut self) {
        self.snap3d_enabled = !self.snap3d_enabled;
    }

    /// Whether 3D snap mode `t` can fire: master on and mode configured.
    pub fn is_on_3d(&self, t: SnapType) -> bool {
        self.snap3d_enabled && self.enabled3d.contains(&t)
    }

    pub fn toggle_3d(&mut self, t: SnapType) {
        if !self.enabled3d.remove(&t) {
            self.enabled3d.insert(t);
        }
    }

    pub fn toggle(&mut self, t: SnapType) {
        if !self.enabled.remove(&t) {
            self.enabled.insert(t);
        }
    }

    pub fn all_on(&self) -> bool {
        ALL_SNAP_MODES
            .iter()
            .all(|(t, _, _)| self.enabled.contains(t))
    }
    pub fn none_on(&self) -> bool {
        self.enabled.is_empty()
    }

    pub fn enable_all(&mut self) {
        for &(t, _, _) in ALL_SNAP_MODES {
            self.enabled.insert(t);
        }
    }
    pub fn disable_all(&mut self) {
        self.enabled.clear();
    }

    /// Update the acquisition state from the snap under the cursor, on every
    /// pointer sample. `snap` is what the cursor resolved to.
    ///
    /// Acquisition is by pause only, as AutoCAD: a point is acquired when the
    /// pointer rests on it for `acquire_dwell_ms`, and an acquired point is released
    /// when the pointer rests on it for that long. A pointer that merely sweeps
    /// across a point, however fast, neither acquires nor releases it. A still
    /// pointer sends no move events, so a pause that ends with the pointer leaving
    /// the point is taken on the leaving move (`acquire_on_leave`).
    pub fn update_otrack_dwell<W: WireSource + ?Sized>(
        &mut self,
        snap: Option<SnapResult>,
        wires: &W,
        view_rot: glam::Mat4,
        eye: glam::DVec3,
        bounds: iced::Rectangle,
        now: Instant,
    ) {
        self.update_otrack_dwell_with(
            snap,
            |point| tracking_dirs_at(point, wires),
            view_rot,
            eye,
            bounds,
            now,
        );
    }

    pub(crate) fn update_otrack_dwell_prepared(
        &mut self,
        snap: Option<SnapResult>,
        prepared: &PreparedSnap<'_>,
        now: Instant,
    ) {
        self.update_otrack_dwell_with(
            snap,
            |point| prepared.tracking_dirs_at(point),
            prepared.view_rot,
            prepared.eye,
            prepared.bounds,
            now,
        );
    }

    fn update_otrack_dwell_with(
        &mut self,
        snap: Option<SnapResult>,
        mut directions: impl FnMut(DVec3) -> TrackingDirs,
        view_rot: Mat4,
        eye: DVec3,
        bounds: Rectangle,
        now: Instant,
    ) {
        // Extension uses acquired points even when OTRACK is off. (#262)
        if !self.tracking_active() {
            self.clear_dwell();
            return;
        }
        // With OTRACK off, acquisition is Extension-driven, and Extension tracks
        // a line only from a real segment endpoint, so acquire endpoints only.
        // This stops a paused cursor on an extension foot (or a midpoint/centre)
        // from being acquired and evicting, through the cap, the very endpoint the
        // user acquired (#262). OTRACK keeps acquiring any snap point.
        let endpoints_only = !self.otrack_enabled;

        // Acquire only stable geometric snap points for OTRACK. (#716)
        let hit = snap.filter(|hit| {
            matches!(
                hit.snap_type,
                SnapType::Endpoint
                    | SnapType::Midpoint
                    | SnapType::Center
                    | SnapType::Node
                    | SnapType::Quadrant
                    | SnapType::Intersection
                    | SnapType::Insertion
                    | SnapType::ApparentIntersection
            )
        });
        let Some(hit) = hit else {
            // Left all geometry: take the pause on the point left behind, if long enough.
            self.acquire_on_leave(now, &mut directions, endpoints_only);
            self.clear_dwell();
            return;
        };
        let point = hit.world;
        let same_point = self.last_snap_world.is_some_and(|prev| {
            let a = world_to_screen(point, view_rot, eye, bounds);
            let b = world_to_screen(prev, view_rot, eye, bounds);
            dist2(a, b) < DWELL_PX * DWELL_PX
        });
        if !same_point {
            // Moved onto another point: take the pause on the one left behind, then
            // start the pause on this one. Its directions are read now, while the
            // pointer is on it (SN1-004).
            self.acquire_on_leave(now, &mut directions, endpoints_only);
            self.last_snap_world = Some(point);
            self.dwell_since = Some(now);
            self.dwell_acquired = false;
            self.dwell_kind = hit.snap_type;
            self.dwell_dirs = Some(directions(point));
        }
        if self.dwell_acquired {
            return;
        }
        let paused = self.dwell_since.is_some_and(|since| {
            now.duration_since(since).as_millis() >= u128::from(self.acquire_dwell_ms)
        });
        if paused {
            self.dwell_acquired = true;
            self.toggle_tracking_point_with_dirs(
                point,
                self.dwell_kind,
                directions(point),
                endpoints_only,
            );
        }
    }

    /// Forget the current pause: the next snap starts a new one.
    fn clear_dwell(&mut self) {
        self.last_snap_world = None;
        self.dwell_since = None;
        self.dwell_acquired = false;
        self.dwell_dirs = None;
    }

    /// Immediately acquire the explicitly engaged grip as a tracking point.
    ///
    /// A grip was deliberately selected by the user, so unlike ordinary cursor
    /// acquisition it should not require dwell before OTRACK/Extension can use
    /// its original position and incident edge directions.
    ///
    /// `wires` must be the frozen pre-drag geometry. It is used only here to
    /// capture directions; it is never added to normal OSNAP candidates.
    pub fn acquire_grip_tracking_point<W: WireSource + ?Sized>(
        &mut self,
        p: DVec3,
        wires: &W,
    ) {
        if !self.tracking_active() {
            return;
        }

        // With OTRACK disabled, Extension remains endpoint-only.
        let endpoints_only = !self.otrack_enabled;

        self.acquire_tracking_point(p, SnapType::Endpoint, wires, endpoints_only);
    }

    /// The snap kind an acquired point was taken from. A point without a recorded
    /// kind reads as an endpoint, which is what the grips and tests supply.
    pub fn tracking_kind(&self, index: usize) -> SnapType {
        self.tracking_kinds
            .get(index)
            .copied()
            .unwrap_or(SnapType::Endpoint)
    }

    /// Keep the per-point kinds the length of `tracking_points`, so one index
    /// names one acquired point across all the per-point lists.
    fn align_tracking_kinds(&mut self) {
        self.tracking_kinds
            .resize(self.tracking_points.len(), SnapType::Endpoint);
    }

    #[cfg(test)]
    fn toggle_tracking_point<W: WireSource + ?Sized>(
        &mut self,
        p: DVec3,
        kind: SnapType,
        wires: &W,
        endpoints_only: bool,
    ) {
        let dirs = tracking_dirs_at(p, wires);
        self.toggle_tracking_point_with_dirs(p, kind, dirs, endpoints_only);
    }

    /// Toggle a point whose directions were read
    /// earlier, while the pointer was on it.
    fn toggle_tracking_point_with_dirs(
        &mut self,
        p: DVec3,
        kind: SnapType,
        dirs: TrackingDirs,
        endpoints_only: bool,
    ) {
        let existing = self
            .tracking_points
            .iter()
            .position(|t| same_tracking_point(*t, p));
        match existing {
            Some(idx) => self.remove_tracking_point(idx),
            None => self.push_tracking_point(p, kind, dirs, endpoints_only),
        }
    }

    /// Drop the acquired point at `idx` with its directions, arcs and kind.
    fn remove_tracking_point(&mut self, idx: usize) {
        self.align_tracking_kinds();
        self.tracking_points.remove(idx);
        self.tracking_kinds.remove(idx);
        if idx < self.tracking_dirs.len() {
            self.tracking_dirs.remove(idx);
        }
        if idx < self.tracking_perp_dirs.len() {
            self.tracking_perp_dirs.remove(idx);
        }
        if idx < self.tracking_arcs.len() {
            self.tracking_arcs.remove(idx);
        }
    }

    /// Add `p` as a tracking point (capturing its corner edge directions) unless
    /// it is already tracked; drops the oldest when the cap of
    /// [`MAX_TRACKING_POINTS`] is reached. Edge directions are scanned once here,
    /// at acquisition, so OTRACK can align to a segment's extension without
    /// rescanning geometry per move (#219).
    fn acquire_tracking_point<W: WireSource + ?Sized>(
        &mut self,
        p: DVec3,
        kind: SnapType,
        wires: &W,
        endpoints_only: bool,
    ) {
        if self.tracking_points.iter().any(|t| same_tracking_point(*t, p)) {
            return;
        }
        let dirs = tracking_dirs_at(p, wires);
        self.push_tracking_point(p, kind, dirs, endpoints_only);
    }

    /// Add `p` with the directions it was read with, dropping the oldest point when
    /// the cap is reached.
    fn push_tracking_point(
        &mut self,
        p: DVec3,
        kind: SnapType,
        dirs: TrackingDirs,
        endpoints_only: bool,
    ) {
        if self.tracking_points.iter().any(|t| same_tracking_point(*t, p)) {
            return;
        }
        let (dirs, perp_dirs, arcs) = dirs;
        // Edge directions double as an endpoint test: a point with no incident
        // segment (a midpoint, centre, intersection or extension foot) has
        // none. Extension-driven acquisition (#262) keeps only endpoints.
        if endpoints_only && dirs.is_empty() && arcs.is_empty() {
            return;
        }
        self.align_tracking_kinds();
        if self.tracking_points.len() >= MAX_TRACKING_POINTS {
            self.remove_tracking_point(0);
        }
        self.tracking_points.push(p);
        self.tracking_kinds.push(kind);
        self.tracking_dirs.push(dirs);
        self.tracking_perp_dirs.push(perp_dirs);
        self.tracking_arcs.push(arcs);
    }

    /// Acquire the point the pointer was on, when its pause reached
    /// `acquire_dwell_ms` before the pointer left it. A pause already acted on in
    /// place is not taken twice.
    fn acquire_on_leave(
        &mut self,
        now: Instant,
        directions: &mut impl FnMut(DVec3) -> TrackingDirs,
        endpoints_only: bool,
    ) {
        if self.dwell_acquired {
            return;
        }
        let (Some(prev), Some(since)) = (self.last_snap_world, self.dwell_since) else {
            return;
        };
        if now.duration_since(since).as_millis() >= u128::from(self.acquire_dwell_ms) {
            self.dwell_acquired = true;
            match self.dwell_dirs.take() {
                Some(dirs) => self.toggle_tracking_point_with_dirs(
                    prev,
                    self.dwell_kind,
                    dirs,
                    endpoints_only,
                ),
                None => self.toggle_tracking_point_with_dirs(
                    prev,
                    self.dwell_kind,
                    directions(prev),
                    endpoints_only,
                ),
            }
        }
    }

    /// Project the cursor onto acquired tracking rays and eligible crossings.
    pub fn otrack_snap(
        &self,
        cursor_world: DVec3,
        view_rot: glam::Mat4,
        eye: glam::DVec3,
        bounds: iced::Rectangle,
        polar_step_deg: Option<f32>,
        last_point: Option<DVec3>,
        required_crossing_ray: Option<(DVec3, DVec3)>,
        // Ortho on: the axis from `last_point` is a hard lock. Only crossings of
        // an acquired ray with that axis lock; single tracking rays are
        // suppressed so the cursor can't leave the ortho axis. (#218)
        ortho: bool,
        // UCS axes in world space: tracking rays follow the active UCS while
        // their world geometry stays in f64.
        ucs_x: DVec3,
        ucs_y: DVec3,
    ) -> Option<OtrackHit> {
        // A point created by typed distance along Extension/OTRACK carries
        // that source direction for exactly one following point. Perpendicular
        // OSNAP may use it even when F11 tracking itself is off.
        let carried_perp = if self.is_on(SnapType::Perpendicular) {
            self.post_distance_perp_dir.zip(last_point)
        } else {
            None
        };

        // Acquired points take part only with OTRACK on. A temporary point (TT) takes
        // part on its own, so it aligns the next point with OTRACK off too.
        let (acquired, acquired_dirs, acquired_perps): (
            &[DVec3],
            &[Vec<DVec3>],
            &[Vec<DVec3>],
        ) = if self.otrack_enabled {
            (&self.tracking_points, &self.tracking_dirs, &self.tracking_perp_dirs)
        } else {
            (&[], &[], &[])
        };
        if acquired.is_empty() && self.temporary_track.is_none() && carried_perp.is_none() {
            return None;
        }

        let cursor_screen = world_to_screen(cursor_world, view_rot, eye, bounds);
        // Use the same aperture as OSNAP so the catch distance is uniform.
        let r = self.osnap_radius_px;
        let screen_dist = |w: DVec3| {
            let s = world_to_screen(w, view_rot, eye, bounds);
            ((s.x - cursor_screen.x).powi(2) + (s.y - cursor_screen.y).powi(2)).sqrt()
        };

        // Only rays near the cursor direction can fall inside the aperture.
        // Quantize that direction and keep its two neighbours; enumerating all
        // 180 rays at a 1° polar increment multiplied every tracking-point and
        // ray-intersection check for no observable benefit.
        // Polar angles are multiples of the increment measured from the reference
        // direction (the last segment under POLARMODE relative, else the X axis), and
        // the additional angles (POLARADDANG) are tracked from the same reference.
        let reference_deg = self
            .polar_reference
            .map_or(0.0, |r| (r.dot(ucs_y)).atan2(r.dot(ucs_x)).to_degrees());
        let additional_deg = &self.polar_additional_deg;
        let ray_angles = |origin: DVec3| -> Vec<f64> {
            let Some(step) = polar_step_deg.filter(|s| valid_polar_increment(*s)) else {
                return vec![0.0, 90.0];
            };
            let step = step as f64;
            let d = cursor_world - origin;
            let ux = d.dot(ucs_x);
            let uy = d.dot(ucs_y);
            let mut out = Vec::new();
            if ux * ux + uy * uy < 1e-24 {
                out.push(reference_deg.rem_euclid(180.0));
            } else {
                let relative = uy.atan2(ux).to_degrees() - reference_deg;
                let nearest = reference_deg + (relative / step).round() * step;
                out.extend([nearest - step, nearest, nearest + step].map(|a| a.rem_euclid(180.0)));
            }
            out.extend(additional_deg.iter().map(|a| a.rem_euclid(180.0)));
            out.sort_by(f64::total_cmp);
            out.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
            out
        };

        // Build candidate rays tagged by origin group so two rays sharing an
        // origin (a parallel pencil that only meets at that origin) are never
        // intersected with each other.
        struct Ray {
            origin: DVec3,
            dir: DVec3,
            group: usize,
            kind: TrackingKind,
            source: RaySource,
        }
        let mut rays: Vec<Ray> = Vec::new();
        let origins: Vec<DVec3> = acquired
            .iter()
            .chain(self.temporary_track.iter())
            .copied()
            .collect();
        for (gi, &tp) in origins.iter().enumerate() {
            // The temporary point is the last origin: it has no edges or perpendiculars,
            // and no base-to-point ray.
            let temporary = gi >= acquired.len();
            let source = if temporary {
                RaySource::Temporary
            } else {
                RaySource::Acquired(self.tracking_kind(gi))
            };
            for adeg in ray_angles(tp) {
                let ar = adeg.to_radians();
                rays.push(Ray {
                    origin: tp,
                    dir: ucs_x * ar.cos() + ucs_y * ar.sin(),
                    group: gi,
                    source,
                    kind: TrackingKind::Generic,
                });
            }
            // Extension rays along the corner's own edges (world-space geometry
            // directions — already oriented, no UCS rotation). Included in the
            // single-ray set so pulling the cursor along a segment's extension
            // locks to it. (#219)
            if let Some(edirs) = acquired_dirs.get(gi) {
                for &d in edirs {
                    rays.push(Ray {
                        origin: tp,
                        dir: d,
                        group: gi,
                        source,
                        kind: TrackingKind::Extension,
                    });
                }
            }
            // Perpendicular tracking ray through the acquired point.
            //
            // This is intentionally OTRACK-only. `tracking_dirs` continues to contain
            // only real edge directions so Extension and extended intersections are not
            // polluted by synthetic perpendicular rays. (#695)
            if self.is_on(SnapType::Perpendicular) {
                if let Some(pdirs) = acquired_perps.get(gi) {
                    for &d in pdirs {
                        rays.push(Ray {
                            origin: tp,
                            dir: d,
                            group: gi,
                            source,
                            kind: TrackingKind::Perpendicular,
                        });
                    }
                }
            }
            // Ray from the command's base point toward this acquired corner:
            // once the first point is placed, the cursor can lock onto the line
            // joining that base point and an existing corner — the direction
            // *between* them, not only the ortho/polar axes or the corner's own
            // edges. Grouped with the corner so it never self-intersects with
            // that corner's other rays (they meet only at the corner).
            if let Some(bp) = last_point.filter(|_| !temporary) {
                let d = tp - bp;
                let len2 = d.x * d.x + d.y * d.y;
                if len2 > 1e-24 {
                    let inv = 1.0 / len2.sqrt();
                    rays.push(Ray {
                        origin: bp,
                        dir: DVec3::new(d.x * inv, d.y * inv, 0.0),
                        group: gi,
                        source,
                        kind: TrackingKind::Generic,
                    });
                }
            }
        }
        // Typed distance along an Extension/OTRACK ray creates a new point
        // that still knows the direction it came from. Offer exactly one
        // perpendicular ray through that new point for the following pick.
        if let Some((dir, origin)) = carried_perp {
            rays.push(Ray {
                origin,
                dir,
                group: origins.len(),
                kind: TrackingKind::Perpendicular,
                source: RaySource::Acquired(SnapType::Perpendicular),
            });
        }

        // OTRACK rays come first; the auxiliary rays appended below (polar from
        // last_point, ortho axis from last_point) only participate in
        // intersection locking, never in single-ray fallback.
        let otrack_ray_count = rays.len();
        const POLAR_GROUP: usize = usize::MAX;
        const ORTHO_GROUP: usize = usize::MAX - 1;
        if let (Some(_), Some(lp)) = (polar_step_deg.filter(|s| valid_polar_increment(*s)), last_point) {
            for angle in ray_angles(lp) {
                let ar = angle.to_radians();
                rays.push(Ray {
                    origin: lp,
                    dir: ucs_x * ar.cos() + ucs_y * ar.sin(),
                    group: POLAR_GROUP,
                    kind: TrackingKind::Generic,
                    source: RaySource::Polar,
                });
            }
        }
        // Ortho axis rays from `last_point`, so a tracking ray crossing the
        // ortho axis locks on-axis (the useful corner-finding case). (#218)
        let ortho_lock = ortho && last_point.is_some();
        if let (true, Some(lp)) = (ortho_lock, last_point) {
            for &adeg in &[0.0_f64, 90.0] {
                let ar = adeg.to_radians();
                rays.push(Ray {
                    origin: lp,
                    dir: ucs_x * ar.cos() + ucs_y * ar.sin(),
                    group: ORTHO_GROUP,
                    kind: TrackingKind::Generic,
                    source: RaySource::Ortho,
                });
            }
        }

        // ── Intersection lock — crossing of two vectors from distinct origins.
        let mut best_x: Option<(f32, OtrackHit)> = None;
        for i in 0..rays.len() {
            for j in (i + 1)..rays.len() {
                if rays[i].group == rays[j].group {
                    continue;
                }
                if required_crossing_ray.is_some_and(|(origin, dir)| {
                    !((rays[i].origin == origin && rays[i].dir == dir)
                        || (rays[j].origin == origin && rays[j].dir == dir))
                }) {
                    continue;
                }
                // Under an ortho lock only crossings that involve the ortho axis
                // are valid — every other crossing lies off it. (#218)
                if ortho_lock && rays[i].group != ORTHO_GROUP && rays[j].group != ORTHO_GROUP {
                    continue;
                }
                let Some(x) =
                    line_intersect_xy(rays[i].origin, rays[i].dir, rays[j].origin, rays[j].dir)
                else {
                    continue;
                };
                if required_crossing_ray.is_some_and(|(origin, dir)| {
                    let len2 = dir.x * dir.x + dir.y * dir.y;
                    let t = ((x.x - origin.x) * dir.x + (x.y - origin.y) * dir.y) / len2;
                    t <= 0.0 || !one_px_beyond(origin, x, view_rot, eye, bounds)
                }) {
                    continue;
                }
                let sd = screen_dist(x);
                if sd < r && best_x.as_ref().map_or(true, |(bd, _)| sd < *bd) {
                    // Report an acquired tracking ray (not an auxiliary
                    // last_point ray) as base/dir for typed-distance entry.
                    let (ot, other) = if rays[i].group != POLAR_GROUP
                        && rays[i].group != ORTHO_GROUP
                    {
                        (&rays[i], &rays[j])
                    } else {
                        (&rays[j], &rays[i])
                    };
                    // Point each ray the way the crossing lies from its own
                    // origin, so the guide drawn for it runs through the lock
                    // rather than away from it.
                    let outward = |ray: &Ray| {
                        let t = (x.x - ray.origin.x) * ray.dir.x
                            + (x.y - ray.origin.y) * ray.dir.y;
                        if t >= 0.0 {
                            ray.dir
                        } else {
                            -ray.dir
                        }
                    };
                    let dir_out = outward(ot);
                    // The paths are named by their own direction, as drawn.
                    let tag_ot = ray_tag(ot.origin, ot.dir, ot.kind, ot.source, x);
                    let tag_other = ray_tag(other.origin, other.dir, other.kind, other.source, x);
                    best_x = Some((
                        sd,
                        OtrackHit {
                            aligned: x,
                            dir: dir_out,
                            base: ot.origin,
                            // The vector the reported one crosses. Both are
                            // drawn, so the intersection reads as one. (#1313)
                            cross: Some((other.origin, outward(other))),
                            kind: ot.kind,
                            tooltip: Some(SnapTooltip::Crossing(tag_ot, tag_other)),
                        }
                    ));
                }
            }
        }
        if let Some((_, h)) = best_x {
            return Some(h);
        }
        if required_crossing_ray.is_some() {
            return None;
        }

        // With Ortho on and a base point, the axis is a hard lock: no single
        // tracking ray may pull the cursor off it. Only crossings with the
        // ortho axis (handled above) lock; otherwise defer to the caller's
        // ortho constraint. (#218)
        if ortho_lock {
            return None;
        }

        // ── Single-ray alignment (OTRACK rays only) ──
        let mut best: Option<(f32, OtrackHit)> = None;
        for ray in rays.iter().take(otrack_ray_count) {
            let t = (cursor_world.x - ray.origin.x) * ray.dir.x
                + (cursor_world.y - ray.origin.y) * ray.dir.y;
            let aligned = DVec3::new(
                ray.origin.x + ray.dir.x * t,
                ray.origin.y + ray.dir.y * t,
                ray.origin.z,
            );
            let sd = screen_dist(aligned);
            if sd < r && best.as_ref().map_or(true, |(bd, _)| sd < *bd) {
                let dir_out = if t >= 0.0 { ray.dir } else { -ray.dir };
                best = Some((
                    sd,
                    OtrackHit {
                        aligned,
                        dir: dir_out,
                        base: ray.origin,
                        // A single-ray alignment has no second vector.
                        cross: None,
                        kind: ray.kind,
                        tooltip: Some(SnapTooltip::Path(ray_tag(
                            ray.origin, ray.dir, ray.kind, ray.source, aligned,
                        ))),
                    },
                ));
            }
        }
        best.map(|(_, h)| h)
    }

    /// Carry the direction of a reference ray used by typed-distance entry
    /// into the next point, as its perpendicular construction direction.
    pub fn remember_distance_reference(&mut self, dir: DVec3) {
        let planar = DVec3::new(dir.x, dir.y, 0.0);
        self.post_distance_perp_dir = planar
            .try_normalize()
            .map(|unit| DVec3::new(-unit.y, unit.x, 0.0));
    }

    /// Set the temporary tracking point (TT) the next point aligns to. It lasts until
    /// the next point is accepted.
    pub fn set_temporary_track(&mut self, p: DVec3) {
        self.temporary_track = Some(p);
    }

    /// Clear all acquired tracking points (e.g. when command ends).
    pub fn clear_tracking(&mut self) {
        self.tracking_points.clear();
        self.tracking_dirs.clear();
        self.tracking_perp_dirs.clear();
        self.tracking_arcs.clear();
        self.temporary_track = None;
        self.post_distance_perp_dir = None;
        self.parallel_ref = None;
        self.parallel_dwell = None;
        self.last_snap_world = None;
        self.dwell_since = None;
        self.dwell_acquired = false;
        self.dwell_dirs = None;
        self.tracking_kinds.clear();
    }

    /// Parallel snap acquisition. When the Parallel object snap is on, hovering
    /// a line (or polyline segment) for a short dwell acquires it as the parallel
    /// reference (its direction + a point on it, which marks it on screen); the
    /// reference persists once the cursor moves off so the user can then draw
    /// parallel to it. Dwelling on the SAME reference line again removes it
    /// (toggle). Curves (circle/arc/ellipse) are ignored — "parallel to a curve"
    /// is undefined. Call on every viewport move. (#277)
    pub fn update_parallel<W: WireSource + ?Sized>(
        &mut self,
        cursor_world: DVec3,
        wires: &W,
        view_rot: glam::Mat4,
        eye: glam::DVec3,
        bounds: iced::Rectangle,
        now: Instant,
    ) {
        let candidate = if self.snap_enabled && self.is_on(SnapType::Parallel) {
            nearest_segment(
                cursor_world,
                wires,
                view_rot,
                eye,
                bounds,
                self.osnap_radius_px,
            )
        } else {
            None
        };
        self.update_parallel_candidate(candidate, view_rot, eye, bounds, now);
    }

    pub(crate) fn update_parallel_prepared(&mut self, prepared: &PreparedSnap<'_>, now: Instant) {
        let candidate = if self.snap_enabled && self.is_on(SnapType::Parallel) {
            nearest_segment_from_pieces(
                prepared.cursor_world,
                prepared.tracking_wires.iter().flat_map(parallel_pieces),
                prepared.view_rot,
                prepared.eye,
                prepared.bounds,
                self.osnap_radius_px,
            )
        } else {
            None
        };
        self.update_parallel_candidate(
            candidate,
            prepared.view_rot,
            prepared.eye,
            prepared.bounds,
            now,
        );
    }

    fn update_parallel_candidate(
        &mut self,
        candidate: Option<(DVec3, DVec3)>,
        view_rot: Mat4,
        eye: DVec3,
        bounds: Rectangle,
        now: Instant,
    ) {
        if !(self.snap_enabled && self.is_on(SnapType::Parallel)) {
            self.parallel_ref = None;
            self.parallel_dwell = None;
            return;
        }
        const PAR_DWELL_MS: u128 = 150;
        let parallel = |a: DVec3, b: DVec3| (a.x * b.x + a.y * b.y).abs() > 0.9998;
        let Some((dir, pt)) = candidate else {
            // Off all lines: drop the in-progress candidate, keep the reference.
            self.parallel_dwell = None;
            return;
        };
        // Restart the dwell when the hovered line changes (different direction,
        // or a parallel line far from the candidate's point on screen).
        let same_candidate = self.parallel_dwell.map_or(false, |(cd, cp, _, _)| {
            parallel(cd, dir)
                && screen_perp_dist(pt, cp, cd, view_rot, eye, bounds) < self.osnap_radius_px
        });
        match self.parallel_dwell {
            Some((cd, cp, since, fired)) if same_candidate => {
                if !fired && now.duration_since(since).as_millis() >= PAR_DWELL_MS {
                    // Dwelt long enough: acquire this line, or remove it if it is
                    // already the reference (hovering it a second time toggles).
                    let is_ref = self.parallel_ref.map_or(false, |(rd, rp)| {
                        parallel(rd, dir)
                            && screen_perp_dist(pt, rp, rd, view_rot, eye, bounds)
                                < self.osnap_radius_px
                    });
                    self.parallel_ref = if is_ref { None } else { Some((dir, pt)) };
                    self.parallel_dwell = Some((cd, cp, since, true));
                }
            }
            _ => self.parallel_dwell = Some((dir, pt, now, false)),
        }
    }

    /// Parallel lock: if the cursor's direction from `base` runs parallel to the
    /// acquired reference, snap the point onto the line through `base` parallel
    /// to the reference (locking when the cursor sits within the snap aperture
    /// of that line). Independent of OTRACK. (#277)
    pub fn parallel_snap(
        &self,
        cursor_world: DVec3,
        base: Option<DVec3>,
        view_rot: glam::Mat4,
        eye: glam::DVec3,
        bounds: iced::Rectangle,
    ) -> Option<SnapResult> {
        if !(self.snap_enabled && self.is_on(SnapType::Parallel)) {
            return None;
        }
        let (dir, _) = self.parallel_ref?;
        let base = base?;
        let d = cursor_world - base;
        // Need a bit of travel from the base, and the cursor must be pulling
        // roughly along the reference (not backward-only noise near the base).
        if (d.x * d.x + d.y * d.y).sqrt() < self.grid_spacing as f64 * 0.01 {
            return None;
        }
        let t = d.x * dir.x + d.y * dir.y;
        let locked = base + dir * t;
        let sl = world_to_screen(locked, view_rot, eye, bounds);
        let sc = world_to_screen(cursor_world, view_rot, eye, bounds);
        if dist2(sl, sc) > self.osnap_radius_px * self.osnap_radius_px {
            return None; // cursor not near the parallel line — don't lock
        }
        Some(SnapResult {
            world: locked,
            screen: sl,
            snap_type: SnapType::Parallel,
            tangent_obj: None,
            extension_base: None,
            extension_base2: None,
            extension_origin: None,
            extension_dir: None,
            viewport: None,
            source: None,
            secondary_source: None,
            model_point: None,
            perpendicular_obj: None,
            tooltip: None,
        })
    }

    /// Only runs Tangent snap — used when a command needs object picks via tangent.
    pub fn snap_tangent_only<W: WireSource + ?Sized>(
        &self,
        cursor_world: DVec3,
        cursor_screen: Point,
        wires: &W,
        view_rot: Mat4,
        eye: glam::DVec3,
        bounds: Rectangle,
    ) -> Option<SnapResult> {
        self.prepare_tangent_only(cursor_world, cursor_screen, wires, view_rot, eye, bounds)
            .1
    }

    pub(crate) fn prepare_tangent_only<'a, W: WireSource + ?Sized>(
        &self,
        cursor_world: DVec3,
        cursor_screen: Point,
        wires: &'a W,
        view_rot: Mat4,
        eye: DVec3,
        bounds: Rectangle,
    ) -> (PreparedSnap<'a>, Option<SnapResult>) {
        let tmp = Snapper {
            snap_enabled: true,
            enabled: {
                let mut s = HashSet::default();
                s.insert(SnapType::Tangent);
                s
            },
            grid_snap_on: false,
            grid_spacing: self.grid_spacing,
            snap_spacing_x: self.snap_spacing_x,
            snap_spacing_y: self.snap_spacing_y,
            snap_base: self.snap_base,
            snap3d_enabled: false,
            enabled3d: HashSet::default(),
            osnap_radius_px: self.osnap_radius_px,
            otrack_enabled: false,
            tracking_points: Vec::new(),
            tracking_dirs: Vec::new(),
            tracking_perp_dirs: Vec::new(),
            tracking_arcs: Vec::new(),
            tracking_kinds: Vec::new(),
            acquire_dwell_ms: self.acquire_dwell_ms,
            dwell_kind: SnapType::Endpoint,
            dwell_dirs: None,
            post_distance_perp_dir: None,
            last_snap_world: None,
            dwell_since: None,
            dwell_acquired: false,
            from_point: None,
            parallel_ref: None,
            parallel_dwell: None,
            override_saved: None,
            work_limited: AtomicBool::new(false),
            temporary_track: None,
            deferred_first_perpendicular: false,
            polar_reference: None,
            polar_additional_deg: Vec::new(),
            osnap_z: self.osnap_z,
            osnap_coord: self.osnap_coord,
            autosnap: self.autosnap,
            track_path: self.track_path,
            osnap_angle_deg: self.osnap_angle_deg,
        };
        // Tangent-only: Grid is disabled here, so the grid basis is irrelevant.
        let prepared = tmp.prepare_snap_with_tracking(
            cursor_world,
            cursor_screen,
            wires,
            view_rot,
            eye,
            bounds,
            DVec3::ZERO,
            (DVec3::X, DVec3::Y, DVec3::Z),
            self.tracking_active() || self.is_on(SnapType::Parallel),
        );
        let hit = prepared.snap(&tmp, None);
        (prepared, hit)
    }

    /// Whether the last snap ran out of intersection work (see
    /// [`MAX_APERTURE_PAIR_WORK`]) and clears the mark, so a caller reports it once.
    pub fn take_work_limit_notice(&self) -> bool {
        self.work_limited.swap(false, Ordering::Relaxed)
    }

    /// Find the best snap candidate near the cursor.
    pub fn snap<W: WireSource + ?Sized>(
        &self,
        cursor_world: glam::DVec3,
        cursor_screen: Point,
        wires: &W,
        view_rot: Mat4,
        eye: glam::DVec3,
        bounds: Rectangle,
        // Grid origin and live drafting axes, so grid snap lands on the same
        // rotated or isometric grid the user sees.
        grid_origin: DVec3,
        grid_axes: (DVec3, DVec3, DVec3),
        construction_ray: Option<(glam::DVec3, glam::DVec3)>,
    ) -> Option<SnapResult> {
        self.snap_pass(
            cursor_world,
            cursor_screen,
            wires,
            view_rot,
            eye,
            bounds,
            grid_origin,
            grid_axes,
            construction_ray,
            false,
        )
        .0
    }

    /// Every candidate the aperture holds at the cursor, in Tab-cycle order: the
    /// one [`Snapper::snap`] returns first, then the rest by tier and then by
    /// cursor distance. A feature reported more than once is listed once.
    pub fn snap_candidates<W: WireSource + ?Sized>(
        &self,
        cursor_world: glam::DVec3,
        cursor_screen: Point,
        wires: &W,
        view_rot: Mat4,
        eye: glam::DVec3,
        bounds: Rectangle,
        grid_origin: DVec3,
        grid_axes: (DVec3, DVec3, DVec3),
        construction_ray: Option<(glam::DVec3, glam::DVec3)>,
    ) -> Vec<SnapResult> {
        let (best, found) = self.snap_pass(
            cursor_world,
            cursor_screen,
            wires,
            view_rot,
            eye,
            bounds,
            grid_origin,
            grid_axes,
            construction_ray,
            true,
        );
        let Some(best) = best else {
            return Vec::new();
        };
        rank_snap_candidates(best, found, cursor_screen)
    }

    pub(crate) fn prepare_snap<'a, W: WireSource + ?Sized>(
        &self,
        cursor_world: DVec3,
        cursor_screen: Point,
        wires: &'a W,
        view_rot: Mat4,
        eye: DVec3,
        bounds: Rectangle,
        grid_origin: DVec3,
        grid_axes: (DVec3, DVec3, DVec3),
    ) -> PreparedSnap<'a> {
        self.prepare_snap_with_tracking(
            cursor_world,
            cursor_screen,
            wires,
            view_rot,
            eye,
            bounds,
            grid_origin,
            grid_axes,
            self.tracking_active() || self.is_on(SnapType::Parallel),
        )
    }

    fn prepare_snap_with_tracking<'a, W: WireSource + ?Sized>(
        &self,
        cursor_world: DVec3,
        cursor_screen: Point,
        wires: &'a W,
        view_rot: Mat4,
        eye: DVec3,
        bounds: Rectangle,
        grid_origin: DVec3,
        grid_axes: (DVec3, DVec3, DVec3),
        capture_tracking: bool,
    ) -> PreparedSnap<'a> {
        #[cfg(test)]
        SNAP_CANDIDATE_PASSES.with(|count| count.set(count.get() + 1));
        #[cfg(test)]
        SNAP_LAST_CANDIDATE_COUNT.with(|count| count.set(wires.len()));
        let mut prepared = PreparedSnap {
            pool: Vec::new(),
            rays_at: None,
            extensions_at: None,
            ray_inputs: Vec::new(),
            ray_geometry: std::cell::RefCell::new(None),
            ray_hits: std::cell::RefCell::new(Vec::new()),
            tracking_wires: Vec::new(),
            tracking_geometry: std::cell::RefCell::new(None),
            deferred: Vec::new(),
            capture_tracking,
            cursor_world,
            cursor_screen,
            view_rot,
            eye,
            bounds,
        };
        let mut pool = self.snap_pass_base(
            cursor_world,
            cursor_screen,
            wires,
            view_rot,
            eye,
            bounds,
            grid_origin,
            grid_axes,
            &mut prepared,
        );
        for candidate in std::mem::take(&mut prepared.deferred) {
            let key = band_key(
                snap_tier(candidate.snap_type),
                snap_priority(candidate.snap_type),
                dist2(candidate.screen, cursor_screen),
                candidate.world,
                eye,
            );
            pool.push((key, candidate));
        }
        prepared.pool = pool;
        prepared
    }

    /// The snap search. With `collect` set, every candidate that clears the
    /// aperture is also returned, so [`Snapper::snap_candidates`] can rank them.
    /// A deferred first perpendicular (no base point) joins the base pass here.
    fn snap_pass<W: WireSource + ?Sized>(
        &self,
        cursor_world: glam::DVec3,
        cursor_screen: Point,
        wires: &W,
        view_rot: Mat4,
        eye: glam::DVec3,
        bounds: Rectangle,
        grid_origin: DVec3,
        grid_axes: (DVec3, DVec3, DVec3),
        construction_ray: Option<(glam::DVec3, glam::DVec3)>,
        collect: bool,
    ) -> (Option<SnapResult>, Vec<SnapResult>) {
        let prepared = self.prepare_snap(
            cursor_world,
            cursor_screen,
            wires,
            view_rot,
            eye,
            bounds,
            grid_origin,
            grid_axes,
        );
        let pool = prepared.pool(self, construction_ray);
        let keys: Vec<BandKey> = pool.iter().map(|(key, _)| *key).collect();
        let mut best = band_best(&keys).map(|i| pool[i].1);
        if let Some(b) = best.as_mut() {
            self.guide_extension_bases(b, view_rot, eye, bounds);
        }
        let mut found: Vec<SnapResult> = if collect {
            pool.into_iter().map(|(_, candidate)| candidate).collect()
        } else {
            Vec::new()
        };
        for candidate in found.iter_mut() {
            self.guide_extension_bases(candidate, view_rot, eye, bounds);
        }
        (best, found)
    }

    /// Attaches the dashed guide to the endpoint(s) an Extension, or an extended
    /// crossing, lies on, so the overlay can draw it back to them. An Extension
    /// yields one base; an extended intersection yields both crossing extensions.
    /// A genuine on-segment intersection yields none, so its guides simply don't
    /// draw. (#238, #247, #259)
    fn guide_extension_bases(
        &self,
        b: &mut SnapResult,
        view_rot: Mat4,
        eye: DVec3,
        bounds: Rectangle,
    ) {
        if matches!(b.snap_type, SnapType::Extension | SnapType::Intersection) {
            let (b1, b2, ray) = extension_bases_screen(
                b.world,
                &self.tracking_points,
                &self.tracking_dirs,
                view_rot,
                eye,
                bounds,
            );
            b.extension_base = b1;
            b.extension_base2 = b2;
            b.extension_origin = ray.map(|(origin, _)| origin);
            b.extension_dir = ray.map(|(_, dir)| dir);
        }
    }

    /// The first point of a deferred perpendicular, with no base point: the nearest
    /// point of each straight piece, arc and circle within the aperture. Each one
    /// carries the object it is perpendicular to, so the command can slide its start
    /// along that object once the second point is known.
    fn deferred_perpendicular_candidates_for_wire(
        &self,
        cursor_world: DVec3,
        cursor_screen: Point,
        wire: &CandidateWire<'_>,
        view_rot: Mat4,
        eye: DVec3,
        bounds: Rectangle,
    ) -> Vec<SnapResult> {
        use std::f64::consts::TAU;
        let radius2 = self.osnap_radius_px * self.osnap_radius_px;
        let mut out = Vec::new();
        let mut offer = |world: DVec3,
                         target: PerpendicularTarget,
                         source: Option<DimensionAssociationSource>| {
            let screen = world_to_screen(world, view_rot, eye, bounds);
            let in_pane = screen.x >= 0.0
                && screen.x <= bounds.width
                && screen.y >= 0.0
                && screen.y <= bounds.height;
            if in_pane && dist2(screen, cursor_screen) < radius2 {
                out.push(SnapResult {
                    world,
                    screen,
                    snap_type: SnapType::Perpendicular,
                    tangent_obj: None,
                    extension_base: None,
                    extension_base2: None,
                    extension_origin: None,
                    extension_dir: None,
                    viewport: None,
                    source,
                    secondary_source: None,
                    model_point: None,
                    perpendicular_obj: Some(target),
                    tooltip: None,
                });
            }
        };
        if wire.is_node_marker() || wire.is_display_only() {
            return out;
        }
        let source = wire_source(&wire);
        for (a, b) in parallel_pieces(&wire) {
            let world = nearest_on_segment(cursor_world, a, b);
            offer(world, PerpendicularTarget::Segment { a, b }, source);
        }
        for geom in wire.tangent_geoms() {
            match &geom {
                TangentGeom::Arc {
                    center,
                    axis_x,
                    axis_y,
                    radius,
                    start_angle,
                    end_angle,
                } => {
                    let plane = kernel::space::Plane::from_axes(*center, *axis_x, *axis_y);
                    let curve = Curve::Arc(kernel::geom2d::Arc {
                        centre: [0.0, 0.0],
                        radius: *radius,
                        start_angle: *start_angle,
                        end_angle: *end_angle,
                    });
                    if let Some(world) = plane_nearest(&plane, &curve, cursor_world) {
                        let target = PerpendicularTarget::Round {
                            centre: DVec3::from_array(*center),
                            axis_x: DVec3::from_array(*axis_x),
                            axis_y: DVec3::from_array(*axis_y),
                            radius: *radius,
                            start_angle: *start_angle,
                            sweep: (end_angle - start_angle).rem_euclid(TAU),
                        };
                        offer(world, target, source);
                    }
                }
                TangentGeom::PlanarCircle {
                    center,
                    axis_x,
                    axis_y,
                    radius,
                } => {
                    let plane = kernel::space::Plane::from_axes(*center, *axis_x, *axis_y);
                    let curve = Curve::Circle(kernel::geom2d::Circle {
                        centre: [0.0, 0.0],
                        radius: *radius,
                    });
                    if let Some(world) = plane_nearest(&plane, &curve, cursor_world) {
                        let target = PerpendicularTarget::Round {
                            centre: DVec3::from_array(*center),
                            axis_x: DVec3::from_array(*axis_x),
                            axis_y: DVec3::from_array(*axis_y),
                            radius: *radius,
                            start_angle: 0.0,
                            sweep: TAU,
                        };
                        offer(world, target, source);
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn prepare_tracking_wire<'a>(
        &self,
        prepared: &mut PreparedSnap<'a>,
        wire: &CandidateWire<'a>,
    ) {
        if prepared.capture_tracking {
            prepared.read_tracking(wire);
        }
        if self.snap_enabled
            && self.from_point.is_none()
            && self.deferred_first_perpendicular
            && self.is_on(SnapType::Perpendicular)
        {
            prepared
                .deferred
                .extend(self.deferred_perpendicular_candidates_for_wire(
                    prepared.cursor_world,
                    prepared.cursor_screen,
                    wire,
                    prepared.view_rot,
                    prepared.eye,
                    prepared.bounds,
                ));
        }
    }

    fn prepared_tracking_candidates(
        &self,
        prepared: &PreparedSnap<'_>,
        construction_ray: Option<(DVec3, DVec3)>,
    ) -> (Vec<(BandKey, SnapResult)>, Vec<(BandKey, SnapResult)>) {
        if !self.snap_enabled && !self.snap3d_enabled {
            return (Vec::new(), Vec::new());
        }
        let (cursor_world, cursor_screen, view_rot, eye, bounds) = (
            prepared.cursor_world,
            prepared.cursor_screen,
            prepared.view_rot,
            prepared.eye,
            prepared.bounds,
        );
        let radius2 = self.osnap_radius_px * self.osnap_radius_px;
        let in_bounds = |screen: Point| {
            screen.x >= 0.0
                && screen.x <= bounds.width
                && screen.y >= 0.0
                && screen.y <= bounds.height
        };
        let pool = std::cell::RefCell::new(Vec::new());
        let pending_tooltip = std::cell::Cell::new(None);
        let ray_label = std::cell::Cell::new(None);
        let try_pt = |world: glam::DVec3,
                      snap_type: SnapType,
                      src: Option<DimensionAssociationSource>,
                      secondary: Option<DimensionAssociationSource>| {
            // Masters are per-system: 2D candidates need the 2D master, 3D
            // solid candidates answer only to the F4 master.
            if !snap_type.is_3d() && !self.snap_enabled {
                return;
            }
            let screen = world_to_screen(world, view_rot, eye, bounds);
            if !in_bounds(screen) {
                return;
            }
            let d2 = dist2(screen, cursor_screen);
            // `!(d2 < radius2)` (not `d2 >= radius2`) so a NaN distance from
            // degenerate geometry is rejected: with priority selection a NaN
            // would otherwise pass the gate and be chosen on rank alone,
            // feeding a NaN snap point to the renderer. (#118)
            if !(d2 < radius2) {
                return;
            }
            let (tier, sub) = (snap_tier(snap_type), snap_priority(snap_type));
            let candidate = SnapResult {
                world,
                screen,
                snap_type,
                tangent_obj: None,
                extension_base: None,
                extension_base2: None,
                extension_origin: None,
                extension_dir: None,
                viewport: None,
                source: src,
                secondary_source: secondary,
                model_point: None,
                perpendicular_obj: None,
                tooltip: pending_tooltip.get(),
            };
            let key = band_key(tier, sub, d2, world, eye);
            pool.borrow_mut().push((key, candidate));
        };

        let ray_crossing_tooltip = |point: DVec3| -> Option<SnapTooltip> {
            ray_label.get().map(|(origin, dir, kind, source)| {
                SnapTooltip::Crossing(ray_tag(origin, dir, kind, source, point), PathTag::Object)
            })
        };
        let try_ray_intersections = |origin: DVec3, through: DVec3| {
            if (through - origin).length_squared() <= 1e-18 {
                return;
            }
            prepared.prepare_rays([(origin, through)]);
            let cache = prepared.ray_hits.borrow();
            if let Some(entry) = cache.iter().find(|entry| entry.ray == (origin, through)) {
                for &(point, source) in &entry.hits {
                    pending_tooltip.set(ray_crossing_tooltip(point));
                    try_pt(point, SnapType::Intersection, source, None);
                    pending_tooltip.set(None);
                }
            }
        };
        // Check engaged extension tracking rays against nearby real geometry.
        // OTRACK can align the cursor to an acquired segment extension even when
        // Extension OSNAP itself is not the current snap result. Allow Intersection
        // to stop that active extension ray where it crosses drawing geometry.
        if self.is_on(SnapType::Intersection) && self.otrack_enabled {
            for (gi, (&origin, dirs)) in self
                .tracking_points
                .iter()
                .zip(&self.tracking_dirs)
                .enumerate()
            {
                for &dir in dirs {
                    // Only test the extension ray while the cursor is actually
                    // engaged with it, so Intersection does not become Nearest.
                    if extension_snap(
                        cursor_world,
                        origin,
                        dir,
                        view_rot,
                        eye,
                        bounds,
                        self.osnap_radius_px,
                    )
                    .is_some()
                    {
                        ray_label.set(Some((
                            origin,
                            dir,
                            TrackingKind::Extension,
                            RaySource::Acquired(self.tracking_kind(gi)),
                        )));
                        try_ray_intersections(origin, origin + dir);
                        ray_label.set(None);
                    }
                }
            }
        }
        if self.is_on(SnapType::Intersection) {
            if let Some((origin, through)) = construction_ray {
                try_ray_intersections(origin, through);
            }
        }

        // Check engaged perpendicular tracking rays against nearby geometry.
        if self.is_on(SnapType::Intersection)
            && self.otrack_enabled
            && self.is_on(SnapType::Perpendicular)
        {
            for (gi, &origin) in self.tracking_points.iter().enumerate() {
                let Some(perp_dirs) = self.tracking_perp_dirs.get(gi) else {
                    continue;
                };

                for &dir in perp_dirs {
                    let rel = cursor_world - origin;
                    let t = rel.x * dir.x + rel.y * dir.y;
                    let aligned =
                        glam::DVec3::new(origin.x + dir.x * t, origin.y + dir.y * t, origin.z);
                    let aligned_screen = world_to_screen(aligned, view_rot, eye, bounds);
                    if dist2(aligned_screen, cursor_screen) > radius2 {
                        continue;
                    }
                    let dir_to_cursor = if t >= 0.0 { dir } else { -dir };
                    ray_label.set(Some((
                        origin,
                        dir_to_cursor,
                        TrackingKind::Perpendicular,
                        RaySource::Acquired(self.tracking_kind(gi)),
                    )));
                    try_ray_intersections(origin, origin + dir_to_cursor);
                    ray_label.set(None);
                }
            }
        }

        let rays = pool.take();
        // ── Extension — persistent rays captured at endpoint acquisition ──
        // The source geometry may be far outside the cursor's spatial query by
        // the time its extension is used. Keep the outward incident directions
        // captured with each tracking point instead of rescanning either the
        // whole drawing or only the now-local candidates.
        if self.is_on(SnapType::Extension) && !self.tracking_points.is_empty() {
            for (&origin, dirs) in self.tracking_points.iter().zip(&self.tracking_dirs) {
                for &dir in dirs {
                    if let Some(ext) = extension_snap(
                        cursor_world,
                        origin,
                        dir,
                        view_rot,
                        eye,
                        bounds,
                        self.osnap_radius_px,
                    ) {
                        pending_tooltip.set(Some(SnapTooltip::Path(extension_tag(origin, ext))));
                        try_pt(ext, SnapType::Extension, None, None);
                        pending_tooltip.set(None);
                    }
                }
            }
            // An arc end continues along its own circle, at the cursor's angle.
            for arc in self.tracking_arcs.iter().flatten() {
                if let Some(ext) = arc_extension_snap(
                    cursor_world,
                    arc,
                    view_rot,
                    eye,
                    bounds,
                    self.osnap_radius_px,
                ) {
                    pending_tooltip.set(Some(SnapTooltip::Path(extension_tag(arc.origin(), ext))));
                    try_pt(ext, SnapType::Extension, None, None);
                    pending_tooltip.set(None);
                }
            }

            // Extended intersection: intersect only outward rays whose infinite
            // lines pass near the cursor. At most four acquired points × six
            // directions participate, independent of drawing density.
            let filter2 = (self.osnap_radius_px * 2.0).powi(2);
            let mut cand: Vec<(glam::DVec3, glam::DVec3)> = Vec::new();
            for (&origin, dirs) in self.tracking_points.iter().zip(&self.tracking_dirs) {
                for &dir in dirs {
                    let s0 = world_to_screen(origin, view_rot, eye, bounds);
                    let s1 = world_to_screen(origin + dir, view_rot, eye, bounds);
                    let ex = s1.x - s0.x;
                    let ey = s1.y - s0.y;
                    let l2 = ex * ex + ey * ey;
                    if l2 < 1e-6 {
                        continue;
                    }
                    // Perpendicular screen distance² from the cursor to the line.
                    let cross = ex * (cursor_screen.y - s0.y) - ey * (cursor_screen.x - s0.x);
                    if cross * cross / l2 <= filter2 {
                        cand.push((origin, dir));
                    }
                }
            }
            for i in 0..cand.len() {
                let (a0, d1) = cand[i];
                for &(b0, d2) in cand.iter().skip(i + 1) {
                    if (a0 - b0).length_squared() < 1e-18 {
                        continue;
                    }
                    let denom = d1.x * d2.y - d1.y * d2.x;
                    if denom.abs() < 1e-12 {
                        continue; // parallel
                    }
                    let t1 = ((b0.x - a0.x) * d2.y - (b0.y - a0.y) * d2.x) / denom;
                    let t2 = ((b0.x - a0.x) * d1.y - (b0.y - a0.y) * d1.x) / denom;
                    if t1 <= 0.0 || t2 <= 0.0 {
                        continue;
                    }
                    // Emit as an Intersection, not an Extension: the crossing is
                    // a distinct point and must outrank the per-segment extension
                    // feet (which sit closer to the cursor on their own lines),
                    // or the cursor would snap to a line instead of the crossing.
                    let pt = glam::DVec3::new(a0.x + t1 * d1.x, a0.y + t1 * d1.y, a0.z);
                    if !one_px_beyond(a0, pt, view_rot, eye, bounds)
                        || !one_px_beyond(b0, pt, view_rot, eye, bounds)
                    {
                        continue;
                    }
                    pending_tooltip.set(Some(SnapTooltip::Crossing(
                        extension_tag(a0, pt),
                        extension_tag(b0, pt),
                    )));
                    try_pt(pt, SnapType::Intersection, None, None);
                    pending_tooltip.set(None);
                }
            }
        }

        (rays, pool.into_inner())
    }

    fn snap_pass_base<'a, W: WireSource + ?Sized>(
        &self,
        cursor_world: glam::DVec3,
        cursor_screen: Point,
        wires: &'a W,
        view_rot: Mat4,
        eye: glam::DVec3,
        bounds: Rectangle,
        grid_origin: DVec3,
        grid_axes: (DVec3, DVec3, DVec3),
        prepared: &mut PreparedSnap<'a>,
    ) -> Vec<(BandKey, SnapResult)> {
        // Every candidate that clears the aperture, in arrival order, with the key the
        // band rule ranks it by. `snap_pass` picks the winner from this pool.
        let pool: std::cell::RefCell<Vec<(BandKey, SnapResult)>> =
            std::cell::RefCell::new(Vec::new());
        // Object-snap selection is priority-then-distance, NOT nearest-wins.
        // "Continuous" snaps (Nearest, Perpendicular, …) sit on the geometry
        // and are therefore almost always closer to the cursor than a discrete
        // Endpoint/Midpoint/Center, so a pure-distance pick would let them mask
        // every other enabled snap. Instead a higher-priority snap inside the
        // snap circle wins even when a lower-priority one is closer; distance
        // only breaks ties within the same priority. See #118.
        let radius2 = self.osnap_radius_px * self.osnap_radius_px;

        // Reject candidates projecting outside the pane rectangle. The GPU
        // scissors viewport content to exactly `bounds`, but the hit-test wire
        // set reaches past it (the cull keeps a margin and lines run beyond the
        // rect), so without this a snap could land on geometry clipped out of
        // the viewport. `bounds` is the full canvas in model space, so this is a
        // no-op there.
        let in_bounds = |s: Point| -> bool {
            s.x >= 0.0 && s.x <= bounds.width && s.y >= 0.0 && s.y <= bounds.height
        };

        // ── Grid snap — a SEPARATE system from object snap ───────────────────
        // Grid snap has its own toggle (`grid_snap_on`) and is independent of
        // the object-snap master (`snap_enabled`) and the object-snap mode set.
        // Object snaps therefore NEVER catch grid points; only when grid snap is
        // on can a grid corner be picked. It is evaluated first and at the
        // lowest priority, so any object snap inside the aperture overrides it.
        // Unlike object snap, grid snap LOCKS: like AutoCAD SNAP, every point
        // rounds to the grid — it is not gated by the aperture. (Gating it
        // would break as soon as the fixed SNAPUNIT spacing differs from the
        // adaptive visible-grid step on screen.)
        if self.grid_snap_on {
            let sx = self.snap_spacing_x;
            let sy = self.snap_spacing_y;
            // Z has no independent spacing in the dialog; follow X.
            let sz = sx;
            if sx.abs() > 1e-9 && sy.abs() > 1e-9 && sz.abs() > 1e-9 {
                // Round in the UCS grid frame, then map back to world.
                let (ax, ay, az) = grid_axes;
                let ax = ax.normalize_or(DVec3::X);
                let ay = ay.normalize_or(DVec3::Y);
                let az = az.normalize_or(DVec3::Z);
                // SNAPBASE, when set, is where the snap grid starts (W20-C).
                let origin = self.snap_base.unwrap_or(grid_origin);
                let rel = cursor_world - origin;
                // The isometric pairs are oblique, so dot products alone are
                // not coordinates. Invert their 2×2 Gram matrix before rounding.
                let aa = ax.dot(ax);
                let ab = ax.dot(ay);
                let bb = ay.dot(ay);
                let det = aa * bb - ab * ab;
                let (ux, uy) = if det.abs() > 1e-9 {
                    let ra = rel.dot(ax);
                    let rb = rel.dot(ay);
                    ((ra * bb - rb * ab) / det, (rb * aa - ra * ab) / det)
                } else {
                    (rel.dot(ax), rel.dot(ay))
                };
                let ux = (ux / sx).round() * sx;
                let uy = (uy / sy).round() * sy;
                let uz = (rel.dot(az) / sz).round() * sz;
                let gp = origin + ax * ux + ay * uy + az * uz;
                let screen = world_to_screen(gp, view_rot, eye, bounds);
                let d2 = dist2(screen, cursor_screen);
                // Lock, don't magnet: any in-pane grid point stands, so the
                // cursor jumps grid-to-grid even when the SNAPUNIT spacing
                // is far from the adaptive visible-grid step.
                if in_bounds(screen) {
                    let grid_snap = SnapResult {
                        world: gp,
                        screen,
                        snap_type: SnapType::Grid,
                        tangent_obj: None,
                        extension_base: None,
                        extension_base2: None,
                        extension_origin: None,
                        extension_dir: None,
                        viewport: None,
                        source: None,
                        secondary_source: None,
                        model_point: None,
                        perpendicular_obj: None,
                        tooltip: None,
                    };
                    let key = band_key(
                        snap_tier(SnapType::Grid),
                        snap_priority(SnapType::Grid),
                        d2,
                        gp,
                        eye,
                    );
                    pool.borrow_mut().push((key, grid_snap));
                }
            }
        }

        // The 2D object-snap master gates the 2D passes below. With it off,
        // the grid result (if any) and the independent 3D system still stand.
        // (`try_pt` drops 2D candidates itself when the master is off.)
        if !self.snap_enabled && !self.snap3d_enabled {
            return pool.into_inner();
        }

        // World-space snap radius — derived from the view scale so wires whose
        // entire extent is clearly outside the snap circle can be skipped cheaply
        // before projecting any of their vertices to screen space.
        // view_proj col-0 x = 2*zoom / viewport_width for an orthographic camera,
        // so scale_x * (width/2) = pixels per world unit.
        let world_snap_r = {
            let s = view_rot.col(0).x.abs() * bounds.width * 0.5;
            if s > 1e-6 {
                self.osnap_radius_px / s
            } else {
                f32::MAX
            }
        };
        let flat_ortho = view_rot.z_axis.x.abs() < 1e-9
            && view_rot.z_axis.y.abs() < 1e-9
            && (view_rot.w_axis.w - 1.0).abs() < 1e-6;

        // Returns false when the wire's AABB does not overlap the snap circle —
        // safe to skip all vertex work for this wire.
        // UNBOUNDED_AABB (±infinity) passes through automatically without a
        // special-case branch because the arithmetic is exact for infinities.
        let wire_in_range = |wire: &CandidateWire| -> bool {
            // In a tilted or perspective view `cursor_world` lies on the active
            // construction plane, while the visible vertex may be anywhere on
            // the same view ray. A world-XY AABB comparison can therefore reject
            // a 3-D solid corner that is directly under the cursor. The scene's
            // screen-space interaction index already performs the broad phase
            // for those views; small unindexed drawings are cheap enough to let
            // the exact screen-aperture checks below decide.
            if !flat_ortho {
                return true;
            }
            // The AABB is stored in f32, so at UTM-scale coordinates each bound
            // is quantized by up to ~1 ulp (≈ coord × 2⁻²³ ≈ 0.7 m at 5.7e6).
            // When zoomed in hard the snap radius shrinks below that, so the
            // raw f32 bound can wrongly exclude a wire the cursor is on. Pad the
            // test by the bound's own quantization so the cull never rejects a
            // genuinely in-range wire (it only ever over-includes, which the
            // per-vertex screen test below then rejects precisely).
            let mag = wire.aabb().iter().fold(0.0f32, |m, c| m.max(c.abs()));
            let pad = (mag * f32::EPSILON * 2.0) as f64;
            let r = world_snap_r as f64 + pad;
            cursor_world.x + r >= wire.aabb()[0] as f64
                && cursor_world.x - r <= wire.aabb()[2] as f64
                && cursor_world.y + r >= wire.aabb()[1] as f64
                && cursor_world.y - r <= wire.aabb()[3] as f64
        };

        // The per-wire snaps below skip out-of-aperture wires via `wire_in_range`,
        // so they stay O(n) and snap at any zoom. Intersection / ApparentIntersection
        // pair segments instead, and only segments that can reach the aperture take
        // part (see `aperture_segments` below), so that work stays near the cursor.
        let mut in_range_wires = InRangeWires::new();
        // POINT wires offer only their Node; their glyph strokes stay out of
        // every geometric snap below.
        let mut in_range_nodes = InRangeWires::new();
        let local_segments = indexed_segments(wires);
        let unindexed = local_segments.is_none();
        if unindexed {
            for (position, w) in wires.iter().enumerate() {
                self.prepare_tracking_wire(prepared, &w);
                if w.is_node_marker() {
                    if wire_in_range(&w) {
                        in_range_nodes.push(position);
                    }
                } else if !w.is_display_only() && wire_in_range(&w) {
                    in_range_wires.push(position);
                    if self.is_on(SnapType::Intersection) {
                        prepared.read_ray_wire(&w);
                    }
                }
            }
        } else if prepared.capture_tracking
            || (self.snap_enabled
                && self.from_point.is_none()
                && self.deferred_first_perpendicular
                && self.is_on(SnapType::Perpendicular))
        {
            // Match the direct deferred/tracking owners' wire order, including
            // candidate wires whose local segments cannot be materialised.
            for wire in candidate_wires_with_segments(wires, local_segments.as_deref()) {
                self.prepare_tracking_wire(prepared, &wire);
            }
        }
        if let Some(segments) = &local_segments {
            if self.is_on(SnapType::Intersection) {
                for segment in segments {
                    prepared.ray_inputs.push(PreparedRayInput::Segment(
                        wires.source_wire(segment.wire),
                        segment.wire,
                        segment.a,
                        segment.b,
                    ));
                }
            }
        }

        // Early out: if no unindexed wires overlap the cursor aperture and
        // no persistent tracking points exist, discrete/continuous object snaps
        // cannot hit anything. Avoid running all subsequent pass setups and loops.
        if unindexed
            && in_range_wires.is_empty()
            && in_range_nodes.is_empty()
            && self.tracking_points.is_empty()
        {
            return pool.into_inner();
        }

        // The segments an intersection or apparent intersection inside the aperture
        // can use. An accepted crossing lies on both of its segments, so a segment
        // whose projection misses the aperture cannot take part in one. Indexed
        // scenes arrive narrowed by the spatial index; unindexed ones are narrowed
        // here in one linear pass, so no drawing density drops a crossing.
        let aperture_radius = self.osnap_radius_px;
        let aperture_pairs = self.is_on(SnapType::Intersection)
            || self.is_on(SnapType::ApparentIntersection);
        let aperture_segments: Vec<IndexedSegment> = match &local_segments {
            // Endpoint-only and similar snaps never pair segments: skip the work.
            _ if !aperture_pairs => Vec::new(),
            Some(segments) => segments
                .iter()
                .copied()
                .filter(|s| {
                    segment_reaches_aperture(
                        s.a,
                        s.b,
                        view_rot,
                        eye,
                        bounds,
                        cursor_screen,
                        aperture_radius,
                    )
                })
                .collect(),
            None => {
                let mut out = Vec::new();
                for (index, wire) in wires.iter().enumerate() {
                    if wire.is_node_marker() || wire.is_display_only() || !wire_in_range(&wire) {
                        continue;
                    }
                    for k in 0..wire.point_count().saturating_sub(1) {
                        let (a, b) = (wp_f64(&wire, k), wp_f64(&wire, k + 1));
                        if a.is_finite()
                            && b.is_finite()
                            && segment_reaches_aperture(
                                a,
                                b,
                                view_rot,
                                eye,
                                bounds,
                                cursor_screen,
                                aperture_radius,
                            )
                        {
                            out.push(IndexedSegment {
                                wire: index as u32,
                                a,
                                b,
                            });
                        }
                    }
                }
                out
            }
        };

        // The tooltip the next candidate takes. It is set around a call that names a
        // path (an Extension, a crossing) and is `None` otherwise.
        let pending_tooltip: std::cell::Cell<Option<SnapTooltip>> = std::cell::Cell::new(None);
        let try_pt = |world: glam::DVec3,
                      snap_type: SnapType,
                      src: Option<DimensionAssociationSource>,
                      secondary: Option<DimensionAssociationSource>| {
            // Masters are per-system: 2D candidates need the 2D master, 3D
            // solid candidates answer only to the F4 master.
            if !snap_type.is_3d() && !self.snap_enabled {
                return;
            }
            let screen = world_to_screen(world, view_rot, eye, bounds);
            if !in_bounds(screen) {
                return;
            }
            let d2 = dist2(screen, cursor_screen);
            // `!(d2 < radius2)` (not `d2 >= radius2`) so a NaN distance from
            // degenerate geometry is rejected: with priority selection a NaN
            // would otherwise pass the gate and be chosen on rank alone,
            // feeding a NaN snap point to the renderer. (#118)
            if !(d2 < radius2) {
                return;
            }
            let (tier, sub) = (snap_tier(snap_type), snap_priority(snap_type));
            let candidate = SnapResult {
                world,
                screen,
                snap_type,
                tangent_obj: None,
                extension_base: None,
                extension_base2: None,
                extension_origin: None,
                extension_dir: None,
                viewport: None,
                source: src,
                secondary_source: secondary,
                model_point: None,
                perpendicular_obj: None,
                tooltip: pending_tooltip.get(),
            };
            let key = band_key(tier, sub, d2, world, eye);
            pool.borrow_mut().push((key, candidate));
        };

        // ── Pre-baked snap points (Center, Node, Quadrant, Insertion) ──────
        let try_snap_hint = |world: DVec3, hint: SnapHint, wire: &CandidateWire<'_>| {
            // 3D hints run on the separate 3D master + mode set; everything
            // else stays on the 2D master + mode set.
            let (snap_type, on) = match hint {
                SnapHint::Center | SnapHint::ArcCenter => {
                    (SnapType::Center, self.is_on(SnapType::Center))
                }
                SnapHint::GeometricCenter => (
                    SnapType::GeometricCenter,
                    self.is_on(SnapType::GeometricCenter),
                ),
                SnapHint::Node => (SnapType::Node, self.is_on(SnapType::Node)),
                SnapHint::Quadrant => (SnapType::Quadrant, self.is_on(SnapType::Quadrant)),
                SnapHint::Insertion => (SnapType::Insertion, self.is_on(SnapType::Insertion)),
                SnapHint::Midpoint => (SnapType::Midpoint, self.is_on(SnapType::Midpoint)),
                SnapHint::Endpoint => (SnapType::Endpoint, self.is_on(SnapType::Endpoint)),
                SnapHint::Vertex => (SnapType::Vertex, self.is_on_3d(SnapType::Vertex)),
                SnapHint::EdgeMidpoint => (
                    SnapType::EdgeMidpoint,
                    self.is_on_3d(SnapType::EdgeMidpoint),
                ),
                SnapHint::FaceCenter => (SnapType::FaceCenter, self.is_on_3d(SnapType::FaceCenter)),
                SnapHint::Knot => (SnapType::Knot, self.is_on_3d(SnapType::Knot)),
            };
            if on {
                let world = if matches!(hint, SnapHint::GeometricCenter) {
                    geometric_center_point(wire, world)
                        .or_else(|| {
                            if wire.source_name().is_empty() {
                                return None;
                            }
                            // Only the wires near the cursor: a hint on a fill's
                            // centre wire takes its outline's exact centre.
                            in_range_wires
                                .read(wires)
                                .filter(|other| other.source_name() == wire.source_name())
                                .find_map(|other| geometric_center_point(&other, world))
                        })
                        .unwrap_or(world)
                } else {
                    world
                };
                try_pt(world, snap_type, wire_source(wire), None);
            }
        };
        if let Some(points) = wires.snap_points() {
            for point_ref in points {
                let Some(wire) = wires.source_wire(point_ref.wire) else {
                    continue;
                };
                let Some((world, hint)) = wire.snap_point(point_ref.index as usize) else {
                    continue;
                };
                try_snap_hint(world, hint, &wire);
            }
        } else {
            for wire in in_range_wires.read(wires).chain(in_range_nodes.read(wires)) {
                for (world, hint) in wire.snap_points() {
                    try_snap_hint(world, hint, &wire);
                }
            }
        }

        // ── Endpoint ───────────────────────────────────────────────────────
        if self.is_on(SnapType::Endpoint) {
            if let Some(vertices) = wires.key_vertices() {
                for vertex_ref in vertices {
                    let Some(wire) = wires.source_wire(vertex_ref.wire) else {
                        continue;
                    };
                    let Some(point) = wire.key_vertex(vertex_ref.index as usize) else {
                        continue;
                    };
                    try_pt(
                        DVec3::from_array(point),
                        SnapType::Endpoint,
                        wire_source(&wire),
                        None,
                    );
                }
                // Tessellated open curves have no key-vertex set. Their only
                // endpoints are first/last, so testing candidate wires remains
                // O(local wires), independent of tessellation density.
                for wire in wires
                    .iter()
                    .filter(|wire| wire.key_vertex_count() == 0 && !wire.is_node_marker())
                {
                    let closed = wire
                        .snap_points()
                        .any(|(_, hint)| matches!(hint, SnapHint::Quadrant));
                    if closed {
                        continue;
                    }
                    if wire.point_count() > 0 {
                        try_pt(wp_f64(&wire, 0), SnapType::Endpoint, wire_source(&wire), None);
                    }
                    if wire.point_count() > 1 {
                        try_pt(
                            wp_f64(&wire, wire.point_count() - 1),
                            SnapType::Endpoint,
                            wire_source(&wire),
                            None,
                        );
                    }
                }
            } else {
                for wire in in_range_wires.read(wires) {
                    let src = wire_source(&wire);
                    if wire.key_vertex_count() > 0 {
                        for point in wire.key_vertices() {
                            try_pt(DVec3::from_array(point), SnapType::Endpoint, src, None);
                        }
                    } else if !wire.is_node_marker() {
                        let closed = wire
                            .snap_points()
                            .any(|(_, hint)| matches!(hint, SnapHint::Quadrant));
                        if !closed {
                            if wire.point_count() > 0 {
                                try_pt(wp_f64(&wire, 0), SnapType::Endpoint, src, None);
                            }
                            if wire.point_count() > 1 {
                                try_pt(
                                    wp_f64(&wire, wire.point_count() - 1),
                                    SnapType::Endpoint,
                                    src,
                                    None,
                                );
                            }
                        }
                    }
                }
            }
        }

        // ── Midpoint ───────────────────────────────────────────────────────
        // Tessellated curves contribute their pre-baked Midpoint above.
        if self.is_on(SnapType::Midpoint) {
            if let Some(segments) = wires.key_segments() {
                for segment_ref in segments {
                    let Some(wire) = wires.source_wire(segment_ref.wire) else {
                        continue;
                    };
                    if carries_midpoints(&wire) {
                        continue;
                    }
                    let start = segment_ref.start as usize;
                    let Some((a, b)) = wire.key_vertex(start).zip(wire.key_vertex(start + 1)) else {
                        continue;
                    };
                    let a = DVec3::from_array(a);
                    let b = DVec3::from_array(b);
                    if a.distance_squared(b) > 1e-12 {
                        try_pt((a + b) * 0.5, SnapType::Midpoint, wire_source(&wire), None);
                    }
                }
            } else {
                for wire in in_range_wires.read(wires) {
                    // A wire that offers its own middles (an arc segment's middle is
                    // the arc's, not its chord's) takes them from those points alone.
                    // Only a wire without them gets middles from its key-vertex
                    // chords, which are exact for its straight segments.
                    if carries_midpoints(&wire) {
                        continue;
                    }
                    let src = wire_source(&wire);
                    for index in 1..wire.key_vertex_count() {
                        let (Some(a), Some(b)) = (wire.key_vertex(index - 1), wire.key_vertex(index))
                        else {
                            continue;
                        };
                        let a = DVec3::from_array(a);
                        let b = DVec3::from_array(b);
                        if a.distance_squared(b) > 1e-12 {
                            try_pt((a + b) * 0.5, SnapType::Midpoint, src, None);
                        }
                    }
                }
            }
        }

        // ── Nearest — closest point on any segment (clamped) ──────────────
        // A wire with an analytic source is answered from that source, exactly.
        // A wire without one keeps its display segments, which are exact for its
        // straight pieces and only a chord approximation for anything else.
        if self.is_on(SnapType::Nearest) {
            if let Some(segments) = &local_segments {
                let mut sources: HashMap<u32, Option<SourceCurves>> = HashMap::default();
                for seg in segments {
                    let Some(wire) = wires.source_wire(seg.wire) else {
                        continue;
                    };
                    if !sources.contains_key(&seg.wire) {
                        let source = source_curves(&wire);
                        if let Some(point) = source
                            .as_ref()
                            .and_then(|source| source_nearest(source, cursor_world))
                        {
                            try_pt(point, SnapType::Nearest, wire_source(&wire), None);
                        }
                        sources.insert(seg.wire, source);
                    }
                    if sources[&seg.wire].is_none() {
                        try_pt(
                            nearest_on_segment(cursor_world, seg.a, seg.b),
                            SnapType::Nearest,
                            wire_source(&wire),
                            None,
                        );
                    }
                }
            } else {
                for wire in in_range_wires.read(wires) {
                    let src = wire_source(&wire);
                    if let Some(source) = source_curves(&wire) {
                        if let Some(point) = source_nearest(&source, cursor_world) {
                            try_pt(point, SnapType::Nearest, src, None);
                        }
                        continue;
                    }
                    for (a, b) in chord_segments(&wire) {
                        try_pt(
                            nearest_on_segment(cursor_world, a, b),
                            SnapType::Nearest,
                            src,
                            None,
                        );
                    }
                }
            }
        }
        // ── Perpendicular — foot of perpendicular from the drawing base ──
        // Perpendicular requires a drawing base; cursor fallback acts like Nearest. (#716)
        if self.is_on(SnapType::Perpendicular) {
            if let Some(q) = self.from_point {
                if let Some(segments) = &local_segments {
                    // A curved wire's feet come from its exact geometry once,
                    // not from each chord of the tessellation. (#1495) Only a wire
                    // with no source (its curves share no plane, or it has none)
                    // falls back to its display segments below.
                    let mut exact: HashMap<u32, bool> = HashMap::default();
                    for seg in segments {
                        let wire = wires.source_wire(seg.wire);
                        let handled = *exact.entry(seg.wire).or_insert_with(|| {
                            let Some(feet) = wire.as_ref().and_then(|w| exact_perpendicular_feet(w, q))
                            else {
                                return false;
                            };
                            for foot in feet {
                                try_pt(
                                    foot,
                                    SnapType::Perpendicular,
                                    wire.as_ref().and_then(wire_source),
                                    None,
                                );
                            }
                            true
                        });
                        if handled {
                            continue;
                        }
                        if let Some(foot) = perp_foot(q, seg.a, seg.b) {
                            try_pt(
                                foot,
                                SnapType::Perpendicular,
                                wires.source_wire(seg.wire).as_ref().and_then(wire_source),
                                None,
                            );
                        }
                    }
                } else {
                    for wire in in_range_wires.read(wires) {
                        let src = wire_source(&wire);
                        if let Some(feet) = exact_perpendicular_feet(&wire, q) {
                            for foot in feet {
                                try_pt(foot, SnapType::Perpendicular, src, None);
                            }
                            continue;
                        }
                        for i in 0..wire.point_count().saturating_sub(1) {
                            if let Some(foot) = perp_foot(q, wp_f64(&wire, i), wp_f64(&wire, i + 1)) {
                                try_pt(foot, SnapType::Perpendicular, src, None);
                            }
                        }
                    }
                }
            }
        }

        prepared.rays_at = Some(pool.borrow().len());

        // The wires an intersection or an apparent intersection pairs, and each
        // one's analytic source, read once for both passes.
        let pairs_needed = self.is_on(SnapType::Intersection)
            || self.is_on(SnapType::ApparentIntersection);
        let pair_wires: InRangeWires = match (&local_segments, pairs_needed) {
            (_, false) => InRangeWires::new(),
            (Some(_), true) => {
                let mut positions = InRangeWires::new();
                for (position, wire) in wires.iter().enumerate() {
                    if wire_in_range(&wire) {
                        positions.push(position);
                    }
                }
                positions
            }
            (None, true) => in_range_wires.clone(),
        };
        let pair_sources: Vec<Option<SourceCurves>> = (0..pair_wires.len())
            .map(|index| {
                let wire = wires.get(pair_wires.at(index)?)?;
                source_curves(&wire)
            })
            .collect();
        // ── Intersection — exact where a source exists, chords elsewhere ──
        // Every pair with an analytic source on either side is answered from the
        // kernel curves: in one shared plane, across the line two planes share,
        // or a source against the chords of a wire that has none. Those pairs are
        // then resolved and the chord sweep below skips them. A pair with no
        // source on either side has only its display chords, and the sweep is the
        // only test it has.
        if self.is_on(SnapType::Intersection) {
            let sources = &pair_sources;
            let pair_key = |a: &CandidateWire, b: &CandidateWire| {
                let (a, b) = (a.index(), b.index());
                (a.min(b), a.max(b))
            };
            let mut resolved_pairs = rustc_hash::FxHashSet::default();
            let mut source_budget = PairBudget::new(MAX_SOURCE_PAIR_WORK);
            'source_pairs: for i in 0..pair_wires.len() {
                let Some(wire_i) = pair_wires.wire(wires, i) else {
                    continue;
                };
                let source_i = &sources[i];
                if let Some(source) = source_i {
                    for point in source_self_hits(source) {
                        try_pt(point, SnapType::Intersection, wire_source(&wire_i), None);
                    }
                    resolved_pairs.insert(pair_key(&wire_i, &wire_i));
                }
                for j in (i + 1)..pair_wires.len() {
                    let source_j = &sources[j];
                    if source_i.is_none() && source_j.is_none() {
                        continue;
                    }
                    // Each exact pair costs far more than a chord test, so the pair
                    // loop has its own budget, reported like the sweep's (SN1-006).
                    if !source_budget.spend() {
                        break 'source_pairs;
                    }
                    let Some(wire_j) = pair_wires.wire(wires, j) else {
                        continue;
                    };
                    // A chord can only cross inside the aperture if it passes near the cursor.
                    let hits = match (
                        exact_curve_intersections(&wire_i, &wire_j),
                        source_i,
                        source_j,
                    ) {
                        (Some(points), _, _) => points,
                        (None, Some(a), Some(b)) => source_pair_across_planes(a, b),
                        (None, Some(a), None) => {
                            chords_near_cursor(&wire_j, cursor_world, flat_ortho, world_snap_r)
                                .flat_map(|(p, q)| source_segment_hits(a, p, q))
                                .collect()
                        }
                        (None, None, Some(b)) => {
                            chords_near_cursor(&wire_i, cursor_world, flat_ortho, world_snap_r)
                                .flat_map(|(p, q)| source_segment_hits(b, p, q))
                                .collect()
                        }
                        (None, None, None) => Vec::new(),
                    };
                    for point in hits {
                        try_pt(
                            point,
                            SnapType::Intersection,
                            wire_source(&wire_i),
                            wire_source(&wire_j),
                        );
                    }
                    resolved_pairs.insert(pair_key(&wire_i, &wire_j));
                }
            }
            if source_budget.exhausted {
                self.work_limited.store(true, Ordering::Relaxed);
            }

            // Chord crossings inside the aperture: one exact sweep over the segments
            // that can reach it, whatever the index. Same-wire pairs are included, so
            // a polyline's own crossings are found too. Neighbours that share a vertex
            // and pairs already answered from their source are skipped.
            let mut local: Vec<IndexedSegment> = aperture_segments.clone();
            local.sort_by(|a, b| a.min_x().total_cmp(&b.min_x()));
            let mut budget = PairBudget::new(MAX_APERTURE_PAIR_WORK);
            'intersection_sweep: for i in 0..local.len() {
                let a = local[i];
                for &b in local.iter().skip(i + 1) {
                    if b.min_x() > a.max_x() {
                        break;
                    }
                    if !budget.spend() {
                        break 'intersection_sweep;
                    }
                    let same_wire_neighbours =
                        a.wire == b.wire && segments_share_endpoint(a.a, a.b, b.a, b.b);

                    if same_wire_neighbours || a.max_y() < b.min_y() || a.min_y() > b.max_y() {
                        continue;
                    }
                    if wires
                        .source_wire(a.wire)
                        .zip(wires.source_wire(b.wire))
                        .is_some_and(|(a, b)| resolved_pairs.contains(&pair_key(&a, &b)))
                    {
                        continue;
                    }
                    if let Some(pt) = seg_intersect_3d(a.a, a.b, b.a, b.b) {
                        let exact_cursor = dist2(
                            world_to_screen(pt, view_rot, eye, bounds),
                            cursor_screen,
                        ) <= f32::EPSILON;
                        let primary = wires.source_wire(a.wire).as_ref().and_then(wire_source);

                        let secondary = if a.wire == b.wire {
                            None
                        } else {
                            wires.source_wire(b.wire).as_ref().and_then(wire_source)
                        };

                        try_pt(pt, SnapType::Intersection, primary, secondary);
                        if exact_cursor {
                            break 'intersection_sweep;
                        }
                    }
                }
            }
            if budget.exhausted {
                self.work_limited.store(true, Ordering::Relaxed);
            }
        }
        prepared.extensions_at = Some(pool.borrow().len());

        // ── Apparent Intersection — screen-space intersections (pairwise, gated) ──
        // Under an orthographic view a planar source projects affinely, so its
        // projected curves cross exactly; the crossing is reported on the source
        // curve. A perspective view projects a curve to a conic of another family,
        // so there every wire keeps its display chords, and a plane seen edge-on
        // has no projection to cross, so it keeps its chords too.
        if self.is_on(SnapType::ApparentIntersection) {
            let sources = &pair_sources;
            let maps: Vec<Option<ScreenMap>> = sources
                .iter()
                .map(|source| {
                    source
                        .as_ref()
                        .and_then(|source| {
                            let frame = &source.frame;
                            screen_map(
                                &view_rot,
                                eye,
                                bounds,
                                frame.origin,
                                frame.axis_x,
                                frame.axis_y,
                            )
                        })
                })
                .collect();
            let pair_key = |a: &CandidateWire, b: &CandidateWire| {
                let (a, b) = (a.index(), b.index());
                (a.min(b), a.max(b))
            };
            // Each wire's curves on screen are built once, not for every pair it takes
            // part in: its source curves when it has them, else its aperture chords.
            let screen: Vec<Vec<Curve>> = (0..pair_wires.len())
                .map(|k| match (&sources[k], &maps[k]) {
                    (Some(source), Some(map)) => screen_curves(source, map),
                    (None, _) => match pair_wires.wire(wires, k) {
                        Some(wire) => {
                            screen_chords(&wire, &view_rot, eye, bounds, cursor_screen, radius2)
                        }
                        None => Vec::new(),
                    },
                    (Some(_), None) => Vec::new(),
                })
                .collect();
            // A sourced side with no orthographic map (a perspective view, or an
            // edge-on plane) is sampled on screen, within the aperture, so its
            // crossings are the projected curves' and not the chords' (SN1-011).
            let sampled_side = |k: usize| sources[k].is_some() && maps[k].is_none();
            let window = [
                cursor_screen.x as f64 - self.osnap_radius_px as f64,
                cursor_screen.y as f64 - self.osnap_radius_px as f64,
                cursor_screen.x as f64 + self.osnap_radius_px as f64,
                cursor_screen.y as f64 + self.osnap_radius_px as f64,
            ];
            let sampled: Vec<Option<Vec<ApparentSegment>>> = if (0..pair_wires.len())
                .any(|k| sampled_side(k))
            {
                (0..pair_wires.len())
                    .map(|k| {
                        let wire = pair_wires.wire(wires, k)?;
                        apparent_segments(sources[k].as_ref(), &wire, &view_rot, eye, bounds, window)
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let mut resolved_apparent = rustc_hash::FxHashSet::default();
            let mut budget = PairBudget::new(MAX_SOURCE_PAIR_WORK);
            'apparent_pairs: for i in 0..pair_wires.len() {
                let Some(wire_i) = pair_wires.wire(wires, i) else {
                    continue;
                };
                for j in (i + 1)..pair_wires.len() {
                    let (source_i, source_j) = (&sources[i], &sources[j]);
                    // Two unsourced wires have only their chords, which the sweep takes.
                    if source_i.is_none() && source_j.is_none() {
                        continue;
                    }
                    if !budget.spend() {
                        break 'apparent_pairs;
                    }
                    let Some(wire_j) = pair_wires.wire(wires, j) else {
                        continue;
                    };
                    let hits = if sampled_side(i) || sampled_side(j) {
                        match (&sampled[i], &sampled[j]) {
                            (Some(side_i), Some(side_j)) => sampled_apparent_hits(
                                source_i.as_ref(),
                                side_i,
                                source_j.as_ref(),
                                side_j,
                            ),
                            // A side that cannot be sampled keeps this pair on chords.
                            _ => continue,
                        }
                    } else {
                        match (source_i, source_j, maps[i], maps[j]) {
                            (Some(a), _, Some(map_a), _) => {
                                apparent_on_source(a, &map_a, &screen[i], &screen[j])
                            }
                            (None, Some(b), _, Some(map_b)) => {
                                apparent_on_source(b, &map_b, &screen[j], &screen[i])
                            }
                            _ => continue,
                        }
                    };
                    for point in hits {
                        try_pt(
                            point,
                            SnapType::ApparentIntersection,
                            wire_source(&wire_i),
                            wire_source(&wire_j),
                        );
                    }
                    resolved_apparent.insert(pair_key(&wire_i, &wire_j));
                }
            }
            if budget.exhausted {
                self.work_limited.store(true, Ordering::Relaxed);
            }

            // Projected once, the aperture's segments are swept for crossings on
            // screen. Indexed and unindexed scenes share this pass; see
            // `aperture_segments` above for why only these segments are needed.
            let mut projected: Vec<(&IndexedSegment, [f64; 2], [f64; 2], [f64; 4])> =
                aperture_segments
                    .iter()
                    .map(|seg| {
                        let a = project_view(&view_rot, eye, bounds, seg.a);
                        let b = project_view(&view_rot, eye, bounds, seg.b);
                        (
                            seg,
                            a,
                            b,
                            [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])],
                        )
                    })
                    .collect();
            projected.sort_by(|a, b| a.3[0].total_cmp(&b.3[0]));
            let mut budget = PairBudget::new(MAX_APERTURE_PAIR_WORK);
            'apparent_sweep: for i in 0..projected.len() {
                let (segment_a, screen_a0, screen_a1, aabb_a) = projected[i];
                for &(segment_b, screen_b0, screen_b1, aabb_b) in projected.iter().skip(i + 1) {
                    if aabb_b[0] > aabb_a[2] {
                        break;
                    }
                    if !budget.spend() {
                        break 'apparent_sweep;
                    }
                    if segment_a.wire == segment_b.wire
                        || aabb_a[3] < aabb_b[1]
                        || aabb_a[1] > aabb_b[3]
                    {
                        continue;
                    }
                    if let Some(ta) = seg_intersect_2d(screen_a0, screen_a1, screen_b0, screen_b1)
                    {
                        let apparent_screen = Point::new(
                            (screen_a0[0] + ta * (screen_a1[0] - screen_a0[0])) as f32,
                            (screen_a0[1] + ta * (screen_a1[1] - screen_a0[1])) as f32,
                        );
                        let (wa, wb) = (
                            wires.source_wire(segment_a.wire),
                            wires.source_wire(segment_b.wire),
                        );
                        if wa
                            .as_ref()
                            .zip(wb.as_ref())
                            .is_some_and(|(a, b)| resolved_apparent.contains(&pair_key(a, b)))
                        {
                            continue;
                        }
                        try_pt(
                            segment_a.a + ta * (segment_a.b - segment_a.a),
                            SnapType::ApparentIntersection,
                            wa.as_ref().and_then(wire_source),
                            wb.as_ref().and_then(wire_source),
                        );
                        if dist2(apparent_screen, cursor_screen) <= f32::EPSILON {
                            break 'apparent_sweep;
                        }
                    }
                }
            }
            if budget.exhausted {
                self.work_limited.store(true, Ordering::Relaxed);
            }
        }
        // ── Tangent ────────────────────────────────────────────────────────
        // Operates directly on tangent_geoms geometry — independent of the
        // wire.points rendering structure so polyline segments work correctly.
        // 2D master applies (the shared `try_pt` gate does not cover this
        // direct-evaluation pass).
        // Every curved piece is answered from its own source curve, in f64. With a
        // reference point it offers the tangent point nearest the cursor, and a
        // piece with no tangent from that point offers nothing. Without one it
        // offers the nearest point of the curve, as a circle always has.
        if self.snap_enabled && self.is_on(SnapType::Tangent) {
            let view = (view_rot, eye, bounds);
            let eval_tangent = |wire: &CandidateWire| {
                let mut line_cursor = 0usize;
                for tg in wire.tangent_geoms() {
                    let found: Option<(DVec3, f32, Option<TangentObject>)> = match &tg {
                        TangentGeom::Line { p1, p2 } => {
                            let (a, b) = tangent_line_endpoints(wire, *p1, *p2, &mut line_cursor);
                            let sa = world_to_screen(a, view_rot, eye, bounds);
                            let sb = world_to_screen(b, view_rot, eye, bounds);
                            let (ax, ay) = (sa.x as f64, sa.y as f64);
                            let (dx, dy) = (sb.x as f64 - ax, sb.y as f64 - ay);
                            let len2 = dx * dx + dy * dy;
                            let t = if len2 < 1e-6 {
                                0.0
                            } else {
                                ((cursor_screen.x as f64 - ax) * dx
                                    + (cursor_screen.y as f64 - ay) * dy)
                                    / len2
                            };
                            let t = t.clamp(0.0, 1.0);
                            Some((
                                a + (b - a) * t,
                                dist2_to_segment(cursor_screen, sa, sb),
                                Some(TangentObject::Line { p1: a, p2: b }),
                            ))
                        }
                        TangentGeom::Circle { center, radius } => {
                            let centre = DVec3::from_array(*center);
                            let radius = *radius;
                            let plane = kernel::space::Plane::from_axes(
                                centre.to_array(),
                                [1.0, 0.0, 0.0],
                                [0.0, 1.0, 0.0],
                            );
                            let curve = Curve::Circle(kernel::geom2d::Circle {
                                centre: [0.0, 0.0],
                                radius,
                            });
                            planar_tangent_candidate(
                                &plane,
                                &curve,
                                self.from_point,
                                cursor_world,
                                cursor_screen,
                                view,
                            )
                            .map(|(world, d2)| {
                                (
                                    world,
                                    d2,
                                    Some(TangentObject::Circle {
                                        center: centre,
                                        radius,
                                    }),
                                )
                            })
                        }
                        TangentGeom::PlanarCircle {
                            center,
                            axis_x,
                            axis_y,
                            radius,
                        } => {
                            let plane = kernel::space::Plane::from_axes(*center, *axis_x, *axis_y);
                            let curve = Curve::Circle(kernel::geom2d::Circle {
                                centre: [0.0, 0.0],
                                radius: *radius,
                            });
                            planar_tangent_candidate(
                                &plane,
                                &curve,
                                self.from_point,
                                cursor_world,
                                cursor_screen,
                                view,
                            )
                            .map(|(world, d2)| {
                                (
                                    world,
                                    d2,
                                    Some(TangentObject::Circle {
                                        center: DVec3::from_array(*center),
                                        radius: *radius,
                                    }),
                                )
                            })
                        }
                        TangentGeom::Arc {
                            center,
                            axis_x,
                            axis_y,
                            radius,
                            start_angle,
                            end_angle,
                        } => {
                            let plane = kernel::space::Plane::from_axes(*center, *axis_x, *axis_y);
                            let curve = Curve::Arc(kernel::geom2d::Arc {
                                centre: [0.0, 0.0],
                                radius: *radius,
                                start_angle: *start_angle,
                                end_angle: *end_angle,
                            });
                            planar_tangent_candidate(
                                &plane,
                                &curve,
                                self.from_point,
                                cursor_world,
                                cursor_screen,
                                view,
                            )
                            .map(|(world, d2)| {
                                (
                                    world,
                                    d2,
                                    Some(TangentObject::Circle {
                                        center: DVec3::from_array(*center),
                                        radius: *radius,
                                    }),
                                )
                            })
                        }
                        TangentGeom::PlanarEllipse {
                            center,
                            major_axis,
                            normal,
                            minor_axis_ratio,
                            start_param,
                            end_param,
                        } => {
                            let c = DVec3::from_array(*center);
                            let u_vec = DVec3::from_array(*major_axis);
                            let a = u_vec.length();
                            if a > 1e-9 {
                                let u_hat = u_vec / a;
                                let n_hat = DVec3::from_array(*normal).normalize_or_zero();
                                let v_hat = n_hat.cross(u_hat).normalize_or_zero();
                                let b = (a * minor_axis_ratio).max(1e-9);
                                let plane = kernel::space::Plane::from_axes(
                                    *center,
                                    u_hat.to_array(),
                                    v_hat.to_array(),
                                );
                                let curve = Curve::Ellipse(kernel::geom2d::EllipseArc {
                                    ellipse: kernel::geom2d::Ellipse {
                                        centre: [0.0, 0.0],
                                        major_radius: a,
                                        minor_radius: b,
                                        major_axis: [1.0, 0.0],
                                    },
                                    start_parameter: *start_param,
                                    end_parameter: *end_param,
                                });
                                planar_tangent_candidate(
                                    &plane,
                                    &curve,
                                    self.from_point,
                                    cursor_world,
                                    cursor_screen,
                                    view,
                                )
                                .map(|(world, d2)| {
                                    (
                                        world,
                                        d2,
                                        Some(TangentObject::Ellipse {
                                            center: c,
                                            major_axis: u_vec,
                                            normal: n_hat,
                                            minor_axis_ratio: *minor_axis_ratio,
                                        }),
                                    )
                                })
                            } else {
                                None
                            }
                        }
                        TangentGeom::PlanarCurve {
                            origin,
                            axis_x,
                            axis_y,
                            curve,
                        } => {
                            let plane = kernel::space::Plane::from_axes(*origin, *axis_x, *axis_y);
                            planar_tangent_candidate(
                                &plane,
                                curve,
                                self.from_point,
                                cursor_world,
                                cursor_screen,
                                view,
                            )
                            .map(|(world, d2)| (world, d2, None))
                        }
                    };
                    let Some((world_pt, d2, tangent_obj)) = found else {
                        continue;
                    };
                    let (tier, sub) = (
                        snap_tier(SnapType::Tangent),
                        snap_priority(SnapType::Tangent),
                    );
                    let screen_pt = world_to_screen(world_pt, view_rot, eye, bounds);
                    if d2 < radius2 && in_bounds(screen_pt) {
                        let candidate = SnapResult {
                            world: world_pt,
                            screen: screen_pt,
                            snap_type: SnapType::Tangent,
                            tangent_obj,
                            extension_base: None,
                            extension_base2: None,
                            extension_origin: None,
                            extension_dir: None,
                            viewport: None,
                            source: wire_source(wire),
                            secondary_source: None,
                            model_point: None,
                            perpendicular_obj: None,
                            tooltip: None,
                        };
                        let key = band_key(tier, sub, d2, world_pt, eye);
                        pool.borrow_mut().push((key, candidate));
                    }
                }
            };

            if unindexed {
                for wire in in_range_wires.read(wires) {
                    eval_tangent(&wire);
                }
            } else {
                for wire in wires.iter() {
                    if wire_in_range(&wire) {
                        eval_tangent(&wire);
                    }
                }
            }
        }
        // ── Center via curve proximity ─────────────────────────────────────
        // A circle/arc/ellipse's centre is offset from its curve — for an arc
        // it usually sits in empty space well off the geometry — so gating the
        // Center snap purely on the cursor's distance to the centre *point*
        // (the pre-baked pass above) means hovering the curve, the natural
        // gesture, never offers it. Mirror running-osnap behaviour: when the
        // cursor is near such a curve, offer its centre, ranked by how close
        // the cursor is to the curve. Runs here, after `try_pt`'s borrow ends,
        // so it can update the candidate state directly. (#152)
        // 2D master applies (this direct-evaluation pass bypasses `try_pt`).
        if self.snap_enabled && self.is_on(SnapType::Center) {
            // A polyline drawn piece by piece keeps its arc centres on one of
            // its wires: the one with the same name that carries them.
            let carries = |w: &CandidateWire| {
                w.snap_points().any(|(_, hint)| matches!(hint, SnapHint::ArcCenter))
            };
            let arc_centre = |wire: &CandidateWire, on: (DVec3, DVec3)| -> Option<DVec3> {
                if carries(wire) {
                    return arc_segment_center(wire, on);
                }
                let carrier = wires
                    .iter()
                    .find(|w| !wire.source_name().is_empty() && w.source_name() == wire.source_name() && carries(w))?;
                arc_segment_center(&carrier, on)
            };
            let has_centre = |wire: &CandidateWire| {
                wire.snap_points().any(|(_, hint)| matches!(hint, SnapHint::Center))
                    || carries(wire)
                    || (!wire.source_name().is_empty()
                        && wires.iter().any(|w| w.source_name() == wire.source_name() && carries(&w)))
            };
            // `on`: the piece of the wire under the cursor, which picks out
            // the arc segment of a polyline whose centre is offered.
            let offer = |wire: &CandidateWire, curve_d2: f32, on: Option<(DVec3, DVec3)>| {
                let Some(center) = wire
                    .snap_points()
                    .find(|(_, hint)| matches!(hint, SnapHint::Center))
                    .map(|(c, _)| c)
                    .or_else(|| arc_centre(wire, on?))
                else {
                    return;
                };
                let screen = world_to_screen(center, view_rot, eye, bounds);
                // Rim-hover Center: the cursor is on the CURVE, not near the
                // centre, so its distance metric (curve_d2 ≈ 0 anywhere on the
                // rim) must not compete inside the discrete tier — it would
                // mask the circle's own Quadrants at every rim position
                // (#420). Tier 1 sits below every discrete point snap and
                // above the continuous ones; the pre-baked Center point (true
                // cursor-to-centre distance) stays in tier 0.
                let (tier, sub) = (1u8, snap_priority(SnapType::Center));
                if curve_d2 < radius2 && in_bounds(screen) {
                    let candidate = SnapResult {
                        world: center,
                        screen,
                        snap_type: SnapType::Center,
                        tangent_obj: None,
                        extension_base: None,
                        extension_base2: None,
                        extension_origin: None,
                        extension_dir: None,
                        viewport: None,
                        source: wire_source(wire),
                        secondary_source: None,
                        model_point: None,
                        perpendicular_obj: None,
                        tooltip: None,
                    };
                    let key = band_key(tier, sub, curve_d2, center, eye);
                    pool.borrow_mut().push((key, candidate));
                }
            };
            if let Some(segments) = &local_segments {
                let mut distances: HashMap<u32, (f32, (DVec3, DVec3))> = HashMap::default();
                for segment in segments {
                    let Some(wire) = wires.source_wire(segment.wire) else {
                        continue;
                    };
                    if !has_centre(&wire) {
                        continue;
                    }
                    let nearest = nearest_on_segment(cursor_world, segment.a, segment.b);
                    let distance = dist2(
                        world_to_screen(nearest, view_rot, eye, bounds),
                        cursor_screen,
                    );
                    let piece = (segment.a, segment.b);
                    distances
                        .entry(segment.wire)
                        .and_modify(|best| {
                            if distance < best.0 {
                                *best = (distance, piece);
                            }
                        })
                        .or_insert((distance, piece));
                }
                for (wire_idx, (distance, piece)) in distances {
                    if let Some(wire) = wires.source_wire(wire_idx) {
                        offer(&wire, distance, Some(piece));
                    }
                }
            } else {
                for wire in in_range_wires.read(wires) {
                    let mut curve_d2 = f32::INFINITY;
                    let mut piece = None;
                    for index in 0..wire.point_count().saturating_sub(1) {
                        let (a, b) = (wp_f64(&wire, index), wp_f64(&wire, index + 1));
                        let nearest = nearest_on_segment(cursor_world, a, b);
                        let distance = dist2(
                            world_to_screen(nearest, view_rot, eye, bounds),
                            cursor_screen,
                        );
                        if distance < curve_d2 {
                            curve_d2 = distance;
                            piece = Some((a, b));
                        }
                    }
                    offer(&wire, curve_d2, piece);
                }
            }
        }

        pool.into_inner()
    }
}

fn rank_snap_candidates(
    best: SnapResult,
    found: Vec<SnapResult>,
    cursor_screen: Point,
) -> Vec<SnapResult> {
    let key = |s: &SnapResult| {
        let q = |v: f64| (v * 1e6).round() as i64;
        (s.snap_type, q(s.world.x), q(s.world.y), q(s.world.z))
    };
    let mut seen: HashSet<_> = HashSet::default();
    seen.insert(key(&best));
    let mut rest: Vec<SnapResult> = found.into_iter().filter(|s| seen.insert(key(s))).collect();
    rest.sort_by(|a, b| {
        let (at, bt) = (snap_tier(a.snap_type), snap_tier(b.snap_type));
        let (ad, bd) = (
            dist2(a.screen, cursor_screen),
            dist2(b.screen, cursor_screen),
        );
        at.cmp(&bt)
            .then(ad.total_cmp(&bd))
            .then(snap_priority(a.snap_type).cmp(&snap_priority(b.snap_type)))
    });
    std::iter::once(best).chain(rest).collect()
}

/// The centre of the polyline arc segment a drawn piece `(a, b)` of `wire`
/// belongs to: the one its two ends are equally far from. A piece joining two
/// of the chain's own vertices is a straight segment, which has none.
fn arc_segment_center(wire: &CandidateWire, (a, b): (DVec3, DVec3)) -> Option<DVec3> {
    let vertex = |p: DVec3| {
        wire.key_vertices()
            .any(|v| DVec3::from_array(v).distance_squared(p) <= 1e-18 * p.length_squared().max(1.0))
    };
    if vertex(a) && vertex(b) {
        return None;
    }
    wire.snap_points()
        .filter(|(_, hint)| matches!(hint, SnapHint::ArcCenter))
        .map(|(c, _)| (c, (c.distance(a) - c.distance(b)).abs()))
        // ponytail: a thousandth of the radius absorbs the drawn points' f32
        // rounding far from the origin; two arcs that close would both fit.
        .filter(|(c, gap)| *gap <= 1e-3 * c.distance(a).max(1e-9))
        .min_by(|x, y| x.1.total_cmp(&y.1))
        .map(|(c, _)| c)
}

// ── Object-snap priority ───────────────────────────────────────────────────

/// Selection priority for an object snap — lower wins. Discrete snaps that
/// land on a specific feature (Endpoint, Midpoint, Center, …) outrank the
/// "continuous" snaps (Perpendicular, Tangent, Nearest) that can sit anywhere
/// along the geometry, so enabling a continuous snap can't suppress the
/// discrete ones the user also turned on. Mirrors the usual CAD running-osnap
/// precedence. See #118.
/// Priority TIER for candidate selection. All discrete point snaps
/// (Endpoint … Insertion) share one tier so the cursor's nearest feature wins
/// among them — a circle's Center must not mask its Quadrants just by rank
/// (#420). Continuous snaps keep their individual lower tiers, preserving the
/// #118 guarantee that they never suppress a discrete snap in the aperture.
pub(crate) fn snap_tier(t: SnapType) -> u8 {
    match t {
        SnapType::Endpoint
        | SnapType::Intersection
        | SnapType::ApparentIntersection
        | SnapType::Midpoint
        | SnapType::Center
        | SnapType::GeometricCenter
        | SnapType::Node
        | SnapType::Quadrant
        | SnapType::Insertion
        // Solid B-rep snaps are discrete like the 2D ones above.
        | SnapType::Vertex
        | SnapType::EdgeMidpoint
        | SnapType::FaceCenter
        | SnapType::Knot => 0,
        // The face-continuous modes slot alongside their 2D analogues —
        // without these arms the sub-priority fallback would rank them
        // below Grid.
        SnapType::FacePerpendicular => 9,
        SnapType::NearestFace => 13,
        other => snap_priority(other),
    }
}

/// Merge paper and viewport snaps using the engine's ordering.
/// Both screen positions must use canvas pixels.
pub fn merge_snap(
    a: Option<SnapResult>,
    b: Option<SnapResult>,
    cursor: Point,
) -> Option<SnapResult> {
    match (a, b) {
        (Some(a), Some(b)) => {
            // Paper and viewport candidates carry no eye point, so no depth tie applies.
            let keys = [a, b].map(|s| BandKey {
                tier: snap_tier(s.snap_type),
                sub: snap_priority(s.snap_type),
                d2: dist2(s.screen, cursor),
                depth2: 0.0,
            });
            if band_best(&keys) == Some(1) {
                Some(b)
            } else {
                Some(a)
            }
        }
        (some, None) | (None, some) => some,
    }
}

/// Screen distance, in pixels, within which two features of different kinds count
/// as coincident for the cursor: the classic sub-priority decides between them.
pub(crate) const SNAP_TIE_BAND_PX: f32 = 2.0;

/// What the band rule needs to know about one candidate that clears the aperture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BandKey {
    /// Priority tier, lower is better (`snap_tier`).
    pub(crate) tier: u8,
    /// Sub-priority within the tier (`snap_priority`), lower is better.
    pub(crate) sub: u8,
    /// Squared screen distance from the cursor, px².
    pub(crate) d2: f32,
    /// Squared eye distance of the candidate's world point. Coincident 3D features
    /// share pixels (top and bottom face centres coincide in plan view), so the
    /// nearer one wins a tie.
    pub(crate) depth2: f64,
}

/// The band key of a candidate at `world`, seen from `eye`.
pub(crate) fn band_key(tier: u8, sub: u8, d2: f32, world: DVec3, eye: DVec3) -> BandKey {
    BandKey {
        tier,
        sub,
        d2,
        depth2: (world - eye).length_squared(),
    }
}

/// The candidate the cursor snaps to, as an index into `keys`; `None` when empty.
///
/// The [`SNAP_TIE_BAND_PX`] band is anchored on the nearest candidate of the best
/// tier: every candidate of that tier within the band of the anchor's distance is
/// one coincidence band. Inside the band the lowest sub-priority wins (an Endpoint
/// still beats an Intersection on the same point); among those, the nearest; among
/// the nearest within 1e-4 px², the nearer eye depth. Candidates of a worse tier never
/// take part. The result depends on the candidates alone, not on the order they
/// arrive in; arrival order decides only between candidates equal in every key.
pub(crate) fn band_best(keys: &[BandKey]) -> Option<usize> {
    let tier = keys.iter().map(|k| k.tier).min()?;
    let anchor = keys
        .iter()
        .filter(|k| k.tier == tier)
        .map(|k| k.d2.sqrt())
        .fold(f32::INFINITY, f32::min);
    let in_band = |k: &BandKey| k.tier == tier && (k.d2.sqrt() - anchor).abs() <= SNAP_TIE_BAND_PX;
    let sub = keys.iter().filter(|k| in_band(k)).map(|k| k.sub).min()?;
    let nearest = keys
        .iter()
        .filter(|k| in_band(k) && k.sub == sub)
        .map(|k| k.d2)
        .fold(f32::INFINITY, f32::min);
    keys.iter()
        .enumerate()
        .filter(|(_, k)| in_band(k) && k.sub == sub && k.d2 - nearest <= 1e-4)
        .min_by(|(_, a), (_, b)| a.depth2.total_cmp(&b.depth2))
        .map(|(i, _)| i)
}

/// Whether `tier`/`d2`/`sub` beats the current `best` under the band rule. This is
/// the two-candidate form of [`band_best`], for callers that fold candidates one at a
/// time (the scene face picker). `d2` and `bd2` are squared screen distances in px².
pub(crate) fn snap_better(tier: u8, d2: f32, sub: u8, best: (u8, f32, u8)) -> bool {
    let (bt, bd2, bsub) = best;
    let keys = [
        BandKey {
            tier: bt,
            sub: bsub,
            d2: bd2,
            depth2: 0.0,
        },
        BandKey {
            tier,
            sub,
            d2,
            depth2: 0.0,
        },
    ];
    band_best(&keys) == Some(1)
}

pub(crate) fn snap_priority(t: SnapType) -> u8 {
    match t {
        SnapType::Endpoint => 0,
        SnapType::Intersection => 1,
        SnapType::ApparentIntersection => 2,
        SnapType::Midpoint => 3,
        SnapType::Center | SnapType::GeometricCenter => 4,
        SnapType::Node => 5,
        SnapType::Quadrant => 6,
        SnapType::Insertion => 7,
        SnapType::ObjectPick => 8,
        SnapType::Perpendicular => 9,
        SnapType::Tangent => 10,
        SnapType::Parallel => 11,
        SnapType::Extension => 12,
        SnapType::Nearest => 13,
        SnapType::Grid => 14,
        // 3D discretes sort after the 2D ones so a coincident 2D feature wins
        // the tie-break; distance still decides first (`band_best`). The
        // face-continuous modes slot alongside their 2D analogues.
        SnapType::Vertex => 15,
        SnapType::EdgeMidpoint => 16,
        SnapType::FaceCenter => 17,
        SnapType::Knot => 18,
        SnapType::FacePerpendicular => 19,
        SnapType::NearestFace => 20,
    }
}

// ── Geometric helpers ─────────────────────────────────────────────────────

/// Outward XY rays from the open ends of a spline or an elliptical arc that sit
/// on `p`, read from the exact source curve (SN1-010). A closed curve or a full
/// ellipse has no end, and a source this does not read gives none.
fn open_end_rays(p: DVec3, tol2: f64, geom: &TangentGeom) -> Vec<DVec3> {
    // Each open end as (world point, world derivative pointing out of the curve).
    let ends: Vec<(DVec3, DVec3)> = match geom {
        TangentGeom::PlanarCurve { origin, axis_x, axis_y, curve } => {
            let (o, ax, ay) = (
                DVec3::from_array(*origin),
                DVec3::from_array(*axis_x),
                DVec3::from_array(*axis_y),
            );
            match curve {
                kernel::geom2d::Curve::Nurbs(nurbs) if !curve.is_closed() => {
                    let to_world = |q: [f64; 2]| o + ax * q[0] + ay * q[1];
                    let along = |d: [f64; 2]| ax * d[0] + ay * d[1];
                    vec![
                        (to_world(curve.point_at(0.0)), -along(nurbs.derivative_at(0.0))),
                        (to_world(curve.point_at(1.0)), along(nurbs.derivative_at(1.0))),
                    ]
                }
                _ => Vec::new(),
            }
        }
        TangentGeom::PlanarEllipse {
            center,
            major_axis,
            normal,
            minor_axis_ratio,
            start_param,
            end_param,
        } => {
            let sweep = end_param - start_param;
            let c = DVec3::from_array(*center);
            let major = DVec3::from_array(*major_axis);
            let n = DVec3::from_array(*normal);
            let a = major.length();
            let closed = !sweep.is_finite() || sweep.abs() >= std::f64::consts::TAU - 1e-9;
            if closed || a <= 1e-12 || n.length_squared() <= 1e-24 {
                Vec::new()
            } else {
                // The ellipse's own frame: P(t) = c + a cos t M + b sin t (n x M).
                let m = major / a;
                let minor = n.normalize().cross(m);
                let b = a * minor_axis_ratio;
                let point = |t: f64| c + m * (a * t.cos()) + minor * (b * t.sin());
                let slope = |t: f64| m * (-a * t.sin()) + minor * (b * t.cos());
                vec![
                    (point(*start_param), -slope(*start_param)),
                    (point(*end_param), slope(*end_param)),
                ]
            }
        }
        _ => Vec::new(),
    };
    ends.into_iter()
        .filter(|(end, _)| (*end - p).length_squared() < tol2)
        .filter_map(|(_, outward)| {
            let flat = DVec3::new(outward.x, outward.y, 0.0);
            let len = flat.length();
            (len > 1e-9).then(|| flat / len)
        })
        .collect()
}

/// Tracking directions through `p`, in one pass: the alignment ray along each
/// segment that ENDS at `p`, and the perpendicular of each segment that PASSES
/// THROUGH it.
///
/// The two ask different questions of the same segments, and the scan is the
/// expensive part — asking separately would walk the whole drawing twice for
/// every acquisition. Both are deduped by near-parallelism and capped.
///
/// Edge rays let the cursor track a segment's extension rather than only the
/// ortho/polar axes (#219); their sign is kept, because Extension needs to know
/// which way the segment left the corner, so two opposite collinear edges stay
/// distinct. Perpendicular rays are OTRACK's alone and describe an infinite
/// line, so one direction covers both sides (#695).
///
/// Scanned once, at acquisition — not per move. The edge list is empty when `p`
/// is not a segment endpoint (midpoint / centre / node), which is what makes it
/// double as the endpoint test.
fn tracking_dirs_at<W: WireSource + ?Sized>(p: DVec3, wires: &W) -> TrackingDirs {
    #[cfg(test)]
    SNAP_CANDIDATE_PASSES.with(|count| count.set(count.get() + 1));
    let mut geometry = TrackingGeometry::default();
    for wire in candidate_wires(wires) {
        geometry.read_wire(&wire);
    }
    geometry.at(p)
}

impl TrackingGeometry {
    fn at(&self, p: DVec3) -> TrackingDirs {
        // Acquired points and reconstructed wire vertices are both f64. Keep a
        // small scale-aware window for double-single reconstruction residuals
        // without allowing unrelated UTM-scale vertices to match.
        let tol = 1e-8_f64.max(2e-12 * p.x.abs().max(p.y.abs()));
        let tol2 = tol * tol;
        let mut edges: Vec<DVec3> = Vec::new();
        let mut perps: Vec<DVec3> = Vec::new();
        let mut arcs: Vec<ArcExtension> = Vec::new();
        let mut end_rays: Vec<DVec3> = Vec::new();
        // Every segment is considered: a point's directions are never truncated.
        let mut consider = |a: DVec3, b: DVec3| {
            if !a.x.is_finite() || !b.x.is_finite() {
                return;
            }
            let seg_len = {
                let seg = b - a;
                (seg.x * seg.x + seg.y * seg.y).sqrt()
            };
            if seg_len < 1e-9 {
                return;
            }
            let at_a = (a - p).length_squared() < tol2;
            let at_b = (b - p).length_squared() < tol2;

            if at_a || at_b {
                // Store the outward ray from the acquired endpoint.
                let seg = if at_a { a - b } else { b - a };
                let d = DVec3::new(seg.x / seg_len, seg.y / seg_len, 0.0);
                // Only an exact repeat of the same ray is dropped; a ray that
                // merely leans a little off another is a different direction.
                if !edges
                    .iter()
                    .any(|e| parallel_directions(*e, d) && e.dot(d) > 0.0)
                {
                    edges.push(d);
                }
            }

            // A perpendicular needs only that `p` lie on the segment — the whole
            // point of #695 is tracking away from a point partway along a line, not
            // just from its ends.
            if at_a || at_b || (nearest_on_segment(p, a, b) - p).length_squared() <= tol2 {
                let seg = b - a;
                let perp = DVec3::new(-seg.y / seg_len, seg.x / seg_len, 0.0);
                // Opposite perpendiculars describe the same infinite tracking line.
                let known = |list: &[DVec3]| list.iter().any(|d| parallel_directions(*d, perp));
                // Also skip a perpendicular that lands on a direction the edge rays
                // already cover: at a square corner one segment's perpendicular is
                // the other's own ray, and two rays down the same line are two
                // things for the cursor to choose between that look identical.
                if !known(&perps) && !known(&edges) {
                    perps.push(perp);
                }
            }
        };
        for piece in &self.pieces {
            match piece {
                TrackingPiece::Line(a, b) => consider(*a, *b),
                TrackingPiece::Curve(geom) => match geom {
                    TangentGeom::Arc {
                        center,
                        axis_x,
                        axis_y,
                        radius,
                        start_angle,
                        end_angle,
                    } => {
                        arcs.extend(arc_end_extensions(
                            p,
                            tol2,
                            *center,
                            *axis_x,
                            *axis_y,
                            *radius,
                            *start_angle,
                            *end_angle,
                        ));
                    }
                    TangentGeom::PlanarCurve { .. } | TangentGeom::PlanarEllipse { .. } => {
                        end_rays.extend(open_end_rays(p, tol2, geom));
                    }
                    _ => {}
                },
            }
        }
        // An open spline or elliptical-arc end is an edge end, as a line end is:
        // Extension runs along its tangent (SN1-010).
        for d in end_rays {
            if !edges
                .iter()
                .any(|e| parallel_directions(*e, d) && e.dot(d) > 0.0)
            {
                edges.push(d);
            }
        }
        (edges, perps, arcs)
    }
}

/// Whether `a` and `b` are one acquired point. Identity up to floating-point
/// residue at the scale of the coordinates, the same tolerance the tracking
/// scan uses. It is not a fraction of the grid: at a grid spacing of 10 two
/// endpoints half a unit apart stay two points.
fn same_tracking_point(a: DVec3, b: DVec3) -> bool {
    let tol = 1e-8_f64.max(2e-12 * a.x.abs().max(a.y.abs()));
    (a - b).length_squared() <= tol * tol
}

/// Whether two planar unit directions lie on one line, in either sense. Only
/// exact parallels (up to floating-point residue) are one direction.
fn parallel_directions(a: DVec3, b: DVec3) -> bool {
    (a.x * b.y - a.y * b.x).abs() <= 1e-12
}

/// The wires a point-local query reads: the indexed candidates' wires (each once),
/// or every wire of an unindexed set.
fn candidate_wires<W: WireSource + ?Sized>(wires: &W) -> CandidateWires<'_, W> {
    candidate_wires_with_segments(wires, indexed_segments(wires).as_deref())
}

fn candidate_wires_with_segments<'a, W: WireSource + ?Sized>(
    wires: &'a W,
    segments: Option<&[IndexedSegment]>,
) -> CandidateWires<'a, W> {
    match segments {
        Some(segments) => {
            let mut seen: HashSet<u32> = HashSet::default();
            let order: Vec<u32> = segments
                .iter()
                .filter(|segment| seen.insert(segment.wire))
                .map(|segment| segment.wire)
                .collect();
            CandidateWires::Segments {
                wires,
                order: order.into_iter(),
            }
        }
        None => CandidateWires::All(wires.iter()),
    }
}

/// The candidate wires of a set, each read when the loop reaches it (PF1-015 F2): a wire a
/// segment names once, in segment order, or every wire of an unindexed set.
enum CandidateWires<'a, W: WireSource + ?Sized> {
    Segments {
        wires: &'a W,
        order: std::vec::IntoIter<u32>,
    },
    All(WireIter<'a>),
}

impl<'a, W: WireSource + ?Sized> Iterator for CandidateWires<'a, W> {
    type Item = CandidateWire<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Segments { wires, order } => loop {
                let index = order.next()?;
                if let Some(wire) = wires.source_wire(index) {
                    return Some(wire);
                }
            },
            Self::All(iter) => iter.next(),
        }
    }
}

/// The circular extension of an arc end, continued past that end along the arc's
/// own circle. AutoCAD extends an arc along its curvature, so the extension is a
/// curve, not a tangent ray. Its geometry is f64, from the arc's own source.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArcExtension {
    centre: DVec3,
    axis_x: DVec3,
    axis_y: DVec3,
    radius: f64,
    /// The acquired end's angle in the plane basis.
    end_angle: f64,
    /// +1 when the arc ends at the acquired point, so the extension runs on in
    /// increasing angle. -1 when the arc starts there, so it runs in decreasing angle.
    turn: f64,
    /// The arc's counter-clockwise sweep, in (0, TAU).
    sweep: f64,
}

impl ArcExtension {
    /// The acquired arc end this extension continues from.
    fn origin(&self) -> DVec3 {
        self.centre
            + self.radius
                * (self.end_angle.cos() * self.axis_x + self.end_angle.sin() * self.axis_y)
    }
}

/// The extensions an arc offers at the acquired point `p`: one for each of its
/// ends that `p` is. A full circle or a degenerate arc offers none.
fn arc_end_extensions(
    p: DVec3,
    tol2: f64,
    centre: [f64; 3],
    axis_x: [f64; 3],
    axis_y: [f64; 3],
    radius: f64,
    start_angle: f64,
    end_angle: f64,
) -> Vec<ArcExtension> {
    use std::f64::consts::TAU;
    let (ax, ay) = (DVec3::from_array(axis_x), DVec3::from_array(axis_y));
    let centre = DVec3::from_array(centre);
    if !(radius > 1e-9 && radius.is_finite())
        || (ax.length_squared() - 1.0).abs() > 1e-6
        || (ay.length_squared() - 1.0).abs() > 1e-6
    {
        return Vec::new();
    }
    let sweep = (end_angle - start_angle).rem_euclid(TAU);
    if sweep <= 1e-12 || TAU - sweep <= 1e-12 {
        return Vec::new();
    }
    let point_at = |angle: f64| centre + radius * (angle.cos() * ax + angle.sin() * ay);
    let make = |ref_angle: f64, turn: f64| ArcExtension {
        centre,
        axis_x: ax,
        axis_y: ay,
        radius,
        end_angle: ref_angle,
        turn,
        sweep,
    };
    let mut out = Vec::new();
    if (point_at(end_angle) - p).length_squared() < tol2 {
        out.push(make(end_angle, 1.0));
    }
    if (point_at(start_angle) - p).length_squared() < tol2 {
        out.push(make(start_angle, -1.0));
    }
    out
}

/// The point an arc end's extension gives for the cursor: the point of the arc's
/// own circle at the cursor's angle, beyond the acquired end and off the arc's own
/// sweep, when it lies within the aperture of the cursor. The point lies on the
/// circle, at its radius, to f64 precision.
fn arc_extension_snap(
    cursor_world: DVec3,
    arc: &ArcExtension,
    view_rot: Mat4,
    eye: DVec3,
    bounds: Rectangle,
    radius_px: f32,
) -> Option<DVec3> {
    use std::f64::consts::TAU;
    let rel = cursor_world - arc.centre;
    let (u, v) = (rel.dot(arc.axis_x), rel.dot(arc.axis_y));
    if u * u + v * v < 1e-24 {
        return None; // the cursor is at the centre: every angle is equally near
    }
    let phi = v.atan2(u);
    // How far the cursor's angle lies past the acquired end, in the extension's
    // direction, in [0, TAU). The arc's own sweep occupies (TAU - sweep, TAU).
    let beyond = (arc.turn * (phi - arc.end_angle)).rem_euclid(TAU);
    // Neither the end itself nor the arc's own span is an extension.
    if beyond <= 0.0 || beyond > TAU - arc.sweep {
        return None;
    }
    let point = arc.centre + arc.radius * (phi.cos() * arc.axis_x + phi.sin() * arc.axis_y);
    if !one_px_beyond(arc.origin(), point, view_rot, eye, bounds) {
        return None;
    }
    let screen_pt = world_to_screen(point, view_rot, eye, bounds);
    let cursor_screen = world_to_screen(cursor_world, view_rot, eye, bounds);
    (dist2(screen_pt, cursor_screen) <= radius_px * radius_px).then_some(point)
}

#[derive(Clone, Copy)]
struct IndexedSegment {
    wire: u32,
    a: DVec3,
    b: DVec3,
}

impl IndexedSegment {
    fn min_x(self) -> f64 {
        self.a.x.min(self.b.x)
    }

    fn max_x(self) -> f64 {
        self.a.x.max(self.b.x)
    }

    fn min_y(self) -> f64 {
        self.a.y.min(self.b.y)
    }

    fn max_y(self) -> f64 {
        self.a.y.max(self.b.y)
    }
}

/// Whether a segment's projection can come within the snap aperture of the
/// cursor. Any crossing the aperture accepts lies on both of its segments, so a
/// segment that misses the aperture cannot take part in one. A projection that
/// cannot be bounded (an endpoint behind the eye) keeps the segment. The margin
/// absorbs the f32 screen rounding of the accepted point.
fn segment_reaches_aperture(
    a: DVec3,
    b: DVec3,
    view_rot: Mat4,
    eye: DVec3,
    bounds: Rectangle,
    cursor: Point,
    radius: f32,
) -> bool {
    let behind_eye = |p: DVec3| {
        let clip = view_rot * (p - eye).as_vec3().extend(1.0);
        !(clip.w > 1e-6 && clip.is_finite())
    };
    if behind_eye(a) || behind_eye(b) {
        return true;
    }
    let sa = world_to_screen(a, view_rot, eye, bounds);
    let sb = world_to_screen(b, view_rot, eye, bounds);
    if !(sa.x.is_finite() && sa.y.is_finite() && sb.x.is_finite() && sb.y.is_finite()) {
        return true;
    }
    let reach = radius + 1.0;
    dist2_to_segment(cursor, sa, sb) <= reach * reach
}

fn indexed_segments<W: WireSource + ?Sized>(wires: &W) -> Option<Vec<IndexedSegment>> {
    let refs = wires.segments()?;
    Some(
        refs.iter()
            .filter_map(|seg| {
                let wire = wires.source_wire(seg.wire)?;
                let start = seg.start as usize;
                if start + 1 >= wire.point_count() {
                    return None;
                }
                let a = wp_f64(&wire, start);
                let b = wp_f64(&wire, start + 1);
                (a.x.is_finite() && a.y.is_finite() && b.x.is_finite() && b.y.is_finite())
                    .then_some(IndexedSegment {
                        wire: seg.wire,
                        a,
                        b,
                    })
            })
            .collect(),
    )
}

/// A straight parallelogram's area centroid is the midpoint of either diagonal.
/// Equal source midpoints establish that symmetry exactly; other shapes retain
/// their area centroid. Batched INSERT wires may contain several closed loops.
fn geometric_center_point(wire: &CandidateWire, hint: DVec3) -> Option<DVec3> {
    let vertices: Vec<_> = wire.key_vertices().map(DVec3::from_array).collect();
    for ring in vertices.windows(5) {
        if ring[0] != ring[4] || ring.iter().any(|point| !point.is_finite()) {
            continue;
        }
        let centre = (ring[0] + ring[2]) * 0.5;
        if centre != (ring[1] + ring[3]) * 0.5
            || !centre.is_finite()
            || centre.distance(hint) > SOURCE_TOL
        {
            continue;
        }
        let straight = ring.windows(2).all(|edge| {
            wire.tangent_geoms().any(|geom| match geom {
                TangentGeom::Line { p1, p2 } => {
                    let (a, b) = (DVec3::from_array(p1), DVec3::from_array(p2));
                    (a == edge[0] && b == edge[1]) || (b == edge[0] && a == edge[1])
                }
                _ => false,
            })
        });
        if straight {
            return Some(centre);
        }
    }
    None
}

/// Reconstruct the absolute f64 position of wire vertex `i` from its
/// double-single high/low pair. At UTM-scale coordinates the `points` (high)
/// f32 alone is ~0.5 m off; adding the low residual restores f64 precision so
/// computed snaps (nearest/perp/intersection/extension) land on the geometry.
#[inline]
fn wp_f64(wire: &CandidateWire, i: usize) -> glam::DVec3 {
    // The residual is rounded to f32 too: two f32 significands do not carry
    // every bit of an f64 source coordinate. Keep analytic piece endpoints.
    if wire.metadata().snap_only && wire.point_count() == 2 && wire.tangent_count() == 1 {
        if let Some(TangentGeom::Line { p1, p2 }) = wire.tangent_geom(0) {
            match i {
                0 => return DVec3::from_array(p1),
                1 => return DVec3::from_array(p2),
                _ => {}
            }
        }
    }
    let Some((h, l)) = wire.point_pair(i) else {
        return glam::DVec3::NAN;
    };
    // Recover a source vertex when this display point is its double-single
    // encoding, rather than returning the rounded residual as geometry.
    let matches = |point: [f64; 3]| {
        (0..3).all(|axis| {
            let high = point[axis] as f32;
            high == h[axis] && (point[axis] - f64::from(high)) as f32 == l[axis]
        })
    };
    if let Some(point) = wire.key_vertex(i).filter(|point| matches(*point)) {
        return DVec3::from_array(point);
    }
    glam::DVec3::new(
        h[0] as f64 + l[0] as f64,
        h[1] as f64 + l[1] as f64,
        h[2] as f64 + l[2] as f64,
    )
}

/// Closest point on segment [p0, p1] to `query`.
fn nearest_on_segment(query: glam::DVec3, p0: glam::DVec3, p1: glam::DVec3) -> glam::DVec3 {
    let d = p1 - p0;
    let len2 = d.x * d.x + d.y * d.y;
    if len2 < 1e-12 {
        return p0;
    }
    let t = ((query.x - p0.x) * d.x + (query.y - p0.y) * d.y) / len2;
    let t = t.clamp(0.0, 1.0);
    glam::DVec3::new(p0.x + t * d.x, p0.y + t * d.y, p0.z + t * d.z)
}

/// Foot of perpendicular from `query` onto the segment [p0, p1] (XY plane). A foot
/// off the segment is no perpendicular point of the object, as the kernel's bounded
/// rule keeps only feet on it (SN1-003). Returns `None` if the segment is degenerate.
fn perp_foot(query: glam::DVec3, p0: glam::DVec3, p1: glam::DVec3) -> Option<glam::DVec3> {
    let d = p1 - p0;
    let len2 = d.x * d.x + d.y * d.y;
    if len2 < 1e-12 {
        return None;
    }
    let t = ((query.x - p0.x) * d.x + (query.y - p0.y) * d.y) / len2;
    if !(0.0..=1.0).contains(&t) {
        return None;
    }
    Some(glam::DVec3::new(
        p0.x + t * d.x,
        p0.y + t * d.y,
        p0.z + t * d.z,
    ))
}

/// True 3D intersection of a forward ray and a finite segment.
fn ray_segment_intersect_3d(
    ray_origin: glam::DVec3,
    ray_through: glam::DVec3,
    b0: glam::DVec3,
    b1: glam::DVec3,
) -> Option<glam::DVec3> {
    let d1x = ray_through.x - ray_origin.x;
    let d1y = ray_through.y - ray_origin.y;
    let d2x = b1.x - b0.x;
    let d2y = b1.y - b0.y;

    let cross = d1x * d2y - d1y * d2x;
    if cross.abs() < 1e-9 {
        return None;
    }

    let ex = b0.x - ray_origin.x;
    let ey = b0.y - ray_origin.y;

    let t = (ex * d2y - ey * d2x) / cross;
    let s = (ex * d1y - ey * d1x) / cross;

    if t < 0.0 || s < 0.0 || s > 1.0 {
        return None;
    }

    let za = ray_origin.z + t * (ray_through.z - ray_origin.z);
    let zb = b0.z + s * (b1.z - b0.z);
    let tol = 1e-6_f64.max(1e-9 * za.abs().max(zb.abs()));

    if (za - zb).abs() > tol {
        return None;
    }

    Some(glam::DVec3::new(
        ray_origin.x + t * d1x,
        ray_origin.y + t * d1y,
        0.5 * (za + zb),
    ))
}

// Coordinates for adapting wire geometry to the kernel intersection solver.
struct WirePlane {
    origin: DVec3,
    axis_x: DVec3,
    axis_y: DVec3,
    normal: DVec3,
}

impl WirePlane {
    fn to_2d(&self, p: DVec3) -> [f64; 2] {
        let rel = p - self.origin;
        [rel.dot(self.axis_x), rel.dot(self.axis_y)]
    }

    /// Projects a *direction*, not a location — for re-expressing another
    /// coplanar curve's own axis vector in this plane's 2D basis.
    fn dir_to_2d(&self, d: DVec3) -> [f64; 2] {
        [d.dot(self.axis_x), d.dot(self.axis_y)]
    }

    fn to_3d(&self, p: [f64; 2]) -> DVec3 {
        self.origin + self.axis_x * p[0] + self.axis_y * p[1]
    }

    fn contains(&self, p: DVec3, tol: f64) -> bool {
        (p - self.origin).dot(self.normal).abs() <= tol
    }
}

fn wire_plane(wire: &CandidateWire) -> Option<WirePlane> {
    for geom in wire.tangent_geoms() {
        let plane_axes = match &geom {
            TangentGeom::Circle { center, .. } => Some((
                DVec3::from_array(*center),
                DVec3::X,
                DVec3::Y,
            )),
            TangentGeom::PlanarCircle { center, axis_x, axis_y, .. }
            | TangentGeom::Arc { center, axis_x, axis_y, .. } => Some((
                DVec3::new(center[0], center[1], center[2]),
                DVec3::new(axis_x[0], axis_x[1], axis_x[2]),
                DVec3::new(axis_y[0], axis_y[1], axis_y[2]),
            )),
            TangentGeom::PlanarEllipse { center, major_axis, normal, .. } => {
                let origin = DVec3::new(center[0], center[1], center[2]);
                let n = DVec3::new(normal[0], normal[1], normal[2]).normalize();
                let major = DVec3::new(major_axis[0], major_axis[1], major_axis[2]);
                if major.length() <= 1e-12 {
                    None
                } else {
                    Some((origin, major.normalize(), n.cross(major.normalize())))
                }
            }
            TangentGeom::PlanarCurve { origin, axis_x, axis_y, .. } => {
                // An orthonormal frame in the curve's plane, so the frame's own
                // coordinates are the ones the kernel curve is read in.
                let (x, y) = (DVec3::from_array(*axis_x), DVec3::from_array(*axis_y));
                let normal = x.cross(y);
                (x.length_squared() > 1e-24 && normal.length_squared() > 1e-24).then(|| {
                    let axis_x = x.normalize();
                    let unit_normal = normal.normalize();
                    (DVec3::from_array(*origin), axis_x, unit_normal.cross(axis_x))
                })
            }
            TangentGeom::Line { .. } => None,
        };
        if let Some((origin, axis_x, axis_y)) = plane_axes {
            return Some(WirePlane { origin, axis_x, axis_y, normal: axis_x.cross(axis_y).normalize() });
        }
    }
    None
}

/// Resolve a `TangentGeom::Line`'s f32 endpoints to the wire's f64
/// `key_vertices`. The two lists are not index-aligned in general — a split
/// polyline keeps every vertex but only its straight geoms, a center mark
/// stores two vertices per segment, a block entry appends per entity — so the
/// vertices are found by value. `cursor` carries the slot of the previous
/// match: the geoms come in vertex order, so the next pair sits at or just
/// after it and the scan is amortised linear over the wire rather than
/// quadratic (a dense contour polyline is checked against every curved wire
/// in the aperture on each cursor move).
fn tangent_line_endpoints(
    wire: &CandidateWire,
    p1: [f64; 3],
    p2: [f64; 3],
    cursor: &mut usize,
) -> (DVec3, DVec3) {
    if wire.point_count() == 2 && wire.tangent_count() == 1 {
        return (wp_f64(wire, 0), wp_f64(wire, 1));
    }

    let matches = |vertex: [f64; 3], point: [f64; 3]| {
        (vertex[0] - point[0]).abs() < 1e-3
            && (vertex[1] - point[1]).abs() < 1e-3
            && (vertex[2] - point[2]).abs() < 1e-3
    };
    let count = wire.key_vertex_count();
    if count >= 2 {
        for step in 0..count {
            let start = (*cursor + step) % count;
            let end = (start + 1) % count;
            let (Some(v_start), Some(v_end)) = (wire.key_vertex(start), wire.key_vertex(end))
            else {
                continue;
            };
            if matches(v_start, p1) && matches(v_end, p2) {
                *cursor = end;
                return (DVec3::from_array(v_start), DVec3::from_array(v_end));
            }
        }
    }

    (DVec3::from_array(p1), DVec3::from_array(p2))
}

fn curves_in_frame(wire: &CandidateWire, frame: &WirePlane, tol: f64) -> Option<Vec<Curve>> {
    use kernel::geom2d::{Arc as KArc, Circle as KCircle, Ellipse as KEllipse, EllipseArc as KEllipseArc, Line as KLine};

    let mut curves = Vec::new();

    if wire.tangent_count() == 0 {
        if wire.point_count() != 2 {
            return None;
        }
        let (p0, p1) = (wp_f64(wire, 0), wp_f64(wire, 1));
        if !frame.contains(p0, tol) || !frame.contains(p1, tol) {
            return None;
        }
        return Some(vec![Curve::Line(KLine {
            start: frame.to_2d(p0),
            end: frame.to_2d(p1),
        })]);
    }

    let angle_in_frame = |world_point: DVec3, centre: DVec3| {
        let (p2, c2) = (frame.to_2d(world_point), frame.to_2d(centre));
        (p2[1] - c2[1]).atan2(p2[0] - c2[0])
    };

    let mut vertex_cursor = 0usize;
    for geom in wire.tangent_geoms() {
        match &geom {
            TangentGeom::Line { p1, p2 } => {
                let (p1, p2) = tangent_line_endpoints(wire, *p1, *p2, &mut vertex_cursor);
                if !frame.contains(p1, tol) || !frame.contains(p2, tol) {
                    return None;
                }
                curves.push(Curve::Line(KLine { start: frame.to_2d(p1), end: frame.to_2d(p2) }));
            }
            TangentGeom::Circle { center, radius } => {
                let c = DVec3::from_array(*center);
                if DVec3::Z.cross(frame.normal).length() > tol || !frame.contains(c, tol) {
                    return None;
                }
                curves.push(Curve::Circle(KCircle { centre: frame.to_2d(c), radius: *radius }));
            }
            TangentGeom::PlanarCircle { center, axis_x, axis_y, radius } => {
                let c = DVec3::new(center[0], center[1], center[2]);
                let n = DVec3::new(axis_x[0], axis_x[1], axis_x[2]).cross(DVec3::new(axis_y[0], axis_y[1], axis_y[2])).normalize();
                if n.cross(frame.normal).length() > tol || !frame.contains(c, tol) {
                    return None;
                }
                curves.push(Curve::Circle(KCircle { centre: frame.to_2d(c), radius: *radius }));
            }
            TangentGeom::Arc { center, axis_x, axis_y, radius, start_angle, end_angle } => {
                let c = DVec3::new(center[0], center[1], center[2]);
                let (ax, ay) = (DVec3::new(axis_x[0], axis_x[1], axis_x[2]), DVec3::new(axis_y[0], axis_y[1], axis_y[2]));
                let n = ax.cross(ay).normalize();
                if n.cross(frame.normal).length() > tol || !frame.contains(c, tol) {
                    return None;
                }
                let arc = KArc { centre: frame.to_2d(c), radius: *radius, start_angle: *start_angle, end_angle: *end_angle };
                let sweep = arc.sweep();
                if (sweep - std::f64::consts::TAU).abs() <= 1e-12 {
                    curves.push(Curve::Circle(KCircle { centre: arc.centre, radius: *radius }));
                } else {
                    let boundary = if n.dot(frame.normal) < 0.0 { *end_angle } else { *start_angle };
                    let start_angle = angle_in_frame(c + *radius * (boundary.cos() * ax + boundary.sin() * ay), c);
                    curves.push(Curve::Arc(KArc { start_angle, end_angle: start_angle + sweep, ..arc }));
                }
            }
            TangentGeom::PlanarCurve { origin, axis_x, axis_y, curve } => {
                // The curve lies in its own plane; it is exact in this frame only
                // when that plane is the frame's, and its plane coordinates map to
                // the frame's affinely.
                let (o, ax, ay) = (DVec3::from_array(*origin), DVec3::from_array(*axis_x), DVec3::from_array(*axis_y));
                let plane_normal = ax.cross(ay);
                if plane_normal.length() <= 1e-12
                    || plane_normal.normalize().cross(frame.normal).length() > tol
                    || !frame.contains(o, tol)
                {
                    return None;
                }
                let transform = kernel::geom2d::Transform {
                    x_axis: frame.dir_to_2d(ax).into(),
                    y_axis: frame.dir_to_2d(ay).into(),
                    origin: frame.to_2d(o).into(),
                };
                curves.extend(curve.transformed_pieces(&transform)?);
            }
            TangentGeom::PlanarEllipse { center, major_axis, normal, minor_axis_ratio, start_param, end_param } => {
                let c = DVec3::new(center[0], center[1], center[2]);
                let ell_normal = DVec3::new(normal[0], normal[1], normal[2]).normalize();
                if ell_normal.cross(frame.normal).length() > tol || !frame.contains(c, tol) {
                    return None;
                }
                let major = DVec3::new(major_axis[0], major_axis[1], major_axis[2]);
                let major_radius = major.length();
                if major_radius <= 1e-12 {
                    return None;
                }
                let minor_radius = major_radius * *minor_axis_ratio;
                let dir2d = frame.dir_to_2d(major / major_radius);
                let len = (dir2d[0] * dir2d[0] + dir2d[1] * dir2d[1]).sqrt();
                if len <= 1e-12 {
                    return None;
                }
                let major_axis_2d = [dir2d[0] / len, dir2d[1] / len];
                let (start_parameter, end_parameter) = if ell_normal.dot(frame.normal) < 0.0 {
                    (-*end_param, -*start_param)
                } else {
                    (*start_param, *end_param)
                };
                curves.push(Curve::Ellipse(KEllipseArc {
                    ellipse: KEllipse { centre: frame.to_2d(c), major_radius, minor_radius, major_axis: major_axis_2d },
                    start_parameter,
                    end_parameter,
                }));
            }
        }
    }

    Some(curves)
}

// ── Exact source geometry ─────────────────────────────────────────────────
//
// A wire's `tangent_geoms` are its analytic source: the kernel curves its shapes
// were built from, in f64. Its `points` are a chord approximation kept for
// drawing and for the spatial index. Snap questions about curved pieces are
// answered from the source wherever one exists. A wire with no source (text,
// meshes, a chain whose pieces share no plane) keeps its display chords, which
// are then the only geometry it has. Straight pieces are exact in their chords.

/// How far a point may sit off a plane, and two crossings may differ, and still
/// be the same point.
const SOURCE_TOL: f64 = 1e-7;

type Box2 = ([f64; 2], [f64; 2]);

/// A wire's analytic source: its curves, all in one plane, in that plane's frame.
struct SourceCurves {
    frame: WirePlane,
    curves: Vec<Curve>,
}

/// The analytic source of `wire`, or `None` when it has none: no curved
/// geometry, or pieces that do not share one plane.
fn source_curves(wire: &CandidateWire) -> Option<SourceCurves> {
    if wire.tangent_count() == 0 {
        return None;
    }
    let frame = wire_plane(wire)?;
    let curves = curves_in_frame(wire, &frame, SOURCE_TOL)?;
    (!curves.is_empty()).then_some(SourceCurves { frame, curves })
}

/// Whether a wire already offers its segment middles as snap points. Its
/// key-vertex chords must then not be offered too: across an arc segment a chord's
/// middle is not on the geometry.
fn carries_midpoints(wire: &CandidateWire) -> bool {
    wire.snap_points()
        .any(|(_, hint)| matches!(hint, SnapHint::Midpoint))
}

/// The display chords of a wire: its consecutive finite points, which are its
/// only geometry wherever it has no source.
fn chord_segments<'w>(wire: &CandidateWire<'w>) -> impl Iterator<Item = (DVec3, DVec3)> + 'w {
    let wire = *wire;
    (0..wire.point_count().saturating_sub(1)).filter_map(move |index| {
        let (a, b) = (wp_f64(&wire, index), wp_f64(&wire, index + 1));
        (a.is_finite() && b.is_finite()).then_some((a, b))
    })
}

/// The point on a source wire nearest `from`, in world space.
fn source_nearest(source: &SourceCurves, from: DVec3) -> Option<DVec3> {
    let (_, closest) = kernel::geom2d::nearest_of(&source.curves, source.frame.to_2d(from))?;
    Some(source.frame.to_3d(closest.point))
}

/// The exact point and tangent under an alignment grip, including INSERT
/// instances. The candidate's analytic source is the same one snapping reads.
pub(crate) fn exact_curve_tangent_at(wire: &CandidateWire, from: DVec3) -> Option<(DVec3, DVec3)> {
    let Some(source) = source_curves(wire) else {
        // As for parallels: a wire with no analytic source is its straight
        // chords; a curved one without its source has no exact tangent.
        return parallel_pieces(wire)
            .into_iter()
            .filter(|(a, b)| (*b - *a).length_squared() > 0.0)
            .map(|(a, b)| (nearest_on_segment(from, a, b), b - a))
            .min_by(|(p, _), (q, _)| p.distance_squared(from).total_cmp(&q.distance_squared(from)))
            .filter(|(point, direction)| point.is_finite() && direction.is_finite());
    };
    let (index, closest) = kernel::geom2d::nearest_of(&source.curves, source.frame.to_2d(from))?;
    let tangent = source.curves.get(index)?.tangent_at(closest.t);
    let point = source.frame.to_3d(closest.point);
    let direction = source.frame.axis_x * tangent[0] + source.frame.axis_y * tangent[1];
    (point.is_finite() && direction.is_finite() && direction.length_squared() > 0.0)
        .then_some((point, direction))
}

/// The point on a planar kernel curve nearest `from`, in world space. The curve
/// is given in the coordinates of `plane`.
fn plane_nearest(plane: &kernel::space::Plane, curve: &Curve, from: DVec3) -> Option<DVec3> {
    let query = plane.project(from.to_array())?;
    let closest = kernel::geom2d::closest_point(curve, query);
    Some(DVec3::from_array(plane.point_at(closest.point)))
}

/// The tangent-snap candidate on one planar curve, and how far the cursor is from
/// that curve on screen. Without a reference point the candidate is the curve's
/// own point nearest the cursor. With one it is the tangent point nearest the
/// cursor, and a curve with no tangent from there gives no candidate.
fn planar_tangent_candidate(
    plane: &kernel::space::Plane,
    curve: &Curve,
    from: Option<DVec3>,
    cursor_world: DVec3,
    cursor_screen: Point,
    (view_rot, eye, bounds): (Mat4, DVec3, Rectangle),
) -> Option<(DVec3, f32)> {
    // The gate measures the cursor to the curve itself, not to a chord of it.
    let nearest = plane_nearest(plane, curve, cursor_world)?;
    let d2 = dist2(
        world_to_screen(nearest, view_rot, eye, bounds),
        cursor_screen,
    );
    let world = match from {
        None => nearest,
        Some(from) => {
            let query = plane.project(from.to_array())?;
            kernel::geom2d::tangent_from(curve, query)
                .into_iter()
                .map(|point| DVec3::from_array(plane.point_at(point.point)))
                .min_by(|a, b| {
                    let sa = world_to_screen(*a, view_rot, eye, bounds);
                    let sb = world_to_screen(*b, view_rot, eye, bounds);
                    dist2(sa, cursor_screen).total_cmp(&dist2(sb, cursor_screen))
                })?
        }
    };
    Some((world, d2))
}

/// The line two non-parallel planes share, as a point on it and a unit direction.
fn shared_line(a: &WirePlane, b: &WirePlane) -> Option<(DVec3, DVec3)> {
    let direction = a.normal.cross(b.normal);
    let denominator = direction.length_squared();
    if denominator <= 1e-24 {
        return None;
    }
    let (da, db) = (a.normal.dot(a.origin), b.normal.dot(b.origin));
    let c = a.normal.dot(b.normal);
    let alpha = (da - c * db) / denominator;
    let beta = (db - c * da) / denominator;
    Some((
        a.normal * alpha + b.normal * beta,
        direction / denominator.sqrt(),
    ))
}

/// Where a source's curves cross a line that lies in its plane, in world space.
fn crossings_on_line(source: &SourceCurves, point: DVec3, direction: DVec3) -> Vec<DVec3> {
    let frame = &source.frame;
    let line = Curve::XLine(kernel::geom2d::XLine {
        base: frame.to_2d(point),
        direction: frame.dir_to_2d(direction),
    });
    let tolerance = kernel::geom2d::Tolerance::new(SOURCE_TOL);
    source
        .curves
        .iter()
        .flat_map(|curve| kernel::geom2d::intersect(curve, &line, tolerance))
        .map(|crossing| frame.to_3d(crossing.point))
        .collect()
}

/// Where two source wires whose planes differ meet. The planes share a line, and
/// each wire's curves are crossed with it. A point counts only where both wires
/// reach it there.
fn source_pair_across_planes(a: &SourceCurves, b: &SourceCurves) -> Vec<DVec3> {
    let Some((point, direction)) = shared_line(&a.frame, &b.frame) else {
        return Vec::new();
    };
    let on_a = crossings_on_line(a, point, direction);
    let on_b = crossings_on_line(b, point, direction);
    let mut hits: Vec<DVec3> = Vec::new();
    for candidate in on_a {
        let reached = on_b
            .iter()
            .any(|other| other.distance(candidate) <= SOURCE_TOL);
        if reached && !hits.iter().any(|hit| hit.distance(candidate) <= SOURCE_TOL) {
            hits.push(candidate);
        }
    }
    hits
}

/// Where a straight segment `a -> b` meets a source wire, in world space.
fn source_segment_hits(source: &SourceCurves, a: DVec3, b: DVec3) -> Vec<DVec3> {
    let frame = &source.frame;
    let tolerance = kernel::geom2d::Tolerance::new(SOURCE_TOL);
    let (height_a, height_b) = (
        (a - frame.origin).dot(frame.normal),
        (b - frame.origin).dot(frame.normal),
    );
    if height_a.abs() <= SOURCE_TOL && height_b.abs() <= SOURCE_TOL {
        let segment = Curve::Line(kernel::geom2d::Line {
            start: frame.to_2d(a),
            end: frame.to_2d(b),
        });
        return source
            .curves
            .iter()
            .flat_map(|curve| kernel::geom2d::intersect(curve, &segment, tolerance))
            .map(|crossing| frame.to_3d(crossing.point))
            .collect();
    }
    // Off the plane the segment meets it at most once; that point must lie on a curve.
    let t = height_a / (height_a - height_b);
    if !t.is_finite() || !(0.0..=1.0).contains(&t) {
        return Vec::new();
    }
    let x = a + (b - a) * t;
    if lies_on_source(source, x) {
        vec![x]
    } else {
        Vec::new()
    }
}

/// Whether a point of the source's plane lies on one of its curves.
fn lies_on_source(source: &SourceCurves, x: DVec3) -> bool {
    matches!(
        kernel::geom2d::nearest_of(&source.curves, source.frame.to_2d(x)),
        Some((_, closest)) if source.frame.to_3d(closest.point).distance(x) <= SOURCE_TOL
    )
}

/// Where a forward ray `origin -> through` meets a source wire, in world space,
/// taken from its exact curves. A ray lying in the wire's plane is crossed with
/// those curves. A ray that pierces the plane meets it at one point, which counts
/// only where that point lies on a curve.
fn source_ray_hits(source: &SourceCurves, origin: DVec3, through: DVec3) -> Vec<DVec3> {
    let frame = &source.frame;
    let dir = through - origin;
    let length = dir.length();
    if !(length > 0.0) || !length.is_finite() {
        return Vec::new();
    }
    let height_origin = (origin - frame.origin).dot(frame.normal);
    let height_dir = dir.dot(frame.normal) / length;
    if height_origin.abs() <= SOURCE_TOL && height_dir.abs() <= SOURCE_TOL {
        let unit = dir / length;
        return crossings_on_line(source, origin, unit)
            .into_iter()
            .filter(|point| (*point - origin).dot(unit) > 0.0)
            .collect();
    }
    if height_dir == 0.0 {
        return Vec::new();
    }
    let t = -height_origin / (height_dir * length);
    if !t.is_finite() || t <= 0.0 {
        return Vec::new();
    }
    let point = origin + dir * t;
    if lies_on_source(source, point) {
        vec![point]
    } else {
        Vec::new()
    }
}

/// The display chords of `wire` that can cross inside the snap aperture. In a plan
/// view that is the chords within the aperture's radius of the cursor, measured in
/// the drawing; in a tilted view the aperture is not a drawing-plane disc, so every
/// chord is kept.
fn chords_near_cursor<'w>(
    wire: &CandidateWire<'w>,
    cursor: DVec3,
    flat_ortho: bool,
    radius: f32,
) -> impl Iterator<Item = (DVec3, DVec3)> + 'w {
    chord_segments(wire).filter(move |&(a, b)| {
        if !flat_ortho {
            return true;
        }
        let nearest = nearest_on_segment(cursor, a, b);
        (nearest.x - cursor.x).hypot(nearest.y - cursor.y) <= radius as f64
    })
}

/// Whether two curves of one wire are consecutive, sharing an end.
fn curves_adjacent(a: &Curve, b: &Curve) -> bool {
    let near = |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]).hypot(p[1] - q[1]) <= 1e-9;
    let (a0, a1, b0, b1) = (
        a.point_at(0.0),
        a.point_at(1.0),
        b.point_at(0.0),
        b.point_at(1.0),
    );
    near(a0, b0) || near(a0, b1) || near(a1, b0) || near(a1, b1)
}

/// Whether two bounding boxes can overlap. A box that is not known cannot be ruled out.
fn boxes_overlap(a: Option<Box2>, b: Option<Box2>) -> bool {
    match (a, b) {
        (Some((alo, ahi)), Some((blo, bhi))) => (0..2)
            .all(|axis| alo[axis] <= bhi[axis] + SOURCE_TOL && blo[axis] <= ahi[axis] + SOURCE_TOL),
        _ => true,
    }
}

/// Where a source wire crosses itself, between curves that are not neighbours.
fn source_self_hits(source: &SourceCurves) -> Vec<DVec3> {
    let tolerance = kernel::geom2d::Tolerance::new(SOURCE_TOL);
    let curves = &source.curves;
    let boxes: Vec<Option<Box2>> = curves
        .iter()
        .map(|curve| kernel::geom2d::analytic_curve_bounds(std::slice::from_ref(curve)))
        .collect();
    let mut hits: Vec<DVec3> = Vec::new();
    for i in 0..curves.len() {
        for j in (i + 1)..curves.len() {
            if !boxes_overlap(boxes[i], boxes[j]) || curves_adjacent(&curves[i], &curves[j]) {
                continue;
            }
            for crossing in kernel::geom2d::intersect(&curves[i], &curves[j], tolerance) {
                let point = source.frame.to_3d(crossing.point);
                if !hits.iter().any(|hit| hit.distance(point) <= SOURCE_TOL) {
                    hits.push(point);
                }
            }
        }
    }
    hits
}

/// A source wire's curves on screen under `map`.
fn screen_curves(source: &SourceCurves, map: &ScreenMap) -> Vec<Curve> {
    source
        .curves
        .iter()
        .filter_map(|curve| map.project(curve))
        .collect()
}

/// A chord-only wire's display chords that pass within the snap aperture of the
/// cursor, on screen, under an orthographic view. A chord further away cannot
/// cross anything inside the aperture.
fn screen_chords(
    wire: &CandidateWire,
    view: &Mat4,
    eye: DVec3,
    bounds: Rectangle,
    cursor_screen: Point,
    radius2: f32,
) -> Vec<Curve> {
    chord_segments(wire)
        .map(|(a, b)| {
            (
                project_view(view, eye, bounds, a),
                project_view(view, eye, bounds, b),
            )
        })
        .filter(|(a, b)| {
            let to_point = |p: [f64; 2]| Point::new(p[0] as f32, p[1] as f32);
            dist2_to_segment(cursor_screen, to_point(*a), to_point(*b)) <= radius2
        })
        .map(|(a, b)| Curve::Line(kernel::geom2d::Line { start: a, end: b }))
        .collect()
}

/// One screen segment of an apparent-intersection side, and how a point on it maps
/// back to the world: along a source curve's parameter, or along a display chord.
struct ApparentSegment {
    a: [f64; 2],
    b: [f64; 2],
    back: ApparentBack,
}

enum ApparentBack {
    /// Piece `piece` of the source, between parameters `t0` and `t1`.
    Source { piece: usize, t0: f64, t1: f64 },
    /// A display chord: it has no source to report a point on.
    Chord,
}

/// Whether the box of segment `a0`..`a1` meets the box of `b0`..`b1`.
fn screen_boxes_meet(a0: [f64; 2], a1: [f64; 2], b0: [f64; 2], b1: [f64; 2]) -> bool {
    a0[0].min(a1[0]) <= b0[0].max(b1[0])
        && b0[0].min(b1[0]) <= a0[0].max(a1[0])
        && a0[1].min(a1[1]) <= b0[1].max(b1[1])
        && b0[1].min(b1[1]) <= a0[1].max(a1[1])
}

/// The screen segments of one apparent-intersection side that meet `window`
/// (pixels, `[min_x, min_y, max_x, max_y]`). A sourced side is sampled on screen
/// within the sag bound, keeping each sample's source parameter; a wire without a
/// source keeps its display chords. `None` when a sourced curve cannot be sampled,
/// so the pair is left to the chord sweep.
fn apparent_segments(
    source: Option<&SourceCurves>,
    wire: &CandidateWire,
    view: &Mat4,
    eye: DVec3,
    bounds: Rectangle,
    window: [f64; 4],
) -> Option<Vec<ApparentSegment>> {
    let in_window = |a: [f64; 2], b: [f64; 2]| {
        screen_boxes_meet(a, b, [window[0], window[1]], [window[2], window[3]])
    };
    let mut out = Vec::new();
    match source {
        Some(source) => {
            for (piece, curve) in source.curves.iter().enumerate() {
                let sampled = sample_projected(&|t| {
                    let world = source.frame.to_3d(curve.point_at(t));
                    project_in_front(view, eye, bounds, world)
                })?;
                for k in 0..sampled.screen.len().saturating_sub(1) {
                    let (a, b) = (sampled.screen[k], sampled.screen[k + 1]);
                    if in_window(a, b) {
                        out.push(ApparentSegment {
                            a,
                            b,
                            back: ApparentBack::Source {
                                piece,
                                t0: sampled.params[k],
                                t1: sampled.params[k + 1],
                            },
                        });
                    }
                }
            }
        }
        None => {
            for (a, b) in chord_segments(wire) {
                let (Some(sa), Some(sb)) = (
                    project_in_front(view, eye, bounds, a),
                    project_in_front(view, eye, bounds, b),
                ) else {
                    continue;
                };
                if in_window(sa, sb) {
                    out.push(ApparentSegment {
                        a: sa,
                        b: sb,
                        back: ApparentBack::Chord,
                    });
                }
            }
        }
    }
    Some(out)
}

/// The world point at fraction `s` along a sampled segment, on its source.
fn apparent_back_point(
    source: Option<&SourceCurves>,
    back: &ApparentBack,
    s: f64,
) -> Option<DVec3> {
    match *back {
        ApparentBack::Source { piece, t0, t1 } => {
            let source = source?;
            let curve = source.curves.get(piece)?;
            Some(source.frame.to_3d(curve.point_at(t0 + s * (t1 - t0))))
        }
        ApparentBack::Chord => None,
    }
}

/// Apparent crossings of two sides in a view where a sourced side has no
/// orthographic map (a perspective view), crossing their sampled segments on
/// screen. Each crossing is reported on the first side's source if it has one,
/// else the second's, at the source parameter of its segment, so it lies on the
/// source curve and projects onto the crossing within the sag bound (SN1-011).
fn sampled_apparent_hits(
    source_a: Option<&SourceCurves>,
    side_a: &[ApparentSegment],
    source_b: Option<&SourceCurves>,
    side_b: &[ApparentSegment],
) -> Vec<DVec3> {
    let mut hits = Vec::new();
    for seg_a in side_a {
        for seg_b in side_b {
            if !screen_boxes_meet(seg_a.a, seg_a.b, seg_b.a, seg_b.b) {
                continue;
            }
            let (Some(ta), Some(tb)) = (
                seg_intersect_2d(seg_a.a, seg_a.b, seg_b.a, seg_b.b),
                seg_intersect_2d(seg_b.a, seg_b.b, seg_a.a, seg_a.b),
            ) else {
                continue;
            };
            let hit = match (&seg_a.back, &seg_b.back) {
                (ApparentBack::Source { .. }, _) => apparent_back_point(source_a, &seg_a.back, ta),
                (_, ApparentBack::Source { .. }) => apparent_back_point(source_b, &seg_b.back, tb),
                _ => None,
            };
            hits.extend(hit);
        }
    }
    hits
}

/// Apparent crossings of a source wire's projected curves with other projected
/// curves, reported as world points on the source wire.
fn apparent_on_source(
    source: &SourceCurves,
    map: &ScreenMap,
    own: &[Curve],
    other: &[Curve],
) -> Vec<DVec3> {
    let tolerance = kernel::geom2d::Tolerance::new(SOURCE_TOL);
    let mut hits = Vec::new();
    for a in own {
        for b in other {
            for crossing in kernel::geom2d::intersect(a, b, tolerance) {
                hits.push(source.frame.to_3d(map.unproject(crossing.point)));
            }
        }
    }
    hits
}
/// Perpendicular feet from `from` onto a wire's exact curves, or `None` when
/// the wire has no curved geometry and its segments are already exact.
fn exact_perpendicular_feet(wire: &CandidateWire, from: DVec3) -> Option<Vec<DVec3>> {
    let frame = wire_plane(wire)?;
    let curves = curves_in_frame(wire, &frame, 1e-7)?;
    let from = frame.to_2d(from);
    Some(
        curves
            .iter()
            .flat_map(|curve| kernel::geom2d::perpendicular_from(curve, from))
            .map(|foot| frame.to_3d(foot.point))
            .collect(),
    )
}

pub(crate) fn exact_curve_intersections(
    wire_a: &CandidateWire,
    wire_b: &CandidateWire,
) -> Option<Vec<DVec3>> {
    let frame = wire_plane(wire_a).or_else(|| wire_plane(wire_b))?;

    const PLANE_TOL: f64 = 1e-7;
    let curves_a = curves_in_frame(wire_a, &frame, PLANE_TOL)?;
    let curves_b = curves_in_frame(wire_b, &frame, PLANE_TOL)?;

    // Two lines have nothing this path can improve on (the segment sweep is
    // already exact for a straight pair); avoid the extra work.
    let a_all_lines = curves_a.iter().all(|c| matches!(c, Curve::Line(_)));
    let b_all_lines = curves_b.iter().all(|c| matches!(c, Curve::Line(_)));
    if a_all_lines && b_all_lines {
        return None;
    }

    let tolerance = kernel::geom2d::Tolerance::new(1e-9_f64.max(PLANE_TOL));
    let mut points: Vec<DVec3> = Vec::new();
    for ca in &curves_a {
        for cb in &curves_b {
            let crossings = kernel::geom2d::intersect(ca, cb, tolerance);
            for c in crossings {
                let pt = frame.to_3d(c.point);
                if !points.iter().any(|existing| existing.distance_squared(pt) <= 1e-12) {
                    points.push(pt);
                }
            }
        }
    }
    Some(points)
}

/// Two segments of the same polyline that merely meet at a shared endpoint
/// are neighbours, not a self-intersection.
///
/// Non-adjacent segments are allowed to intersect even when they belong to
/// the same WireModel.
fn segments_share_endpoint(
    a0: DVec3,
    a1: DVec3,
    b0: DVec3,
    b1: DVec3,
) -> bool {
    const EPS2: f64 = 1.0e-18;

    a0.distance_squared(b0) <= EPS2
        || a0.distance_squared(b1) <= EPS2
        || a1.distance_squared(b0) <= EPS2
        || a1.distance_squared(b1) <= EPS2
}
/// Where two straight segments cross in space, exactly. Two segments cross only
/// if they lie in one plane and are not parallel; the crossing is then the
/// kernel's answer in that plane. Skew segments never meet, so a vertical segment
/// that pierces a horizontal one is found, and two that only overlap in plan at
/// different heights are not a real Intersection. That case is left to Apparent
/// Intersection, the view-space crossing. (#335)
fn seg_intersect_3d(a0: DVec3, a1: DVec3, b0: DVec3, b1: DVec3) -> Option<DVec3> {
    let (da, db) = (a1 - a0, b1 - b0);
    let (length_a, length_b) = (da.length(), db.length());
    let normal = da.cross(db);
    if !(length_a > 0.0 && length_b > 0.0) || normal.length() <= 1e-12 * length_a * length_b {
        return None;
    }
    let normal = normal / normal.length();
    if (b0 - a0).dot(normal).abs() > SOURCE_TOL {
        return None;
    }
    let axis_x = da / length_a;
    let frame = WirePlane {
        origin: a0,
        axis_x,
        axis_y: normal.cross(axis_x),
        normal,
    };
    let segment_a = Curve::Line(kernel::geom2d::Line {
        start: frame.to_2d(a0),
        end: frame.to_2d(a1),
    });
    let segment_b = Curve::Line(kernel::geom2d::Line {
        start: frame.to_2d(b0),
        end: frame.to_2d(b1),
    });
    let tolerance = kernel::geom2d::Tolerance::new(SOURCE_TOL);
    kernel::geom2d::intersect(&segment_a, &segment_b, tolerance)
        .first()
        .map(|crossing| frame.to_3d(crossing.point))
}
/// Intersection of two infinite lines in the XY plane, each given by an origin
/// and a direction. Returns `None` when the lines are parallel.
fn line_intersect_xy(o1: DVec3, d1: DVec3, o2: DVec3, d2: DVec3) -> Option<DVec3> {
    let cross = d1.x * d2.y - d1.y * d2.x;
    // Parallel is judged against the lengths of the two directions, which are
    // not normalised, so a short direction is not taken for a parallel one.
    let scale = d1.x.hypot(d1.y) * d2.x.hypot(d2.y);
    if !(cross.abs() > 1e-12 * scale) {
        return None;
    }
    let ex = o2.x - o1.x;
    let ey = o2.y - o1.y;
    let t = (ex * d2.y - ey * d2.x) / cross;
    Some(DVec3::new(o1.x + d1.x * t, o1.y + d1.y * t, o1.z))
}

/// Screen-space 2D segment intersection, in f64. Returns the parameter `t` along
/// `a0 -> a1` if the segments cross, and `None` when they are parallel or miss.
fn seg_intersect_2d(a0: [f64; 2], a1: [f64; 2], b0: [f64; 2], b1: [f64; 2]) -> Option<f64> {
    let d1 = [a1[0] - a0[0], a1[1] - a0[1]];
    let d2 = [b1[0] - b0[0], b1[1] - b0[1]];
    let cross = d1[0] * d2[1] - d1[1] * d2[0];
    let scale = d1[0].hypot(d1[1]) * d2[0].hypot(d2[1]);
    if !(cross.abs() > 1e-12 * scale) {
        return None;
    }
    let e = [b0[0] - a0[0], b0[1] - a0[1]];
    let t = (e[0] * d2[1] - e[1] * d2[0]) / cross;
    let s = (e[0] * d1[1] - e[1] * d1[0]) / cross;
    if !(0.0..=1.0).contains(&t) || !(0.0..=1.0).contains(&s) {
        return None;
    }
    Some(t)
}

#[cfg(test)]
/// Returns the two external tangent points on an XY circle.
fn circle_tangent_points(p: Vec3, center: Vec3, radius: f32) -> Option<(Vec3, Vec3)> {
    let curve = kernel::geom2d::Curve::Circle(kernel::geom2d::Circle {
        centre: [center.x as f64, center.y as f64],
        radius: radius as f64,
    });
    let points = kernel::geom2d::tangent_from(&curve, [p.x as f64, p.y as f64]);
    let [first, second] = points.as_slice() else {
        return None;
    };
    Some((
        Vec3::new(first.point[0] as f32, first.point[1] as f32, center.z),
        Vec3::new(second.point[0] as f32, second.point[1] as f32, center.z),
    ))
}

/// Snap to the extension of a ray beyond `origin` in `dir` direction.
/// Returns `None` if the cursor is not near the extension line.
fn extension_snap(
    cursor_world: glam::DVec3,
    origin: glam::DVec3,
    dir: glam::DVec3,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    radius_px: f32,
) -> Option<glam::DVec3> {
    let len2 = dir.x * dir.x + dir.y * dir.y;
    if len2 < 1e-12 {
        return None;
    }
    let t = ((cursor_world.x - origin.x) * dir.x + (cursor_world.y - origin.y) * dir.y) / len2;
    // Only beyond the endpoint, and by a pixel on screen (SN1-012).
    if t <= 0.0 {
        return None;
    }
    let world_pt = glam::DVec3::new(origin.x + t * dir.x, origin.y + t * dir.y, origin.z);
    if !one_px_beyond(origin, world_pt, view_rot, eye, bounds) {
        return None;
    }
    let screen_pt = world_to_screen(world_pt, view_rot, eye, bounds);
    let cursor_screen = world_to_screen(cursor_world, view_rot, eye, bounds);
    if dist2(screen_pt, cursor_screen) > radius_px * radius_px {
        return None;
    }
    Some(world_pt)
}

/// Find acquired endpoint(s) whose outward ray contains `snapped`, returning
/// their screen positions for Extension guides. The captured ray set persists
/// after its source geometry leaves the cursor-local spatial query.
fn extension_bases_screen(
    snapped: glam::DVec3,
    tracking_points: &[glam::DVec3],
    tracking_dirs: &[Vec<glam::DVec3>],
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> (
    Option<Point>,
    Option<Point>,
    Option<(glam::DVec3, glam::DVec3)>,
) {
    let snapped_screen = world_to_screen(snapped, view_rot, eye, bounds);
    // Collect qualifying endpoints, off-ray distance measured in screen space so
    // the tolerance stays scale-independent at UTM coordinates (a world² test
    // would reject the crossing base once coordinates reach ~1e7).
    let mut found: Vec<(f32, glam::DVec3, glam::DVec3, Point)> = Vec::new();
    for (&origin, dirs) in tracking_points.iter().zip(tracking_dirs) {
        for &dir in dirs {
            let len2 = dir.x * dir.x + dir.y * dir.y;
            if len2 < 1e-12 {
                continue;
            }
            let t = ((snapped.x - origin.x) * dir.x + (snapped.y - origin.y) * dir.y) / len2;
            if t <= 0.0 {
                continue;
            }
            let on = glam::DVec3::new(origin.x + t * dir.x, origin.y + t * dir.y, origin.z);
            if !one_px_beyond(origin, on, view_rot, eye, bounds) {
                continue;
            }
            let off = dist2(world_to_screen(on, view_rot, eye, bounds), snapped_screen);
            if off <= 4.0 {
                let base = world_to_screen(origin, view_rot, eye, bounds);
                found.push((off, origin, dir, base));
            }
        }
    }
    // Nearest-fit first, then keep up to two with distinct origins (collinear
    // segments sharing an endpoint must not draw the same guide twice).
    found.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut bases: [Option<Point>; 2] = [None, None];
    let mut origins: Vec<glam::DVec3> = Vec::new();
    let mut directions: Vec<glam::DVec3> = Vec::new();
    for (_, origin, dir, base) in found {
        if origins
            .iter()
            .any(|o| (*o - origin).length_squared() < 1e-12)
        {
            continue;
        }
        origins.push(origin);
        directions.push(dir);
        if bases[0].is_none() {
            bases[0] = Some(base);
        } else {
            bases[1] = Some(base);
            break;
        }
    }
    // `origins` is sorted nearest-fit first, so its head is the endpoint the
    // primary guide is drawn from — the one a typed distance measures along.
    (
        bases[0],
        bases[1],
        origins.first().copied().zip(directions.first().copied()),
    )
}

// ── Projection helpers ────────────────────────────────────────────────────

/// Project a world point to screen relative-to-eye: subtract the f64 eye first
/// so the result is precise at UTM-scale absolute coordinates (a full
/// view-projection with a ~1e7 translation cancels catastrophically in f32).
/// `view_rot` is the rotation-only view-projection (Camera::view_proj_rte).
fn world_to_screen(
    world: glam::DVec3,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Point {
    // A point at or behind the eye is not drawn: it has no screen position (PK1-002).
    let rel = (world - eye).as_vec3();
    let Some(ndc) = ndc_in_front(view_rot * rel.extend(1.0)) else {
        return Point::new(f32::NAN, f32::NAN);
    };
    Point::new(
        (ndc.x + 1.0) * 0.5 * bounds.width,
        (1.0 - ndc.y) * 0.5 * bounds.height,
    )
}

/// Whether `point` lies at least a pixel from `origin` on screen. An extension or
/// crossing closer than that is the origin itself, not a point beyond it (SN1-012).
fn one_px_beyond(
    origin: glam::DVec3,
    point: glam::DVec3,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> bool {
    dist2(
        world_to_screen(point, view_rot, eye, bounds),
        world_to_screen(origin, view_rot, eye, bounds),
    ) >= 1.0
}

#[inline]
fn dist2(a: Point, b: Point) -> f32 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    dx * dx + dy * dy
}

/// Closest point on the 2D triangle (a, b, c) to `p`: the point, its squared
/// distance, and its barycentric weights for (a, b, c) so callers can lift
/// the result back to 3D. Used to land Nearest-to-face on a projected mesh
/// triangle.
pub(crate) fn closest_point_on_tri_2d(
    p: [f32; 2],
    a: [f32; 2],
    b: [f32; 2],
    c: [f32; 2],
) -> ([f32; 2], f32, [f32; 3]) {
    let close = |q: [f32; 2], w: [f32; 3]| {
        let dx = p[0] - q[0];
        let dy = p[1] - q[1];
        (q, dx * dx + dy * dy, w)
    };
    // Barycentric region tests (Real-Time Collision Detection §5.1.5).
    let ab = [b[0] - a[0], b[1] - a[1]];
    let ac = [c[0] - a[0], c[1] - a[1]];
    let ap = [p[0] - a[0], p[1] - a[1]];
    let d1 = ab[0] * ap[0] + ab[1] * ap[1];
    let d2 = ac[0] * ap[0] + ac[1] * ap[1];
    if d1 <= 0.0 && d2 <= 0.0 {
        return close(a, [1.0, 0.0, 0.0]);
    }
    let bp = [p[0] - b[0], p[1] - b[1]];
    let d3 = ab[0] * bp[0] + ab[1] * bp[1];
    let d4 = ac[0] * bp[0] + ac[1] * bp[1];
    if d3 >= 0.0 && d4 <= d3 {
        return close(b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return close([a[0] + v * ab[0], a[1] + v * ab[1]], [1.0 - v, v, 0.0]);
    }
    let cp = [p[0] - c[0], p[1] - c[1]];
    let d5 = ab[0] * cp[0] + ab[1] * cp[1];
    let d6 = ac[0] * cp[0] + ac[1] * cp[1];
    if d6 >= 0.0 && d5 <= d6 {
        return close(c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return close([a[0] + w * ac[0], a[1] + w * ac[1]], [1.0 - w, 0.0, w]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return close(
            [b[0] + w * (c[0] - b[0]), b[1] + w * (c[1] - b[1])],
            [0.0, 1.0 - w, w],
        );
    }
    // Inside: barycentric interpolation.
    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    close(
        [a[0] + ab[0] * v + ac[0] * w, a[1] + ab[1] * v + ac[1] * w],
        [1.0 - v - w, v, w],
    )
}

/// Foot of the perpendicular from `base` onto the triangle (a, b, c):
/// `None` for degenerate triangles, a base already in the face plane
/// (perpendicular undefined), or a foot landing outside the triangle.
pub(crate) fn foot_on_triangle(
    base: glam::DVec3,
    a: glam::DVec3,
    b: glam::DVec3,
    c: glam::DVec3,
) -> Option<glam::DVec3> {
    let ab = b - a;
    let ac = c - a;
    let n = ab.cross(ac);
    let n2 = n.length_squared();
    if !(n2 > 1e-24) {
        return None;
    }
    let dist = (base - a).dot(n) / n2.sqrt();
    if dist.abs() <= 1e-9 {
        return None;
    }
    let foot = base - n * ((base - a).dot(n) / n2);
    // Inside test via barycentric areas (tolerant sliver at the rim).
    let v0 = c - a;
    let v1 = b - a;
    let v2 = foot - a;
    let d00 = v0.dot(v0);
    let d01 = v0.dot(v1);
    let d11 = v1.dot(v1);
    let d20 = v2.dot(v0);
    let d21 = v2.dot(v1);
    let denom = d00 * d11 - d01 * d01;
    if denom.abs() <= 1e-24 {
        return None;
    }
    let v = (d11 * d20 - d01 * d21) / denom;
    let w = (d00 * d21 - d01 * d20) / denom;
    if v >= -1e-9 && w >= -1e-9 && v + w <= 1.0 + 1e-9 {
        Some(foot)
    } else {
        None
    }
}

/// The straight pieces of a wire as exact world segments: a line's, or a
/// polyline's straight segments. A curved piece (an arc, a bulge, a circle,
/// an ellipse, a spline) is not a parallel reference and yields nothing, and
/// its display chords are never offered as one. A wire with no analytic source
/// keeps its chords, which are its only geometry.
fn parallel_pieces(wire: &CandidateWire) -> Vec<(DVec3, DVec3)> {
    if wire.tangent_count() == 0 {
        if wire
            .snap_points()
            .any(|(_, h)| matches!(h, SnapHint::Center))
        {
            return Vec::new();
        }
        return chord_segments(wire).collect();
    }
    let mut cursor = 0usize;
    wire.tangent_geoms()
        .filter_map(|tg| match &tg {
            TangentGeom::Line { p1, p2 } => {
                Some(tangent_line_endpoints(wire, *p1, *p2, &mut cursor))
            }
            _ => None,
        })
        .collect()
}

/// The nearest straight piece under the cursor as (unit direction, world point on
/// it), within `aperture_px` in screen space, or None. Used to acquire the
/// Parallel-snap reference. (#277)
fn nearest_segment<W: WireSource + ?Sized>(
    cursor_world: DVec3,
    wires: &W,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    aperture_px: f32,
) -> Option<(DVec3, DVec3)> {
    #[cfg(test)]
    SNAP_CANDIDATE_PASSES.with(|count| count.set(count.get() + 1));
    let pieces = candidate_wires(wires).flat_map(|wire| parallel_pieces(&wire));
    nearest_segment_from_pieces(cursor_world, pieces, view_rot, eye, bounds, aperture_px)
}

fn nearest_segment_from_pieces(
    cursor_world: DVec3,
    pieces: impl IntoIterator<Item = (DVec3, DVec3)>,
    view_rot: Mat4,
    eye: DVec3,
    bounds: Rectangle,
    aperture_px: f32,
) -> Option<(DVec3, DVec3)> {
    let cs = world_to_screen(cursor_world, view_rot, eye, bounds);
    let mut best_d2 = aperture_px * aperture_px;
    let mut best: Option<(DVec3, DVec3)> = None;
    let mut offer = |a: DVec3, b: DVec3| {
        let sa = world_to_screen(a, view_rot, eye, bounds);
        let sb = world_to_screen(b, view_rot, eye, bounds);
        let d2 = dist2_to_segment(cs, sa, sb);
        if d2 < best_d2 {
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let l = (dx * dx + dy * dy).sqrt();
            if l > 1e-9 {
                best_d2 = d2;
                let dir = DVec3::new(dx / l, dy / l, 0.0);
                best = Some((dir, nearest_on_segment(cursor_world, a, b)));
            }
        }
    };
    for (a, b) in pieces {
        offer(a, b);
    }
    best
}

/// Perpendicular screen-space distance (px) from world point `q` to the infinite
/// line through `line_pt` along `line_dir`. Used to tell whether a hovered line
/// is the acquired parallel reference (same line) regardless of zoom. (#277)
fn screen_perp_dist(
    q: DVec3,
    line_pt: DVec3,
    line_dir: DVec3,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> f32 {
    let sq = world_to_screen(q, view_rot, eye, bounds);
    let s0 = world_to_screen(line_pt, view_rot, eye, bounds);
    let s1 = world_to_screen(line_pt + line_dir, view_rot, eye, bounds);
    let ex = s1.x - s0.x;
    let ey = s1.y - s0.y;
    let l = (ex * ex + ey * ey).sqrt();
    if l < 1e-6 {
        return dist2(sq, s0).sqrt();
    }
    (ex * (sq.y - s0.y) - ey * (sq.x - s0.x)).abs() / l
}

/// Squared distance from point p to line segment [a, b] in screen space.
fn dist2_to_segment(p: Point, a: Point, b: Point) -> f32 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len2 = dx * dx + dy * dy;
    if len2 < 1e-6 {
        let ex = p.x - a.x;
        let ey = p.y - a.y;
        return ex * ex + ey * ey;
    }
    let t = ((p.x - a.x) * dx + (p.y - a.y) * dy) / len2;
    let t = t.clamp(0.0, 1.0);
    let nx = a.x + t * dx - p.x;
    let ny = a.y + t * dy - p.y;
    nx * nx + ny * ny
}

#[cfg(test)]
mod ext_tests {
    use super::*;

    /// `exact_curve_intersections` over owned test wires, read as their flat views.
    fn exact_curve_intersections(a: &WireModel, b: &WireModel) -> Option<Vec<DVec3>> {
        super::exact_curve_intersections(&CandidateWire::flat(0, a), &CandidateWire::flat(1, b))
    }

    /// DU1-003: two tracking rays whose directions are 3e-8 long still cross at
    /// (5, 5). The old absolute parallel gate (1e-15 on the raw cross product)
    /// dropped this crossing.
    #[test]
    fn du1_003_short_tracking_directions_still_cross() {
        let x = line_intersect_xy(
            DVec3::new(5.0, 0.0, 0.0),
            DVec3::new(0.0, 3.0e-8, 0.0),
            DVec3::new(0.0, 5.0, 0.0),
            DVec3::new(3.0e-8, 0.0, 0.0),
        )
        .expect("the rays cross at (5, 5)");
        assert!((x.x - 5.0).abs() < 1e-9 && (x.y - 5.0).abs() < 1e-9, "{x:?}");
        // Truly parallel rays still do not cross.
        assert!(line_intersect_xy(
            DVec3::ZERO,
            DVec3::new(3.0e-8, 0.0, 0.0),
            DVec3::new(0.0, 1.0, 0.0),
            DVec3::new(6.0e-8, 0.0, 0.0),
        )
        .is_none());
    }

    #[test]
    fn closest_point_on_triangle_2d_handles_inside_edge_and_vertex() {
        let (a, b, c) = ([0.0f32, 0.0], [10.0, 0.0], [0.0, 10.0]);
        // Interior → itself, with barycentric weights for (a, b, c).
        let (q, d2, w) = closest_point_on_tri_2d([2.0, 2.0], a, b, c);
        assert!((q[0] - 2.0).abs() < 1e-6 && (q[1] - 2.0).abs() < 1e-6);
        assert!(d2 < 1e-12);
        assert!((w[0] - 0.6).abs() < 1e-6 && (w[1] - 0.2).abs() < 1e-6 && (w[2] - 0.2).abs() < 1e-6);
        // Outside near an edge → foot on the edge.
        let (q, d2, w) = closest_point_on_tri_2d([5.0, -3.0], a, b, c);
        assert!((q[0] - 5.0).abs() < 1e-6 && q[1].abs() < 1e-6);
        assert!((d2 - 9.0).abs() < 1e-6);
        assert!(w[2].abs() < 1e-6, "edge AB carries no C weight: {w:?}");
        // Outside near a vertex → the vertex.
        let (q, d2, _) = closest_point_on_tri_2d([-4.0, -3.0], a, b, c);
        assert!(q[0].abs() < 1e-6 && q[1].abs() < 1e-6);
        assert!((d2 - 25.0).abs() < 1e-6);
    }

    #[test]
    fn foot_on_triangle_needs_off_plane_base_and_inside_landing() {
        let (a, b, c) = (
            DVec3::new(0.0, 0.0, 5.0),
            DVec3::new(10.0, 0.0, 5.0),
            DVec3::new(0.0, 10.0, 5.0),
        );
        // Base below the face interior → foot straight above it.
        let foot = foot_on_triangle(DVec3::new(2.0, 3.0, 0.0), a, b, c)
            .expect("interior foot");
        assert!((foot - DVec3::new(2.0, 3.0, 5.0)).length() < 1e-9);
        // Base outside the triangle's span → the foot misses it.
        assert!(foot_on_triangle(DVec3::new(9.0, 9.0, 0.0), a, b, c).is_none());
        // Base already in the face plane → perpendicular undefined.
        assert!(foot_on_triangle(DVec3::new(2.0, 3.0, 5.0), a, b, c).is_none());
    }

    #[test]
    fn snap3d_master_and_set_gate_independently_of_2d() {
        let mut s = Snapper::default();
        // Defaults: master on; every 3D mode configured except
        // Nearest-to-face, which would mask the discrete snaps.
        assert!(s.is_on_3d(SnapType::Vertex));
        assert!(s.is_on_3d(SnapType::EdgeMidpoint));
        assert!(!s.is_on_3d(SnapType::NearestFace));
        // The 2D master has no say over 3D modes.
        s.snap_enabled = false;
        assert!(s.is_on_3d(SnapType::Vertex));
        // Per-mode toggle.
        s.toggle_3d(SnapType::Vertex);
        assert!(!s.is_on_3d(SnapType::Vertex));
        assert!(s.is_on_3d(SnapType::EdgeMidpoint));
        // Master toggle gates the whole 3D system, keeping the set.
        s.toggle_snap3d();
        assert!(!s.is_on_3d(SnapType::EdgeMidpoint));
        assert!(s.enabled3d.contains(&SnapType::EdgeMidpoint));
        s.toggle_snap3d();
        assert!(s.is_on_3d(SnapType::EdgeMidpoint));
        // 3D modes never leak into the 2D set.
        assert!(!s.is_on(SnapType::Vertex));
        assert!(!s.is_on(SnapType::EdgeMidpoint));
    }

    #[test]
    fn tracking_active_covers_otrack_and_extension() {
        let mut s = Snapper::default();
        // OTRACK off, Extension not enabled → no acquisition.
        s.snap_enabled = true;
        s.otrack_enabled = false;
        assert!(!s.tracking_active());
        // Extension on with the snap master on → acquire, independent of OTRACK.
        s.enabled.insert(SnapType::Extension);
        assert!(s.tracking_active());
        // Extension is gated by the snap master.
        s.snap_enabled = false;
        assert!(!s.tracking_active());
        // OTRACK acquires regardless of the object-snap master.
        s.enabled.remove(&SnapType::Extension);
        s.otrack_enabled = true;
        assert!(s.tracking_active());
    }

    #[test]
    fn extension_acquisition_keeps_only_endpoints() {
        let mut s = Snapper::default();
        // A single line segment (0,0)-(10,0): its endpoints are vertices, its
        // midpoint and any extension foot are not.
        let wire = WireModel {
            text_verts: Vec::new(),
            points: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
            ..Default::default()
};
        let wires = [wire];

        // Extension-driven acquisition (endpoints_only): a midpoint — like an
        // extension foot the cursor paused on — is ignored, so it can't fill the
        // buffer and evict the real endpoint (#262).
        s.acquire_tracking_point(DVec3::new(5.0, 0.0, 0.0), SnapType::Endpoint, &wires, true);
        assert!(s.tracking_points.is_empty());
        // The genuine endpoint is acquired.
        s.acquire_tracking_point(DVec3::new(10.0, 0.0, 0.0), SnapType::Endpoint, &wires, true);
        assert_eq!(s.tracking_points.len(), 1);
        // OTRACK (endpoints_only = false) still acquires any snap point.
        s.acquire_tracking_point(DVec3::new(5.0, 0.0, 0.0), SnapType::Endpoint, &wires, false);
        assert_eq!(s.tracking_points.len(), 2);
    }

    #[test]
    fn base_to_corner_direction_is_tracked() {
        let mut s = Snapper::default();
        s.otrack_enabled = true;
        s.osnap_radius_px = 10.0;
        // An acquired corner of an existing line, and the base point (first
        // point) of the line currently being drawn.
        let corner = DVec3::new(8_000.0, 6_000.0, 0.0);
        s.tracking_points.push(corner);
        s.tracking_dirs.push(Vec::new());
        let base = DVec3::new(0.0, 0.0, 0.0);

        // A plain orthographic camera: world * 0.0001 → NDC.
        let view_rot = Mat4::from_scale(Vec3::splat(0.0001));
        let eye = glam::DVec3::ZERO;
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 1000.0,
            height: 1000.0,
        };

        // Cursor 5000 units along the base→corner ray (3-4-5 direction), nudged
        // a hair off it. The OTRACK result must retain that exact distance.
        let dir = (corner - base).normalize();
        let perp = DVec3::new(-dir.y, dir.x, 0.0);
        let cursor = base + dir * 5_000.0 + perp * 0.05;

        let hit = s
            .otrack_snap(
                cursor,
                view_rot,
                eye,
                bounds,
                None,
                Some(base),
                None,
                false,
                DVec3::X,
                DVec3::Y,
            )
            .expect("base→corner alignment should lock");
        // The aligned point lies on the base→corner line, and the reported base
        // is the command's base point (so typed-distance runs from there).
        let off = hit.aligned - base;
        let cross = off.x * dir.y - off.y * dir.x;
        assert!((off.length() - 5_000.0).abs() < 1e-10);
        assert!(
            cross.abs() < 1e-12,
            "aligned point off the base→corner line: {:?}",
            hit.aligned
        );
        assert!(
            (hit.base - base).length() < 1e-12,
            "ray base is not the command base"
        );

        // Without a base point the alignment does not exist (nothing to join).
        let none = s.otrack_snap(
            cursor,
            view_rot,
            eye,
            bounds,
            None,
            None,
            None,
            false,
            DVec3::X,
            DVec3::Y,
        );
        assert!(none.is_none(), "no base point → no base→corner alignment");
    }

    /// #1313: an intersection lock must report both of the vectors it is the
    /// crossing of, so the overlay can draw both. Reporting only the one a
    /// typed distance runs along leaves the user with a single guide and no
    /// sign of what the point actually is.
    #[test]
    fn intersection_lock_reports_both_crossing_vectors() {
        let mut s = Snapper::default();
        s.otrack_enabled = true;
        s.osnap_radius_px = 10.0;
        // Two acquired corners. With no polar step each offers a horizontal and
        // a vertical ray, so their rays cross at (10, 0) and at (0, 5).
        let first = DVec3::new(0.0, 0.0, 0.0);
        let second = DVec3::new(10.0, 5.0, 0.0);
        for corner in [first, second] {
            s.tracking_points.push(corner);
            s.tracking_dirs.push(Vec::new());
        }

        let view_rot = Mat4::from_scale(Vec3::splat(0.0001));
        let eye = glam::DVec3::ZERO;
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 1000.0,
            height: 1000.0,
        };

        // Cursor a hair off the crossing of the first corner's horizontal ray
        // and the second corner's vertical one.
        let crossing = DVec3::new(10.0, 0.0, 0.0);
        let hit = s
            .otrack_snap(
                crossing + DVec3::new(0.02, 0.02, 0.0),
                view_rot,
                eye,
                bounds,
                None,
                None,
                None,
                false,
                DVec3::X,
                DVec3::Y,
            )
            .expect("the two rays cross inside the aperture");
        assert!(
            (hit.aligned - crossing).length() < 1e-9,
            "locked off the crossing: {:?}",
            hit.aligned
        );

        let (cross_base, cross_dir) = hit.cross.expect("a crossing reports its second vector");
        let bases = [hit.base, cross_base];
        for corner in [first, second] {
            assert!(
                bases.iter().any(|b| (*b - corner).length() < 1e-9),
                "{corner:?} is not one of the two reported vectors: {bases:?}"
            );
        }

        // Each vector runs from its own corner through the crossing, pointing
        // at it — the guides are drawn along these.
        for (base, dir) in [(hit.base, hit.dir), (cross_base, cross_dir)] {
            let off = crossing - base;
            assert!(
                (off.x * dir.y - off.y * dir.x).abs() < 1e-9,
                "the crossing is off the vector from {base:?} along {dir:?}"
            );
            assert!(
                off.dot(dir) > 0.0,
                "vector from {base:?} points away from the crossing"
            );
        }
    }

    /// The second vector belongs to a crossing alone: a plain single-ray
    /// alignment has nothing to cross, and must not draw a second guide.
    #[test]
    fn single_ray_alignment_reports_no_crossing_vector() {
        let mut s = Snapper::default();
        s.otrack_enabled = true;
        s.osnap_radius_px = 10.0;
        let corner = DVec3::new(10.0, 5.0, 0.0);
        s.tracking_points.push(corner);
        s.tracking_dirs.push(Vec::new());

        let view_rot = Mat4::from_scale(Vec3::splat(0.0001));
        let eye = glam::DVec3::ZERO;
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 1000.0,
            height: 1000.0,
        };

        let hit = s
            .otrack_snap(
                DVec3::new(60.0, 5.02, 0.0),
                view_rot,
                eye,
                bounds,
                None,
                None,
                None,
                false,
                DVec3::X,
                DVec3::Y,
            )
            .expect("the corner's horizontal ray catches the cursor");
        assert!(
            hit.cross.is_none(),
            "a single-ray alignment reported a crossing vector: {:?}",
            hit.cross
        );
    }

    #[test]
    fn typed_distance_reference_offers_perpendicular_for_next_point() {
        let mut s = Snapper::default();
        s.enabled.insert(SnapType::Perpendicular);
        // This must not depend on F11: the carried construction belongs to
        // Perpendicular OSNAP itself.
        s.otrack_enabled = false;
        s.osnap_radius_px = 10.0;

        // The first point was placed along a horizontal Extension ray.
        s.remember_distance_reference(DVec3::X);
        let base = DVec3::new(2_000.0, 3_000.0, 0.0);

        let view_rot = Mat4::from_scale(Vec3::splat(0.0001));
        let eye = DVec3::ZERO;
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 1000.0,
            height: 1000.0,
        };

        // Pull almost vertically from the newly placed point. The preserved
        // horizontal reference must produce a vertical perpendicular guide.
        let cursor = base + DVec3::Y * 5_000.0 + DVec3::X * 0.05;
        let hit = s
            .otrack_snap(
                cursor,
                view_rot,
                eye,
                bounds,
                None,
                Some(base),
                None,
                false,
                DVec3::X,
                DVec3::Y,
            )
            .expect("carried Extension direction should offer perpendicular");

        assert_eq!(hit.kind, TrackingKind::Perpendicular);
        assert!((hit.base - base).length() < 1e-12);
        assert!((hit.aligned.x - base.x).abs() < 1e-12);
        assert!((hit.aligned.y - (base.y + 5_000.0)).abs() < 1e-9);

        // It is deliberately one-step state: the next accepted point clears it.
        s.clear_tracking();
        assert!(
            s.otrack_snap(
                cursor,
                view_rot,
                eye,
                bounds,
                None,
                Some(base),
                None,
                false,
                DVec3::X,
                DVec3::Y,
            )
            .is_none()
        );
    }

    #[test]
    fn tangent_points_are_perpendicular_to_the_radius() {
        let c = Vec3::new(0.0, 0.0, 0.0);
        let p = Vec3::new(10.0, 0.0, 0.0);
        let (t0, t1) = circle_tangent_points(p, c, 5.0).expect("external tangents exist");
        for t in [t0, t1] {
            // On the circle...
            assert!(((t - c).length() - 5.0).abs() < 1e-3, "{t:?} off circle");
            // ...and the radius C→T is perpendicular to the line P→T — the
            // defining property of a tangent (not just the nearest point).
            let ct = t - c;
            let pt = t - p;
            assert!(
                (ct.x * pt.x + ct.y * pt.y).abs() < 1e-3,
                "radius not perpendicular to the line at {t:?}"
            );
        }
        // Known geometry: acos(5/10) = 60°, so the tangents are at (2.5, ±4.330).
        assert!((t0.x - 2.5).abs() < 1e-2 && (t0.y.abs() - 4.330).abs() < 1e-2);
        // A point inside the circle has no external tangent.
        assert!(circle_tangent_points(Vec3::new(1.0, 0.0, 0.0), c, 5.0).is_none());
    }

    #[test]
    fn intersection_requires_matching_z_not_just_plan_crossing() {
        use glam::DVec3;
        // Two segments whose plans cross at the origin, both at z = 0: a real
        // 3D intersection.
        let hit = seg_intersect_3d(
            DVec3::new(-1.0, 0.0, 0.0),
            DVec3::new(1.0, 0.0, 0.0),
            DVec3::new(0.0, -1.0, 0.0),
            DVec3::new(0.0, 1.0, 0.0),
        )
        .expect("coplanar crossing is a real intersection");
        assert!(hit.x.abs() < 1e-9 && hit.y.abs() < 1e-9 && hit.z.abs() < 1e-9);

        // Same plan crossing, but the second segment sits at z = 5: the lines
        // only *appear* to cross in top view — not a real intersection (#335).
        assert!(
            seg_intersect_3d(
                DVec3::new(-1.0, 0.0, 0.0),
                DVec3::new(1.0, 0.0, 0.0),
                DVec3::new(0.0, -1.0, 5.0),
                DVec3::new(0.0, 1.0, 5.0),
            )
            .is_none(),
            "different-Z plan crossing must not be a real Intersection"
        );

        // A real 3D crossing above the ground plane: both segments pass through
        // (0,0,5), so it snaps there at the true height.
        let hi = seg_intersect_3d(
            DVec3::new(-1.0, 0.0, 5.0),
            DVec3::new(1.0, 0.0, 5.0),
            DVec3::new(0.0, -1.0, 5.0),
            DVec3::new(0.0, 1.0, 5.0),
        )
        .expect("coplanar crossing at z=5");
        assert!(
            (hi.z - 5.0).abs() < 1e-9,
            "z should be the true height, got {}",
            hi.z
        );
    }

    #[test]
    fn exact_curve_intersections_matches_the_3_4_5_report() {
        let c1 = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarCircle {
                center: [0.0, 0.0, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, 1.0, 0.0],
                radius: 4.0,
            }],
            ..Default::default()
        };
        let c2 = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarCircle {
                center: [3.0, 0.0, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, 1.0, 0.0],
                radius: 5.0,
            }],
            ..Default::default()
        };
        let pts = exact_curve_intersections(&c1, &c2).expect("two overlapping circles must intersect");
        assert_eq!(pts.len(), 2, "two distinct circles crossing at two points");
        let upper = pts.iter().copied().find(|p| p.y > 0.0).expect("an upper intersection");
        assert!((upper - DVec3::new(0.0, 4.0, 0.0)).length() < 1e-9, "expected exactly (0,4,0), got {upper:?}");
        for p in &pts {
            assert!(((*p - DVec3::ZERO).length() - 4.0).abs() < 1e-9, "must be exactly radius 4 from c1's centre, got {p:?}");
            assert!(((*p - DVec3::new(3.0, 0.0, 0.0)).length() - 5.0).abs() < 1e-9, "must be exactly radius 5 from c2's centre, got {p:?}");
        }
    }

    #[test]
    fn exact_curve_intersections_respects_an_arcs_own_sweep() {
        let arc = WireModel {
            tangent_geoms: vec![TangentGeom::Arc {
                center: [0.0, 0.0, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, 1.0, 0.0],
                radius: 4.0,
                start_angle: 0.0,
                end_angle: std::f64::consts::FRAC_PI_2,
            }],
            ..Default::default()
        };
        let circle = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarCircle {
                center: [3.0, 0.0, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, 1.0, 0.0],
                radius: 5.0,
            }],
            ..Default::default()
        };
        // Full-circle math gives (0,4,0) [on the 0..90° arc] and (0,-4,0)
        // [not on it].
        let pts = exact_curve_intersections(&arc, &circle).expect("the circles still cross");
        assert_eq!(pts.len(), 1, "only the point on the arc's own sweep");
        assert!((pts[0] - DVec3::new(0.0, 4.0, 0.0)).length() < 1e-9);
    }

    #[test]
    fn exact_curve_intersections_is_none_for_non_coplanar_circles() {
        let flat = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarCircle {
                center: [0.0, 0.0, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, 1.0, 0.0],
                radius: 4.0,
            }],
            ..Default::default()
        };
        let tilted = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarCircle {
                center: [0.0, 0.0, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, 0.0, 1.0],
                radius: 4.0,
            }],
            ..Default::default()
        };
        assert!(
            exact_curve_intersections(&flat, &tilted).is_none(),
            "a genuinely-3D pair must fall back to the ordinary sweep, not guess a plane"
        );
    }

    #[test]
    fn exact_curve_intersections_resolves_disjoint_circles() {
        let near = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarCircle { center: [0.0, 0.0, 0.0], axis_x: [1.0, 0.0, 0.0], axis_y: [0.0, 1.0, 0.0], radius: 1.0 }],
            ..Default::default()
        };
        let far = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarCircle { center: [100.0, 0.0, 0.0], axis_x: [1.0, 0.0, 0.0], axis_y: [0.0, 1.0, 0.0], radius: 1.0 }],
            ..Default::default()
        };
        assert!(exact_curve_intersections(&near, &far).unwrap().is_empty());
    }

    #[test]
    fn exact_curve_intersections_handles_two_arcs_in_differently_rotated_frames() {
        // Arc A: quarter circle 0..90°, axis_x along world +X.
        let arc_a = WireModel {
            tangent_geoms: vec![TangentGeom::Arc {
                center: [0.0, 0.0, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, 1.0, 0.0],
                radius: 4.0,
                start_angle: 0.0,
                end_angle: std::f64::consts::FRAC_PI_2,
            }],
            ..Default::default()
        };
        let arc_b = WireModel {
            tangent_geoms: vec![TangentGeom::Arc {
                center: [3.0, 0.0, 0.0],
                axis_x: [0.0, 1.0, 0.0],
                axis_y: [-1.0, 0.0, 0.0],
                radius: 5.0,
                start_angle: std::f64::consts::FRAC_PI_2,
                end_angle: 3.0 * std::f64::consts::FRAC_PI_2,
            }],
            ..Default::default()
        };
        assert!(exact_curve_intersections(&arc_a, &arc_b).unwrap().is_empty());

        // Flip A to cover the lower-right quadrant (270..360°) instead: now
        // (0,-4,0) is on both A's and B's own sweep, independently checked
        // in each one's own (differently rotated) frame.
        let arc_a_lower = WireModel {
            tangent_geoms: vec![TangentGeom::Arc {
                center: [0.0, 0.0, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, 1.0, 0.0],
                radius: 4.0,
                start_angle: 3.0 * std::f64::consts::FRAC_PI_2,
                end_angle: std::f64::consts::TAU,
            }],
            ..Default::default()
        };
        let pts = exact_curve_intersections(&arc_a_lower, &arc_b).expect("both sweeps cover (0,-4,0)");
        assert_eq!(pts.len(), 1);
        assert!((pts[0] - DVec3::new(0.0, -4.0, 0.0)).length() < 1e-9, "got {:?}", pts[0]);
    }

    fn plain_line(a: [f64; 3], b: [f64; 3]) -> WireModel {
        WireModel { points: vec![[a[0] as f32, a[1] as f32, a[2] as f32], [b[0] as f32, b[1] as f32, b[2] as f32]], points_low: vec![], ..Default::default() }
    }

    #[test]
    fn exact_curve_intersections_handles_a_line_against_a_circle() {
        let line = plain_line([-10.0, 0.0, 0.0], [10.0, 0.0, 0.0]);
        let circle = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarCircle { center: [0.0, 0.0, 0.0], axis_x: [1.0, 0.0, 0.0], axis_y: [0.0, 1.0, 0.0], radius: 5.0 }],
            ..Default::default()
        };
        let pts = exact_curve_intersections(&line, &circle).expect("a diameter line crosses its circle twice");
        assert_eq!(pts.len(), 2);
        let mut xs: Vec<f64> = pts.iter().map(|p| p.x).collect();
        xs.sort_by(f64::total_cmp);
        assert!((xs[0] - -5.0).abs() < 1e-9 && (xs[1] - 5.0).abs() < 1e-9, "expected x = -5 and +5, got {xs:?}");
        for p in &pts {
            assert!(p.y.abs() < 1e-9);
        }
    }

    #[test]
    fn exact_curve_intersections_handles_a_line_against_an_arcs_own_sweep() {
        let arc = WireModel {
            tangent_geoms: vec![TangentGeom::Arc {
                center: [0.0, 0.0, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, 1.0, 0.0],
                radius: 4.0,
                start_angle: 0.0,
                end_angle: std::f64::consts::FRAC_PI_2,
            }],
            ..Default::default()
        };
        let line = plain_line([0.0, -10.0, 0.0], [0.0, 10.0, 0.0]);
        let pts = exact_curve_intersections(&arc, &line).expect("the line crosses the arc's own sweep");
        assert_eq!(pts.len(), 1);
        assert!((pts[0] - DVec3::new(0.0, 4.0, 0.0)).length() < 1e-9);
    }

    #[test]
    fn exact_curve_intersections_handles_a_line_against_an_ellipse() {
        // x^2/16 + y^2/4 = 1 -- a vertical line at x=0 crosses it exactly at
        // y = +-2.
        let ellipse = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarEllipse {
                center: [0.0, 0.0, 0.0],
                major_axis: [4.0, 0.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                minor_axis_ratio: 0.5,
                start_param: 0.0,
                end_param: std::f64::consts::TAU,
            }],
            ..Default::default()
        };
        let line = plain_line([0.0, -10.0, 0.0], [0.0, 10.0, 0.0]);
        let pts = exact_curve_intersections(&ellipse, &line).expect("the line crosses the ellipse");
        assert_eq!(pts.len(), 2);
        for p in &pts {
            assert!(p.x.abs() < 1e-9);
            assert!((p.y.abs() - 2.0).abs() < 1e-9, "expected y = +-2, got {p:?}");
        }
    }

    #[test]
    fn exact_curve_intersections_handles_a_circle_against_a_full_ellipse() {
        // x^2/25 + y^2/9 = 1 against a radius-3 circle at (6,0,0): computed
        // independently (not via this module's own math) as crossing at
        // exactly x = 3.75, y = +-sqrt(63)/4.
        let ellipse = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarEllipse {
                center: [0.0, 0.0, 0.0],
                major_axis: [5.0, 0.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                minor_axis_ratio: 0.6,
                start_param: 0.0,
                end_param: std::f64::consts::TAU,
            }],
            ..Default::default()
        };
        let circle = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarCircle { center: [6.0, 0.0, 0.0], axis_x: [1.0, 0.0, 0.0], axis_y: [0.0, 1.0, 0.0], radius: 3.0 }],
            ..Default::default()
        };
        let pts = exact_curve_intersections(&ellipse, &circle).expect("the circle crosses the ellipse");
        assert_eq!(pts.len(), 2);
        let expected_y = (63.0_f64).sqrt() / 4.0;
        for p in &pts {
            assert!((p.x - 3.75).abs() < 1e-6, "expected x=3.75, got {p:?}");
            assert!((p.y.abs() - expected_y).abs() < 1e-6, "expected y=+-{expected_y}, got {p:?}");
        }
    }

    #[test]
    fn exact_curve_intersections_ellipse_arc_respects_normal_direction() {
        // Full ellipse x^2/25 + y^2/9 = 1, and a radius-3 "ellipse" (ratio
        // 1.0, i.e. a circle) at (6,0,0) — same pair as the full-ellipse
        // test above, crossing at (3.75, +-1.9843...).
        let ellipse = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarEllipse {
                center: [0.0, 0.0, 0.0],
                major_axis: [5.0, 0.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                minor_axis_ratio: 0.6,
                start_param: 0.0,
                end_param: std::f64::consts::TAU,
            }],
            ..Default::default()
        };
        let deg = std::f64::consts::PI / 180.0;
        let make_arc = |normal_z: f64| WireModel {
            tangent_geoms: vec![TangentGeom::PlanarEllipse {
                center: [6.0, 0.0, 0.0],
                major_axis: [3.0, 0.0, 0.0],
                normal: [0.0, 0.0, normal_z],
                minor_axis_ratio: 1.0,
                start_param: 100.0 * deg,
                end_param: 170.0 * deg,
            }],
            ..Default::default()
        };

        // normal=+Z: independently computed, param range [100,170]deg holds
        // only the UPPER crossing's own angle (~138.59deg under +Z).
        let plus = exact_curve_intersections(&ellipse, &make_arc(1.0)).expect("normal=+Z arc crosses the ellipse");
        assert_eq!(plus.len(), 1);
        assert!(plus[0].y > 0.0, "expected the upper point, got {:?}", plus[0]);
        assert!((plus[0] - DVec3::new(3.75, (63.0_f64).sqrt() / 4.0, 0.0)).length() < 1e-6);

        // normal=-Z, SAME numeric [100,170]deg range: independently computed
        // to hold only the LOWER crossing's own angle under this flipped
        // convention (~138.59deg under -Z maps to the lower world point).
        let minus = exact_curve_intersections(&ellipse, &make_arc(-1.0)).expect("normal=-Z arc crosses the ellipse");
        assert_eq!(minus.len(), 1);
        assert!(minus[0].y < 0.0, "expected the lower point (normal flip must change which physical arc this is), got {:?}", minus[0]);
        assert!((minus[0] - DVec3::new(3.75, -(63.0_f64).sqrt() / 4.0, 0.0)).length() < 1e-6);
    }

    #[test]
    fn exact_curve_intersections_arc_respects_normal_direction_against_an_ellipse_frame() {
        let ellipse = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarEllipse {
                center: [0.0, 0.0, 0.0],
                major_axis: [5.0, 0.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                minor_axis_ratio: 0.6,
                start_param: 0.0,
                end_param: std::f64::consts::TAU,
            }],
            ..Default::default()
        };
        let deg = std::f64::consts::PI / 180.0;
        // normal=-Z arc: axis_x/axis_y chosen so axis_x x axis_y = (0,0,-1),
        // mirroring the ellipse test's make_arc(-1.0) exactly.
        let arc_minus_z = WireModel {
            tangent_geoms: vec![TangentGeom::Arc {
                center: [6.0, 0.0, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, -1.0, 0.0],
                radius: 3.0,
                start_angle: 100.0 * deg,
                end_angle: 170.0 * deg,
            }],
            ..Default::default()
        };
        let pts = exact_curve_intersections(&ellipse, &arc_minus_z).expect("the arc crosses the ellipse");
        assert_eq!(pts.len(), 1);
        assert!(pts[0].y < 0.0, "expected the lower point (normal flip must change which physical arc this is), got {:?}", pts[0]);
        assert!((pts[0] - DVec3::new(3.75, -(63.0_f64).sqrt() / 4.0, 0.0)).length() < 1e-6);
    }
    #[test]
    fn indexed_intersection_uses_true_curves_even_when_chords_miss_the_aperture() {
        use crate::scene::pick::interaction_index::InteractionIndex;
        use std::sync::Arc;
        let circle = |name: &str, x: f64, radius: f64| {
            let points = (0..=48).map(|i| {
                let angle = i as f64 * std::f64::consts::TAU / 48.0 + if x == 0.0 { 0.03 } else { 0.0 };
                [(x + radius * angle.cos()) as f32, (radius * angle.sin()) as f32, 0.0]
            }).collect();
            let mut wire = WireModel::solid(name.to_owned(), points, [1.0; 4], false);
            wire.aabb = [(x - radius) as f32, -radius as f32, (x + radius) as f32, radius as f32];
            wire.tangent_geoms = vec![TangentGeom::PlanarCircle {
                center: [x, 0.0, 0.0], axis_x: [1.0, 0.0, 0.0], axis_y: [0.0, 1.0, 0.0], radius,
            }];
            wire
        };
        let wires = Arc::new(vec![circle("1", 0.0, 4.0), circle("2", 3.0, 5.0)]);
        let index = InteractionIndex::build(&wires);
        let candidates = index.query_xy(crate::scene::resident::ResidentWires::new(Arc::clone(&wires)), [-0.0001, 3.9999, 0.0001, 4.0001]);
        assert_eq!(candidates.len(), 2);
        assert!(candidates.segments().unwrap().iter().all(|segment| segment.wire == 1));
        let point = DVec3::new(0.0, 4.0, 0.0);
        let mut snapper = Snapper::default();
        snapper.snap_enabled = true;
        snapper.enabled = [SnapType::Intersection].into_iter().collect();
        let result = snapper.snap(
            point, Point::new(500.0, 500.0), &candidates,
            Mat4::from_scale(Vec3::splat(100.0)), point,
            Rectangle { x: 0.0, y: 0.0, width: 1000.0, height: 1000.0 },
            DVec3::ZERO, (DVec3::X, DVec3::Y, DVec3::Z), None,
        ).expect("the true intersection remains available at high zoom");
        assert!((result.world - point).length() < 1e-9);
    }

    #[test]
    fn line_circle_intersection_retains_low_coordinate_bits() {
        let origin = 1_000_000_000.0;
        let a = [origin - 10.0, origin, 0.0];
        let b = [origin + 10.0, origin, 0.0];
        let points = [a, b].map(|point| point.map(|value| value as f32));
        let low = [a, b].into_iter().zip(points).map(|(point, high)| {
            std::array::from_fn(|axis| (point[axis] - high[axis] as f64) as f32)
        }).collect();
        let line = WireModel {
            points: points.to_vec(), points_low: low,
            tangent_geoms: vec![TangentGeom::Line { p1: a, p2: b }],
            ..Default::default()
        };
        let circle = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarCircle {
                center: [origin, origin, 0.0], axis_x: [1.0, 0.0, 0.0], axis_y: [0.0, 1.0, 0.0], radius: 3.0,
            }], ..Default::default()
        };
        let points = exact_curve_intersections(&line, &circle).unwrap();
        assert_eq!(points.len(), 2);
        assert!(points.iter().all(|point| (point.x - origin).abs() == 3.0 && point.y == origin));
    }

    #[test]
    fn test_unindexed_snap_endpoint_and_midpoint_accuracy() {
        let mut snapper = Snapper::default();
        snapper.snap_enabled = true;
        snapper.enabled = [SnapType::Endpoint, SnapType::Midpoint].into_iter().collect();

        let line = WireModel {
            points: vec![[0.0, 0.0, 0.0], [100.0, 100.0, 0.0]],
            key_vertices: vec![[0.0, 0.0, 0.0], [100.0, 100.0, 0.0]],
            aabb: [0.0, 0.0, 100.0, 100.0],
            tangent_geoms: vec![TangentGeom::Line { p1: [0.0, 0.0, 0.0], p2: [100.0, 100.0, 0.0] }],
            ..Default::default()
        };
        let wires = vec![line];

        let view_rot = Mat4::IDENTITY;
        let bounds = Rectangle { x: 0.0, y: 0.0, width: 1000.0, height: 1000.0 };

        // Test Endpoint snap near (0, 0) with eye at (0, 0, 500)
        let eye_origin = DVec3::new(0.0, 0.0, 500.0);
        let cursor_world = DVec3::new(0.01, 0.01, 0.0);
        let cursor_screen = world_to_screen(cursor_world, view_rot, eye_origin, bounds);
        let res = snapper.snap(
            cursor_world, cursor_screen, wires.as_slice(),
            view_rot, eye_origin, bounds, DVec3::ZERO, (DVec3::X, DVec3::Y, DVec3::Z), None,
        ).expect("should snap to endpoint");
        assert_eq!(res.snap_type, SnapType::Endpoint);
        assert_eq!(res.world, DVec3::new(0.0, 0.0, 0.0));

        // Test Midpoint snap near (50, 50) with eye at (50, 50, 500)
        let eye_mid = DVec3::new(50.0, 50.0, 500.0);
        let cursor_world = DVec3::new(50.01, 50.01, 0.0);
        let cursor_screen = world_to_screen(cursor_world, view_rot, eye_mid, bounds);
        let res = snapper.snap(
            cursor_world, cursor_screen, wires.as_slice(),
            view_rot, eye_mid, bounds, DVec3::ZERO, (DVec3::X, DVec3::Y, DVec3::Z), None,
        ).expect("should snap to midpoint");
        assert_eq!(res.snap_type, SnapType::Midpoint);
        assert_eq!(res.world, DVec3::new(50.0, 50.0, 0.0));
    }

    #[test]
    fn test_unindexed_snap_empty_space_early_out() {
        let mut snapper = Snapper::default();
        snapper.snap_enabled = true;
        snapper.enable_all();

        let line = WireModel {
            points: vec![[0.0, 0.0, 0.0], [10.0, 10.0, 0.0]],
            key_vertices: vec![[0.0, 0.0, 0.0], [10.0, 10.0, 0.0]],
            aabb: [0.0, 0.0, 10.0, 10.0],
            ..Default::default()
        };
        let wires = vec![line];

        let view_rot = Mat4::IDENTITY;
        let eye = DVec3::new(500.0, 500.0, 500.0);
        let bounds = Rectangle { x: 0.0, y: 0.0, width: 1000.0, height: 1000.0 };

        // Cursor in far whitespace (5000, 5000)
        let cursor_world = DVec3::new(5000.0, 5000.0, 0.0);
        let cursor_screen = Point::new(500.0, 500.0);
        let res = snapper.snap(
            cursor_world, cursor_screen, wires.as_slice(),
            view_rot, eye, bounds, DVec3::ZERO, (DVec3::X, DVec3::Y, DVec3::Z), None,
        );
        assert!(res.is_none(), "whitespace cursor must return None");
    }

    #[test]
    fn test_unindexed_snap_intersection_pair() {
        let mut snapper = Snapper::default();
        snapper.snap_enabled = true;
        snapper.enabled = [SnapType::Intersection].into_iter().collect();

        let line1 = WireModel {
            points: vec![[0.0, 0.0, 0.0], [100.0, 100.0, 0.0]],
            key_vertices: vec![[0.0, 0.0, 0.0], [100.0, 100.0, 0.0]],
            aabb: [0.0, 0.0, 100.0, 100.0],
            ..Default::default()
        };
        let line2 = WireModel {
            points: vec![[0.0, 100.0, 0.0], [100.0, 0.0, 0.0]],
            key_vertices: vec![[0.0, 100.0, 0.0], [100.0, 0.0, 0.0]],
            aabb: [0.0, 0.0, 100.0, 100.0],
            ..Default::default()
        };
        let wires = vec![line1, line2];

        let view_rot = Mat4::IDENTITY;
        let eye = DVec3::new(50.0, 50.0, 500.0);
        let bounds = Rectangle { x: 0.0, y: 0.0, width: 1000.0, height: 1000.0 };

        // Cursor near intersection (50, 50)
        let cursor_world = DVec3::new(50.01, 50.01, 0.0);
        let cursor_screen = world_to_screen(cursor_world, view_rot, eye, bounds);
        let res = snapper.snap(
            cursor_world, cursor_screen, wires.as_slice(),
            view_rot, eye, bounds, DVec3::ZERO, (DVec3::X, DVec3::Y, DVec3::Z), None,
        ).expect("should snap to intersection");
        assert_eq!(res.snap_type, SnapType::Intersection);
        assert!((res.world - DVec3::new(50.0, 50.0, 0.0)).length() < 1e-6);
    }

    #[test]
    fn test_unindexed_snap_dense_cluster_fallback() {
        let mut snapper = Snapper::default();
        snapper.snap_enabled = true;
        snapper.enabled = [SnapType::Endpoint].into_iter().collect();

        // Generate 25 lines passing through (0, 0) to force > 16 wires in aperture
        let mut wires = Vec::new();
        for i in 0..25 {
            let angle = (i as f64) * 0.1;
            let p1 = [0.0f32, 0.0, 0.0];
            let p2 = [(angle.cos() * 50.0) as f32, (angle.sin() * 50.0) as f32, 0.0];
            let p1_f64 = [0.0f64, 0.0, 0.0];
            let p2_f64 = [angle.cos() * 50.0, angle.sin() * 50.0, 0.0];
            wires.push(WireModel {
                points: vec![p1, p2],
                key_vertices: vec![p1_f64, p2_f64],
                aabb: [p1[0].min(p2[0]), p1[1].min(p2[1]), p1[0].max(p2[0]), p1[1].max(p2[1])],
                ..Default::default()
            });
        }

        let view_rot = Mat4::IDENTITY;
        let eye = DVec3::new(0.0, 0.0, 500.0);
        let bounds = Rectangle { x: 0.0, y: 0.0, width: 1000.0, height: 1000.0 };

        let cursor_world = DVec3::new(0.01, 0.01, 0.0);
        let cursor_screen = world_to_screen(cursor_world, view_rot, eye, bounds);
        let res = snapper.snap(
            cursor_world, cursor_screen, wires.as_slice(),
            view_rot, eye, bounds, DVec3::ZERO, (DVec3::X, DVec3::Y, DVec3::Z), None,
        ).expect("should snap to endpoint even with > 16 wires in aperture");
        assert_eq!(res.snap_type, SnapType::Endpoint);
        assert_eq!(res.world, DVec3::ZERO);
    }

    #[test]
    fn grid_snap_locks_beyond_aperture_with_independent_xy() {
        let mut s = Snapper::default();
        s.grid_snap_on = true;
        s.snap_enabled = false; // grid only
        s.snap_spacing_x = 1.0;
        s.snap_spacing_y = 0.5;
        s.osnap_radius_px = 15.0;

        let view_rot = Mat4::IDENTITY;
        let eye = DVec3::new(0.0, 0.0, 500.0);
        let bounds = Rectangle { x: 0.0, y: 0.0, width: 1000.0, height: 1000.0 };
        let wires: Vec<WireModel> = Vec::new();

        // 500 px per world unit: the cursor sits ~160 px from the nearest
        // grid corner — far outside the 15 px aperture — yet SNAP must still
        // lock like AutoCAD instead of magnetizing only when near a point.
        let cursor_world = DVec3::new(0.32, 0.47, 500.0);
        let cursor_screen = world_to_screen(cursor_world, view_rot, eye, bounds);
        let res = s.snap(
            cursor_world, cursor_screen, &wires,
            view_rot, eye, bounds, DVec3::ZERO, (DVec3::X, DVec3::Y, DVec3::Z), None,
        ).expect("grid snap must lock even outside the aperture");
        assert_eq!(res.snap_type, SnapType::Grid);
        assert!((res.world.x - 0.0).abs() < 1e-9, "x rounds to 0: {:?}", res.world);
        assert!((res.world.y - 0.5).abs() < 1e-9, "y rounds to 0.5: {:?}", res.world);
    }

    #[test]
    fn exact_curve_intersections_handles_multisegment_polyline_against_circle_at_vertex() {
        let polyline = WireModel {
            key_vertices: vec![[-10.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 10.0, 0.0]],
            tangent_geoms: vec![
                TangentGeom::Line { p1: [-10.0, 0.0, 0.0], p2: [0.0, 0.0, 0.0] },
                TangentGeom::Line { p1: [0.0, 0.0, 0.0], p2: [0.0, 10.0, 0.0] },
            ],
            ..Default::default()
        };
        let circle = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarCircle {
                center: [0.0, 5.0, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, 1.0, 0.0],
                radius: 5.0,
            }],
            ..Default::default()
        };
        let pts = exact_curve_intersections(&polyline, &circle)
            .expect("polyline must analytically intersect circle");
        assert_eq!(pts.len(), 2, "expected intersections at (0,0) and (0,10), got {pts:?}");
        let mut ys: Vec<f64> = pts.iter().map(|p| p.y).collect();
        ys.sort_by(f64::total_cmp);
        assert!((ys[0] - 0.0).abs() < 1e-9, "expected corner intersection at y=0, got {}", ys[0]);
        assert!((ys[1] - 10.0).abs() < 1e-9, "expected endpoint intersection at y=10, got {}", ys[1]);
        for p in &pts {
            assert!(p.x.abs() < 1e-9, "expected x=0, got {}", p.x);
            assert!(p.z.abs() < 1e-9, "expected z=0, got {}", p.z);
        }
    }

    #[test]
    fn exact_curve_intersections_handles_polyline_with_bulge_arc_against_circle() {
        let polyline = WireModel {
            tangent_geoms: vec![
                TangentGeom::Line { p1: [-10.0, 0.0, 0.0], p2: [0.0, 0.0, 0.0] },
                TangentGeom::Arc {
                    center: [0.0, 4.0, 0.0],
                    axis_x: [1.0, 0.0, 0.0],
                    axis_y: [0.0, 1.0, 0.0],
                    radius: 4.0,
                    start_angle: -std::f64::consts::FRAC_PI_2,
                    end_angle: std::f64::consts::FRAC_PI_2,
                },
            ],
            ..Default::default()
        };
        let circle = WireModel {
            tangent_geoms: vec![TangentGeom::PlanarCircle {
                center: [0.0, 0.0, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, 1.0, 0.0],
                radius: 5.0,
            }],
            ..Default::default()
        };
        let pts = exact_curve_intersections(&polyline, &circle)
            .expect("polyline with arc must intersect circle");
        assert!(!pts.is_empty());
        let line_pt = pts.iter().find(|p| (p.x - -5.0).abs() < 1e-9 && p.y.abs() < 1e-9);
        assert!(line_pt.is_some(), "expected line crossing at (-5, 0, 0), got {pts:?}");
    }

    fn xy_circle(cx: f64, cy: f64, radius: f64) -> WireModel {
        WireModel {
            tangent_geoms: vec![TangentGeom::PlanarCircle {
                center: [cx, cy, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, 1.0, 0.0],
                radius,
            }],
            ..Default::default()
        }
    }

    fn line_geom(a: [f64; 3], b: [f64; 3]) -> TangentGeom {
        TangentGeom::Line { p1: a, p2: b }
    }

    /// A center mark (`entities/line.rs`) stores two `key_vertices` per
    /// segment plus the centre, so index `i` of `tangent_geoms` does not name
    /// vertex `i`; the endpoints must be found by value.
    #[test]
    fn exact_curve_intersections_handles_center_mark_vertex_layout() {
        let segments: [([f64; 3], [f64; 3]); 4] = [
            ([-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
            ([0.0, -1.0, 0.0], [0.0, 1.0, 0.0]),
            ([2.0, 0.0, 0.0], [7.0, 0.0, 0.0]),
            ([0.0, 2.0, 0.0], [0.0, 7.0, 0.0]),
        ];
        let mut mark = WireModel::default();
        for (a, b) in segments {
            mark.key_vertices.push(a);
            mark.key_vertices.push(b);
            mark.tangent_geoms.push(line_geom(a, b));
        }
        mark.key_vertices.push([0.0, 0.0, 0.0]);

        let mut pts = exact_curve_intersections(&mark, &xy_circle(0.0, 0.0, 5.0))
            .expect("the extension lines cross the circle");
        pts.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert_eq!(pts.len(), 2, "only the two extension lines reach r=5: {pts:?}");
        assert!((pts[0] - DVec3::new(0.0, 5.0, 0.0)).length() < 1e-9, "{pts:?}");
        assert!((pts[1] - DVec3::new(5.0, 0.0, 0.0)).length() < 1e-9, "{pts:?}");
    }

    /// A block entry (`cache/block_cache.rs`) appends each entity's
    /// `key_vertices` and `tangent_geoms` in turn; the seam between two
    /// entities must not be read as a segment.
    #[test]
    fn exact_curve_intersections_handles_block_entry_vertex_layout() {
        let (a0, a1) = ([-10.0, 0.0, 0.0], [10.0, 0.0, 0.0]);
        let (b0, b1) = ([20.0, -10.0, 0.0], [20.0, 10.0, 0.0]);
        let block = WireModel {
            key_vertices: vec![a0, a1, b0, b1],
            tangent_geoms: vec![
                line_geom(a0, a1),
                line_geom(b0, b1),
                TangentGeom::PlanarCircle {
                    center: [30.0, 0.0, 0.0],
                    axis_x: [1.0, 0.0, 0.0],
                    axis_y: [0.0, 1.0, 0.0],
                    radius: 1.0,
                },
            ],
            ..Default::default()
        };

        let mut pts = exact_curve_intersections(&block, &xy_circle(0.0, 0.0, 5.0))
            .expect("the first line crosses the circle");
        pts.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert_eq!(pts.len(), 2, "the seam a1->b0 is not a segment: {pts:?}");
        assert!((pts[0] - DVec3::new(-5.0, 0.0, 0.0)).length() < 1e-9, "{pts:?}");
        assert!((pts[1] - DVec3::new(5.0, 0.0, 0.0)).length() < 1e-9, "{pts:?}");
    }

    /// The closing segment of a closed polyline runs from the last vertex
    /// back to the first; it must still resolve to f64 vertices rather than
    /// the f32 geom endpoints, which drift by centimetres at UTM scale.
    #[test]
    fn exact_curve_intersections_closing_segment_keeps_f64_vertices() {
        let (ox, oy) = (500_000.123456, 4_000_000.654321);
        let v = [
            [ox + 10.0, oy, 0.0],
            [ox + 10.0, oy + 10.0, 0.0],
            [ox, oy + 10.0, 0.0],
            [ox, oy, 0.0],
        ];
        let square = WireModel {
            key_vertices: v.to_vec(),
            tangent_geoms: (0..4).map(|i| line_geom(v[i], v[(i + 1) % 4])).collect(),
            ..Default::default()
        };

        // Centred on the closing edge x = ox, so both crossings sit on it.
        let pts = exact_curve_intersections(&square, &xy_circle(ox, oy + 5.0, 1.0))
            .expect("the circle crosses the closing edge");
        assert_eq!(pts.len(), 2, "{pts:?}");
        for p in &pts {
            assert!((p.x - ox).abs() < 1e-9, "closing edge fell back to f32 endpoints: {p:?}");
        }
    }

    /// The by-value vertex lookup must stay linear over the wire: each geom's
    /// pair is expected at the cursor left by the previous match.
    #[test]
    fn tangent_line_endpoints_cursor_walks_the_wire_once() {
        let n = 64;
        let verts: Vec<[f64; 3]> = (0..=n).map(|i| [i as f64, (i % 3) as f64, 0.0]).collect();
        let wire = WireModel {
            key_vertices: verts.clone(),
            tangent_geoms: (0..n).map(|i| line_geom(verts[i], verts[i + 1])).collect(),
            ..Default::default()
        };
        let view = CandidateWire::flat(0, &wire);
        let mut cursor = 0usize;
        for (i, geom) in wire.tangent_geoms.iter().enumerate() {
            let TangentGeom::Line { p1, p2 } = geom else { unreachable!() };
            let (a, b) = tangent_line_endpoints(&view, *p1, *p2, &mut cursor);
            assert_eq!(a, DVec3::from_array(verts[i]));
            assert_eq!(b, DVec3::from_array(verts[i + 1]));
            assert_eq!(cursor, i + 1, "cursor must land on the segment's end vertex");
        }
    }

    /// A full ellipse seen from an outside point has two tangent points, from the kernel. The
    /// production Tangent snap, with that point as its reference, returns each of them, and each
    /// tangent line passes through the reference point.
    #[test]
    fn test_planar_ellipse_tangent_points() {
        use kernel::geom2d::{Curve, Ellipse as KEllipse, EllipseArc as KEllipseArc};
        use std::f64::consts::TAU;
        let (a, b) = (10.0_f64, 5.0_f64);
        let from = DVec3::new(10.0, 10.0, 0.0);
        let curve = Curve::Ellipse(KEllipseArc {
            ellipse: KEllipse {
                centre: [0.0, 0.0],
                major_radius: a,
                minor_radius: b,
                major_axis: [1.0, 0.0],
            },
            start_parameter: 0.0,
            end_parameter: TAU,
        });
        let expected = kernel::geom2d::tangent_from(&curve, [from.x, from.y]);
        assert_eq!(expected.len(), 2, "an outside point has two tangents to a full ellipse");
        for tangent in &expected {
            let [x, y] = tangent.point;
            assert!(((x / a).powi(2) + (y / b).powi(2) - 1.0).abs() < 1e-9, "on the ellipse");
            // The tangent line at (x, y) has normal (x/a^2, y/b^2) and passes through `from`.
            let along = (from.x - x) * x / (a * a) + (from.y - y) * y / (b * b);
            assert!(along.abs() < 1e-9, "the reference lies on the tangent line: {along}");
        }

        let wire = WireModel {
            points: (0..=64)
                .map(|i| {
                    let t = i as f64 / 64.0 * TAU;
                    [(a * t.cos()) as f32, (b * t.sin()) as f32, 0.0]
                })
                .collect(),
            aabb: [-10.0, -5.0, 10.0, 5.0],
            tangent_geoms: vec![TangentGeom::PlanarEllipse {
                center: [0.0, 0.0, 0.0],
                major_axis: [a, 0.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                minor_axis_ratio: b / a,
                start_param: 0.0,
                end_param: TAU,
            }],
            ..Default::default()
        };
        let wires = vec![wire];
        let view_rot = Mat4::from_scale(Vec3::new(0.005, 0.005, 1.0));
        let bounds = Rectangle { x: 0.0, y: 0.0, width: 1000.0, height: 1000.0 };
        let eye = DVec3::ZERO;
        let mut snapper = Snapper::default();
        snapper.snap_enabled = true;
        snapper.enabled = [SnapType::Tangent].into_iter().collect();
        snapper.from_point = Some(from);
        for tangent in &expected {
            let cursor = DVec3::new(tangent.point[0], tangent.point[1], 0.0);
            let screen = world_to_screen(cursor, view_rot, eye, bounds);
            let hit = snapper
                .snap(
                    cursor,
                    screen,
                    wires.as_slice(),
                    view_rot,
                    eye,
                    bounds,
                    DVec3::ZERO,
                    (DVec3::X, DVec3::Y, DVec3::Z),
                    None,
                )
                .expect("the tangent point under the cursor is offered");
            assert_eq!(hit.snap_type, SnapType::Tangent);
            assert!(
                (hit.world - cursor).length() < 1e-6,
                "snapped to {:?}, expected {:?}",
                hit.world,
                cursor
            );
        }
    }

    #[test]
    fn test_ellipse_arc_tangent_snap_ignores_break() {
        use std::f64::consts::PI;
        let mut snapper = Snapper::default();
        snapper.snap_enabled = true;
        snapper.enabled = [SnapType::Tangent].into_iter().collect();

        // Upper semi-ellipse: center at (0, 0), a = 100, b = 50, theta from 0 to PI
        let center = [0.0, 0.0, 0.0];
        let major_axis = [100.0, 0.0, 0.0];
        let normal = [0.0, 0.0, 1.0];
        let minor_axis_ratio = 0.5;
        let start_param = 0.0;
        let end_param = PI;

        // Sample points along the upper semi-ellipse (0..PI)
        let mut points = Vec::new();
        let segments = 32;
        for i in 0..=segments {
            let t = (i as f64 / segments as f64) * PI;
            points.push([(100.0 * t.cos()) as f32, (50.0 * t.sin()) as f32, 0.0]);
        }

        let ellipse_arc = WireModel {
            points,
            aabb: [-100.0, -50.0, 100.0, 50.0],
            tangent_geoms: vec![TangentGeom::PlanarEllipse {
                center,
                major_axis,
                normal,
                minor_axis_ratio,
                start_param,
                end_param,
            }],
            ..Default::default()
        };
        let wires = vec![ellipse_arc];

        let view_rot = Mat4::from_scale(Vec3::new(0.005, 0.005, 1.0));
        let bounds = Rectangle { x: 0.0, y: 0.0, width: 1000.0, height: 1000.0 };
        let eye = DVec3::ZERO;

        // 1. Cursor hovering directly over the drawn arc near apex (0, 50, 0)
        let cursor_world_arc = DVec3::new(0.0, 50.0, 0.0);
        let cursor_screen_arc = world_to_screen(cursor_world_arc, view_rot, eye, bounds);
        let res_arc = snapper.snap(
            cursor_world_arc,
            cursor_screen_arc,
            wires.as_slice(),
            view_rot,
            eye,
            bounds,
            DVec3::ZERO,
            (DVec3::X, DVec3::Y, DVec3::Z),
            None,
        );
        assert!(res_arc.is_some(), "cursor near valid ellipse arc must snap to tangent");
        let snap = res_arc.unwrap();
        assert_eq!(snap.snap_type, SnapType::Tangent);
        assert!((snap.world.y - 50.0).abs() < 1.0);

        // 2. Cursor hovering over the break at (0, -50, 0)
        let cursor_world_break = DVec3::new(0.0, -50.0, 0.0);
        let cursor_screen_break = world_to_screen(cursor_world_break, view_rot, eye, bounds);
        let res_break = snapper.snap(
            cursor_world_break,
            cursor_screen_break,
            wires.as_slice(),
            view_rot,
            eye,
            bounds,
            DVec3::ZERO,
            (DVec3::X, DVec3::Y, DVec3::Z),
            None,
        );
        assert!(res_break.is_none(), "cursor over ellipse arc break must NOT snap to tangent");
    }
}

/// F2 slices S2 and S4: exact curve snaps and geometric centres, driven through
/// the real owners: entities tessellated by `tessellate` into the wires the
/// viewport hands `Snapper::snap`, never hand-built display chords.
#[cfg(test)]
mod f2_exact_curve_tests {
    use super::*;
    use codec::entities::lwpolyline::LwVertex;
    use codec::entities::{
        Arc as ArcEnt, Circle as CircleEnt, Ellipse as EllipseEnt, Line as LineEnt, LwPolyline,
        Spline,
    };
    use codec::types::{Vector2, Vector3};
    use codec::EntityType;
    use std::f64::consts::{PI, TAU};

    /// Plan view: 50 world units across 1000 px, so one unit is 10 px and the 15 px aperture 1.5 units.
    fn plan_view() -> (Mat4, DVec3, Rectangle) {
        (
            Mat4::from_scale(Vec3::splat(1.0 / 50.0)),
            DVec3::new(0.0, 0.0, 500.0),
            Rectangle {
                x: 0.0,
                y: 0.0,
                width: 1000.0,
                height: 1000.0,
            },
        )
    }

    fn snapper_with(types: &[SnapType]) -> Snapper {
        let mut snapper = Snapper::default();
        snapper.snap_enabled = true;
        snapper.enabled = types.iter().copied().collect();
        snapper
    }

    fn snap_in<W: WireSource + ?Sized>(
        snapper: &Snapper,
        wires: &W,
        cursor: DVec3,
        (view, eye, bounds): (Mat4, DVec3, Rectangle),
    ) -> Option<SnapResult> {
        let screen = world_to_screen(cursor, view, eye, bounds);
        snapper.snap(
            cursor,
            screen,
            wires,
            view,
            eye,
            bounds,
            DVec3::ZERO,
            (DVec3::X, DVec3::Y, DVec3::Z),
            None,
        )
    }

    fn snap_plan<W: WireSource + ?Sized>(
        snapper: &Snapper,
        wires: &W,
        cursor: DVec3,
    ) -> Option<SnapResult> {
        snap_in(snapper, wires, cursor, plan_view())
    }

    /// The same wires through the spatial index the viewport snaps against, which
    /// answers from segment and key-vertex references rather than a plain scan.
    fn indexed(
        wires: Vec<WireModel>,
    ) -> crate::scene::pick::interaction_index::InteractionCandidates {
        let index = crate::scene::pick::interaction_index::InteractionIndex::build(&wires);
        index.query_xy(crate::scene::resident::ResidentWires::new(std::sync::Arc::new(wires)), [-200.0, -200.0, 200.0, 200.0])
    }

    /// The wires one entity tessellates into, through the production path.
    fn wires_of(entity: EntityType) -> Vec<WireModel> {
        let document = codec::CadDocument::new();
        crate::scene::convert::tessellate::tessellate(
            &document,
            codec::types::Handle::new(1),
            &entity,
            false,
            [1.0, 1.0, 1.0, 1.0],
            0.0,
            [0.0; 8],
            1.0,
            1.0,
            None,
            None,
            [0.0, 0.0, 0.0, 1.0],
            false,
        )
    }

    fn circle_entity(cx: f64, cy: f64, radius: f64) -> EntityType {
        let mut circle = CircleEnt::default();
        circle.center = Vector3::new(cx, cy, 0.0);
        circle.radius = radius;
        EntityType::Circle(circle)
    }

    fn line_entity(a: [f64; 3], b: [f64; 3]) -> EntityType {
        let mut line = LineEnt::default();
        line.start = Vector3::new(a[0], a[1], a[2]);
        line.end = Vector3::new(b[0], b[1], b[2]);
        EntityType::Line(line)
    }

    fn polyline_entity(vertices: Vec<LwVertex>, closed: bool) -> EntityType {
        let mut polyline = LwPolyline::default();
        polyline.normal = Vector3::new(0.0, 0.0, 1.0);
        polyline.is_closed = closed;
        polyline.vertices = vertices;
        EntityType::LwPolyline(polyline)
    }

    /// A rational quadratic circle of `radius` about `(cx, cy)`, as a SPLINE.
    fn circle_spline(cx: f64, cy: f64, radius: f64, closed: bool) -> EntityType {
        let s = std::f64::consts::FRAC_1_SQRT_2;
        let controls = [
            (1.0, 0.0),
            (1.0, 1.0),
            (0.0, 1.0),
            (-1.0, 1.0),
            (-1.0, 0.0),
            (-1.0, -1.0),
            (0.0, -1.0),
            (1.0, -1.0),
            (1.0, 0.0),
        ];
        let mut spline = Spline::default();
        spline.degree = 2;
        spline.control_points = controls
            .iter()
            .map(|&(x, y)| Vector3::new(cx + radius * x, cy + radius * y, 0.0))
            .collect();
        spline.weights = vec![1.0, s, 1.0, s, 1.0, s, 1.0, s, 1.0];
        spline.knots = vec![
            0.0, 0.0, 0.0, 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0, 1.0,
        ];
        spline.flags.rational = true;
        spline.flags.closed = closed;
        spline.normal = Vector3::new(0.0, 0.0, 1.0);
        EntityType::Spline(spline)
    }

    fn assert_near(actual: DVec3, expected: DVec3, tolerance: f64) {
        assert!(
            (actual - expected).length() < tolerance,
            "snapped to {actual:?}, expected {expected:?}"
        );
    }

    /// A cursor `offset` world units along +X from `on`, in the plan view.
    fn cursor_near(on: DVec3, offset: f64) -> DVec3 {
        on + DVec3::new(offset, 0.0, 0.0)
    }

    #[test]
    fn f2_nearest_on_a_circle_is_exactly_on_the_circle() {
        let wires = wires_of(circle_entity(0.0, 0.0, 20.0));
        let snapper = snapper_with(&[SnapType::Nearest]);
        for angle in [0.3_f64, 1.1, 2.7, 4.0, 5.9] {
            let direction = DVec3::new(angle.cos(), angle.sin(), 0.0);
            let hit = snap_plan(&snapper, &wires, direction * 20.4).expect("nearest on circle");
            assert_eq!(hit.snap_type, SnapType::Nearest);
            assert!(
                (hit.world.length() - 20.0).abs() < 1e-9,
                "radius {} at angle {angle}",
                hit.world.length()
            );
            assert!(
                (hit.world.normalize() - direction).length() < 1e-9,
                "{:?}",
                hit.world
            );
        }
    }

    #[test]
    fn f2_nearest_on_a_bulged_polyline_arc_is_exactly_on_the_arc() {
        // Bulge 1 from (-20, 0) to (20, 0): the lower half of the circle about the origin.
        let wires = wires_of(polyline_entity(
            vec![
                LwVertex::with_bulge(Vector2::new(-20.0, 0.0), 1.0),
                LwVertex::from_coords(20.0, 0.0),
            ],
            false,
        ));
        let snapper = snapper_with(&[SnapType::Nearest]);
        for angle in [-0.6_f64, -1.2, -2.4] {
            let direction = DVec3::new(angle.cos(), angle.sin(), 0.0);
            let hit = snap_plan(&snapper, &wires, direction * 20.4).expect("nearest on arc");
            assert!(
                (hit.world.length() - 20.0).abs() < 1e-9,
                "radius {} at angle {angle}",
                hit.world.length()
            );
            assert!(
                (hit.world.normalize() - direction).length() < 1e-9,
                "{:?}",
                hit.world
            );
        }
    }

    #[test]
    fn f2_nearest_on_a_spline_is_exactly_on_the_curve() {
        let wires = wires_of(circle_spline(0.0, 0.0, 20.0, false));
        let snapper = snapper_with(&[SnapType::Nearest]);
        for angle in [0.4_f64, 2.2, 4.5] {
            let direction = DVec3::new(angle.cos(), angle.sin(), 0.0);
            let hit = snap_plan(&snapper, &wires, direction * 20.4).expect("nearest on spline");
            assert!(
                (hit.world.length() - 20.0).abs() < 1e-7,
                "radius {} at angle {angle}",
                hit.world.length()
            );
        }
    }

    #[test]
    fn f2_midpoint_of_a_bulge_one_segment_is_the_arc_midpoint() {
        // The semicircle's midpoint is (0, -20); the chord's midpoint is the origin.
        let wires = wires_of(polyline_entity(
            vec![
                LwVertex::with_bulge(Vector2::new(-20.0, 0.0), 1.0),
                LwVertex::from_coords(20.0, 0.0),
            ],
            false,
        ));
        let snapper = snapper_with(&[SnapType::Midpoint]);
        let hit = snap_plan(&snapper, &wires, DVec3::new(0.0, -20.2, 0.0)).expect("midpoint");
        assert_eq!(hit.snap_type, SnapType::Midpoint);
        assert_near(hit.world, DVec3::new(0.0, -20.0, 0.0), 1e-9);
    }

    #[test]
    fn f2_midpoint_of_an_elliptical_arc_is_the_parameter_midpoint() {
        let mut ellipse = EllipseEnt::default();
        ellipse.center = Vector3::new(0.0, 0.0, 0.0);
        ellipse.major_axis = Vector3::new(20.0, 0.0, 0.0);
        ellipse.minor_axis_ratio = 0.5;
        ellipse.start_parameter = 0.0;
        ellipse.end_parameter = PI;
        ellipse.normal = Vector3::new(0.0, 0.0, 1.0);
        let wires = wires_of(EntityType::Ellipse(ellipse));
        let snapper = snapper_with(&[SnapType::Midpoint]);
        let hit = snap_plan(&snapper, &wires, DVec3::new(0.2, 10.0, 0.0)).expect("midpoint");
        assert_near(hit.world, DVec3::new(0.0, 10.0, 0.0), 1e-9);
    }

    #[test]
    fn f2_intersection_of_a_line_with_a_spline_is_the_exact_root() {
        // y = 5 meets the circle of radius 20 at x = ±sqrt(375).
        let mut wires = wires_of(circle_spline(0.0, 0.0, 20.0, false));
        wires.extend(wires_of(line_entity([-30.0, 5.0, 0.0], [30.0, 5.0, 0.0])));
        let snapper = snapper_with(&[SnapType::Intersection]);
        let root = 375.0_f64.sqrt();
        let hit =
            snap_plan(&snapper, &wires, DVec3::new(root + 0.1, 5.0, 0.0)).expect("intersection");
        assert_eq!(hit.snap_type, SnapType::Intersection);
        assert_near(hit.world, DVec3::new(root, 5.0, 0.0), 1e-7);
    }

    /// SN1-003: a perpendicular foot exists only on the segment. A foot past the end
    /// of a short line is not offered; a foot on it is.
    #[test]
    fn sn1_003_perpendicular_to_a_line_is_offered_only_on_the_segment() {
        let wires = wires_of(line_entity([0.0, 0.0, 0.0], [10.0, 0.0, 0.0]));
        let snapper = snapper_with(&[SnapType::Perpendicular]);
        let mut past_the_end = snapper_with(&[SnapType::Perpendicular]);
        past_the_end.from_point = Some(DVec3::new(15.0, 3.0, 0.0));
        assert!(
            snap_plan(&past_the_end, &wires, DVec3::new(15.0, 0.0, 0.0)).is_none(),
            "a foot at (15,0) lies off the 0..10 segment"
        );
        let mut on_it = snapper;
        on_it.from_point = Some(DVec3::new(5.0, 3.0, 0.0));
        let hit = snap_plan(&on_it, &wires, DVec3::new(5.0, 0.0, 0.0)).expect("the foot on the line");
        assert_eq!(hit.snap_type, SnapType::Perpendicular);
        assert_near(hit.world, DVec3::new(5.0, 0.0, 0.0), 1e-9);
    }

    /// SN1-004: a pause on an endpoint is acquired on the move that leaves it, and
    /// keeps the edge that runs away from the endpoint, even when the leaving
    /// move's candidates no longer hold that edge.
    #[test]
    fn sn1_004_a_pause_acquired_on_leave_keeps_its_away_going_edge() {
        let near = wires_of(line_entity([0.0, 0.0, 0.0], [10.0, 0.0, 0.0]));
        let far = wires_of(line_entity([100.0, 100.0, 0.0], [110.0, 100.0, 0.0]));
        let mut snapper = snapper_with(&[SnapType::Endpoint, SnapType::Extension]);
        snapper.acquire_dwell_ms = 100;
        let (view, eye, bounds) = plan_view();
        let endpoint = snap_plan(&snapper, &near, DVec3::ZERO).expect("the endpoint");
        snapper.update_otrack_dwell(Some(endpoint), &near, view, eye, bounds, Instant::now());
        std::thread::sleep(std::time::Duration::from_millis(120));
        snapper.update_otrack_dwell(None, &far, view, eye, bounds, Instant::now());
        let index = snapper
            .tracking_points
            .iter()
            .position(|p| p.distance(DVec3::ZERO) < 1e-9)
            .expect("the endpoint is acquired on the leaving move");
        // The segment runs from the endpoint towards +X, so the extension away from
        // it runs towards -X.
        assert!(
            snapper.tracking_dirs[index]
                .iter()
                .any(|d| (*d + DVec3::X).length() < 1e-9),
            "the away-going edge is kept: {:?}",
            snapper.tracking_dirs[index]
        );
    }

    /// SN1-006: a dense field of small circles under the cursor still yields the
    /// crossing of the pair under it.
    #[test]
    fn sn1_006_a_field_of_small_circles_finds_the_crossing_under_the_cursor() {
        let mut wires = Vec::new();
        for ix in -12..12 {
            for iy in -12..13 {
                wires.extend(wires_of(circle_entity(ix as f64 * 0.2, iy as f64 * 0.2, 0.15)));
            }
        }
        let candidates = indexed(wires);
        let snapper = snapper_with(&[SnapType::Intersection]);
        // Circles of radius 0.15 at (0,0) and (0.2,0) cross at (0.1, sqrt(0.0125)).
        let crossing = DVec3::new(0.1, 0.0125_f64.sqrt(), 0.0);
        let hit = snap_plan(&snapper, &candidates, crossing).expect("the crossing");
        assert_eq!(hit.snap_type, SnapType::Intersection);
        assert_near(hit.world, crossing, 1e-6);
    }

    /// SN1-006: a set whose pair tests exceed the source budget is reported, not
    /// silently cut short.
    #[test]
    fn sn1_006_pairs_past_the_source_budget_are_reported() {
        // 800 coincident circles: about 320 thousand pair tests, past the budget.
        let mut wires = Vec::new();
        for _ in 0..800 {
            wires.extend(wires_of(circle_entity(0.0, 0.0, 0.15)));
        }
        let candidates = indexed(wires);
        let snapper = snapper_with(&[SnapType::Intersection]);
        let _ = snap_plan(&snapper, &candidates, DVec3::ZERO);
        assert!(snapper.take_work_limit_notice(), "an over-budget pair set went unreported");
    }

    /// SN1-012: an extension is offered a pixel past its endpoint whatever the
    /// drawing's units, so a point 0.02 units beyond an endpoint is 2 px away here.
    #[test]
    fn sn1_012_extension_is_offered_a_pixel_past_the_endpoint_at_any_scale() {
        let wires = wires_of(line_entity([0.0, 0.0, 0.0], [10.0, 0.0, 0.0]));
        // Extension alone: an Endpoint two pixels away would win the tie band.
        let mut snapper = snapper_with(&[SnapType::Extension]);
        snapper.acquire_tracking_point(DVec3::new(10.0, 0.0, 0.0), SnapType::Endpoint, &wires, true);
        // 100 px per unit on a 1000 px pane, the endpoint at its centre.
        let view = (
            Mat4::from_scale(Vec3::splat(0.2)),
            DVec3::new(10.0, 0.0, 500.0),
            Rectangle {
                x: 0.0,
                y: 0.0,
                width: 1000.0,
                height: 1000.0,
            },
        );
        let hit = snap_in(&snapper, &wires, DVec3::new(10.02, 0.0, 0.0), view)
            .expect("the extension a pixel past the endpoint");
        assert_eq!(hit.snap_type, SnapType::Extension);
        assert_near(hit.world, DVec3::new(10.02, 0.0, 0.0), 1e-9);
    }

    /// SN1-010: an open spline end and an elliptical-arc end extend along their
    /// tangent as a line end does, and a full ellipse has no end to extend.
    #[test]
    fn sn1_010_open_spline_and_elliptical_arc_ends_extend_along_their_tangent() {
        let view = plan_view();
        // A degree-1 spline (0,0) to (10,0), read from its exact kernel curve.
        let curve = kernel::geom2d::Curve::Nurbs(
            kernel::geom2d::NurbsCurve::new(1, vec![[0.0, 0.0], [10.0, 0.0]], vec![0.0, 0.0, 1.0, 1.0], None)
                .expect("a valid degree-1 spline"),
        );
        let spline = vec![WireModel {
            points: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
            tangent_geoms: vec![TangentGeom::PlanarCurve {
                origin: [0.0, 0.0, 0.0],
                axis_x: [1.0, 0.0, 0.0],
                axis_y: [0.0, 1.0, 0.0],
                curve,
            }],
            ..Default::default()
        }];
        let mut snapper = snapper_with(&[SnapType::Extension]);
        snapper.acquire_tracking_point(DVec3::ZERO, SnapType::Endpoint, &spline, true);
        assert_eq!(snapper.tracking_points.len(), 1, "the spline's start is acquired with OTRACK off");
        let hit = snap_in(&snapper, &spline, DVec3::new(-5.0, 0.0, 0.0), view)
            .expect("the spline's start extends along its tangent");
        assert_eq!(hit.snap_type, SnapType::Extension);
        assert_near(hit.world, DVec3::new(-5.0, 0.0, 0.0), 1e-9);

        // A half ellipse, semi-axes 4 and 2: its start (4,0) leaves downward.
        let half = vec![WireModel {
            tangent_geoms: vec![TangentGeom::PlanarEllipse {
                center: [0.0, 0.0, 0.0],
                major_axis: [4.0, 0.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                minor_axis_ratio: 0.5,
                start_param: 0.0,
                end_param: std::f64::consts::PI,
            }],
            ..Default::default()
        }];
        let mut snapper = snapper_with(&[SnapType::Extension]);
        snapper.acquire_tracking_point(DVec3::new(4.0, 0.0, 0.0), SnapType::Endpoint, &half, true);
        let hit = snap_in(&snapper, &half, DVec3::new(4.0, -5.0, 0.0), view)
            .expect("the arc's start extends along its tangent");
        assert_eq!(hit.snap_type, SnapType::Extension);
        assert_near(hit.world, DVec3::new(4.0, -5.0, 0.0), 1e-9);

        // A full ellipse has no end, so the point on it is not acquired.
        let full = vec![WireModel {
            tangent_geoms: vec![TangentGeom::PlanarEllipse {
                center: [0.0, 0.0, 0.0],
                major_axis: [4.0, 0.0, 0.0],
                normal: [0.0, 0.0, 1.0],
                minor_axis_ratio: 0.5,
                start_param: 0.0,
                end_param: std::f64::consts::TAU,
            }],
            ..Default::default()
        }];
        let mut snapper = snapper_with(&[SnapType::Extension]);
        snapper.acquire_tracking_point(DVec3::new(4.0, 0.0, 0.0), SnapType::Endpoint, &full, true);
        assert!(snapper.tracking_points.is_empty(), "a full ellipse has no end");
    }

    #[test]
    fn f2_intersection_of_a_line_through_a_circle_in_another_plane_is_found() {
        // The vertical segment pierces the XY circle at (0, -20, 0). In plan view
        // it projects to a single point, so a screen-projected sweep never sees it.
        let mut wires = wires_of(circle_entity(0.0, 0.0, 20.0));
        wires.extend(wires_of(line_entity(
            [0.0, -20.0, -10.0],
            [0.0, -20.0, 10.0],
        )));
        let snapper = snapper_with(&[SnapType::Intersection]);
        let hit = snap_plan(&snapper, &wires, DVec3::new(0.0, -20.0, 0.0))
            .expect("cross-plane intersection");
        assert_eq!(hit.snap_type, SnapType::Intersection);
        assert_near(hit.world, DVec3::new(0.0, -20.0, 0.0), 1e-9);
    }

    #[test]
    fn sn1_001_construction_ray_crossing_an_arc_is_on_the_source_curve() {
        // A construction ray at x = x0 going +Y meets an R500 arc at 200 degrees.
        // 200 degrees is not a tessellation vertex (7.5 degree steps), so the
        // display chord misses the arc by about a unit; only the source gives 1e-9.
        let angle = 200.0_f64.to_radians();
        let on_arc = DVec3::new(500.0 * angle.cos(), 500.0 * angle.sin(), 0.0);
        let wires = wires_of(arc_entity(DVec3::ZERO, 500.0, 0.0, 2.0 * PI));
        let snapper = snapper_with(&[SnapType::Intersection]);
        let view = Mat4::from_scale(Vec3::splat(1.0 / 1000.0));
        let eye = DVec3::new(0.0, 0.0, 500.0);
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 1000.0,
            height: 1000.0,
        };
        let cursor = on_arc + DVec3::new(0.5, 0.0, 0.0);
        let ray = (
            DVec3::new(on_arc.x, -1000.0, 0.0),
            DVec3::new(on_arc.x, -999.0, 0.0),
        );
        let hit = snapper
            .snap(
                cursor,
                world_to_screen(cursor, view, eye, bounds),
                &wires,
                view,
                eye,
                bounds,
                DVec3::ZERO,
                (DVec3::X, DVec3::Y, DVec3::Z),
                Some(ray),
            )
            .expect("construction-ray intersection");
        assert_eq!(hit.snap_type, SnapType::Intersection);
        assert_near(hit.world, on_arc, 1e-9);
    }

    #[test]
    fn f2_apparent_intersection_lies_on_the_source_curve_in_a_tilted_view() {
        // A 3D line through P on the circle; in this view both project through P.
        let p = DVec3::new(20.0 * 0.7_f64.cos(), 20.0 * 0.7_f64.sin(), 0.0);
        let d = DVec3::new(0.3, 0.2, 1.0).normalize();
        let mut wires = wires_of(circle_entity(0.0, 0.0, 20.0));
        wires.extend(wires_of(line_entity(
            (p - 10.0 * d).to_array(),
            (p + 10.0 * d).to_array(),
        )));
        let snapper = snapper_with(&[SnapType::ApparentIntersection]);
        let view = Mat4::from_rotation_x(0.5) * Mat4::from_scale(Vec3::splat(1.0 / 50.0));
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 1000.0,
            height: 1000.0,
        };
        let hit = snap_in(&snapper, &wires, p, (view, DVec3::ZERO, bounds))
            .expect("apparent intersection");
        assert_eq!(hit.snap_type, SnapType::ApparentIntersection);
        assert_near(hit.world, p, 1e-7);
    }

    /// A perspective view looking down at the origin from (0, 0, 400), 45 degree
    /// field, 800 by 600 pixels. Snap works on the eye-relative view, as the
    /// viewport supplies it.
    fn perspective_view() -> (Mat4, DVec3, Rectangle) {
        let eye = DVec3::new(0.0, 0.0, 400.0);
        let view = glam::camera::rh::proj::directx::perspective(
            std::f32::consts::FRAC_PI_4,
            800.0 / 600.0,
            1.0,
            5000.0,
        ) * glam::camera::rh::view::look_at_mat4(
            Vec3::ZERO,
            Vec3::new(0.0, 0.0, -400.0),
            Vec3::Y,
        );
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        };
        (view, eye, bounds)
    }

    /// Screen pixels of a world point in the perspective view, in f64.
    fn perspective_pixel(world: DVec3) -> [f64; 2] {
        let (view, eye, bounds) = perspective_view();
        crate::scene::pick::screen_map::project_view(&view, eye, bounds, world)
    }

    /// KN1-064: a nearest snap in a perspective view lands on the source arc
    /// exactly, not on one of its display chords.
    #[test]
    fn kn1_064_nearest_snap_in_perspective_is_exactly_on_the_arc() {
        let wires = wires_of(circle_entity(0.0, 0.0, 100.0));
        let snapper = snapper_with(&[SnapType::Nearest]);
        // Three units outside the arc: about 5 px, inside the osnap aperture.
        let cursor = DVec3::new(103.0 * 0.6_f64.cos(), 103.0 * 0.6_f64.sin(), 0.0);
        let hit = snap_in(&snapper, &wires, cursor, perspective_view())
            .expect("the nearest point on the arc");
        assert_eq!(hit.snap_type, SnapType::Nearest);
        assert!(hit.world.z.abs() < 1e-9, "{:?}", hit.world);
        let radius = (hit.world.x * hit.world.x + hit.world.y * hit.world.y).sqrt();
        assert!(
            (radius - 100.0).abs() < 1e-9,
            "radius {radius} is off the arc"
        );
    }

    /// KN1-061: the centre of a hatch with a circular boundary of radius 5 at
    /// (10, 10) is a geometric-centre snap, exactly at (10, 10).
    #[test]
    fn kn1_061_snap_offers_the_centre_of_a_hatch_with_a_circular_boundary() {
        use codec::entities::hatch::{BoundaryEdge, BoundaryPath, CircularArcEdge};
        let arc = |start: f64, end: f64| {
            BoundaryEdge::CircularArc(CircularArcEdge {
                center: Vector2::new(10.0, 10.0),
                radius: 5.0,
                start_angle: start,
                end_angle: end,
                counter_clockwise: true,
            })
        };
        let mut hatch = codec::entities::Hatch::new();
        hatch.normal = Vector3::UNIT_Z;
        let mut path = BoundaryPath::new();
        path.edges = vec![arc(0.0, PI), arc(PI, TAU)];
        hatch.paths = vec![path];
        let wires = wires_of(EntityType::Hatch(hatch));
        let snapper = snapper_with(&[SnapType::GeometricCenter]);
        let hit = snap_plan(&snapper, &wires, DVec3::new(10.2, 10.1, 0.0))
            .expect("the hatch offers its centre");
        assert_eq!(hit.snap_type, SnapType::GeometricCenter);
        assert_near(hit.world, DVec3::new(10.0, 10.0, 0.0), 1e-9);
    }

    /// SN1-011: in a perspective view the apparent intersection of an arc and a
    /// line is on the source arc, and it lands on the screen crossing of the two
    /// projected curves within the sag bound. The line passes through a point P
    /// of the arc, so both project through P's pixel.
    #[test]
    fn sn1_011_apparent_intersection_in_perspective_is_on_the_source_arc() {
        let p = DVec3::new(100.0 * 0.7_f64.cos(), 100.0 * 0.7_f64.sin(), 0.0);
        let d = DVec3::new(0.3, 0.2, 1.0).normalize();
        let mut wires = wires_of(circle_entity(0.0, 0.0, 100.0));
        wires.extend(wires_of(line_entity(
            (p - 10.0 * d).to_array(),
            (p + 10.0 * d).to_array(),
        )));
        let snapper = snapper_with(&[SnapType::ApparentIntersection]);
        let hit =
            snap_in(&snapper, &wires, p, perspective_view()).expect("the apparent intersection");
        assert_eq!(hit.snap_type, SnapType::ApparentIntersection);
        assert!(hit.world.z.abs() < 1e-9, "{:?}", hit.world);
        let radius = (hit.world.x * hit.world.x + hit.world.y * hit.world.y).sqrt();
        assert!(
            (radius - 100.0).abs() < 1e-9,
            "radius {radius} is off the arc"
        );
        let (got, want) = (perspective_pixel(hit.world), perspective_pixel(p));
        let miss = (got[0] - want[0]).hypot(got[1] - want[1]);
        assert!(
            miss <= 0.05,
            "the crossing is {miss} px from the projected crossing"
        );
    }

    #[test]
    fn f2_perpendicular_to_a_spline_is_exactly_on_the_curve() {
        // From (30, 5) the perpendicular foot on the circle lies along the radius.
        let from = DVec3::new(30.0, 5.0, 0.0);
        let foot = 20.0 * from.normalize();
        let wires = wires_of(circle_spline(0.0, 0.0, 20.0, false));
        let mut snapper = snapper_with(&[SnapType::Perpendicular]);
        snapper.from_point = Some(from);
        let hit = snap_plan(&snapper, &wires, cursor_near(foot, 0.1)).expect("perpendicular");
        assert_eq!(hit.snap_type, SnapType::Perpendicular);
        assert_near(hit.world, foot, 1e-7);
    }

    #[test]
    fn f2_tangent_to_an_arc_without_a_reference_point_is_on_the_arc() {
        let mut arc = ArcEnt::default();
        arc.center = Vector3::new(0.0, 0.0, 0.0);
        arc.radius = 20.0;
        arc.start_angle = 0.0;
        arc.end_angle = PI / 2.0;
        arc.normal = Vector3::new(0.0, 0.0, 1.0);
        let wires = wires_of(EntityType::Arc(arc));
        let snapper = snapper_with(&[SnapType::Tangent]);
        let direction = DVec3::new(0.5_f64.cos(), 0.5_f64.sin(), 0.0);
        let hit = snap_plan(&snapper, &wires, direction * 20.4).expect("tangent");
        assert_eq!(hit.snap_type, SnapType::Tangent);
        assert_near(hit.world, direction * 20.0, 1e-9);
    }

    /// The tangent-only pick reads the exact cursor: at UTM scale an f32 cursor
    /// moves the nearest point of the circle by about 0.1 unit, so the result
    /// must sit on the circle exactly where the f64 cursor points.
    #[test]
    fn ra5_tangent_only_pick_at_utm_scale_uses_the_exact_cursor() {
        // A 0.2-unit circle at UTM scale, viewed at 500 px per unit. The cursor
        // is 0.01 unit (5 px) outside it. An f32 cursor here is rounded to half
        // a unit, which moves its nearest point on the circle far more than 1e-6.
        let centre = DVec3::new(4_100_000.0, 2_000_000.0, 0.0);
        let wires = wires_of(circle_entity(centre.x, centre.y, 0.2));
        let snapper = snapper_with(&[SnapType::Tangent]);
        let direction = DVec3::new(0.5_f64.cos(), 0.5_f64.sin(), 0.0);
        let cursor = centre + direction * 0.21;
        let view_rot = Mat4::IDENTITY;
        let eye = DVec3::new(centre.x, centre.y, 500.0);
        let bounds = Rectangle { x: 0.0, y: 0.0, width: 1000.0, height: 1000.0 };
        let cursor_screen = world_to_screen(cursor, view_rot, eye, bounds);
        let hit = snapper
            .snap_tangent_only(cursor, cursor_screen, wires.as_slice(), view_rot, eye, bounds)
            .expect("tangent-only snap on the circle");
        assert_eq!(hit.snap_type, SnapType::Tangent);
        assert_near(hit.world, centre + direction * 0.2, 1e-6);
    }

    #[test]
    fn f2_geometric_centre_of_a_circle_is_its_centre() {
        let wires = wires_of(circle_entity(3.0, -2.0, 5.0));
        let snapper = snapper_with(&[SnapType::GeometricCenter]);
        let hit =
            snap_plan(&snapper, &wires, DVec3::new(3.1, -2.0, 0.0)).expect("geometric centre");
        assert_eq!(hit.snap_type, SnapType::GeometricCenter);
        assert_near(hit.world, DVec3::new(3.0, -2.0, 0.0), 1e-9);
    }

    #[test]
    fn f2_geometric_centre_of_an_ellipse_is_its_centre() {
        let mut ellipse = EllipseEnt::default();
        ellipse.center = Vector3::new(5.0, -3.0, 0.0);
        ellipse.major_axis = Vector3::new(10.0, 0.0, 0.0);
        ellipse.minor_axis_ratio = 0.5;
        ellipse.start_parameter = 0.0;
        ellipse.end_parameter = TAU;
        ellipse.normal = Vector3::new(0.0, 0.0, 1.0);
        let wires = wires_of(EntityType::Ellipse(ellipse));
        let snapper = snapper_with(&[SnapType::GeometricCenter]);
        let hit =
            snap_plan(&snapper, &wires, DVec3::new(5.1, -3.0, 0.0)).expect("geometric centre");
        assert_near(hit.world, DVec3::new(5.0, -3.0, 0.0), 1e-9);
    }

    #[test]
    fn f2_geometric_centre_of_a_closed_spline_is_its_area_centroid() {
        let wires = wires_of(circle_spline(7.0, -4.0, 20.0, true));
        let snapper = snapper_with(&[SnapType::GeometricCenter]);
        let hit =
            snap_plan(&snapper, &wires, DVec3::new(7.1, -4.0, 0.0)).expect("geometric centre");
        assert_near(hit.world, DVec3::new(7.0, -4.0, 0.0), 1e-7);
    }

    #[test]
    fn f2_geometric_centre_of_a_closed_polyline_with_an_arc_is_the_half_disk_centroid() {
        // Lower half-disk of radius 20: its centroid is 4r / (3π) below the chord.
        let wires = wires_of(polyline_entity(
            vec![
                LwVertex::with_bulge(Vector2::new(-20.0, 0.0), 1.0),
                LwVertex::from_coords(20.0, 0.0),
            ],
            true,
        ));
        let snapper = snapper_with(&[SnapType::GeometricCenter]);
        let expected = DVec3::new(0.0, -80.0 / (3.0 * PI), 0.0);
        let hit =
            snap_plan(&snapper, &wires, cursor_near(expected, 0.1)).expect("geometric centre");
        assert_near(hit.world, expected, 1e-9);
    }

    #[test]
    fn f2_geometric_centre_of_an_l_shape_is_its_area_centroid() {
        // Two rectangles of areas 4 and 3: centroid (9.5 / 7, 9.5 / 7).
        let vertices = [
            (0.0, 0.0),
            (4.0, 0.0),
            (4.0, 1.0),
            (1.0, 1.0),
            (1.0, 4.0),
            (0.0, 4.0),
        ]
        .into_iter()
        .map(|(x, y)| LwVertex::from_coords(x, y))
        .collect();
        let wires = wires_of(polyline_entity(vertices, true));
        let snapper = snapper_with(&[SnapType::GeometricCenter]);
        let expected = DVec3::new(9.5 / 7.0, 9.5 / 7.0, 0.0);
        let hit =
            snap_plan(&snapper, &wires, cursor_near(expected, 0.1)).expect("geometric centre");
        assert_near(hit.world, expected, 1e-9);
    }

    #[test]
    fn f2_indexed_snaps_match_the_exact_source() {
        // Through the spatial index, the same answers as the plain wire slice.
        let mut spline_and_line = wires_of(circle_spline(0.0, 0.0, 20.0, false));
        spline_and_line.extend(wires_of(line_entity([-30.0, 5.0, 0.0], [30.0, 5.0, 0.0])));
        let root = 375.0_f64.sqrt();
        let intersection = snapper_with(&[SnapType::Intersection]);
        let hit = snap_plan(
            &intersection,
            &indexed(spline_and_line),
            DVec3::new(root + 0.1, 5.0, 0.0),
        )
        .expect("indexed intersection");
        assert_eq!(hit.snap_type, SnapType::Intersection);
        assert_near(hit.world, DVec3::new(root, 5.0, 0.0), 1e-7);

        let nearest = snapper_with(&[SnapType::Nearest]);
        let direction = DVec3::new(0.3_f64.cos(), 0.3_f64.sin(), 0.0);
        let hit = snap_plan(
            &nearest,
            &indexed(wires_of(circle_entity(0.0, 0.0, 20.0))),
            direction * 20.4,
        )
        .expect("indexed nearest");
        assert!(
            (hit.world.length() - 20.0).abs() < 1e-9,
            "radius {}",
            hit.world.length()
        );
    }

    #[test]
    fn f2_indexed_cross_plane_intersection_is_found() {
        let mut wires = wires_of(circle_entity(0.0, 0.0, 20.0));
        wires.extend(wires_of(line_entity(
            [0.0, -20.0, -10.0],
            [0.0, -20.0, 10.0],
        )));
        let snapper = snapper_with(&[SnapType::Intersection]);
        let hit = snap_plan(&snapper, &indexed(wires), DVec3::new(0.0, -20.0, 0.0))
            .expect("indexed cross-plane intersection");
        assert_near(hit.world, DVec3::new(0.0, -20.0, 0.0), 1e-9);
    }

    #[test]
    fn f2_intersection_of_a_vertical_line_with_a_horizontal_line_is_found() {
        // A vertical segment projects to a point in plan, so a plan-projected test
        // never finds it crossing the horizontal segment at (0, 0, 0).
        let mut wires = wires_of(line_entity([-10.0, 0.0, 0.0], [10.0, 0.0, 0.0]));
        wires.extend(wires_of(line_entity([0.0, 0.0, -10.0], [0.0, 0.0, 10.0])));
        let snapper = snapper_with(&[SnapType::Intersection]);
        let hit =
            snap_plan(&snapper, &wires, DVec3::new(0.0, 0.0, 0.0)).expect("line-line intersection");
        assert_eq!(hit.snap_type, SnapType::Intersection);
        assert_near(hit.world, DVec3::new(0.0, 0.0, 0.0), 1e-9);
    }

    #[test]
    fn f2_nearest_on_an_ellipse_is_stationary_and_on_the_ellipse() {
        // Semi-axes 20 and 10. The nearest point to (4, 9.5) is where the cursor's
        // offset is along the normal: its tangent is orthogonal to the offset.
        let mut ellipse = EllipseEnt::default();
        ellipse.center = Vector3::new(0.0, 0.0, 0.0);
        ellipse.major_axis = Vector3::new(20.0, 0.0, 0.0);
        ellipse.minor_axis_ratio = 0.5;
        ellipse.start_parameter = 0.0;
        ellipse.end_parameter = TAU;
        ellipse.normal = Vector3::new(0.0, 0.0, 1.0);
        let wires = wires_of(EntityType::Ellipse(ellipse));
        let snapper = snapper_with(&[SnapType::Nearest]);
        let cursor = DVec3::new(4.0, 9.5, 0.0);
        let hit = snap_plan(&snapper, &wires, cursor).expect("nearest on ellipse");
        let p = hit.world;
        let on_curve = (p.x / 20.0).powi(2) + (p.y / 10.0).powi(2) - 1.0;
        assert!(on_curve.abs() < 1e-9, "off the ellipse by {on_curve}");
        let t = (p.y / 10.0).atan2(p.x / 20.0);
        let tangent = DVec3::new(-20.0 * t.sin(), 10.0 * t.cos(), 0.0);
        assert!(
            (cursor - p).normalize().dot(tangent.normalize()).abs() < 1e-9,
            "not the nearest point"
        );
    }

    /// Two candidates whose distances differ by no more than the 2 px tie band are
    /// one coincidence band: the sub-priority decides, so the endpoint keeps the
    /// 5 px slot over a 3.5 px intersection. A 2.5 px intersection is 2.5 px closer
    /// than the endpoint, outside the band, so distance decides.
    #[test]
    fn s3_snap_tie_band_is_two_pixels_of_distance() {
        let key = |sub: u8, d: f32| BandKey {
            tier: 0,
            sub,
            d2: d * d,
            depth2: 0.0,
        };
        assert_eq!(
            band_best(&[key(0, 5.0), key(1, 3.5)]),
            Some(0),
            "3.5 px intersection is inside the 2 px band of a 5 px endpoint"
        );
        assert_eq!(
            band_best(&[key(0, 5.0), key(1, 2.5)]),
            Some(1),
            "2.5 px intersection is outside the band and must win on distance"
        );
    }

    /// The band is between different kinds only. Two intersections (one kind) in a
    /// dense cluster are ranked by distance: the one under the cursor wins over a
    /// neighbour 1.14 px away, although both are inside a 2 px band.
    #[test]
    fn s3_snap_same_kind_ranks_by_distance_inside_the_band() {
        let key = |d: f32| BandKey {
            tier: 0,
            sub: 1,
            d2: d * d,
            depth2: 0.0,
        };
        assert_eq!(
            band_best(&[key(1.14), key(0.0)]),
            Some(1),
            "the candidate under the cursor must beat a 1.14 px crossing of the same kind"
        );
    }

    /// A, B and C: A and B are within the 2 px band of each other, B and C are, and A
    /// and C are not. The band is anchored on the nearest candidate (A), so B's lower
    /// sub-priority wins and C stays out. The winner is B whatever order they arrive in.
    #[test]
    fn s3_snap_band_is_anchored_on_the_nearest_candidate_in_any_order() {
        let a = BandKey {
            tier: 0,
            sub: 1,
            d2: 1.0,
            depth2: 0.0,
        };
        let b = BandKey {
            tier: 0,
            sub: 0,
            d2: 2.5 * 2.5,
            depth2: 0.0,
        };
        let c = BandKey {
            tier: 0,
            sub: 2,
            d2: 4.0 * 4.0,
            depth2: 0.0,
        };
        let orders = [
            [a, b, c],
            [a, c, b],
            [b, a, c],
            [b, c, a],
            [c, a, b],
            [c, b, a],
        ];
        for order in orders {
            let winner = band_best(&order).map(|i| order[i]);
            assert_eq!(winner, Some(b), "arrival order {order:?}");
        }
    }

    /// Coincident 3D features (same kind, same pixel) are settled by eye depth, and
    /// the outcome does not depend on arrival order.
    #[test]
    fn s3_snap_coincident_tie_goes_to_the_nearer_eye() {
        let near = BandKey {
            tier: 0,
            sub: 1,
            d2: 9.0,
            depth2: 1.0,
        };
        let far = BandKey {
            depth2: 4.0,
            ..near
        };
        assert_eq!(band_best(&[far, near]), Some(1));
        assert_eq!(band_best(&[near, far]), Some(0));
    }

    /// An unindexed drawing with more than 3000 points inside the aperture used to
    /// skip every intersection pass, so the crossing under the cursor was silently
    /// lost. The aperture-bounded pass must still find it.
    #[test]
    fn s3_unindexed_crossing_under_cursor_is_found_beside_a_long_polyline() {
        // A zigzag of 4001 vertices across x in [-200, 200]. Its one segment that
        // spans x = 0 runs from (-0.05, -0.01) to (0.05, 0.01): it crosses the
        // vertical stroke exactly at the origin.
        let vertices: Vec<LwVertex> = (0..4001)
            .map(|i| {
                LwVertex::new(Vector2::new(
                    -200.0 + 0.05 + i as f64 * 0.1,
                    if i % 2 == 0 { 0.01 } else { -0.01 },
                ))
            })
            .collect();
        let mut wires = wires_of(polyline_entity(vertices, false));
        wires.extend(wires_of(line_entity([0.0, -5.0, 0.0], [0.0, 5.0, 0.0])));
        assert!(wires.len() >= 2, "both strokes must tessellate");
        let snapper = snapper_with(&[SnapType::Intersection]);
        let hit = snap_plan(&snapper, &wires, DVec3::ZERO)
            .expect("the crossing under the cursor was skipped");
        assert_eq!(hit.snap_type, SnapType::Intersection);
        assert_near(hit.world, DVec3::ZERO, 1e-6);
    }

    /// Indexed twin: 1101 strokes all inside the aperture make the sweep ~600k pair
    /// tests, past the old 500k budget that dropped the sweep without a word. The
    /// crossing of the vertical stroke with the stroke through the cursor is the
    /// only correct answer and must still be found.
    #[test]
    fn s3_indexed_crossing_under_cursor_survives_a_dense_aperture() {
        let mut wires = Vec::new();
        for k in -550..=550 {
            let y = k as f64 * 0.0013;
            wires.extend(wires_of(line_entity([-1.0, y, 0.0], [1.0, y, 0.0])));
        }
        wires.extend(wires_of(line_entity([0.0, -1.0, 0.0], [0.0, 1.0, 0.0])));
        let candidates = indexed(wires);
        assert!(candidates.segments().is_some(), "the scene must be indexed");
        let snapper = snapper_with(&[SnapType::Intersection]);
        let hit = snap_plan(&snapper, &candidates, DVec3::ZERO)
            .expect("the dense aperture dropped the crossing under the cursor");
        assert_eq!(hit.snap_type, SnapType::Intersection);
        assert_near(hit.world, DVec3::ZERO, 1e-9);
    }

    /// A cluster past the pair-work budget cannot be swept whole. The snap reports
    /// it, once, instead of dropping the rest silently.
    #[test]
    fn s3_pair_work_past_the_budget_is_reported_not_silent() {
        // 2900 strokes inside the aperture: about 4.2 million pair tests, past the
        // budget of 4 million.
        let mut wires = Vec::new();
        for k in 0..2900 {
            let y = (k as f64 - 1450.0) * 0.0005;
            wires.extend(wires_of(line_entity([-1.0, y, 0.0], [1.0, y, 0.0])));
        }
        let candidates = indexed(wires);
        let snapper = snapper_with(&[SnapType::Intersection]);
        let _ = snap_plan(&snapper, &candidates, DVec3::ZERO);
        assert!(
            snapper.take_work_limit_notice(),
            "an over-budget intersection sweep went unreported"
        );
        assert!(
            !snapper.take_work_limit_notice(),
            "the notice is taken once, not kept"
        );
    }

    // ── F2-D: exact arc NEA, parallel from true pieces, arc extension ───────

    /// The plan view centred on `at`, so a drawing far from the origin stays in view.
    fn plan_view_at(at: DVec3) -> (Mat4, DVec3, Rectangle) {
        let (view, _, bounds) = plan_view();
        (view, DVec3::new(at.x, at.y, at.z + 500.0), bounds)
    }

    fn arc_entity(centre: DVec3, radius: f64, start: f64, end: f64) -> EntityType {
        let mut arc = ArcEnt::default();
        arc.center = Vector3::new(centre.x, centre.y, centre.z);
        arc.radius = radius;
        arc.start_angle = start;
        arc.end_angle = end;
        EntityType::Arc(arc)
    }

    fn lw_vertex(x: f64, y: f64, bulge: f64) -> codec::entities::lwpolyline::LwVertex {
        let mut vertex = codec::entities::lwpolyline::LwVertex::from_coords(x, y);
        vertex.bulge = bulge;
        vertex
    }

    /// NEA on an arc at UTM-scale coordinates is the radial foot to 1e-9. The
    /// arc's centre, radius and angles are f64 in its tangent source.
    #[test]
    fn d_arc_nearest_at_utm_scale_is_exact_to_1e9() {
        let centre = DVec3::new(1.0e6, 2.0e6, 0.0);
        let wires = wires_of(arc_entity(centre, 5.0, 0.0, PI));
        let snapper = snapper_with(&[SnapType::Nearest]);
        let view = plan_view_at(centre);
        for angle in [0.4_f64, 1.9, 2.8] {
            let dir = DVec3::new(angle.cos(), angle.sin(), 0.0);
            let hit = snap_in(&snapper, &wires, centre + dir * 5.3, view)
                .unwrap_or_else(|| panic!("no nearest snap at {angle} rad"));
            assert_eq!(hit.snap_type, SnapType::Nearest);
            let radius = (hit.world - centre).length();
            assert!(
                (radius - 5.0).abs() < 1e-9,
                "NEA radius {radius} at {angle} rad, expected 5 within 1e-9"
            );
            assert_near(hit.world, centre + dir * 5.0, 1e-9);
        }
    }

    /// A parallel reference is a straight piece's exact direction. A bulged
    /// polyline segment is an arc, which is not a parallel reference, and its
    /// tessellation chords must not stand in for its tangent.
    #[test]
    fn d_parallel_reference_is_a_straight_piece_and_never_an_arc_chord() {
        // A straight run along +X, then a semicircle (bulge 1) from (20,0) to (40,0)
        // bowing to -Y, about the centre (30,0).
        let wires = wires_of(polyline_entity(
            vec![
                lw_vertex(0.0, 0.0, 0.0),
                lw_vertex(20.0, 0.0, 1.0),
                lw_vertex(40.0, 0.0, 0.0),
            ],
            false,
        ));
        let (view, eye, bounds) = plan_view();
        let (dir, _) = nearest_segment(DVec3::new(10.0, 0.2, 0.0), &wires, view, eye, bounds, 15.0)
            .expect("the straight piece is a parallel reference");
        assert!((dir - DVec3::X).length() < 1e-12, "straight piece direction {dir:?}");

        // A point on the semicircle, at 300 degrees about (30,0).
        let on_arc = DVec3::new(35.0, -10.0 * 3f64.sqrt() / 2.0, 0.0);
        assert!(
            nearest_segment(on_arc, &wires, view, eye, bounds, 15.0).is_none(),
            "a bulge's chord was offered as a parallel reference"
        );
    }

    /// EXT from an arc end follows the arc's own circle. A point beyond the end lies
    /// on the circle, at radius 20 to 1e-9, on the ray from the centre at the cursor's
    /// angle.
    #[test]
    fn d_extension_from_an_arc_end_follows_its_circle() {
        let wires = wires_of(arc_entity(DVec3::ZERO, 20.0, 0.0, PI / 2.0));
        let mut snapper = snapper_with(&[SnapType::Extension]);
        // The arc runs from (20,0) counter-clockwise to (0,20). Acquire the start.
        snapper.acquire_tracking_point(
            DVec3::new(20.0, 0.0, 0.0),
            SnapType::Endpoint,
            &wires,
            true,
        );
        assert_eq!(
            snapper.tracking_points.len(),
            1,
            "the arc end was not acquired"
        );

        // Beyond the start the circle continues clockwise, to angles below zero.
        let angle = -30f64.to_radians();
        let cursor = DVec3::new(angle.cos(), angle.sin(), 0.0) * 20.3;
        let hit = snap_plan(&snapper, &wires, cursor).expect("extension past the arc start");
        assert_eq!(hit.snap_type, SnapType::Extension);
        let radius = hit.world.length();
        assert!((radius - 20.0).abs() < 1e-9, "left the circle: radius {radius}");
        assert_near(hit.world, DVec3::new(20.0 * angle.cos(), 20.0 * angle.sin(), 0.0), 1e-9);

        // Inside the arc's own span there is no extension from its start.
        let inside = DVec3::new(
            (PI / 4.0).cos() * 20.3,
            (PI / 4.0).sin() * 20.3,
            0.0,
        );
        assert!(
            snap_plan(&snapper, &wires, inside).is_none(),
            "an extension was offered along the arc's own span"
        );
    }

    /// The other end of the same arc extends counter-clockwise, on the same circle.
    #[test]
    fn d_extension_from_the_far_arc_end_follows_its_circle() {
        let wires = wires_of(arc_entity(DVec3::ZERO, 20.0, 0.0, PI / 2.0));
        let mut snapper = snapper_with(&[SnapType::Extension]);
        snapper.acquire_tracking_point(
            DVec3::new(0.0, 20.0, 0.0),
            SnapType::Endpoint,
            &wires,
            true,
        );
        assert_eq!(
            snapper.tracking_points.len(),
            1,
            "the arc end was not acquired"
        );
        let angle = 120f64.to_radians();
        let cursor = DVec3::new(angle.cos(), angle.sin(), 0.0) * 20.3;
        let hit = snap_plan(&snapper, &wires, cursor).expect("extension past the arc end");
        assert_eq!(hit.snap_type, SnapType::Extension);
        assert!(((hit.world.length()) - 20.0).abs() < 1e-9, "left the circle: {:?}", hit.world);
        assert_near(hit.world, DVec3::new(20.0 * angle.cos(), 20.0 * angle.sin(), 0.0), 1e-9);
    }

    /// EXT from a bulged polyline's arc end follows that arc's circle, not its chord.
    #[test]
    fn d_extension_from_a_bulged_polyline_end_follows_its_arc() {
        // A semicircle from (20,0) to (40,0) about (30,0), counter-clockwise, so its
        // end (40,0) extends upward along the circle.
        let wires = wires_of(polyline_entity(
            vec![lw_vertex(20.0, 0.0, 1.0), lw_vertex(40.0, 0.0, 0.0)],
            false,
        ));
        let mut snapper = snapper_with(&[SnapType::Extension]);
        snapper.acquire_tracking_point(
            DVec3::new(40.0, 0.0, 0.0),
            SnapType::Endpoint,
            &wires,
            true,
        );
        assert_eq!(
            snapper.tracking_points.len(),
            1,
            "the bulge end was not acquired"
        );
        let angle = 60f64.to_radians();
        let cursor = DVec3::new(30.0 + 10.3 * angle.cos(), 10.3 * angle.sin(), 0.0);
        let hit = snap_plan(&snapper, &wires, cursor).expect("extension past the bulge end");
        assert_eq!(hit.snap_type, SnapType::Extension);
        let radius = (hit.world - DVec3::new(30.0, 0.0, 0.0)).length();
        assert!((radius - 10.0).abs() < 1e-9, "left the arc's circle: radius {radius}");
        assert_near(
            hit.world,
            DVec3::new(30.0 + 10.0 * angle.cos(), 10.0 * angle.sin(), 0.0),
            1e-9,
        );
    }

    /// A line's EXT is its exact direction: beyond its end the ray is the segment's
    /// own line, to 1e-9.
    #[test]
    fn d_extension_from_a_line_end_is_exact_along_the_line() {
        let wires = wires_of(line_entity([0.0, 0.0, 0.0], [3.0, 4.0, 0.0]));
        let mut snapper = snapper_with(&[SnapType::Extension]);
        snapper.acquire_tracking_point(DVec3::new(3.0, 4.0, 0.0), SnapType::Endpoint, &wires, true);
        // A cursor 0.01 off the line, across it: its foot on the line is (6,8).
        let cursor = DVec3::new(6.0, 8.0, 0.0) + DVec3::new(-0.008, 0.006, 0.0);
        let hit = snap_plan(&snapper, &wires, cursor).expect("extension past the line end");
        assert_eq!(hit.snap_type, SnapType::Extension);
        assert_near(hit.world, DVec3::new(6.0, 8.0, 0.0), 1e-9);
    }
}

#[cfg(test)]
mod ra3_tracking_identity_tests {
    use super::*;

    fn wires() -> Vec<WireModel> {
        Vec::new()
    }

    /// Two endpoints half a unit apart are two tracking points at a grid
    /// spacing of 10 (metres at GRIDUNIT 10): the window is identity, not a
    /// fraction of the grid.
    #[test]
    fn endpoints_half_a_unit_apart_are_both_acquired_at_grid_ten() {
        let mut s = Snapper { grid_spacing: 10.0, ..Snapper::default() };
        let wires = wires();
        s.toggle_tracking_point(DVec3::new(0.0, 0.0, 0.0), SnapType::Endpoint, wires.as_slice(), false);
        s.toggle_tracking_point(DVec3::new(0.5, 0.0, 0.0), SnapType::Endpoint, wires.as_slice(), false);
        assert_eq!(s.tracking_points.len(), 2, "{:?}", s.tracking_points);
    }

    /// Floating-point residue of the same point still matches it, so acquiring
    /// it again releases it.
    #[test]
    fn the_same_point_with_float_residue_releases_its_acquisition() {
        let mut s = Snapper { grid_spacing: 10.0, ..Snapper::default() };
        let wires = wires();
        let p = DVec3::new(4_100_000.25, 2_000_000.5, 0.0);
        s.toggle_tracking_point(p, SnapType::Endpoint, wires.as_slice(), false);
        s.toggle_tracking_point(p + DVec3::new(1e-12, 0.0, 0.0), SnapType::Endpoint, wires.as_slice(), false);
        assert!(s.tracking_points.is_empty(), "{:?}", s.tracking_points);
    }
}

#[cfg(test)]
mod ra5_tracking_direction_tests {
    use super::*;

    /// A straight wire from `a` to `b`, in small exact coordinates.
    fn segment(a: [f32; 3], b: [f32; 3]) -> WireModel {
        WireModel {
            points: vec![a, b],
            ..Default::default()
        }
    }

    /// Eight segments meet at the origin. All eight rays are tracked: the scan
    /// no longer stops at six.
    #[test]
    fn a_point_where_eight_segments_meet_keeps_all_eight_directions() {
        let ends = [
            [1.0_f32, 0.0],
            [1.0, 1.0],
            [0.0, 1.0],
            [-1.0, 1.0],
            [-1.0, 0.0],
            [-1.0, -1.0],
            [0.0, -1.0],
            [1.0, -1.0],
        ];
        let wires: Vec<WireModel> = ends
            .iter()
            .map(|e| segment([0.0, 0.0, 0.0], [e[0] * 10.0, e[1] * 10.0, 0.0]))
            .collect();
        let (edges, _, _) = tracking_dirs_at(DVec3::ZERO, wires.as_slice());
        assert_eq!(edges.len(), 8, "{edges:?}");
    }

    /// Two segments that lean a fraction of a degree apart are two directions.
    /// Only exact parallels merge.
    #[test]
    fn segments_a_fraction_of_a_degree_apart_are_two_directions() {
        let tenth = 0.01745_f32; // tan(0.1 degrees) * 10, to f32 precision
        let wires = vec![
            segment([0.0, 0.0, 0.0], [10.0, 0.0, 0.0]),
            segment([0.0, 0.0, 0.0], [10.0, tenth, 0.0]),
        ];
        let (edges, _, _) = tracking_dirs_at(DVec3::ZERO, wires.as_slice());
        assert_eq!(edges.len(), 2, "{edges:?}");
    }

    /// Collinear segments that point the same way are one direction.
    #[test]
    fn exactly_parallel_segments_in_one_direction_are_one_direction() {
        let wires = vec![
            segment([0.0, 0.0, 0.0], [10.0, 0.0, 0.0]),
            segment([0.0, 0.0, 0.0], [5.0, 0.0, 0.0]),
        ];
        let (edges, _, _) = tracking_dirs_at(DVec3::ZERO, wires.as_slice());
        assert_eq!(edges.len(), 1, "{edges:?}");
    }
}

#[cfg(test)]
mod ra4_grid_origin_tests {
    use super::*;

    /// A UCS origin at UTM scale keeps its exact lattice. An f32 origin rounds
    /// 4100000.1 to 4100000.0, so the snapped grid point must be the exact
    /// origin plus one cell in each axis.
    #[test]
    fn grid_snap_at_utm_scale_keeps_the_f64_origin() {
        let mut s = Snapper::default();
        s.grid_snap_on = true;
        s.snap_enabled = false;
        s.snap_spacing_x = 0.25;
        s.snap_spacing_y = 0.25;
        s.osnap_radius_px = 15.0;
        let origin = DVec3::new(4_100_000.1, 2_000_000.3, 0.0);
        let view_rot = Mat4::IDENTITY;
        let eye = DVec3::new(origin.x, origin.y, 500.0);
        let bounds = Rectangle { x: 0.0, y: 0.0, width: 1000.0, height: 1000.0 };
        let wires: Vec<WireModel> = Vec::new();
        let cursor_world = origin + DVec3::new(0.3, 0.2, 0.0);
        let cursor_screen = world_to_screen(cursor_world, view_rot, eye, bounds);
        let res = s
            .snap(
                cursor_world,
                cursor_screen,
                &wires,
                view_rot,
                eye,
                bounds,
                origin,
                (DVec3::X, DVec3::Y, DVec3::Z),
                None,
            )
            .expect("grid snap must lock");
        assert_eq!(res.snap_type, SnapType::Grid);
        let expected = origin + DVec3::new(0.25, 0.25, 0.0);
        assert!(res.world.abs_diff_eq(expected, 1e-6), "{:?}", res.world);
    }
}

#[cfg(test)]
mod w20c_snap_base_tests {
    use super::*;

    /// SNAPBASE moves the grid that grid snap rounds to. With spacing 0.1 and the
    /// UCS origin at zero, a cursor at (0.12, 0.12) locks to (0.1, 0.1). With the
    /// base at (0.05, 0.05) the same cursor locks to (0.15, 0.15). The grid stays
    /// within 0.15 units of the eye so every grid point is inside the pane.
    #[test]
    fn snap_base_moves_the_snap_grid_origin() {
        let mut s = Snapper::default();
        s.grid_snap_on = true;
        s.snap_enabled = false;
        s.snap_spacing_x = 0.1;
        s.snap_spacing_y = 0.1;
        s.osnap_radius_px = 15.0;
        let view_rot = Mat4::IDENTITY;
        let eye = DVec3::new(0.0, 0.0, 500.0);
        let bounds = Rectangle { x: 0.0, y: 0.0, width: 1000.0, height: 1000.0 };
        let wires: Vec<WireModel> = Vec::new();
        let cursor = DVec3::new(0.12, 0.12, 0.0);
        let cursor_screen = world_to_screen(cursor, view_rot, eye, bounds);
        let grid_point = |s: &Snapper| {
            s.snap(
                cursor,
                cursor_screen,
                &wires,
                view_rot,
                eye,
                bounds,
                DVec3::ZERO,
                (DVec3::X, DVec3::Y, DVec3::Z),
                None,
            )
            .map(|hit| hit.world)
        };
        let no_base = grid_point(&s).expect("grid snap locks");
        assert!(no_base.abs_diff_eq(DVec3::new(0.1, 0.1, 0.0), 1e-9), "no base: the UCS origin {no_base:?}");
        s.snap_base = Some(DVec3::new(0.05, 0.05, 0.0));
        let based = grid_point(&s).expect("grid snap locks");
        assert!(based.abs_diff_eq(DVec3::new(0.15, 0.15, 0.0), 1e-9), "the base starts the grid {based:?}");
    }
}
