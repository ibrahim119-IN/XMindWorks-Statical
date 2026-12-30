//! Pick decisions on the exact source curve.
//!
//! A wire's display tessellation is a set of f32 chords, and a chord lies
//! inside a bulging arc. A window that the arc leaves can still hold every
//! chord, and a crossing box can miss a bulge that enters between two chords.
//! So where an entity has an exact planar curve and its wire carries nothing
//! but that curve, the answer is decided here on the curve projected to screen
//! in f64. Every other wire answers `None` and keeps the tessellated test.
//!
//! There is one decision per gesture shape ([`Region`]) and one for a click
//! ([`ScreenPicks::click_distance`]); both read the curve through
//! [`ScreenPicks`], so the selection paths cannot drift apart.

use glam::{DVec3, Mat4};
use iced::{Point, Rectangle};
use kernel::geom2d::{
    analytic_curve_bounds, contains, distance_to, inside_spans, intersect, Curve, Extent, Line,
    Polyline, PolylineVertex, Tolerance,
};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use codec::EntityType;

use crate::entities::curve::{entity_curve, outer_bounds};
use crate::scene::model::wire_model::{TangentGeom, WireModel};
use crate::scene::pick::interaction_index::{wire_aabb_pad, CandidateWire, WireSource};
use crate::scene::pick::screen_map::{
    plan_projection, project_in_front, project_view, sample_projected, screen_map,
};
use crate::scene::Scene;

/// Two places closer than this, in pixels, are one place. Screen geometry is
/// in pixels, so this is a sub-millionth of a pixel.
const SCREEN_TOLERANCE_PX: f64 = 1e-6;

/// A width at or below this is no width, as the tessellation reads it.
const WIDTH_EPSILON: f64 = 1e-9;

/// Farther than this, in pixels, from the cursor no pick can reach: the pick
/// aperture and a line's half width are both far smaller.
const PICK_REACH_PX: f64 = 128.0;

thread_local! {
    // Scene geometry epochs are globally unique, including new scenes. Build
    // the renderer's name fallback once per epoch, never once per hover.
    static MLINE_STYLE_NAMES: std::cell::RefCell<(u64, HashMap<String, codec::Handle>)> =
        std::cell::RefCell::new((u64::MAX, HashMap::default()));
}

/// A selection gesture's screen shape, built once and tested against every
/// candidate wire.
pub(crate) enum Region {
    /// A box, corner to corner, in pixels. A window takes a curve whose exact
    /// bounds lie inside it; a crossing takes a curve with any part inside, or
    /// any crossing of an edge.
    Box {
        min: [f64; 2],
        max: [f64; 2],
        crossing: bool,
    },
    /// A closed polygon as its edges. A window takes a curve lying inside it; a
    /// crossing takes a curve inside it or touching its boundary.
    Polygon {
        edges: Vec<Curve>,
        extent: [f64; 4],
        crossing: bool,
    },
    /// An open fence as its legs. A curve it crosses is taken.
    Fence { legs: Vec<Curve>, extent: [f64; 4] },
}

impl Region {
    /// A box from two corners, in pane pixels. The caller has already clamped
    /// it to the pane.
    pub(crate) fn boxed(a: Point, b: Point, crossing: bool) -> Self {
        Self::Box {
            min: [a.x.min(b.x) as f64, a.y.min(b.y) as f64],
            max: [a.x.max(b.x) as f64, a.y.max(b.y) as f64],
            crossing,
        }
    }

    /// A closed polygon through `points`, in pane pixels.
    pub(crate) fn polygon(points: &[Point], crossing: bool) -> Self {
        let pts = to_f64(points);
        Self::Polygon {
            edges: closed_edges(&pts),
            extent: extent_of(&pts),
            crossing,
        }
    }

    /// An open fence through `points`, in pane pixels.
    pub(crate) fn fence(points: &[Point]) -> Self {
        let pts = to_f64(points);
        Self::Fence {
            legs: open_edges(&pts),
            extent: extent_of(&pts),
        }
    }

    /// The answer when a wire box `bx`, in screen pixels, settles the region
    /// on its own, or `None` when the curve has to be measured.
    fn settles_box(&self, bx: [f64; 4], pane: [f64; 2]) -> Option<bool> {
        match self {
            Self::Box { min, max, .. } => {
                let extent = [min[0], min[1], max[0], max[1]];
                if !overlaps(bx, extent) {
                    return Some(false);
                }
                (within(bx, extent) && within(bx, [0.0, 0.0, pane[0], pane[1]])).then_some(true)
            }
            Self::Polygon { extent, .. } | Self::Fence { extent, .. } => {
                (!overlaps(bx, *extent)).then_some(false)
            }
        }
    }

    /// Whether the region takes a wire whose screen curve is `curve`. `pane`
    /// is the pane's size; a window needs the whole curve on the pane, as the
    /// tessellated window does.
    ///
    /// Outer bounds decide what they can: a curve lies within its outer bound,
    /// so a bound inside the region settles a window, and a bound that misses
    /// the region settles a crossing. Only the rest is measured exactly.
    fn takes(&self, curve: &Curve, pane: [f64; 2]) -> bool {
        let tolerance = Tolerance::new(SCREEN_TOLERANCE_PX);
        let frame = [0.0, 0.0, pane[0], pane[1]];
        match self {
            Self::Box {
                min,
                max,
                crossing: false,
            } => {
                let extent = [min[0], min[1], max[0], max[1]];
                let inside = |b: [f64; 4]| within(b, extent) && within(b, frame);
                match outer_bounds(curve) {
                    Some(outer) if inside(outer) => true,
                    // No hull (a weight that is not positive) or a hull that
                    // leaves the box: the exact bounds decide.
                    _ => exact_bounds(curve).is_some_and(inside),
                }
            }
            Self::Box {
                min,
                max,
                crossing: true,
            } => {
                let extent = [min[0], min[1], max[0], max[1]];
                let edges = box_edges(*min, *max);
                match outer_bounds(curve) {
                    Some(outer) if !overlaps(outer, extent) => false,
                    Some(outer) if within(outer, extent) => true,
                    _ => touches_area(curve, &edges, tolerance),
                }
            }
            Self::Polygon {
                edges,
                extent,
                crossing: false,
            } => {
                // An unbounded curve has no extent to lie inside.
                curve.extent() == Extent::Bounded
                    && exact_bounds(curve).is_some_and(|b| {
                        within(b, *extent)
                            && within(b, frame)
                            && lies_inside(curve, edges, tolerance)
                    })
            }
            Self::Polygon {
                edges,
                extent,
                crossing: true,
            } => may_touch(outer_bounds(curve), *extent) && touches_area(curve, edges, tolerance),
            Self::Fence { legs, extent } => {
                may_touch(outer_bounds(curve), *extent)
                    && legs
                        .iter()
                        .any(|leg| !intersect(curve, leg, tolerance).is_empty())
            }
        }
    }
}

/// The exact answers for the candidate wires that have one.
pub(crate) struct ExactAnswers<'a> {
    /// Names the region takes on their exact curve, each once: an entity with
    /// several wires is one name, as the tessellated test reports it.
    pub(crate) taken: Vec<&'a str>,
    /// The names already in `taken`.
    taken_names: HashSet<&'a str>,
    /// Every wire whose answer came from its exact curve. The tessellated tests
    /// leave these alone, so a wire is decided once.
    pub(crate) decided: HashSet<&'a str>,
}

impl<'a> ExactAnswers<'a> {
    /// Decides every candidate wire in `wires` that has an exact curve under
    /// `region`. Without `picks` nothing is decided.
    pub(crate) fn of<W: WireSource + ?Sized>(
        wires: &'a W,
        picks: Option<&ScreenPicks<'_>>,
        region: &Region,
    ) -> Self {
        let mut answers = Self {
            taken: Vec::new(),
            taken_names: HashSet::default(),
            decided: HashSet::default(),
        };
        let Some(picks) = picks else {
            return answers;
        };
        for wire in wires.iter() {
            if wire.metadata().snap_only {
                continue;
            }
            let Some(takes) = picks.region_takes(&wire, region) else {
                continue;
            };
            answers.decided.insert(wire.source_name());
            if takes && answers.taken_names.insert(wire.source_name()) {
                answers.taken.push(wire.source_name());
            }
        }
        answers
    }
}

/// The screen view a pick is taken in: the scene, the view matrix the caller
/// draws with, the eye and the pane.
pub struct ScreenPicks<'a> {
    scene: &'a Scene,
    view: Mat4,
    eye: DVec3,
    bounds: Rectangle,
}

impl<'a> ScreenPicks<'a> {
    pub(crate) fn new(scene: &'a Scene, view: Mat4, eye: DVec3, bounds: Rectangle) -> Self {
        Self {
            scene,
            view,
            eye,
            bounds,
        }
    }

    /// Whether `region` takes `wire`, decided on its exact curve. `None` when
    /// the wire has no exact curve in this view and keeps the tessellated test.
    pub(crate) fn region_takes(&self, wire: &CandidateWire, region: &Region) -> Option<bool> {
        let entity = self.exact_entity(wire)?;
        let pane = [self.bounds.width as f64, self.bounds.height as f64];
        if let Some(answer) = self.box_answer(wire, entity, region, pane) {
            return Some(answer);
        }
        let curve = self.screen_curve(entity)?;
        Some(region.takes(&curve, pane))
    }

    /// The distance in pixels from `cursor` to `wire`'s exact curve. A filled
    /// multiline body has distance zero; unfilled bodies keep the stroke test.
    /// Other wires return `None` under the conditions of [`Self::region_takes`].
    pub(crate) fn click_distance(&self, wire: &CandidateWire, cursor: Point) -> Option<f64> {
        let handle = Scene::handle_from_wire_name(wire.source_name())?;
        if let EntityType::MLine(mline) = self.scene.document.get_entity(handle)? {
            if !self.mline_style(mline).is_some_and(|style| style.flags.fill_on) {
                return None;
            }
            return self.mline_contains(mline, cursor)?.then_some(0.0);
        }
        let entity = self.exact_entity(wire)?;
        // Far from the cursor is far enough: a wire whose footprint lies beyond
        // any pick reach is not sampled at all, so a click in a large perspective
        // drawing does not sample every curve in it.
        if self.footprint_misses(wire, entity, cursor) {
            return Some(f64::INFINITY);
        }
        let curve = self.screen_curve(entity)?;
        Some(distance_to(&curve, [cursor.x as f64, cursor.y as f64]))
    }

    fn mline_style(&self, mline: &codec::entities::MLine) -> Option<&codec::objects::MLineStyle> {
        use codec::objects::ObjectType;

        let objects = &self.scene.document.objects;
        if let Some(ObjectType::MLineStyle(style)) =
            mline.style_handle.and_then(|handle| objects.get(&handle))
        {
            return Some(style);
        }
        let handle = MLINE_STYLE_NAMES.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.0 != self.scene.geometry_epoch {
                cache.1.clear();
                // Keep the first name match in object iteration order, exactly
                // as resolved_mline_style does when the handle is absent/stale.
                for (handle, object) in objects.iter() {
                    if let ObjectType::MLineStyle(style) = object {
                        cache
                            .1
                            .entry(style.name.to_ascii_lowercase())
                            .or_insert(*handle);
                    }
                }
                cache.0 = self.scene.geometry_epoch;
            }
            cache.1.get(&mline.style_name.to_ascii_lowercase()).copied()
        })?;
        match objects.get(&handle) {
            Some(ObjectType::MLineStyle(style)) => Some(style),
            _ => None,
        }
    }

    /// Closed source boundaries remain available when their display layers are off.
    pub(crate) fn closed_entities_distance<'e>(
        &self,
        entities: impl IntoIterator<Item = &'e EntityType>,
        cursor: Point,
    ) -> Option<f64> {
        let boundary: Vec<_> = entities
            .into_iter()
            .filter_map(|entity| {
                let curve = self.screen_curve(entity)?;
                curve.is_closed().then_some(curve)
            })
            .collect();
        area_distance(&boundary, cursor)
    }

    /// Distance to the area enclosed by these source wires, including its edge.
    /// Multiple rings keep their holes; multiline bodies form a union of spans.
    pub(crate) fn enclosed_distance<'w>(
        &self,
        wires: impl IntoIterator<Item = CandidateWire<'w>>,
        cursor: Point,
    ) -> Option<f64> {
        let mut boundary = Vec::new();
        let mut body: Option<f64> = None;
        for wire in wires {
            if wire.metadata().snap_only {
                continue;
            }
            let handle = Scene::handle_from_wire_name(wire.source_name())?;
            let entity = self.scene.document.get_entity(handle)?;
            if let EntityType::MLine(mline) = entity {
                // Outside the body the click is as near as the nearest rail, so
                // the pick aperture reaches a beam beside a slab as it does a wall.
                if let Some(distance) = self.mline_distance(mline, cursor, PICK_REACH_PX) {
                    body = Some(body.map_or(distance, |known| known.min(distance)));
                }
            } else if let Some(curve) = self.closed_wire_curve(&wire, entity) {
                boundary.push(curve);
            }
        }
        let distance = area_distance(&boundary, cursor);
        match (body, distance) {
            (Some(body), Some(distance)) => Some(body.min(distance)),
            (body, distance) => body.or(distance),
        }
    }

    fn closed_wire_curve(&self, wire: &CandidateWire, entity: &EntityType) -> Option<Curve> {
        if matches!(entity, EntityType::Insert(_)) {
            // Expanded straight outlines retain their source vertices in f64.
            // A repeated final vertex closes the source; display chords never do.
            if wire.tangent_count() == 0
                || !wire
                    .tangent_geoms()
                    .all(|geometry| matches!(geometry, TangentGeom::Line { .. }))
            {
                return None;
            }
            let points: Vec<_> = wire.key_vertices().collect();
            if points.len() < 4
                || points.first() != points.last()
                || points.iter().flatten().any(|value| !value.is_finite())
            {
                return None;
            }
            let vertices: Option<Vec<_>> = points[..points.len() - 1]
                .iter()
                .map(|point| {
                    project_in_front(&self.view, self.eye, self.bounds, DVec3::from_array(*point))
                        .map(PolylineVertex::straight)
                })
                .collect();
            return Some(Curve::Polyline(Polyline {
                vertices: vertices?,
                closed: true,
            }));
        }
        self.exact_entity(wire)?;
        let curve = self.screen_curve(entity)?;
        curve.is_closed().then_some(curve)
    }

    fn mline_contains(&self, mline: &codec::entities::MLine, cursor: Point) -> Option<bool> {
        self.mline_distance(mline, cursor, SCREEN_TOLERANCE_PX)
            .map(|distance| distance == 0.0)
    }

    /// The distance in pixels from `cursor` to the multiline's body: zero inside
    /// it, else to the nearest span edge within `reach` (infinite beyond it).
    fn mline_distance(
        &self,
        mline: &codec::entities::MLine,
        cursor: Point,
        reach: f64,
    ) -> Option<f64> {
        let first = mline.vertices.first()?;
        let offset = |index: usize| {
            first
                .segments
                .get(index)?
                .parameters
                .first()
                .copied()
                .filter(|value| value.is_finite())
        };
        let (mut low, mut high) = (0, 0);
        let mut minimum = offset(0)?;
        let mut maximum = minimum;
        for index in 1..first.segments.len() {
            let value = offset(index)?;
            if value < minimum {
                low = index;
                minimum = value;
            }
            if value > maximum {
                high = index;
                maximum = value;
            }
        }
        let width = maximum - minimum;
        if !width.is_finite() || width <= WIDTH_EPSILON {
            return None;
        }
        let count = if mline.is_closed() {
            mline.vertices.len()
        } else {
            mline.vertices.len().saturating_sub(1)
        };
        let tolerance = Tolerance::try_new(SCREEN_TOLERANCE_PX)?;
        let point = [cursor.x as f64, cursor.y as f64];
        let mut nearest = f64::INFINITY;
        for segment in 0..count {
            let (a, b) = crate::entities::mline::mline_element_endpoints(mline, segment, low)?;
            let (c, d) = crate::entities::mline::mline_element_endpoints(mline, segment, high)?;
            let [Some(a), Some(b), Some(c), Some(d)] = [a, b, d, c].map(|point| {
                project_in_front(
                    &self.view,
                    self.eye,
                    self.bounds,
                    DVec3::from_array(point.to_array()),
                )
            }) else {
                return None;
            };
            let points = [a, b, c, d];
            let mut extent = [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ];
            for at in points {
                if at.iter().any(|value| !value.is_finite()) {
                    return None;
                }
                extent[0] = extent[0].min(at[0]);
                extent[1] = extent[1].min(at[1]);
                extent[2] = extent[2].max(at[0]);
                extent[3] = extent[3].max(at[1]);
            }
            if point[0] < extent[0] - reach
                || point[0] > extent[2] + reach
                || point[1] < extent[1] - reach
                || point[1] > extent[3] + reach
            {
                continue;
            }
            let boundary: [_; 4] = std::array::from_fn(|index| {
                Curve::Line(Line {
                    start: points[index],
                    end: points[(index + 1) % points.len()],
                })
            });
            if contains(&boundary, point, tolerance) {
                return Some(0.0);
            }
            if let Some((_, closest)) = kernel::geom2d::nearest_of(&boundary, point) {
                nearest = nearest.min(closest.distance);
            }
        }
        Some(nearest)
    }

    /// Whether the wire's footprint, projected, lies farther from `cursor` than
    /// [`PICK_REACH_PX`]. The footprint is the wire's plan box at the curve's
    /// elevation, which encloses a flat curve, and a box in front of the eye
    /// projects inside the box of its projected corners. `false` whenever that
    /// does not hold: no plan box, a curve off the XY plane, or a corner behind
    /// the eye.
    fn footprint_misses(&self, wire: &CandidateWire, entity: &EntityType, cursor: Point) -> bool {
        let aabb = wire.aabb();
        if aabb == WireModel::UNBOUNDED_AABB || !aabb.iter().all(|v| v.is_finite()) {
            return false;
        }
        let Some(planar) = entity_curve(entity) else {
            return false;
        };
        if !planar.plane.is_xy_aligned() {
            return false;
        }
        let z = planar.plane.origin[2];
        let pad = wire_aabb_pad(aabb);
        let [x0, y0, x1, y1] = aabb.map(f64::from);
        let (x0, y0, x1, y1) = (x0 - pad, y0 - pad, x1 + pad, y1 + pad);
        let mut screen = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for corner in [[x0, y0], [x1, y0], [x1, y1], [x0, y1]] {
            let Some(at) = project_in_front(
                &self.view,
                self.eye,
                self.bounds,
                DVec3::new(corner[0], corner[1], z),
            ) else {
                return false;
            };
            screen[0] = screen[0].min(at[0]);
            screen[1] = screen[1].min(at[1]);
            screen[2] = screen[2].max(at[0]);
            screen[3] = screen[3].max(at[1]);
        }
        let (cx, cy) = (cursor.x as f64, cursor.y as f64);
        let dx = (screen[0] - cx).max(cx - screen[2]).max(0.0);
        let dy = (screen[1] - cy).max(cy - screen[3]).max(0.0);
        dx.hypot(dy) > PICK_REACH_PX
    }

    /// The entity `wire` draws, when the wire is that entity's curve and
    /// nothing else. A wire that also carries a surface or text is not its
    /// curve alone, so it keeps the tessellated test.
    fn exact_entity(&self, wire: &CandidateWire) -> Option<&'a EntityType> {
        if wire.point_marker().is_some()
            || wire.fill_count() > 0
            || wire.pick_count() > 0
            || wire.text_vertex_count() > 0
        {
            return None;
        }
        let scene: &'a Scene = self.scene;
        let handle = Scene::handle_from_wire_name(wire.source_name())?;
        let entity = scene.document.get_entity(handle)?;
        (!has_width(entity)).then_some(entity)
    }

    /// The entity's curve on screen, when it is a planar curve in this view.
    ///
    /// An orthographic view maps the plane affinely, so the curve stays exact.
    /// A perspective view projects it to a conic, which no kernel curve holds:
    /// there the curve's own samples, bounded in sag on screen, stand in for it
    /// (KN1-064). An unbounded curve has no end to sample to, so it keeps the
    /// tessellated test.
    fn screen_curve(&self, entity: &EntityType) -> Option<Curve> {
        let planar = entity_curve(entity)?;
        let plane = planar.plane;
        if let Some(map) = screen_map(
            &self.view,
            self.eye,
            self.bounds,
            DVec3::from_array(plane.origin),
            DVec3::from_array(plane.x_axis),
            DVec3::from_array(plane.y_axis),
        ) {
            return map.project(&planar.curve);
        }
        if planar.curve.extent() != Extent::Bounded {
            return None;
        }
        let sampled = sample_projected(&|t| {
            let world = DVec3::from_array(plane.point_at(planar.curve.point_at(t)));
            project_in_front(&self.view, self.eye, self.bounds, world)
        })?;
        let vertices = sampled
            .screen
            .into_iter()
            .map(PolylineVertex::straight)
            .collect();
        Some(Curve::Polyline(Polyline {
            vertices,
            closed: false,
        }))
    }

    /// The answer when the wire's own box settles the region, or `None`.
    ///
    /// In a plan view the wire box encloses the curve's XY extent, so a box
    /// that misses the region misses the curve, and a box inside a box region
    /// takes the curve. Only entities whose box is known to enclose them are
    /// decided this way; a ray or construction line is unbounded.
    fn box_answer(
        &self,
        wire: &CandidateWire,
        entity: &EntityType,
        region: &Region,
        pane: [f64; 2],
    ) -> Option<bool> {
        let aabb = wire.aabb();
        if !plan_projection(&self.view)
            || !encloses_its_curve(entity)
            || aabb == WireModel::UNBOUNDED_AABB
        {
            return None;
        }
        // The stored box is rounded to f32; decide on it grown by that rounding (PK1-001).
        let pad = wire_aabb_pad(aabb);
        let [x0, y0, x1, y1] = aabb.map(f64::from);
        let (x0, y0, x1, y1) = (x0 - pad, y0 - pad, x1 + pad, y1 + pad);
        let mut screen = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for corner in [[x0, y0], [x1, y0], [x1, y1], [x0, y1]] {
            let at = project_view(
                &self.view,
                self.eye,
                self.bounds,
                DVec3::new(corner[0], corner[1], 0.0),
            );
            screen[0] = screen[0].min(at[0]);
            screen[1] = screen[1].min(at[1]);
            screen[2] = screen[2].max(at[0]);
            screen[3] = screen[3].max(at[1]);
        }
        region.settles_box(screen, pane)
    }
}

/// Entities whose wire box encloses their whole curve in plan: the bounded
/// planar kinds. A ray or construction line is unbounded, so it never does.
fn encloses_its_curve(entity: &EntityType) -> bool {
    matches!(
        entity,
        EntityType::Line(_)
            | EntityType::Arc(_)
            | EntityType::Circle(_)
            | EntityType::Ellipse(_)
            | EntityType::LwPolyline(_)
            | EntityType::Polyline2D(_)
            | EntityType::Spline(_)
    )
}

/// A wide polyline or multiline has a body its centreline does not describe.
fn has_width(entity: &EntityType) -> bool {
    let wide = |start: f64, end: f64| start.abs() > WIDTH_EPSILON || end.abs() > WIDTH_EPSILON;
    match entity {
        EntityType::LwPolyline(polyline) => {
            polyline.constant_width.abs() > WIDTH_EPSILON
                || polyline
                    .vertices
                    .iter()
                    .any(|v| wide(v.start_width, v.end_width))
        }
        EntityType::Polyline2D(polyline) => {
            wide(polyline.start_width, polyline.end_width)
                || polyline
                    .vertices
                    .iter()
                    .any(|v| wide(v.start_width, v.end_width))
        }
        EntityType::MLine(_) => true,
        _ => false,
    }
}

fn area_distance(boundary: &[Curve], cursor: Point) -> Option<f64> {
    analytic_curve_bounds(boundary)?;
    let tolerance = Tolerance::try_new(SCREEN_TOLERANCE_PX)?;
    let point = [cursor.x as f64, cursor.y as f64];
    if contains(boundary, point, tolerance) {
        return Some(0.0);
    }
    kernel::geom2d::nearest_of(boundary, point).map(|(_, closest)| closest.distance)
}

fn to_f64(points: &[Point]) -> Vec<[f64; 2]> {
    points.iter().map(|p| [p.x as f64, p.y as f64]).collect()
}

fn closed_edges(points: &[[f64; 2]]) -> Vec<Curve> {
    (0..points.len())
        .map(|i| {
            Curve::Line(Line {
                start: points[i],
                end: points[(i + 1) % points.len()],
            })
        })
        .collect()
}

fn open_edges(points: &[[f64; 2]]) -> Vec<Curve> {
    points
        .windows(2)
        .map(|leg| {
            Curve::Line(Line {
                start: leg[0],
                end: leg[1],
            })
        })
        .collect()
}

fn box_edges(min: [f64; 2], max: [f64; 2]) -> [Curve; 4] {
    let corners = [
        [min[0], min[1]],
        [max[0], min[1]],
        [max[0], max[1]],
        [min[0], max[1]],
    ];
    std::array::from_fn(|i| {
        Curve::Line(Line {
            start: corners[i],
            end: corners[(i + 1) % 4],
        })
    })
}

fn extent_of(points: &[[f64; 2]]) -> [f64; 4] {
    points.iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |mut extent, p| {
            extent[0] = extent[0].min(p[0]);
            extent[1] = extent[1].min(p[1]);
            extent[2] = extent[2].max(p[0]);
            extent[3] = extent[3].max(p[1]);
            extent
        },
    )
}

/// The exact screen bounds of a bounded curve, `[min_x, min_y, max_x, max_y]`.
/// `None` for an unbounded curve.
fn exact_bounds(curve: &Curve) -> Option<[f64; 4]> {
    analytic_curve_bounds(std::slice::from_ref(curve)).map(|(lo, hi)| [lo[0], lo[1], hi[0], hi[1]])
}

/// Whether bounds `inner` lie within `outer`.
fn within(inner: [f64; 4], outer: [f64; 4]) -> bool {
    inner[0] >= outer[0] && inner[1] >= outer[1] && inner[2] <= outer[2] && inner[3] <= outer[3]
}

/// Whether two boxes share any point.
fn overlaps(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// Whether a curve with outer bound `outer` can reach `extent`. A curve with no
/// bound is not ruled out.
fn may_touch(outer: Option<[f64; 4]>, extent: [f64; 4]) -> bool {
    outer.is_none_or(|b| overlaps(b, extent))
}

/// Whether the whole of a bounded curve lies inside the closed `edges`.
fn lies_inside(curve: &Curve, edges: &[Curve], tolerance: Tolerance) -> bool {
    let spans = inside_spans(edges, curve, tolerance);
    matches!(spans.as_slice(), [span] if span[0] <= 1e-9 && span[1] >= 1.0 - 1e-9)
}

/// Whether any part of the curve lies inside the closed `edges`, or the curve
/// crosses one of them.
fn touches_area(curve: &Curve, edges: &[Curve], tolerance: Tolerance) -> bool {
    if edges
        .iter()
        .any(|edge| !intersect(curve, edge, tolerance).is_empty())
    {
        return true;
    }
    // Without a crossing the curve lies wholly inside or wholly outside, so one
    // of its points settles it. An unbounded curve cannot lie wholly inside.
    curve.extent() == Extent::Bounded && contains(edges, curve.point_at(0.0), tolerance)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An arc of radius 100 about (400, 300), so it sits inside an 800 by 600
    /// pane. Screen y grows downwards: the upper half of the circle, angles
    /// pi to 2 pi, reaches its top at y = 200.
    fn upper_arc() -> Curve {
        Curve::Arc(kernel::geom2d::Arc {
            centre: [400.0, 300.0],
            radius: 100.0,
            start_angle: std::f64::consts::PI,
            end_angle: 2.0 * std::f64::consts::PI,
        })
    }

    #[test]
    fn a_window_needs_the_whole_curve_inside_its_box() {
        let pane = [800.0, 600.0];
        let arc = upper_arc();
        // The arc's top is at y = 200; a box whose top edge is at 210 leaves it.
        let leaving = Region::boxed(Point::new(250.0, 210.0), Point::new(550.0, 450.0), false);
        assert!(!leaving.takes(&arc, pane));
        let holding = Region::boxed(Point::new(250.0, 190.0), Point::new(550.0, 450.0), false);
        assert!(holding.takes(&arc, pane));
    }

    #[test]
    fn an_unbounded_line_is_never_window_selected() {
        let xline = Curve::XLine(kernel::geom2d::XLine {
            base: [400.0, 300.0],
            direction: [1.0, 0.0],
        });
        let window = Region::boxed(Point::new(0.0, 0.0), Point::new(800.0, 600.0), false);
        assert!(!window.takes(&xline, [800.0, 600.0]));
        let crossing = Region::boxed(Point::new(395.0, 295.0), Point::new(405.0, 305.0), true);
        assert!(crossing.takes(&xline, [800.0, 600.0]));
    }

    #[test]
    fn a_click_distance_is_measured_to_the_curve() {
        let arc = upper_arc();
        let distance = distance_to(&arc, [400.0, 199.0]);
        assert!((distance - 1.0).abs() < 1e-9, "{distance}");
    }
}
