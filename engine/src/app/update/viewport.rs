//! `viewport` arms and helpers, split out of the original `update.rs` (#mechanical decomposition).

#![allow(unused_imports)]
use super::dynamic::{dyn_buffer_has_explicit_sign, rectangle_extent_signed};
use super::util::*;
use super::{format_size, VIEWCUBE_HIT_SIZE};
use crate::app::helpers::{
    axis_lock_apply, axis_lock_capture, drafting_axes, drafting_constrain, parse_coord,
    polar_constrain_if_near, polar_constrain_near, ucs_to_wcs, ucs_z_axis,
    CoordKind,
};
use crate::app::{Message, OpenCADStudio, SelectionPreviewSample};
use crate::modules::ModuleEvent;
use crate::scene::model::object::GripApply;
use crate::scene::pick::grip::{
    find_hit_grip, find_hit_grip_paper, find_hit_grip_rte, GripEdit, GripEditMode, GripTarget,
};
use crate::scene::{
    self, hover_id, CubeRegion, Scene, VIEWCUBE_DRAW_PX, VIEWCUBE_PAD, VIEWCUBE_PX,
};
use crate::ui::PropertiesPanel;
use codec::types::Color as AcadColor;
use codec::{EntityType as AcadEntityType, Handle};
use iced::time::Instant;
use iced::{mouse, Point, Task};
use std::sync::Arc;

thread_local! {
    /// The exact world point of a control `grip_drag` for the grip move in
    /// progress (see `on_grip_move_exact`). Unset for pointer moves.
    static GRIP_EXACT_TARGET: std::cell::Cell<Option<glam::DVec3>> =
        const { std::cell::Cell::new(None) };
}

/// Pixel radius for grabbing a UCS-icon grip (origin dot or an axis tip).
const UCS_GRIP_HIT_PX: f32 = 9.0;
/// Pixel reach for hovering/clicking the icon body (origin, tips, or an arm).
const UCS_ICON_PICK_PX: f32 = 10.0;
/// Pixel half-width for clicking an icon arm (line segment).
const UCS_ICON_ARM_PX: f32 = 6.0;

fn pt_pt_d2(a: Point, b: Point) -> f32 {
    (a.x - b.x).powi(2) + (a.y - b.y).powi(2)
}

/// What one scroll delta asks the viewport to do.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ScrollIntent {
    /// Wheel notches to zoom by; positive zooms in.
    Zoom { notches: f32 },
    /// Trackpad movement to pan by, in screen pixels.
    ///
    Pan { dx: f32, dy: f32 },
}

/// How far a ZOOM Dynamic drag must travel vertically before the magnifier
/// cursor flips between "+" and "-". Without the dead zone a hand holding
/// still at the top of a drag strobes the glyph on every jittered pixel.
const ZOOM_DIR_FLIP_PX: f32 = 2.0;

/// A wheel notch zooms; a trackpad's two fingers pan.
///
/// On macOS a wheel reports notches and a trackpad pixels, and that is the
/// whole distinction. Elsewhere a touchpad's two-finger drag arrives as wheel
/// notches (the browser build reports every wheel as pixels), so nothing tells
/// it from a wheel: with `touchpad_pan` on, every scroll pans and Ctrl+scroll —
/// what a pinch sends there — zooms.
fn scroll_intent(delta: mouse::ScrollDelta, touchpad_pan: bool, ctrl: bool) -> ScrollIntent {
    /// Screen pixels one wheel line pans.
    const LINE_PX: f32 = 40.0;
    if touchpad_pan && !ctrl {
        return match delta {
            mouse::ScrollDelta::Pixels { x, y } => ScrollIntent::Pan { dx: x, dy: y },
            mouse::ScrollDelta::Lines { x, y } => {
                ScrollIntent::Pan { dx: x * LINE_PX, dy: y * LINE_PX }
            }
        };
    }
    match delta {
        // Both axes go straight through: the two-finger gesture moves the
        // drawing the same way the middle-button drag moves it. If a pan ever
        // comes out mirrored, this is the line.
        #[cfg(target_os = "macos")]
        mouse::ScrollDelta::Pixels { x, y } => ScrollIntent::Pan { dx: x, dy: y },
        #[cfg(not(target_os = "macos"))]
        mouse::ScrollDelta::Pixels { y, .. } => ScrollIntent::Zoom { notches: y * 0.01 },
        mouse::ScrollDelta::Lines { y, .. } => ScrollIntent::Zoom { notches: y },
    }
}

/// The camera step that pinches the view 1:1 with the fingers, from AppKit's
/// magnification delta (0.05 = the fingers moved 5% further apart).
///
/// AppKit reports the increment of a scale factor, and a 5% wider pinch has to
/// leave the view 5% closer, so the step is the one that scales the camera
/// distance by exactly `1 / (1 + m)`. The camera is asked for that step
/// instead of being told it: inverting the zoom law here by hand (it read
/// `1 - step / 10 = 1 / (1 + m)`) is what made the pinch stop tracking the
/// fingers the moment the law itself changed.
///
/// The ratio is bounded because a magnification of -1 or beyond — which the
/// gesture should never report — has no finite answer, and because no single
/// gesture event has any business moving the view a hundredfold.
fn pinch_zoom_steps(magnification: f32) -> f32 {
    let ratio = (1.0 / (1.0 + magnification)).clamp(0.01, 100.0);
    crate::scene::view::camera::Camera::zoom_steps_for_ratio(ratio)
}

/// Whether a command point keeps the elevation of its snap instead of being
/// clamped to the world XY plane.
///
/// A genuine object snap carries its Z into the command point, so 3D vertices
/// stay snappable. Grid snaps, misses and entity picks stay on the
/// construction plane, preserving the long-standing 2D behavior exactly
/// (a planar snap still resolves to z = 0 as before).
pub(in crate::app) fn snap_keeps_elevation(hit: Option<crate::snap::SnapType>) -> bool {
    matches!(hit, Some(t) if t != crate::snap::SnapType::Grid)
}

/// Point on a command's construction axis (height / distance steps). A
/// genuine object snap supplies its own coordinate along the axis, so a
/// height or push distance seats on existing geometry — as axis grips do.
/// Otherwise the cursor maps onto the axis on screen.
fn command_axis_point(
    snap: Option<crate::snap::SnapResult>,
    cursor: Point,
    bounds: iced::Rectangle,
    view: glam::Mat4,
    eye: glam::DVec3,
    origin: glam::DVec3,
    direction: glam::DVec3,
) -> Option<glam::DVec3> {
    match snap.filter(|hit| snap_keeps_elevation(Some(hit.snap_type))) {
        Some(hit) => {
            let axis = direction.try_normalize()?;
            Some(origin + axis * (hit.world - origin).dot(axis))
        }
        None => cursor_on_projected_axis(cursor, bounds, view, eye, origin, direction),
    }
}

fn cursor_on_projected_axis(
    cursor: Point,
    bounds: iced::Rectangle,
    view: glam::Mat4,
    eye: glam::DVec3,
    origin: glam::DVec3,
    direction: glam::DVec3,
) -> Option<glam::DVec3> {
    let direction = direction.normalize_or_zero();
    if direction.length_squared() <= 1e-12 {
        return None;
    }
    let relative = (origin - eye).as_vec3();
    let start = view * relative.extend(1.0);
    let next = view * (relative + direction.as_vec3()).extend(1.0);
    if start.w.abs() <= 1e-9 {
        return None;
    }
    let delta = next - start;
    let ndc = start.truncate() / start.w;
    let derivative = glam::Vec2::new(
        (delta.x * start.w - start.x * delta.w) / start.w.powi(2),
        (delta.y * start.w - start.y * delta.w) / start.w.powi(2),
    );
    let screen_origin = glam::Vec2::new(
        (ndc.x + 1.0) * 0.5 * bounds.width,
        (1.0 - ndc.y) * 0.5 * bounds.height,
    );
    let screen_direction = glam::Vec2::new(
        derivative.x * 0.5 * bounds.width,
        -derivative.y * 0.5 * bounds.height,
    );
    let length_squared = screen_direction.length_squared();
    if length_squared <= 1e-8 {
        return None;
    }
    let cursor = glam::Vec2::new(cursor.x, cursor.y);
    let screen = screen_origin
        + screen_direction * (cursor - screen_origin).dot(screen_direction) / length_squared;
    let target = glam::Vec2::new(
        screen.x / bounds.width * 2.0 - 1.0,
        1.0 - screen.y / bounds.height * 2.0,
    );
    let x_denominator = target.x * delta.w - delta.x;
    let y_denominator = target.y * delta.w - delta.y;
    if x_denominator.abs().max(y_denominator.abs()) <= 1e-9 {
        return None;
    }
    let distance = if x_denominator.abs() >= y_denominator.abs() {
        (start.x - target.x * start.w) / x_denominator
    } else {
        (start.y - target.y * start.w) / y_denominator
    };
    distance
        .is_finite()
        .then_some(origin + direction * distance as f64)
}

/// A typed grip point, placed on the grip's construction: projected onto its axis
/// or its plane, the projection the pointer path makes. A grip with neither keeps
/// the typed point (KN1-062).
fn constrain_typed_grip_point(
    typed: glam::DVec3,
    origin: glam::DVec3,
    axis: Option<glam::DVec3>,
    plane: Option<glam::DVec3>,
) -> glam::DVec3 {
    if let Some(axis) = axis.and_then(|axis| axis.try_normalize()) {
        return origin + axis * (typed - origin).dot(axis);
    }
    if let Some(normal) = plane.and_then(|normal| normal.try_normalize()) {
        return typed - normal * (typed - origin).dot(normal);
    }
    typed
}

/// The point under `cursor` on the plane through `origin` with `normal`.
fn cursor_on_plane(
    cursor: Point,
    bounds: iced::Rectangle,
    view: glam::Mat4,
    eye: glam::DVec3,
    origin: glam::DVec3,
    normal: glam::DVec3,
) -> Option<glam::DVec3> {
    let inverse = view.as_dmat4().inverse();
    let x = cursor.x as f64 / bounds.width as f64 * 2.0 - 1.0;
    let y = 1.0 - cursor.y as f64 / bounds.height as f64 * 2.0;
    let near = inverse.project_point3(glam::DVec3::new(x, y, 0.0));
    let far = inverse.project_point3(glam::DVec3::new(x, y, 1.0));
    let direction = far - near;
    let along = direction.dot(normal);
    if along.abs() <= 1e-12 {
        return None;
    }
    let t = ((origin - eye) - near).dot(normal) / along;
    t.is_finite().then(|| eye + near + direction * t)
}

fn is_added_polyline_vertex(
    original: &AcadEntityType,
    current: &AcadEntityType,
    vertex_id: usize,
) -> bool {
    match (original, current) {
        (AcadEntityType::LwPolyline(before), AcadEntityType::LwPolyline(after)) => {
            after.vertices.len() == before.vertices.len() + 1 && vertex_id < after.vertices.len()
        }
        (AcadEntityType::Polyline2D(before), AcadEntityType::Polyline2D(after)) => {
            after.vertices.len() == before.vertices.len() + 1 && vertex_id < after.vertices.len()
        }
        _ => false,
    }
}

/// Return the source bulge when `vertex_id` is the provisional point inserted
/// into an arc segment. Straight segments stay straight during placement.
fn added_arc_bulge(
    original: &AcadEntityType,
    current: &AcadEntityType,
    vertex_id: usize,
) -> Option<f64> {
    if !is_added_polyline_vertex(original, current, vertex_id) {
        return None;
    }
    let prev = vertex_id.checked_sub(1)?;
    let (n, closed, bulge) = match original {
        AcadEntityType::LwPolyline(polyline) => (
            polyline.vertices.len(),
            polyline.is_closed,
            polyline.vertices.get(prev)?.bulge,
        ),
        AcadEntityType::Polyline2D(polyline) => (
            polyline.vertices.len(),
            polyline.is_closed(),
            polyline.vertices.get(prev)?.bulge,
        ),
        _ => return None,
    };
    // A straight origin reports a zero bulge: the placed vertex then refits both
    // halves exactly as PEDIT Insert splits them (zero stays zero).
    (closed || prev + 1 < n).then_some(if bulge.abs() >= 1e-9 { bulge } else { 0.0 })
}

/// Squared distance from `p` to the segment `a`–`b`.
fn pt_seg_d2(p: Point, a: Point, b: Point) -> f32 {
    let (vx, vy) = (b.x - a.x, b.y - a.y);
    let len2 = vx * vx + vy * vy;
    let t = if len2 > 1e-6 {
        (((p.x - a.x) * vx + (p.y - a.y) * vy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    pt_pt_d2(p, Point::new(a.x + t * vx, a.y + t * vy))
}

/// Which UCS grip (if any) the cursor `p` is on.
/// `true` when `p` lies on the outline of `rect`: within `tolerance` pixels of
/// one of its four sides and not well inside it.
fn point_on_rect_border(p: Point, rect: iced::Rectangle, tolerance: f32) -> bool {
    let (x0, y0) = (rect.x, rect.y);
    let (x1, y1) = (rect.x + rect.width, rect.y + rect.height);
    let outside = p.x < x0 - tolerance
        || p.x > x1 + tolerance
        || p.y < y0 - tolerance
        || p.y > y1 + tolerance;
    let well_inside = p.x > x0 + tolerance
        && p.x < x1 - tolerance
        && p.y > y0 + tolerance
        && p.y < y1 - tolerance;
    !outside && !well_inside
}

fn ucs_grip_under(p: Point, h: &crate::ui::overlay::UcsIconHit) -> Option<crate::app::UcsGripKind> {
    let r2 = UCS_GRIP_HIT_PX * UCS_GRIP_HIT_PX;
    if pt_pt_d2(p, h.origin) <= r2 {
        Some(crate::app::UcsGripKind::Origin)
    } else if pt_pt_d2(p, h.tips[0]) <= r2 {
        Some(crate::app::UcsGripKind::XAxis)
    } else if pt_pt_d2(p, h.tips[1]) <= r2 {
        Some(crate::app::UcsGripKind::YAxis)
    } else {
        None
    }
}

/// True when `p` is over the icon body (origin, a tip, or an arm) — the pick
/// region for hover-highlight and select.
fn over_ucs_icon(p: Point, h: &crate::ui::overlay::UcsIconHit) -> bool {
    let pick2 = UCS_ICON_PICK_PX * UCS_ICON_PICK_PX;
    if pt_pt_d2(p, h.origin) <= pick2 || h.tips.iter().any(|t| pt_pt_d2(p, *t) <= pick2) {
        return true;
    }
    let arm2 = UCS_ICON_ARM_PX * UCS_ICON_ARM_PX;
    h.tips.iter().any(|t| pt_seg_d2(p, h.origin, *t) <= arm2)
}

/// The pointer as a command point's snap stage sees it: the model point under
/// it, its canvas and tile positions, and the wires the snap engine reads.
pub(crate) struct PointerInput<'a> {
    /// Model point under the pointer (the snap engine's world-space input).
    pub cursor: glam::DVec3,
    /// Pointer in the active tile, canvas pixels.
    pub local: iced::Point,
    /// Pointer in the canvas, pixels.
    pub canvas: iced::Point,
    /// Size of the active tile, canvas pixels.
    pub canvas_size: (f32, f32),
    /// Model wires near the pointer, as the snap engine reads them.
    pub candidates: &'a crate::scene::pick::interaction_index::InteractionCandidates,
    pub view_rot: glam::Mat4,
    pub eye: glam::DVec3,
    pub bounds: iced::Rectangle,
    /// No floating viewport owns the pointer, so paper-sheet viewport snaps apply.
    pub paper: bool,
}

/// What the active command's point step lets the snap stage do.
#[derive(Clone, Copy, Default)]
struct PointPick {
    /// A command is running. The idle client pick has none.
    command: bool,
    /// An entity pick (TRIM, EXTEND and similar), which takes no point of its own.
    entity: bool,
    /// The entity pick also accepts points (constraint picks).
    takes_points: bool,
    tangent: bool,
    gathering: bool,
    structure: bool,
    window_corner: bool,
    cursor_plane: bool,
}

impl PointPick {
    /// The base snap runs for this step: the object-snap engine or the tangent pick.
    fn snap_point(self) -> bool {
        !self.gathering && !self.structure && (!self.entity || self.takes_points)
    }

    /// The object-snap engine proper runs, with its tracking and parallel passes.
    fn object(self) -> bool {
        self.snap_point() && !self.tangent
    }

    /// Paper-sheet viewport snaps and solid-face snaps apply to ordinary point steps.
    fn sheet_snaps(self) -> bool {
        !self.entity && !self.gathering && !self.structure && !self.tangent
    }

    /// The Shift axis lock applies to this step.
    fn axis_allowed(self) -> bool {
        !self.entity && !self.tangent && !self.gathering && !self.window_corner && !self.cursor_plane
    }
}

/// The object-snap result of one command point at one pointer position.
pub(crate) struct PointSnap {
    /// The marker the user sees. A click accepts the point through this snap.
    marker: Option<crate::snap::SnapResult>,
    /// Layout viewport the marker came through, when it came through one.
    frame: Option<crate::scene::viewport_ref::ViewportFrame>,
    /// Shift axis-lock direction, while it is active.
    axis: Option<glam::DVec3>,
    /// OTRACK alignment through the snap, when one applies.
    otrack: Option<crate::snap::OtrackHit>,
}

#[derive(Default)]
struct PointSnapQueries<'a> {
    primary: Option<crate::snap::PreparedSnap<'a>>,
    tangent: Option<Option<crate::snap::SnapResult>>,
    paper: Vec<(Handle, crate::snap::PreparedSnap<'static>)>,
}

impl OpenCADStudio {
    fn structural_click_target(
        &mut self,
        i: usize,
        hit: Option<Handle>,
        cursor: Point,
        candidates: Option<&rustc_hash::FxHashSet<Handle>>,
        wires: &scene::pick::interaction_index::InteractionCandidates,
        view: glam::Mat4,
        eye: glam::DVec3,
        bounds: iced::Rectangle,
    ) -> Option<Handle> {
        use crate::structural::{PieceKind, StructKind, StructRecord};

        let hit = hit?;
        let aperture = f64::from(crate::ui::overlay::pick_box_aperture_px(self.pick_box));
        let scene = &mut self.tabs[i].scene;
        let record = StructRecord::read(&scene.document, hit).ok().flatten();
        let parent = match record {
            Some(StructRecord::Object(
                StructKind::Slab { .. } | StructKind::Beam { .. } | StructKind::Wall { .. },
            )) => None,
            Some(StructRecord::Piece { parent, .. })
                if matches!(
                    scene.document.get_entity(hit),
                    Some(AcadEntityType::Hatch(_))
                ) =>
            {
                if !matches!(
                    StructRecord::read(&scene.document, parent),
                    Ok(Some(StructRecord::Object(_)))
                ) || !scene.passes_selection_filter(parent)
                {
                    return Some(hit);
                }
                Some(parent)
            }
            _ => return Some(hit),
        };
        scene.refresh_structural_record_index(&[]);
        let picks = scene.screen_picks(view, eye, bounds);
        let contains = |handle| {
            if let Ok(Some(StructRecord::Object(StructKind::Slab { .. }))) =
                StructRecord::read(&scene.document, handle)
            {
                return picks
                    .closed_entities_distance(scene.document.get_entity(handle), cursor)
                    .is_some_and(|distance| distance <= aperture);
            }
            let wall = matches!(
                StructRecord::read(&scene.document, handle),
                Ok(Some(StructRecord::Object(StructKind::Wall { .. })))
            );
            if wall {
                let outlines = scene.structural_record_handles.iter().filter_map(|&piece| {
                    matches!(StructRecord::read(&scene.document, piece),
                        Ok(Some(StructRecord::Piece { parent, part: PieceKind::WallOutline }))
                            if parent == handle)
                    .then(|| scene.document.get_entity(piece))
                    .flatten()
                });
                return picks
                    .closed_entities_distance(outlines, cursor)
                    .is_some_and(|distance| distance <= aperture);
            }
            wires
                .iter()
                .filter(|wire| Scene::handle_from_wire_name(wire.source_name()) == Some(handle))
                .any(|wire| {
                    picks
                        .enclosed_distance([wire], cursor)
                        .is_some_and(|distance| distance <= aperture)
                })
        };
        let target = parent.filter(|&parent| contains(parent)).unwrap_or(hit);
        let mut handles: Vec<_> = match candidates {
            Some(candidates) => candidates
                .iter()
                .copied()
                .filter(|handle| scene.structural_record_handles.contains(handle))
                .collect(),
            None => scene.structural_record_handles.iter().copied().collect(),
        };
        // A wall's outline can be in the broad phase while its centreline is not.
        let parents: Vec<_> = handles
            .iter()
            .filter_map(
                |&handle| match StructRecord::read(&scene.document, handle) {
                    Ok(Some(StructRecord::Piece { parent, .. })) => Some(parent),
                    _ => None,
                },
            )
            .collect();
        handles.extend(parents);
        let mut support = matches!(
            record,
            Some(StructRecord::Object(
                StructKind::Beam { .. } | StructKind::Wall { .. }
            ))
        )
        .then_some((false, hit));
        for handle in scene.selectable_now(&handles) {
            let column = match StructRecord::read(&scene.document, handle) {
                Ok(Some(StructRecord::Object(
                    StructKind::Column { .. } | StructKind::ColumnGroup,
                ))) => true,
                Ok(Some(StructRecord::Object(
                    StructKind::Beam { .. } | StructKind::Wall { .. },
                ))) => false,
                _ => continue,
            };
            if contains(handle) && support.is_none_or(|(known, _)| column && !known) {
                support = Some((column, handle));
            }
        }
        Some(support.map_or(target, |(_, handle)| handle))
    }

    /// What the active point step allows. Idle (no command) allows the plain snap.
    fn point_pick(&self, i: usize) -> PointPick {
        match self.tabs[i].active_cmd.as_ref() {
            None => PointPick::default(),
            Some(command) => {
                let entity = command.needs_entity_pick();
                PointPick {
                    command: true,
                    entity,
                    takes_points: entity && command.entity_pick_accepts_points(),
                    tangent: command.needs_tangent_pick(),
                    gathering: command.is_selection_gathering(),
                    structure: command.needs_structure_point_pick(),
                    window_corner: command.window_corner_pick(),
                    cursor_plane: command.cursor_plane().is_some(),
                }
            }
        }
    }

    /// The view matrices and the visible grid step a pointer's snap reads: the
    /// viewport camera inside a viewport, the model or paper camera otherwise.
    pub(crate) fn pointer_view(
        &self,
        i: usize,
        edit_cam: &Option<crate::scene::view::camera::Camera>,
        bounds: iced::Rectangle,
    ) -> (glam::Mat4, glam::DVec3, f32) {
        let (gx, gy, adaptive) = (self.grid_spacing_x, self.grid_spacing_y, self.grid_adaptive);
        let step = |distance: f32, fov_y: f32| {
            let (sx, sy) =
                crate::ui::overlay::compute_grid_steps(gx, gy, distance, fov_y, bounds, adaptive);
            sx.max(sy)
        };
        match edit_cam {
            Some(cam) => (cam.view_proj_rte(bounds), cam.eye(), step(cam.distance, cam.fov_y)),
            None => {
                let cam = self.tabs[i].scene.camera.borrow();
                (cam.view_proj_rte(bounds), cam.eye(), step(cam.distance, cam.fov_y))
            }
        }
    }

    /// The object-snap stage of a command point, or of an idle client pick: the
    /// marker the snap shows at this pointer, and the OTRACK and axis state the
    /// accepted point is built from. A click resolves the same stage, so the point
    /// it accepts is the one the marker showed.
    ///
    /// `advance` is the move's hover sampling. The move samples the dwell and the
    /// parallel reference first, and resolves the stage again when that changed the
    /// tracking state. A click does not sample: it reads the state the last move
    /// left, which is the state the marker was resolved against.
    pub(crate) fn command_point_snap(
        &mut self,
        i: usize,
        input: &PointerInput<'_>,
        advance: bool,
    ) -> PointSnap {
        let pick = self.point_pick(i);
        // A point exists only while a command runs, so idle snapping has no
        // construction anchor for perpendicular and tangent snaps.
        let base_point = if pick.command { self.last_point } else { None };
        self.snapper.from_point = base_point;
        self.sync_polar_tracking(i);
        // A first point with no base may be a deferred perpendicular, for the commands
        // that resolve it from their second point (LINE). Idle picks answer as LINE does.
        self.snapper.deferred_first_perpendicular = self.tabs[i]
            .active_cmd
            .as_ref()
            .map_or(true, |command| command.defers_first_perpendicular());
        let axis = match base_point {
            Some(base) => self.active_axis_lock(i, input.cursor, base, pick.axis_allowed()),
            None => {
                self.axis_lock_dir = None;
                None
            }
        };
        let mut queries = PointSnapQueries::default();
        let (mut base, mut frame) = self.point_base(i, input, pick, base_point, axis, &mut queries);
        if advance && pick.command {
            let before = (
                self.snapper.tracking_points.clone(),
                self.snapper.tracking_dirs.clone(),
                self.snapper.parallel_ref,
            );
            let now = Instant::now();
            if let Some(prepared) = queries.primary.as_ref() {
                self.snapper
                    .update_otrack_dwell_prepared(base, prepared, now);
                self.snapper.update_parallel_prepared(prepared, now);
            } else {
                self.snapper.update_otrack_dwell(
                    base,
                    input.candidates,
                    input.view_rot,
                    input.eye,
                    input.bounds,
                    now,
                );
                self.snapper.update_parallel(
                    input.cursor,
                    input.candidates,
                    input.view_rot,
                    input.eye,
                    input.bounds,
                    now,
                );
            }
            let after = (
                self.snapper.tracking_points.clone(),
                self.snapper.tracking_dirs.clone(),
                self.snapper.parallel_ref,
            );
            if before != after {
                (base, frame) = self.point_base(i, input, pick, base_point, axis, &mut queries);
            }
        }
        let otrack = if axis.is_none() && pick.object() {
            self.active_otrack_hit(
                i,
                input.cursor,
                base,
                base_point,
                !pick.window_corner,
                input.view_rot,
                input.eye,
                input.bounds,
            )
        } else {
            None
        };
        // A parallel lock stands in for the marker only where nothing else snaps
        // and no tracking vector is in play.
        let marker = match base {
            None if pick.object() && axis.is_none() && otrack.is_none() => {
                self.snapper.parallel_snap(
                    input.cursor,
                    base_point,
                    input.view_rot,
                    input.eye,
                    input.bounds,
                )
            }
            _ => base,
        };
        self.note_snap_work_limit();
        // The deferred first perpendicular is offered to this point stage only.
        self.snapper.deferred_first_perpendicular = false;
        PointSnap {
            marker,
            frame,
            axis,
            otrack,
        }
    }

    /// The base snap of a point step: the object-snap engine (or the tangent-only
    /// pick), merged with a paper-sheet viewport hit and a solid-face hit, and with
    /// an OTRACK crossing where one exists. A Tab-cycled candidate replaces all of
    /// it.
    fn point_base<'a>(
        &mut self,
        i: usize,
        input: &PointerInput<'a>,
        pick: PointPick,
        base_point: Option<glam::DVec3>,
        axis: Option<glam::DVec3>,
        queries: &mut PointSnapQueries<'a>,
    ) -> (
        Option<crate::snap::SnapResult>,
        Option<crate::scene::viewport_ref::ViewportFrame>,
    ) {
        if !pick.snap_point() {
            return (None, None);
        }
        if pick.tangent {
            if queries.tangent.is_none() {
                let (prepared, hit) = self.snapper.prepare_tangent_only(
                    input.cursor,
                    input.local,
                    input.candidates,
                    input.view_rot,
                    input.eye,
                    input.bounds,
                );
                queries.primary = Some(prepared);
                queries.tangent = Some(hit);
            }
            return (queries.tangent.flatten(), None);
        }
        let (go, gr) = self.drafting_grid_basis(i);
        let construction = if pick.window_corner {
            None
        } else {
            base_point.and_then(|base| {
                self.active_construction_ray(
                    i,
                    input.cursor,
                    base,
                    input.view_rot,
                    input.eye,
                    input.bounds,
                )
            })
        };
        let prepared = queries.primary.get_or_insert_with(|| {
            self.snapper.prepare_snap(
                input.cursor,
                input.local,
                input.candidates,
                input.view_rot,
                input.eye,
                input.bounds,
                go,
                gr,
            )
        });
        if self.snap_cycle_at(i, input.canvas) {
            let ranked = prepared.candidates(&self.snapper, construction);
            let cycle = self.snap_cycle.map_or(0, |c| c.index);
            let index = if ranked.is_empty() {
                0
            } else {
                cycle % ranked.len()
            };
            if let Some(state) = self.snap_cycle.as_mut() {
                state.len = ranked.len();
                state.index = index;
            }
            return (ranked.get(index).copied(), None);
        }
        let track = if pick.object() && axis.is_none() && !pick.window_corner {
            self.active_otrack_hit(
                i,
                input.cursor,
                None,
                base_point,
                true,
                input.view_rot,
                input.eye,
                input.bounds,
            )
        } else {
            None
        };
        let (mut snap, tracked) = prepared.snap_pair(
            &self.snapper,
            construction,
            track.map(|hit| (hit.base, hit.base + hit.dir)),
        );
        let mut frame = None;
        if input.paper && pick.sheet_snaps() {
            if let Some((hit, viewport_frame)) = self.paper_viewport_snap_prepared(
                i,
                input.canvas,
                input.canvas_size,
                input.cursor,
                &mut queries.paper,
            ) {
                let merged = crate::snap::merge_snap(snap, Some(hit), input.canvas);
                if merged.is_some_and(|h| h.viewport.is_some()) {
                    frame = Some(viewport_frame);
                }
                snap = merged;
            }
        }
        if pick.sheet_snaps()
            && !pick.window_corner
            && (self
                .snapper
                .is_on_3d(crate::snap::SnapType::FacePerpendicular)
                || self.snapper.is_on_3d(crate::snap::SnapType::NearestFace))
        {
            let face_hit = self.tabs[i].scene.solid_face_snaps(
                input.local,
                input.view_rot,
                input.eye,
                input.bounds,
                self.snapper.osnap_radius_px,
                base_point,
                self.snapper
                    .is_on_3d(crate::snap::SnapType::FacePerpendicular),
                self.snapper.is_on_3d(crate::snap::SnapType::NearestFace),
            );
            if face_hit.is_some() {
                snap = crate::snap::merge_snap(snap, face_hit, input.local);
            }
        }
        // An acquired OTRACK ray can cross real drawing geometry before the command
        // has a first point. Probe the active tracking ray against the snap engine,
        // so that the crossing is a real Intersection snap the dwell can acquire.
        if let Some(track) = track {
            if let Some(mut hit) =
                tracked.filter(|hit| hit.snap_type == crate::snap::SnapType::Intersection)
            {
                // The crossing of the tracking path with the object names both.
                hit.tooltip = track.tooltip.and_then(|tooltip| match tooltip {
                    crate::snap::SnapTooltip::Path(path) => Some(
                        crate::snap::SnapTooltip::Crossing(path, crate::snap::PathTag::Object),
                    ),
                    _ => None,
                });
                snap = Some(hit);
            }
        }
        (snap, frame)
    }

    /// The point the active step takes from the snap stage, before the DYN and
    /// checked-point step: the marker (or the cursor) moved onto the axis lock,
    /// the OTRACK alignment, or the ortho or polar constraint, and held in the
    /// working plane. A cursor-axis command reshapes it last.
    fn command_point_world(
        &self,
        i: usize,
        input: &PointerInput<'_>,
        snap: &PointSnap,
    ) -> glam::DVec3 {
        let pick = self.point_pick(i);
        let marker_world = snap.marker.map_or(input.cursor, |hit| hit.world);
        let mut pt = if let (Some(dir), Some(base)) = (snap.axis, self.last_point) {
            axis_lock_apply(marker_world, base, dir)
        } else if let Some(hit) = snap.otrack {
            hit.aligned
        } else {
            let mut pt = marker_world;
            // An object snap wins over ortho and polar; a grid point still combines.
            let osnap_locked = snap
                .marker
                .is_some_and(|hit| hit.snap_type != crate::snap::SnapType::Grid);
            if !osnap_locked && !pick.window_corner && !pick.cursor_plane {
                if let Some(base) = self.last_point {
                    let ucs_xf = self.tabs[i].ucs_xform();
                    if self.ortho_mode {
                        pt = drafting_constrain(
                            pt,
                            base,
                            &ucs_xf,
                            self.isometric_drafting,
                            self.iso_plane,
                            self.snap_angle_deg,
                        );
                    } else if self.polar_mode {
                        pt = polar_constrain_near(
                            pt,
                            base,
                            &self.polar_angles(i, 0.0),
                            input.view_rot,
                            input.eye,
                            input.bounds,
                            self.snapper.osnap_radius_px,
                            &ucs_xf,
                        );
                    }
                }
            }
            pt
        };
        // Clamp to world XY only when no UCS is active; with a UCS the point already
        // lies on the UCS plane. A genuine 3D object snap keeps its elevation, and
        // only grid snaps and misses are flattened.
        if pick.command
            && self.tabs[i].active_ucs.is_none()
            && !pick.cursor_plane
            && !snap_keeps_elevation(snap.marker.map(|hit| hit.snap_type))
        {
            pt.z = 0.0;
        }
        self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.cursor_axis())
            .and_then(|(origin, direction)| {
                command_axis_point(
                    snap.marker,
                    input.local,
                    input.bounds,
                    input.view_rot,
                    input.eye,
                    origin,
                    direction,
                )
            })
            .unwrap_or(pt)
    }

    /// Tab on a point prompt steps to the next snap candidate at the pointer. It
    /// applies only when the canvas owns the key (no text field took it), a point
    /// is requested, no DYN field is in use, and the pointer has more than one
    /// candidate in the aperture. Returns whether the candidate was cycled; when it
    /// was not, the caller keeps Tab's DYN and focus meaning.
    pub(crate) fn cycle_snap_candidate(&mut self, i: usize) -> bool {
        let Some(command) = self.tabs[i].active_cmd.as_ref() else {
            return false;
        };
        // A point is requested unless the step collects free text or an entity,
        // a tangent or a selection. Keyword options (LINE's Undo) still ask for one.
        let point_requested = command.input_kind() != crate::command::InputKind::FreeText
            && !command.needs_entity_pick()
            && !command.needs_tangent_pick()
            && !command.is_selection_gathering();
        if !point_requested || !self.command_line.input.is_empty() {
            return false;
        }
        let dyn_in_use = self.tabs[i].dyn_active != 0
            || self.tabs[i].dyn_fields.iter().any(|field| {
                field
                    .buffer
                    .as_deref()
                    .is_some_and(|value| !value.trim().is_empty())
            });
        if dyn_in_use {
            return false;
        }
        let Some(canvas) = self.tabs[i].scene.selection.borrow().input.last_move_pos else {
            return false;
        };
        let camera = self.tabs[i].scene.camera_generation;
        let index = self
            .snap_cycle
            .filter(|c| c.tab == i && c.canvas == canvas && c.camera == camera)
            .map_or(0, |c| c.index)
            + 1;
        self.snap_cycle = Some(crate::app::SnapCycle {
            tab: i,
            canvas,
            camera,
            index,
            len: 0,
        });
        // Re-resolve the same pointer, so the marker, the preview and the OTRACK
        // guide show the candidate the next click will accept.
        let _ = self.on_viewport_move_at(canvas, false);
        match self.snap_cycle {
            Some(cycle) if cycle.len > 1 => true,
            _ => {
                self.snap_cycle = None;
                false
            }
        }
    }

    /// Whether a Tab cycle is in progress at this pointer position.
    pub(crate) fn snap_cycle_at(&self, i: usize, canvas: iced::Point) -> bool {
        self.snap_cycle.is_some_and(|c| {
            c.tab == i && c.canvas == canvas && c.camera == self.tabs[i].scene.camera_generation
        })
    }

    /// Report an intersection sweep that ran out of work. The notice is shown once,
    /// and again only after a snap that did not hit the limit.
    fn note_snap_work_limit(&mut self) {
        if self.snapper.take_work_limit_notice() {
            if !self.snap_limit_noted {
                self.snap_limit_noted = true;
                self.command_line.push_info(
                    "Object snap checked the crossings nearest the cursor only: too many objects overlap the aperture. Zoom in to check every crossing.",
                );
            }
        } else {
            self.snap_limit_noted = false;
        }
    }
}

impl OpenCADStudio {
    /// The polar tracking angles on tab `tab`: POLARANG's increment, POLARADDANG's
    /// additional angles when they are on, and POLARMODE's relative reference, the
    /// last segment of the active command. `base_deg` is the absolute angle the
    /// multiples start from when there is no reference.
    pub(in crate::app) fn polar_angles(
        &self,
        tab: usize,
        base_deg: f64,
    ) -> crate::app::helpers::PolarAngles {
        let reference = if self.polar_relative {
            self.tabs[tab]
                .active_cmd
                .as_ref()
                .and_then(|command| command.last_segment_direction())
        } else {
            None
        };
        crate::app::helpers::PolarAngles {
            step_deg: self.polar_increment_deg,
            base_deg,
            reference,
            additional_deg: if self.polar_additional_on {
                self.polar_additional_deg.clone()
            } else {
                Vec::new()
            },
        }
    }

    /// The POLAR tooltip path of `point` on the polar ray from `base`: its distance,
    /// and its angle from the reference under POLARMODE relative, or from the UCS X
    /// axis otherwise.
    pub(crate) fn polar_tag(
        &self,
        tab: usize,
        base: glam::DVec3,
        point: glam::DVec3,
    ) -> Option<crate::snap::PathTag> {
        let angles = self.polar_angles(tab, 0.0);
        let ucs = self.tabs[tab].ucs_xform();
        let p = ucs.to_ucs(point);
        let b = ucs.to_ucs(base);
        let (dx, dy) = (p.x - b.x, p.y - b.y);
        let distance = dx.hypot(dy);
        if distance < 1e-9 {
            return None;
        }
        let from = angles.reference.map_or(0.0, |reference| {
            crate::app::helpers::reference_angle_deg(reference, &ucs)
        });
        Some(crate::snap::PathTag::Polar {
            distance,
            angle_deg: (dy.atan2(dx).to_degrees() - from).rem_euclid(360.0),
        })
    }

    /// Hand the polar angles of the active point to the snap engine, so OTRACK's
    /// polar rays follow POLARMODE and POLARADDANG the same way the point does.
    pub(crate) fn sync_polar_tracking(&mut self, tab: usize) {
        let angles = self.polar_angles(tab, 0.0);
        self.snapper.polar_reference = if self.polar_mode {
            angles.reference
        } else {
            None
        };
        self.snapper.polar_additional_deg = if self.polar_mode {
            angles.additional_deg
        } else {
            Vec::new()
        };
    }

    fn active_construction_ray(
        &self,
        tab: usize,
        cursor: glam::DVec3,
        base: glam::DVec3,
        view_rot: glam::Mat4,
        eye: glam::DVec3,
        bounds: iced::Rectangle,
    ) -> Option<(glam::DVec3, glam::DVec3)> {
        let ucs = self.tabs[tab].ucs_xform();
        let mut target = if self.ortho_mode {
            drafting_constrain(
                cursor,
                base,
                &ucs,
                self.isometric_drafting,
                self.iso_plane,
                self.snap_angle_deg,
            )
        } else if self.polar_mode {
            polar_constrain_if_near(
                cursor,
                base,
                &self.polar_angles(tab, 0.0),
                view_rot,
                eye,
                bounds,
                self.snapper.osnap_radius_px,
                &ucs,
            )?
        } else {
            return None;
        };
        if self.tabs[tab].active_ucs.is_none() {
            target.z = base.z;
        }
        Some((base, target))
    }

    fn active_axis_lock(
        &mut self,
        tab: usize,
        cursor: glam::DVec3,
        base: glam::DVec3,
        allowed: bool,
    ) -> Option<glam::DVec3> {
        if self.shift_down && allowed {
            if self.axis_lock_dir.is_none() {
                let ucs = self.tabs[tab].ucs_xform();
                // Shift lock follows the polar angles only while POLAR is on; its
                // multiples start from the snap angle, as the lock always has.
                let angles = self
                    .polar_mode
                    .then(|| self.polar_angles(tab, f64::from(self.snap_angle_deg)));
                self.axis_lock_dir = axis_lock_capture(
                    cursor,
                    base,
                    angles.as_ref(),
                    &ucs,
                    self.isometric_drafting,
                    self.iso_plane,
                    self.snap_angle_deg,
                );
            }
        } else {
            self.axis_lock_dir = None;
        }
        self.axis_lock_dir
    }

    fn active_otrack_hit(
        &self,
        tab: usize,
        cursor: glam::DVec3,
        snap: Option<crate::snap::SnapResult>,
        base: Option<glam::DVec3>,
        drafting: bool,
        view_rot: glam::Mat4,
        eye: glam::DVec3,
        bounds: iced::Rectangle,
    ) -> Option<crate::snap::OtrackHit> {
        let intersection = snap.filter(|hit| hit.snap_type == crate::snap::SnapType::Intersection);

        // Ordinary object snaps suppress OTRACK. Extension and Intersection are
        // exceptions: both may lie on an active tracking vector.
        if snap.is_some_and(|hit| {
            !matches!(
                hit.snap_type,
                crate::snap::SnapType::Extension | crate::snap::SnapType::Intersection
            )
        }) {
            return None;
        }

        let required_crossing_ray = match snap {
            Some(extension) if extension.snap_type == crate::snap::SnapType::Extension => {
                Some((extension.extension_origin?, extension.extension_dir?))
            }
            _ => None,
        };

        // When Intersection has already won OSNAP selection, test OTRACK at the
        // exact intersection rather than at the free cursor position.
        let track_cursor = intersection.map(|hit| hit.world).unwrap_or(cursor);

        let step = (self.polar_mode && drafting).then_some(self.polar_increment_deg);
        let (_, (ucs_x, ucs_y, _)) = self.drafting_grid_basis(tab);

        let mut hit = self.snapper.otrack_snap(
            track_cursor,
            view_rot,
            eye,
            bounds,
            step,
            base,
            required_crossing_ray,
            self.ortho_mode && drafting,
            ucs_x,
            ucs_y,
        )?;

        if let Some(intersection) = intersection {
            // Only keep the vector when it really passes through the highlighted
            // intersection. This avoids showing an unrelated nearby tracking ray.
            let ndc = view_rot.project_point3((hit.aligned - eye).as_vec3());
            let aligned_screen = iced::Point::new(
                (ndc.x + 1.0) * 0.5 * bounds.width,
                (1.0 - ndc.y) * 0.5 * bounds.height,
            );

            let dx = aligned_screen.x - intersection.screen.x;
            let dy = aligned_screen.y - intersection.screen.y;

            if dx * dx + dy * dy > 4.0 {
                return None;
            }

            // OTRACK is only providing the visual/reference vector here.
            // Intersection remains the exact picked point.
            hit.aligned = intersection.world;
        }

        Some(hit)
    }

    /// Write PDSIZE from the dialog buffer with the current relative/absolute
    /// sign. A relative size is stored negative; absolute positive. Switching to
    /// absolute with an empty/zero size seeds a positive value from the current
    /// on-screen size so the point stays representable (PDSIZE 0 always reads as
    /// relative, so absolute needs a non-zero magnitude).
    pub(in crate::app) fn apply_point_size(&mut self) {
        let i = self.active_tab;
        let mut mag = self
            .point_size_buf
            .trim()
            .parse::<f64>()
            .unwrap_or(0.0)
            .abs();
        if !self.point_size_relative && mag == 0.0 {
            let wpp = self.tabs[i].scene.world_per_pixel().unwrap_or(0.0);
            let viewport_height = self.tabs[i].scene.selection.borrow().view.vp_size.1;
            mag = if wpp > 0.0 {
                crate::entities::point::relative_world_size(0.0, wpp, viewport_height)
            } else {
                1.0
            };
            self.point_size_buf = format!("{mag:.4}");
        }
        let next = if self.point_size_relative { -mag } else { mag };
        self.push_undo_snapshot(i, "PDSIZE");
        self.tabs[i].scene.document.header.point_display_size = next;
        self.tabs[i].scene.invalidate_point_dependencies();
        self.tabs[i].dirty = true;
    }

    /// Replace the `mask` bits of PDMODE with `value`, rebuild the point glyphs
    /// and mark the document dirty. Used by the Point Style (DDPTYPE) dialog.
    pub(in crate::app) fn set_point_mode_bits(&mut self, mask: i16, value: i16) {
        let i = self.active_tab;
        let cur = self.tabs[i].scene.document.header.point_display_mode;
        let next = (cur & !mask) | (value & mask);
        if next == cur {
            return;
        }
        self.push_undo_snapshot(i, "PDMODE");
        self.tabs[i].scene.document.header.point_display_mode = next;
        self.tabs[i].scene.invalidate_point_dependencies();
        self.tabs[i].dirty = true;
    }

    /// Mirror the live grid display + grid-snap toggles onto tab `i`'s active
    /// model tile so a save writes them to that viewport's VPort entry (#121).
    pub(in crate::app) fn sync_vport_display(&mut self, i: usize) {
        let grid_on = self.show_grid;
        let snap_on = self.snapper.grid_snap();
        self.tabs[i]
            .scene
            .set_active_tile_grid_snap(grid_on, snap_on);
    }

    /// Grid origin plus the rotated/isometric axes used by both drawing and snap.
    /// SNAPBASE, when set, is the origin: the displayed grid and grid snap start
    /// at the same point (W20-C).
    pub(in crate::app) fn drafting_grid_basis(
        &self,
        i: usize,
    ) -> (glam::DVec3, (glam::DVec3, glam::DVec3, glam::DVec3)) {
        let (ucs_origin, (x, y, z)) = self.tabs[i].ucs_grid_basis();
        let origin = self.snapper.snap_base.unwrap_or(ucs_origin);
        let (x, y, z) = drafting_axes(
            x,
            y,
            z,
            self.isometric_drafting,
            self.iso_plane,
            self.snap_angle_deg,
        );
        (origin, (x, y, z))
    }

    /// Adopt the active viewport's display state into the live toggles. Called
    /// on load and whenever the active tab or viewport changes.
    ///
    /// Grid *snap* (`SnapType::Grid`) is deliberately NOT adopted here: it stays
    /// off by default everywhere and is controlled solely by the user's snap
    /// toggle, so it never silently leaks into object-snap when entering a
    /// viewport whose stored `snap_on` flag happens to be set.
    pub(in crate::app) fn adopt_view_display(&mut self, i: usize) {
        if let Some((grid_on, _snap_on)) = self.tabs[i].scene.active_tile_grid_snap() {
            self.show_grid = grid_on;
        }
        // SNAPBASE is the view's own: the grid and grid snap start there (W20-C).
        self.snapper.snap_base = self.tabs[i].scene.active_tile_snap_base();
        let ortho =
            self.tabs[i].scene.active_camera_projection() == crate::scene::Projection::Orthographic;
        self.ribbon.set_ortho(ortho);
    }

    pub(in crate::app) fn sync_render_mode_to_active_tile(&mut self, i: usize) {
        use codec::entities::ViewportRenderMode as M;
        if self.tabs[i].scene.current_layout != "Model" {
            return;
        }
        let mode = self.tabs[i].scene.active_model_tile_render_mode();
        if self.tabs[i].render_mode == mode {
            return;
        }
        let label = match mode {
            M::Wireframe2D => "Wireframe 2D",
            M::Wireframe3D => "Wireframe 3D",
            M::HiddenLine => "Hidden Line",
            M::FlatShaded => "Flat Shaded",
            M::GouraudShaded => "Gouraud Shaded",
            M::FlatShadedWithEdges => "Flat Shaded + Edges",
            M::GouraudShadedWithEdges => "Gouraud Shaded + Edges",
        };
        self.tabs[i].render_mode = mode;
        let wf = matches!(mode, M::Wireframe2D | M::Wireframe3D);
        self.tabs[i].wireframe = wf;
        self.ribbon.set_wireframe(wf);
        self.tabs[i].visual_style = label.into();
        self.tabs[i].scene.bump_geometry_no_blocks();
    }

    /// Project a pane-local cursor onto the active drawing plane and return a
    /// **model-space** point. Inside a floating viewport `edit_cam` is the
    /// viewport's own camera (a target-plane / UCS pick there already yields
    /// model coords); otherwise the paper camera projects onto the sheet and
    /// the result is mapped paper→model. Used by the readout, snap and click
    /// paths so all three agree on the cursor's model location.

    pub(in crate::app) fn cursor_model_point(
        &self,
        i: usize,
        edit_cam: &Option<crate::scene::view::camera::Camera>,
        p: iced::Point,
        bounds: iced::Rectangle,
    ) -> glam::DVec3 {
        // Model-space input always belongs to a drawing plane. With no active
        // UCS that plane is world XY; using the camera target plane and only
        // clearing Z afterwards shifts the picked point on screen in an
        // oblique view. Plain paper space still uses the camera target plane.
        let plane = if self.tabs[i].editing_model_space() {
            self.tabs[i]
                .active_cmd
                .as_ref()
                .and_then(|command| command.cursor_plane())
                .or_else(|| {
                    Some(match self.tabs[i].active_ucs.as_ref() {
                        Some(ucs) => (
                            ucs_z_axis(ucs),
                            glam::DVec3::new(ucs.origin.x, ucs.origin.y, ucs.origin.z),
                        ),
                        None => (glam::DVec3::Z, glam::DVec3::ZERO),
                    })
                })
        } else {
            None
        };
        let pick = |cam: &crate::scene::view::camera::Camera| match plane {
            Some((normal, origin)) => cam.pick_on_plane(p, bounds, normal.as_vec3(), origin),
            None => Some(cam.pick_on_target_plane(p, bounds)),
        };
        let picked = match edit_cam {
            Some(cam) => pick(cam),
            None => {
                let paper = {
                    let c = self.tabs[i].scene.camera.borrow();
                    pick(&c)
                };
                paper.map(|paper| self.tabs[i].scene.paper_to_model(paper))
            }
        };
        // The drawing plane is seen edge-on, so no point of it is under the cursor:
        // the move is ignored and the pointer keeps its last point. It is never the
        // plane origin (PK1-017).
        picked.unwrap_or(self.tabs[i].last_cursor_world)
    }

    /// An acquired planar profile can lie away from the current UCS plane.
    /// Reproject the cursor onto that profile before using it as a drag anchor
    /// or looking for its supporting solid face.
    fn profile_pick_point(
        &self,
        i: usize,
        handle: Handle,
        edit_cam: &Option<crate::scene::view::camera::Camera>,
        cursor: iced::Point,
        bounds: iced::Rectangle,
    ) -> Option<glam::DVec3> {
        let entity = self.tabs[i].scene.document.get_entity(handle)?;
        let (plane, _, _) = crate::scene::model::presspull_model::profile_geometry(entity)?;
        let normal = glam::DVec3::from_array(plane.normal()?).as_vec3();
        let origin = glam::DVec3::from_array(plane.origin);
        // Edge-on to the profile's plane there is no point to drag from (PK1-017).
        let point = match edit_cam {
            Some(camera) => camera.pick_on_plane(cursor, bounds, normal, origin),
            None => self.tabs[i]
                .scene
                .camera
                .borrow()
                .pick_on_plane(cursor, bounds, normal, origin),
        }?;
        point.is_finite().then_some(point)
    }

    /// Projection + hit-test wires for the active pane. Inside a floating
    /// viewport (`edit_cam` Some) it returns the viewport camera and the live
    /// **model** wires, so wire / hatch picking lands on the entity under the
    /// cursor exactly where the GPU draws it; otherwise the model/paper camera
    /// and the normal hit-test wires. `bounds` is the pane-local rectangle.

    /// The entities a selection box from `a` to `p` (tile pixels) catches,
    /// as a window or crossing, through the wire, hatch and mesh tests — the
    /// one box test the drag and click-move-click gestures and automation
    /// share. The selection filter is the caller's.
    pub(in crate::app) fn box_selection_handles(
        &self,
        i: usize,
        edit_cam: &Option<crate::scene::view::camera::Camera>,
        bounds: iced::Rectangle,
        a: iced::Point,
        p: iced::Point,
        crossing: bool,
    ) -> (Vec<Handle>, BoxSelectTiming) {
        let (view_rot, eye, all_wires) = self.pick_view(i, edit_cam, bounds);
        let world_aabb = [a, iced::Point::new(a.x, p.y), p, iced::Point::new(p.x, a.y)]
            .map(|point| self.cursor_model_point(i, edit_cam, point, bounds))
            .into_iter()
            .fold(
                [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY],
                |mut aabb, world| {
                    aabb[0] = aabb[0].min(world.x);
                    aabb[1] = aabb[1].min(world.y);
                    aabb[2] = aabb[2].max(world.x);
                    aabb[3] = aabb[3].max(world.y);
                    aabb
                },
            );
        // A large box selection was slow and two guesses about which step
        // owns the time were both wrong, so each step is timed.
        let elapsed = |start: Option<Instant>| {
            start.map_or(0.0, |start| start.elapsed().as_secs_f64() * 1000.0)
        };
        let mut timing = BoxSelectTiming::default();
        let t_sel = crate::perf::enabled().then(Instant::now);
        let area_candidates = self.tabs[i].scene.interaction_candidates_in_aabb(
            all_wires,
            world_aabb,
            [a.x.min(p.x), a.y.min(p.y), a.x.max(p.x), a.y.max(p.y)],
            view_rot,
            eye,
            bounds,
        );
        timing.candidates = elapsed(t_sel);
        let t_hit = crate::perf::enabled().then(Instant::now);
        let scene = &self.tabs[i].scene;
        let candidate_handles = scene.interaction_candidate_handles(&area_candidates);
        timing.handles = elapsed(t_hit);
        let picks = scene.screen_picks(view_rot, eye, bounds);
        let mut handles: Vec<Handle> = scene::pick::hit_test::box_hit(
            a,
            p,
            crossing,
            &area_candidates,
            view_rot,
            eye,
            bounds,
            Some(&picks),
        )
        .into_iter()
        .filter_map(|s| Scene::handle_from_wire_name(s))
        .collect();
        timing.wires = elapsed(t_hit);
        handles.extend(scene::pick::hit_test::box_hit_hatch(
            a,
            p,
            crossing,
            &scene.visible_hatches_for_click(candidate_handles.as_ref()),
            view_rot,
            eye,
            bounds,
            candidate_handles.as_ref(),
        ));
        handles.extend(scene::pick::hit_test::box_hit_insert_hatch(
            a,
            p,
            crossing,
            scene.insert_hatches_for_click().as_ref(),
            view_rot,
            eye,
            bounds,
            candidate_handles.as_ref(),
        ));
        timing.hatch = elapsed(t_hit);
        handles.extend(scene.mesh_box_hit(
            a,
            p,
            crossing,
            view_rot,
            eye,
            bounds,
            candidate_handles.as_ref(),
        ));
        handles.extend(scene.block_mesh_box_hit(
            a,
            p,
            crossing,
            view_rot,
            eye,
            bounds,
            candidate_handles.as_ref(),
        ));
        timing.hit = elapsed(t_hit);
        (handles, timing)
    }

    pub(in crate::app) fn pick_view(
        &self,
        i: usize,
        edit_cam: &Option<crate::scene::view::camera::Camera>,
        bounds: iced::Rectangle,
    ) -> (
        glam::Mat4,
        glam::DVec3,
        crate::scene::resident::ResidentWires,
    ) {
        match edit_cam {
            Some(cam) => {
                let wires = match self.tabs[i].scene.active_viewport {
                    Some(h) => self.tabs[i]
                        .scene
                        .model_wires_for_viewport_arc(h, bounds.height),
                    None => self.tabs[i].scene.hit_test_wires(),
                };
                (cam.view_proj_rte(bounds), cam.eye(), wires)
            }
            None => {
                let (view_rot, eye) = {
                    let c = self.tabs[i].scene.camera.borrow();
                    (c.view_proj_rte(bounds), c.eye())
                };
                (view_rot, eye, self.tabs[i].scene.hit_test_wires())
            }
        }
    }

    pub(in crate::app) fn grip_edit_for_hit(
        &mut self,
        i: usize,
        handle: Handle,
        grip_id: usize,
        is_translate: bool,
        world: glam::DVec3,
    ) -> GripEdit {
        let axis = self.tabs[i]
            .selected_grip_handles
            .iter()
            .copied()
            .zip(self.tabs[i].selected_grips.iter())
            .find(|(owner, grip)| *owner == handle && grip.id == grip_id)
            .and_then(|(_, grip)| grip.axis);

        // A group's centre grip moves every member of the group, each as a
        // translate, as one edit.
        if crate::app::group_grips::is_group_centre_grip(grip_id) {
            let index = grip_id - crate::app::group_grips::GROUP_CENTRE_GRIP_BASE;
            let members = self.tabs[i]
                .selected_group_grip_members
                .get(index)
                .cloned()
                .unwrap_or_default();
            self.tabs[i].hot_grips.clear();
            let mut edit = GripEdit::single(handle, grip_id, true, world);
            edit.targets = members
                .into_iter()
                .map(|member| GripTarget {
                    handle: member,
                    grip_id,
                    is_translate: true,
                    last_world: world,
                })
                .collect();
            return edit;
        }

        // A move-gizmo part moves its cloud alone, along its axis or plane.
        let gizmo_shape = self.tabs[i]
            .selected_grip_handles
            .iter()
            .copied()
            .zip(self.tabs[i].selected_grips.iter())
            .find(|(owner, grip)| *owner == handle && grip.id == grip_id)
            .map(|(_, grip)| grip.shape)
            .filter(|shape| {
                matches!(
                    shape,
                    crate::scene::model::object::GripShape::GizmoAxis(_)
                        | crate::scene::model::object::GripShape::GizmoPlane(_)
                )
            });
        if let Some(shape) = gizmo_shape {
            self.tabs[i].hot_grips.clear();
            let mut edit = GripEdit::single(handle, grip_id, true, world);
            edit.axis = axis;
            edit.gizmo = true;
            if let crate::scene::model::object::GripShape::GizmoPlane(k) = shape {
                let (a, b) = crate::scene::pick::grip::gizmo_plane_axes(k);
                edit.plane = Some(
                    crate::scene::pick::grip::gizmo_axis(a)
                        .cross(crate::scene::pick::grip::gizmo_axis(b)),
                );
            }
            return edit;
        }

        let clicked_is_hot = self.tabs[i].hot_grips.contains(&(handle, grip_id));

        let mut targets: Vec<GripTarget> = if clicked_is_hot {
            // Explicit hot grips keep their existing multi-grip behaviour.
            self.tabs[i]
                .selected_grip_handles
                .iter()
                .copied()
                .zip(self.tabs[i].selected_grips.iter())
                .filter(|(owner, grip)| self.tabs[i].hot_grips.contains(&(*owner, grip.id)))
                .filter(|(_, grip)| !crate::app::dynamic_params::is_reference_grip(grip.id))
                .map(|(owner, grip)| GripTarget {
                    handle: owner,
                    grip_id: grip.id,
                    is_translate: grip.is_midpoint,
                    last_world: grip.world,
                })
                .collect()
        } else {
            // A normal click on coincident grips stretches all selected grips that
            // share the same geometric point. Use a tiny world-space tolerance:
            // visually-near grips caused by zoom must remain independent.
            self.tabs[i].hot_grips.clear();

            const COINCIDENT_GRIP_EPSILON: f64 = 1.0e-9;
            let epsilon_sq = COINCIDENT_GRIP_EPSILON * COINCIDENT_GRIP_EPSILON;

            self.tabs[i]
                .selected_grip_handles
                .iter()
                .copied()
                .zip(self.tabs[i].selected_grips.iter())
                .filter(|(_, grip)| !crate::app::dynamic_params::is_reference_grip(grip.id))
                .filter(|(_, grip)| (grip.world - world).length_squared() <= epsilon_sq)
                .map(|(owner, grip)| GripTarget {
                    handle: owner,
                    grip_id: grip.id,
                    is_translate: grip.is_midpoint,
                    last_world: grip.world,
                })
                .collect()
        };

        // A midpoint/centre grip translates its whole entity. If that entity also
        // has coincident point grips, applying both would move it twice; one
        // translate target owns that entity in that case.
        let translate_handles: rustc_hash::FxHashSet<_> = targets
            .iter()
            .filter(|target| target.is_translate)
            .map(|target| target.handle)
            .collect();

        let mut used_translates = rustc_hash::FxHashSet::default();

        targets.retain(|target| {
            if translate_handles.contains(&target.handle) {
                target.is_translate && used_translates.insert(target.handle)
            } else {
                true
            }
        });

        if targets.is_empty() {
            let mut edit = GripEdit::single(handle, grip_id, is_translate, world);
            edit.axis = axis;
            return edit;
        }

        // An axis constraint belongs to a single grip. When several coincident
        // grips participate, let the common cursor delta drive all of them.
        let axis = (targets.len() == 1).then_some(axis).flatten();

        GripEdit {
            handle,
            grip_id,
            origin_world: world,
            last_world: world,
            mode: GripEditMode::Stretch,
            axis,
            targets,
            rectangle_frame: None,
            plane: None,
            grab: None,
            gizmo: false,
        }
    }

    /// The selected grip under the screen point `p`, as the hover and the
    /// UCS icon's press test see it.
    fn selected_grip_hit(
        &self,
        i: usize,
        p: iced::Point,
    ) -> Option<(usize, usize, bool, glam::DVec3)> {
        let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
        let bounds = iced::Rectangle {
            x: 0.0,
            y: 0.0,
            width: vw,
            height: vh,
        };
        let is_paper = self.tabs[i].scene.current_layout != "Model";
        // In-viewport grips are model-space — project with the viewport camera
        // at the viewport's own rect; the cursor is mapped into that rect.
        let edit_frame = self.tabs[i].scene.viewport_edit_frame((vw, vh));
        if let Some((cam, full)) = &edit_frame {
            let local = iced::Rectangle {
                x: 0.0,
                y: 0.0,
                width: full.width,
                height: full.height,
            };
            let p_local = iced::Point::new(p.x - full.x, p.y - full.y);
            find_hit_grip_rte(
                p_local,
                &self.tabs[i].selected_grips,
                cam.view_proj_rte(local),
                cam.eye(),
                local,
            )
        } else if is_paper {
            let cam = self.tabs[i].scene.camera.borrow();
            let aspect = if vh > 0.0 { vw / vh } else { 1.0 };
            let half_h = cam.ortho_size();
            let half_w = half_h * aspect;
            let tx = cam.target.x as f32;
            let ty = cam.target.y as f32;
            drop(cam);
            find_hit_grip_paper(
                p,
                &self.tabs[i].selected_grips,
                tx,
                ty,
                half_w,
                half_h,
                bounds,
            )
        } else {
            let cam = self.tabs[i].scene.camera.borrow();
            find_hit_grip(p, &self.tabs[i].selected_grips, &cam, bounds)
        }
    }

    /// The selected grip a left press at `p` (full canvas of `vw` by `vh`)
    /// takes: hit-tested in the active tile or floating viewport, as the
    /// press picks it, and only while a grip may be picked.
    fn press_grip_hit(
        &self,
        i: usize,
        p: iced::Point,
        vw: f32,
        vh: f32,
    ) -> Option<(usize, usize, bool, glam::DVec3)> {
        if !self.grip_pick_available(i)
            || self.tabs[i].active_grip.is_some()
            || self.client_pick_pending(i)
            || self.tabs[i].selected_grips.is_empty()
        {
            return None;
        }
        let edit_frame = self.tabs[i].scene.viewport_edit_frame((vw, vh));
        let tile = match &edit_frame {
            Some((_, full)) => *full,
            None => self.tabs[i].scene.active_model_tile_bounds(vw, vh),
        };
        let p = iced::Point::new(p.x - tile.x, p.y - tile.y);
        let (vw, vh) = (tile.width, tile.height);
        let bounds = iced::Rectangle {
            x: 0.0,
            y: 0.0,
            width: vw,
            height: vh,
        };
        let is_paper = self.tabs[i].scene.current_layout != "Model";
        // In-viewport grips are model-space; project them with the viewport
        // camera so they hit-test where the GPU draws them. Paper-space
        // entities use the 2-D paper transform; the model tab uses the model
        // camera.
        if let Some((cam, _)) = &edit_frame {
            find_hit_grip_rte(
                p,
                &self.tabs[i].selected_grips,
                cam.view_proj_rte(bounds),
                cam.eye(),
                bounds,
            )
        } else if is_paper {
            let cam = self.tabs[i].scene.camera.borrow();
            let aspect = if vh > 0.0 { vw / vh } else { 1.0 };
            let half_h = cam.ortho_size();
            let half_w = half_h * aspect;
            let tx = cam.target.x as f32;
            let ty = cam.target.y as f32;
            drop(cam);
            find_hit_grip_paper(
                p,
                &self.tabs[i].selected_grips,
                tx,
                ty,
                half_w,
                half_h,
                bounds,
            )
        } else {
            let cam = self.tabs[i].scene.camera.borrow();
            find_hit_grip(p, &self.tabs[i].selected_grips, &cam, bounds)
        }
    }

    pub(in crate::app) fn update_grip_hover(&mut self, i: usize, p: iced::Point) {
        const HOVER_OPEN_MS: u128 = 1_000;
        const POPUP_DISMISS_PX: f32 = 80.0;
        if !self.grip_pick_available(i)
            || self.tabs[i].active_grip.is_some()
            || self.client_pick_pending(i)
            || self.tabs[i].selected_grips.is_empty()
        {
            self.grip_hover = None;
            self.grip_popup = None;
            return;
        }
        let hit = self.selected_grip_hit(i, p);
        match hit {
            Some((grip_index, grip_id, _, _)) => {
                let Some(&handle) = self.tabs[i].selected_grip_handles.get(grip_index) else {
                    self.grip_hover = None;
                    self.grip_popup = None;
                    return;
                };
                let same = self
                    .grip_hover
                    .as_ref()
                    .map_or(false, |h| h.handle == handle && h.grip_id == grip_id);
                if !same {
                    self.grip_hover = Some(crate::app::GripHover {
                        handle,
                        grip_id,
                        screen: p,
                        started: iced::time::Instant::now(),
                    });
                    if !self.grip_popup.as_ref().is_some_and(|popup| popup.pinned) {
                        self.grip_popup = None;
                    }
                } else if let Some(h) = self.grip_hover.as_mut() {
                    h.screen = p;
                }
                // Open popup once dwell crosses the threshold. The visibility
                // grip has its own click-to-open dropdown, so it gets no
                // hover grip-menu.
                if self.grip_popup.is_none()
                    && !crate::app::dynamic_params::is_reference_grip(grip_id)
                    && self
                        .grip_hover
                        .as_ref()
                        .map_or(false, |h| h.started.elapsed().as_millis() >= HOVER_OPEN_MS)
                {
                    let entity_opt = self.tabs[i].scene.document.get_entity(handle);
                    if let Some(e) = entity_opt {
                        use crate::entities::traits::EntityTypeOps;
                        let items = self
                            .array_grip_menu_items(i, handle, grip_id)
                            .unwrap_or_else(|| e.grip_menu(grip_id));
                        if !items.is_empty() {
                            let selected = items
                                .iter()
                                .position(|item| item.label.starts_with('✓'))
                                .unwrap_or(0);
                            self.grip_popup = Some(crate::app::GripPopup {
                                handle,
                                grip_id,
                                anchor: p,
                                items,
                                selected,
                                pinned: false,
                            });
                        }
                    }
                }
            }
            None => {
                self.grip_hover = None;
                if let Some(popup) = self.grip_popup.as_ref().filter(|popup| !popup.pinned) {
                    let dx = p.x - popup.anchor.x;
                    let dy = p.y - popup.anchor.y;
                    if (dx * dx + dy * dy).sqrt() > POPUP_DISMISS_PX {
                        self.grip_popup = None;
                    }
                }
            }
        }
    }

    pub(super) fn on_tick(&mut self, t: Instant) -> Task<Message> {
        let i = self.active_tab;
        self.tabs[i].scene.update(t - self.start);
        // Dynamic dimensions keep their screen size across zoom bands.
        self.tabs[i].scene.refresh_dynamic_dimension_scales(false);
        // Underlays are rasterised again for the zoom once it settles.
        self.tabs[i].scene.refresh_underlay_resolution(t);

        // If the camera moved since we last synced, write it back to
        // the document and mark the file dirty.
        let gen = self.tabs[i].scene.camera_generation;
        if gen != self.tabs[i].last_synced_camera_gen {
            self.tabs[i].last_synced_camera_gen = gen;
            if self.tabs[i].active_block_edit.is_some() {
                let camera = self.tabs[i].scene.camera.borrow().clone();
                if let Some(session) = self.tabs[i].active_block_edit_session_mut() {
                    session.editor_camera = camera;
                }
            } else if self.tabs[i].scene.active_viewport.is_some() {
                // Floating-viewport navigation writes its camera straight to
                // the viewport entity. Syncing the separate main camera here
                // can overwrite the saved Model/Paper view with a camera that
                // does not own this change.
                self.tabs[i].dirty = true;
            } else if self.tabs[i].scene.sync_camera_to_document() {
                self.tabs[i].dirty = true;
            }
        }

        // Surface any plugin-guard panic messages that piled up since
        // the last tick (the host singleton isn't reachable from inside
        // the plugin hooks, so they queue and we flush here). (#145)
        #[cfg(not(target_arch = "wasm32"))]
        for msg in crate::plugin::drain_errors() {
            self.command_line.push_error(&msg);
        }

        Task::none()
    }

    pub(super) fn on_set_render_mode(
        &mut self,
        mode: codec::entities::ViewportRenderMode,
    ) -> Task<Message> {
        use codec::entities::ViewportRenderMode as M;
        let i = self.active_tab;
        let label = match mode {
            M::Wireframe2D => "Wireframe 2D",
            M::Wireframe3D => "Wireframe 3D",
            M::HiddenLine => "Hidden Line",
            M::FlatShaded => "Flat Shaded",
            M::GouraudShaded => "Gouraud Shaded",
            M::FlatShadedWithEdges => "Flat Shaded + Edges",
            M::GouraudShadedWithEdges => "Gouraud Shaded + Edges",
        };
        // In a paper layout with an active (double-clicked)
        // viewport, the picker drives that viewport entity's own
        // render mode; the model-layout tab style is untouched.
        if self.tabs[i].scene.set_active_viewport_render_mode(mode) {
            self.tabs[i].scene.bump_geometry_no_blocks();
            self.tabs[i].dirty = true;
            self.command_line
                .push_output(crate::tf!("Viewport visual style: {label}", label = label).as_ref());
            return Task::none();
        }
        self.tabs[i].render_mode = mode;
        // Write the style onto the active Model tile alone so it
        // sticks when that tile loses focus and the other tiles keep
        // their own styles.
        self.tabs[i].scene.set_active_model_tile_render_mode(mode);
        // Keep the legacy `wireframe` bool synced — both wireframe
        // modes set it, everything else clears it.
        let wf = matches!(mode, M::Wireframe2D | M::Wireframe3D);
        self.tabs[i].wireframe = wf;
        self.ribbon.set_wireframe(wf);
        self.tabs[i].visual_style = label.into();
        // Re-upload face3d fills on the next frame — the render
        // pipeline keys its upload cache off `geometry_epoch`.
        self.tabs[i].scene.bump_geometry_no_blocks();
        self.tabs[i].dirty = true;
        self.command_line
            .push_output(crate::tf!("Visual style: {label}", label = label).as_ref());
        // The point cloud move gizmo follows the visual style.
        if i == self.active_tab {
            self.refresh_selected_grips();
        }
        Task::none()
    }

    pub(super) fn on_cursor_moved(
        &mut self,
        p: Point,
        expected_viewport: Option<codec::Handle>,
    ) -> Task<Message> {
        if self.color_pick_target.is_some() {
            return Task::none();
        }

        // `p` is relative to the ViewCube hit area's top-left. Map
        // it back to full-canvas coordinates so ViewportClick's
        // hit-test lines up. The hit area sits in the top-right of
        // the full canvas in model space, or of the active
        // viewport's screen rectangle in a paper layout.
        let i = self.active_tab;
        if self.tabs[i].scene.active_viewport != expected_viewport
            || (expected_viewport.is_none() && self.tabs[i].scene.current_layout != "Model")
        {
            return Task::none();
        }
        let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
        let (ox, oy) = match self.tabs[i]
            .scene
            .active_viewport
            .and_then(|h| self.tabs[i].scene.viewport_screen_rect(h, (vw, vh)))
        {
            Some(rect) => (
                rect.x + rect.width - VIEWCUBE_PAD - VIEWCUBE_HIT_SIZE,
                rect.y + VIEWCUBE_PAD,
            ),
            None => {
                // Model layout: the cube sits in the active tile's
                // top-right corner.
                let tb = self.tabs[i].scene.active_model_tile_bounds(vw, vh);
                (
                    tb.x + tb.width - VIEWCUBE_PAD - VIEWCUBE_HIT_SIZE,
                    tb.y + VIEWCUBE_PAD,
                )
            }
        };
        self.cursor_pos = iced::Point::new(ox + p.x, oy + p.y);

        // Drive the ViewCube hover highlight directly from this
        // message — it fires whenever the cube's hit-area overlay
        // sees motion, so we don't depend on the shader widget's
        // `Program::update` receiving the same event (overlays sit
        // above the shader and can mask it). Map the cursor into
        // the active viewport's local box and use that box's size,
        // since that's where the cube is actually drawn.
        let tile = match self.tabs[i]
            .scene
            .active_viewport
            .and_then(|h| self.tabs[i].scene.viewport_screen_rect(h, (vw, vh)))
        {
            Some(rect) => rect,
            None => self.tabs[i].scene.active_model_tile_bounds(vw, vh),
        };
        let cam_rot = self.tabs[i].scene.active_view_rotation_mat();
        let hover = hover_id(
            self.cursor_pos.x - tile.x,
            self.cursor_pos.y - tile.y,
            tile.width,
            tile.height,
            cam_rot,
            VIEWCUBE_PX,
        );
        self.tabs[i].scene.viewcube_hover.set(hover);
        Task::none()
    }

    /// A client automation pick (`getpoint`/`user_select`) is waiting on tab
    /// `i`'s document — the cursor behaves like a command point pick: the snap
    /// engine runs on every move and the marker stays until the pick settles.
    pub(super) fn client_pick_pending(&self, i: usize) -> bool {
        self.control
            .get_point
            .as_ref()
            .is_some_and(|session| session.document_id == self.tabs[i].id)
            || self
                .control
                .user_select
                .as_ref()
                .is_some_and(|session| session.document_id == self.tabs[i].id)
    }

    pub(in crate::app) fn on_viewport_move(&mut self, p: Point) -> Task<Message> {
        // Every pointer move of the model panes and of the single viewport comes
        // through here, so the in-place editor always knows where the pointer is.
        if let Some(ed) = self.mtext_editor.as_mut() {
            ed.pointer = Some(p);
        }
        self.on_viewport_move_at(p, true)
    }

    /// Move the active grip to the exact world point `world` (control
    /// `grip_drag`). The pointer `p` only drives the viewport's own pick, so
    /// a plain grip lands on `world` in f64 with no screen round trip.
    pub(in crate::app) fn on_grip_move_exact(
        &mut self,
        p: Point,
        world: glam::DVec3,
    ) -> Task<Message> {
        GRIP_EXACT_TARGET.with(|target| target.set(Some(world)));
        let task = self.on_viewport_move(p);
        GRIP_EXACT_TARGET.with(|target| target.set(None));
        task
    }

    /// Moves the active grip to the exact world point `world` through the
    /// viewport's own grip move, so the preview is the one a click makes (arc
    /// refit and Add Vertex included). Object snap, grid, ortho, polar and
    /// tracking are off for this move so nothing bends the point. `pick` only
    /// drives the viewport's pick. Returns false when the grip edit was
    /// cancelled before it moved.
    pub(in crate::app) fn move_active_grip_exact(
        &mut self,
        i: usize,
        pick: Point,
        world: glam::DVec3,
    ) -> bool {
        let saved = (
            self.snapper.snap_enabled,
            self.snapper.snap3d_enabled,
            self.snapper.grid_snap_on,
            self.snapper.otrack_enabled,
            self.ortho_mode,
            self.polar_mode,
        );
        self.snapper.snap_enabled = false;
        self.snapper.snap3d_enabled = false;
        self.snapper.grid_snap_on = false;
        self.snapper.otrack_enabled = false;
        self.ortho_mode = false;
        self.polar_mode = false;
        let _ = self.on_grip_move_exact(pick, world);
        (
            self.snapper.snap_enabled,
            self.snapper.snap3d_enabled,
            self.snapper.grid_snap_on,
            self.snapper.otrack_enabled,
            self.ortho_mode,
            self.polar_mode,
        ) = saved;
        self.tabs[i].active_grip.is_some()
    }

    /// Places the hot grip at a typed world point and commits it: the same
    /// grip move and release a click makes, at the exact f64 point, as one
    /// undo group. The point is already resolved by the shared point owner.
    pub(in crate::app) fn place_active_grip_at_typed_point(
        &mut self,
        world: glam::DVec3,
    ) -> Task<Message> {
        let i = self.active_tab;
        if self.dyn_grip_drag.is_some() {
            if let Err(message) = self.check_dynamic_grip_point(i, world) {
                self.command_line.push_error(&message);
                return Task::none();
            }
        }
        let Some(base) = self.tabs[i]
            .active_grip
            .as_ref()
            .map(|grip| grip.origin_world)
        else {
            return Task::none();
        };
        let pick = self.tabs[i].last_cursor_screen;
        if !self.move_active_grip_exact(i, pick, world) {
            self.command_line
                .push_error("The grip edit was cancelled before it moved; nothing was changed.");
            return Task::none();
        }
        let landed = self.tabs[i].active_grip.as_ref().is_some_and(|grip| {
            (grip.last_world - world).length() <= 1e-9 * world.length().max(1.0)
        });
        if !landed {
            // The viewport did not take the point (for example a ribbon menu
            // was open over the viewport). The grip keeps its last preview.
            self.command_line.push_error(
                "The typed point could not be applied to the grip; the grip is unchanged.",
            );
            return Task::none();
        }
        let task = self.commit_active_grip_edit();
        if self.tabs[i].active_grip.is_some() && world == base {
            self.command_line
                .push_info("The grip is at its base point; nothing was placed.");
        }
        self.sync_dyn_fields();
        self.reset_tracking_after_point();
        task
    }

    /// The pointer is at `p`. `advance` is the hover sampling a real move makes
    /// (dwell and parallel reference). A Tab cycle re-resolves the same pointer
    /// with it off, so the hover state is not sampled twice.
    pub(crate) fn on_viewport_move_at(&mut self, p: Point, advance: bool) -> Task<Message> {
        // A pan, orbit or zoom drag moved the view under the pointer: resolve the
        // active command's candidate on that view, once.
        if self.on_viewport_move_pass(p, advance, true) {
            self.refresh_command_pointer();
        }
        Task::none()
    }

    pub(in crate::app) fn start_queued_interaction_index_task(&mut self) -> Task<Message> {
        if self.active_interaction_index.is_none() {
            while let Some((tab_id, epoch, source, wires, _)) =
                self.queued_interaction_indices.pop_front()
            {
                let Some(i) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
                    continue;
                };
                if self.tabs[i].scene.geometry_epoch == epoch {
                    return self.start_interaction_index_task(i, wires, epoch, source);
                }
                let wires = self.tabs[i].scene.hit_test_wires();
                let height = self.tabs[i].scene.selection.borrow().view.vp_size.1;
                if let Some(task) = self.prepare_interaction_index_task(i, wires, height) {
                    return task;
                }
            }
        }
        Task::none()
    }

    /// One pointer pass. `navigate` applies a pan, orbit or zoom drag held on the
    /// middle button; without it the pass only re-resolves the pointer. Returns
    /// true when a navigation drag moved the view.
    fn on_viewport_move_pass(&mut self, p: Point, advance: bool, navigate: bool) -> bool {
        crate::perf::note_pointer_move();
        // A ribbon dropdown is open over the viewport. Its backdrop
        // cannot swallow cursor motion — in iced 0.14 mouse_area/opaque
        // capture only button presses, never CursorMoved — so the move
        // leaks through the stack to the pane mouse_area beneath and
        // would track the crosshair over the dropdown's empty areas.
        // Drop the move here instead. (#227)
        if self.ribbon.open_dropdown.is_some() || self.color_pick_target.is_some() {
            return false;
        }
        // A pointer that moved ends any Tab cycle: its candidates were for the old spot.
        if advance && self.snap_cycle.is_some_and(|cycle| cycle.canvas != p) {
            self.snap_cycle = None;
        }
        let i = self.active_tab;
        self.constraint_glyph_tooltip = None;
        let constraint_hover = self
            .constraint_glyph_under(i, p)
            .map(|(_, references)| references)
            .unwrap_or_default();
        self.tabs[i]
            .scene
            .set_constraint_hover_highlights(&constraint_hover);
        // Modifier-driven selection must be known before cursor_plane/axis and
        // drafting constraints are read, not merely before the final callback.
        if let Some(command) = self.tabs[i].active_cmd.as_mut() {
            command.set_ctrl(self.ctrl_down);
            command.set_shift(self.shift_down);
        }
        let perf_move = crate::perf::enabled();
        let move_started = Instant::now();

        // An engaged parameter grip of a dynamic reference: the cursor moves it.
        if self.tabs[i]
            .active_grip
            .as_ref()
            .is_some_and(|grip| grip.mode.is_dynamic_parameter())
        {
            let exact = GRIP_EXACT_TARGET.with(|target| target.get());
            self.drag_reference_grip(i, p, exact);
            self.tabs[i]
                .scene
                .selection
                .borrow_mut()
                .input
                .last_move_pos = Some(p);
            return false;
        }
        // UCS icon grip drag: map the cursor onto the UCS plane and
        // slide the origin / rotate the axis. Short-circuits pan & snap.
        if let Some(kind) = self.ucs_grip_drag {
            self.drag_ucs_grip(i, kind, p);
            self.tabs[i].scene.selection.borrow_mut().input.last_move_pos = Some(p);
            return false;
        }

        // Keep the ViewCube hover in sync as the cursor leaves the
        // hit-area overlay and moves over the rest of the viewport.
        // `hover_id` returns None outside the cube box, which clears
        // any stale highlight from the previous `CursorMoved`.
        let (svw, svh) = self.tabs[i].scene.selection.borrow().view.vp_size;
        let cube_tile = match self.tabs[i]
            .scene
            .active_viewport
            .and_then(|h| self.tabs[i].scene.viewport_screen_rect(h, (svw, svh)))
        {
            Some(rect) => rect,
            None => self.tabs[i].scene.active_model_tile_bounds(svw, svh),
        };
        let cam_rot = self.tabs[i].scene.active_view_rotation_mat();
        self.tabs[i].scene.viewcube_hover.set(hover_id(
            p.x - cube_tile.x,
            p.y - cube_tile.y,
            cube_tile.width,
            cube_tile.height,
            cam_rot,
            VIEWCUBE_PX,
        ));

        let navigating = self.tabs[i].scene.selection.borrow().input.middle_down;
        if navigating {
            self.clear_navigation_hover(i);
        } else {
            // Multi-functional grip hover: detect cursor sitting on a
            // selected entity's grip and, after a dwell, open the
            // popup menu. See scene::model::object::GripMenuItem.
            self.update_grip_hover(i, p);

            // UCS icon hover highlight (suppressed mid grip-drag).
            self.ucs_icon_hover = self.ucs_grip_drag.is_none()
                && self
                    .ucs_icon_hit_info(i, svw, svh)
                    .map(|h| over_ucs_icon(p, &h))
                    .unwrap_or(false);
        }

        let mut sel = self.tabs[i].scene.selection.borrow_mut();
        sel.input.last_move_pos = Some(p);

        if sel.input.right_down {
            if let Some(press) = sel.input.right_press_pos {
                let delta = p - press;
                sel.input.right_dragging |= delta.x * delta.x + delta.y * delta.y > 9.0;
            }
        }

        if sel.input.left_down {
            let press = sel.input.left_press_pos.unwrap_or(p);
            let dx = p.x - press.x;
            let dy = p.y - press.y;
            let dist2 = dx * dx + dy * dy;
            // The click that closes an open click-click window stays a click.
            if !sel.input.left_dragging && sel.gesture.box_anchor.is_none() && dist2 > 9.0 {
                sel.input.left_dragging = true;
                if self.pick_drag_rect {
                    // PICKDRAG 1 (#226): press-drag spans a RECTANGLE
                    // marquee — drive the existing box machinery (its
                    // overlay and completion) instead of the lasso.
                    sel.gesture.box_anchor = Some(press);
                    sel.gesture.box_current = Some(p);
                    if !sel.gesture.box_crossing_locked {
                        sel.gesture.box_crossing = p.x < press.x;
                    }
                } else {
                    sel.gesture.poly_active = true;
                    sel.gesture.poly_crossing = p.x < press.x;
                    sel.gesture.poly_points.clear();
                    sel.gesture.poly_points.push(press);
                    sel.gesture.poly_points.push(p);
                }
            } else if sel.input.left_dragging && sel.gesture.poly_active {
                if sel.gesture.poly_points.last().map_or(true, |lp| {
                    let ddx = p.x - lp.x;
                    let ddy = p.y - lp.y;
                    ddx * ddx + ddy * ddy > 16.0
                }) {
                    sel.gesture.poly_points.push(p);
                }
            } else if sel.input.left_dragging {
                if let Some(a) = sel.gesture.box_anchor {
                    sel.gesture.box_current = Some(p);
                    if !sel.gesture.box_crossing_locked {
                        sel.gesture.box_crossing = p.x < a.x;
                    }
                }
            }
        } else if sel.gesture.box_anchor.is_some() {
            sel.gesture.box_current = Some(p);
            if let Some(a) = sel.gesture.box_anchor {
                if !sel.gesture.box_crossing_locked {
                    sel.gesture.box_crossing = p.x < a.x;
                }
            }
        }

        let (mid_down, mid_last, vp_size) = (sel.input.middle_down, sel.input.middle_last_pos, sel.view.vp_size);
        if mid_down && navigate {
            if let Some(last) = mid_last {
                let (dx, dy) = (p.x - last.x, p.y - last.y);
                if self.tabs[i].zoom_dynamic_mode {
                    let bounds = self.tabs[i]
                        .scene
                        .active_model_tile_bounds(vp_size.0, vp_size.1);
                    drop(sel);
                    let zoom_delta = -dy * 0.03;
                    if self.tabs[i].scene.active_viewport.is_some() {
                        self.tabs[i].scene.pan_active_viewport(dx, 0.0, bounds);
                        self.tabs[i].scene.zoom_active_viewport(zoom_delta, None);
                    } else {
                        let local = iced::Point {
                            x: p.x - bounds.x,
                            y: p.y - bounds.y,
                        };
                        let local_bounds = iced::Rectangle {
                            x: 0.0,
                            y: 0.0,
                            width: bounds.width,
                            height: bounds.height,
                        };
                        let mut camera = self.tabs[i].scene.camera.borrow_mut();
                        camera.pan_screen(dx, 0.0, bounds.height);
                        camera.zoom_about_point(local, local_bounds, zoom_delta);
                    }
                    self.tabs[i].scene.camera_generation += 1;
                    self.tabs[i]
                        .scene
                        .record_nav_perf(crate::scene::NavPerfOp::Zoom, move_started);
                    let mut sel = self.tabs[i].scene.selection.borrow_mut();
                    // Latch the direction for the magnifier cursor. A dead
                    // zone keeps the +/- glyph from strobing when a slow drag
                    // wobbles a pixel either side of where it started.
                    if dy.abs() >= ZOOM_DIR_FLIP_PX {
                        sel.input.zoom_dir_out = dy > 0.0;
                    }
                    sel.input.middle_last_pos = Some(p);
                    return true;
                }
                // Shift+MMB drag orbits the model view instead of panning
                // — the requested Zoom=wheel / Pan=MMB / Rotate=Shift+MMB
                // scheme (#229). Floating viewports and paper keep the
                // plain MMB pan.
                if self.shift_down || self.tabs[i].orbit_mode {
                    if self.tabs[i].scene.active_viewport.is_some() {
                        // Orbit the floating viewport's own model view.
                        drop(sel);
                        self.tabs[i].scene.orbit_active_viewport(dx, dy);
                        self.tabs[i].scene.camera_generation += 1;
                        self.tabs[i]
                            .scene
                            .record_nav_perf(crate::scene::NavPerfOp::Rotate, move_started);
                        self.tabs[i].scene.selection.borrow_mut().input.middle_last_pos = Some(p);
                        return true;
                    } else if self.tabs[i].scene.current_layout == "Model" {
                        if sel.orbit.pivot.is_none() {
                            let scene = &self.tabs[i].scene;
                            let bounds = scene.active_model_tile_bounds(vp_size.0, vp_size.1);
                            sel.orbit.pivot = Some(
                                scene
                                    .orbit_pivot()
                                    .or_else(|| scene.view_center_surface_pivot(bounds))
                                    .unwrap_or_else(|| scene.camera.borrow().target),
                            );
                        }
                        let pivot = sel.orbit.pivot;
                        drop(sel);
                        self.tabs[i].scene.refresh_projection_bounds();
                        self.tabs[i].scene.camera.borrow_mut().orbit(dx, dy, pivot);
                        self.tabs[i].scene.camera_generation += 1;
                        self.tabs[i]
                            .scene
                            .record_nav_perf(crate::scene::NavPerfOp::Rotate, move_started);
                        self.tabs[i].scene.selection.borrow_mut().input.middle_last_pos = Some(p);
                        return true;
                    }
                    // Paper sheet is top-locked. Shift+MMB keeps its existing
                    // pan fallback; the explicit orbit tool does nothing here.
                    if self.tabs[i].orbit_mode {
                        sel.input.middle_last_pos = Some(p);
                        return false;
                    }
                }
                // Drop `sel` before calling mutable scene methods.
                drop(sel);
                // A middle-button pan drag is one ZOOM Previous entry: its view is
                // recorded on the first move, before the pan moves it (PK1-011).
                if !self.pan_drag_recorded {
                    self.tabs[i].scene.remember_current_view();
                    self.pan_drag_recorded = true;
                }
                self.pan_active_view(i, dx, dy, move_started);
                self.tabs[i].scene.selection.borrow_mut().input.middle_last_pos = Some(p);
                return true;
            }
            sel.input.middle_last_pos = Some(p);
        }

        let dragging = sel.input.left_down || sel.input.right_down || sel.input.middle_down;
        let vp_size = sel.view.vp_size;
        drop(sel);

        // The active pane already follows the cursor (each pane's own
        // mouse_area focuses it via `PaneMove` → `focus_model_pane`), so
        // the camera + tile bounds used for picking below are already the
        // pane the cursor is in.

        // Tile-relative picking: shadow `p` with the cursor mapped
        // into the active Model tile and `vp_size` with the tile's
        // size, so every pick / snap / view_proj below operates in
        // the active pane. `p_full` keeps the canvas-space cursor
        // for screen overlays (cursor marker, snap glyph).
        let p_full = p;
        // Inside a floating viewport (MSPACE) the active "pane" is the
        // viewport's own screen rectangle and its own camera — the very
        // camera the GPU draws the content with. Routing picking / snap
        // / projection through it makes in-viewport editing behave like
        // the main model view (model coords, no paper round-trip) and
        // track the viewport's pan / zoom / twist exactly.
        let edit_frame = self.tabs[i].scene.viewport_edit_frame(vp_size);
        let tile_b = match &edit_frame {
            Some((_, full)) => *full,
            None => self.tabs[i]
                .scene
                .active_model_tile_bounds(vp_size.0, vp_size.1),
        };
        let edit_cam = edit_frame.map(|(cam, _)| cam);
        let p = iced::Point {
            x: p_full.x - tile_b.x,
            y: p_full.y - tile_b.y,
        };
        let vp_size = (tile_b.width, tile_b.height);

        // ── Grip drag ─────────────────────────────────────────────
        if let Some(grip) = self.tabs[i].active_grip.clone() {
            if grip
                .targets
                .iter()
                .any(|target| self.tabs[i].scene.is_layer_locked(target.handle))
            {
                self.cancel_active_grip_edit();
                return false;
            }
            let grip_started = Instant::now();
            let (vw, vh) = vp_size;
            let bounds = iced::Rectangle {
                x: 0.0,
                y: 0.0,
                width: vw,
                height: vh,
            };
            // In a viewport, pick the cursor's model point with the
            // viewport camera directly; otherwise project on the paper
            // sheet and map to model. Either way `raw` is model space.
            let raw = match &edit_cam {
                Some(cam) => cam.pick_on_target_plane(p, bounds),
                None => {
                    let paper = self.tabs[i]
                        .scene
                        .camera
                        .borrow()
                        .pick_on_target_plane(p, bounds);
                    self.tabs[i].scene.paper_to_model(paper)
                }
            };
            let (view_rot, eye) = match &edit_cam {
                Some(cam) => (cam.view_proj_rte(bounds), cam.eye()),
                None => {
                    let cam = self.tabs[i].scene.camera.borrow();
                    (cam.view_proj_rte(bounds), cam.eye())
                }
            };

            let mut seen_handles = rustc_hash::FxHashSet::default();
            let edited_handles: Vec<_> = grip
                .targets
                .iter()
                .map(|target| target.handle)
                .filter(|handle| seen_handles.insert(*handle))
                .collect();

            // Initialize once: constraint solves may add neighbors to this gesture.
            // Wire entities use the overlay; solid meshes stay visible and move live.
            if self.grip_preview_handles.is_empty() {
                let preview_handles = self.tabs[i].scene.parametric_connected_handles(
                    self.tabs[i].current_parametric_scope(), &edited_handles, true,
                );
                if self.grip_dirty_before.is_none() {
                    self.grip_dirty_before = Some(self.tabs[i].dirty);
                }
                // Interactive Add Vertex seeds this with the entity from
                // before insertion so append + placement is one undo step.
                // Normal grip drags still snapshot their current entities here.
                if self.grip_originals.is_empty() {
                    self.grip_originals = preview_handles
                        .iter()
                        .filter_map(|&handle| {
                            self.tabs[i]
                                .scene
                                .document
                                .get_entity(handle)
                                .cloned()
                                .map(|entity| (handle, entity))
                        })
                        .collect();
                }
                let structural_originals = match self.tabs[i].scene.structural_grip_originals(&preview_handles) {
                    Ok(originals) => originals,
                    Err(error) => {
                        self.cancel_active_grip_edit();
                        self.command_line.push_error(&error.to_string());
                        return false;
                    }
                };
                self.capture_grip_history_originals(i, &edited_handles);
                self.grip_hatch_originals = self.tabs[i]
                    .scene
                    .associative_hatch_originals(&preview_handles);
                // Use the existing dependent before-images so Esc and commit
                // consume the same capture, including a slab's replaced pieces.
                let mut captured = self.grip_originals.iter().chain(&self.grip_hatch_originals)
                    .map(|(handle, _)| *handle).collect::<std::collections::HashSet<_>>();
                self.grip_hatch_originals.extend(structural_originals.into_iter()
                    .filter(|(handle, _)| captured.insert(*handle)));
                for &handle in &preview_handles {
                    if !self.tabs[i].scene.meshes.contains_key(&handle) {
                        self.tabs[i].scene.preview_hidden.insert(handle);
                    }
                }
                let changes: Vec<_> = preview_handles
                    .iter()
                    .map(|&handle| (handle, crate::scene::ChangeKind::Modified))
                    .collect();
                self.tabs[i].scene.bump_entities_after_parametric_solve(&changes);
                self.grip_preview_handles = preview_handles;
                // Snapshot the entity's glyph quads once so each move can
                // slide the already-shaped text rather than re-shaping it
                // (issue #316). The fast slide path only runs for a rigid
                // whole-entity move of pure text: no wire geometry (so a
                // dimension re-tessellates) and a Square insertion grip (so
                // an MTEXT width handle, a Triangle, still re-tessellates so
                // the re-wrap is exact).
                let snap = self.tabs[i].scene.wire_models_for(&self.grip_preview_handles);

                // Preserve the exact geometry from the instant the grip drag began.
                // This snapshot is visual/reference-only: do NOT append it to
                // `snap_candidates`, otherwise phantom self-snapping can return.
                self.grip_reference_wires = super::super::GripReferenceWires::new(snap.clone());

                // The engaged grip is always an intentional OTRACK reference.
                self.snapper.acquire_grip_tracking_point(
                    grip.origin_world,
                    self.grip_reference_wires.wires.as_ref(),
                );

                self.grip_text_verts = snap
                    .iter()
                    .flat_map(|w| w.text_verts.iter().copied())
                    .collect();
                let square_grip = self.tabs[i]
                    .selected_grip_handles
                    .iter()
                    .copied()
                    .zip(self.tabs[i].selected_grips.iter())
                    .find(|(owner, grip_def)| *owner == grip.handle && grip_def.id == grip.grip_id)
                    .map(|(_, grip_def)| {
                        grip_def.shape == crate::scene::model::object::GripShape::Square
                    })
                    .unwrap_or(false);
                self.grip_text_slide = self.grip_preview_handles.len() == 1
                    && grip.targets.len() == 1
                    && !self.grip_text_verts.is_empty()
                    && snap.iter().all(|w| w.points.is_empty())
                    && square_grip;
            }
            let setup_ms = grip_started.elapsed().as_secs_f64() * 1000.0;
            let snap_started = Instant::now();

            // The edited entity is hidden, so it's already absent from
            // `hit_test_wires` — snap against the set directly, no clone
            // and no self-snap.
            let all_wires =
                if let (Some(_), Some(h)) = (&edit_cam, self.tabs[i].scene.active_viewport) {
                    self.tabs[i]
                        .scene
                        .model_wires_for_viewport_arc(h, bounds.height)
                } else {
                    self.tabs[i].scene.hit_test_wires()
                };
            let snap_candidates = self.snap_interaction_candidates_near(
                i, all_wires, raw, view_rot, eye, bounds,
            );
            // The engaged grip is the rubber-band origin. Perpendicular
            // snapping must drop its foot from this point, including when a
            // hot-grip set is moved by the same drag vector.
            self.snapper.from_point = Some(grip.origin_world);
            let (go, gr) = self.drafting_grid_basis(i);
            let base = grip.origin_world;
            let construction_ray =
                self.active_construction_ray(i, raw, base, view_rot, eye, bounds);
            // `raw` is already model space (viewport camera or paper→model),
            // and the wires are model space, so the snap result is model.
            // Normal snap: only the rest of the drawing participates here.
            // The frozen grip-reference geometry deliberately stays out, so it cannot
            // pull the edited point back onto its old shape.
            let snap_query = self.snapper.prepare_snap(
                raw,
                p,
                &snap_candidates,
                view_rot,
                eye,
                bounds,
                go,
                gr,
            );
            let snap_hit = snap_query.snap(&self.snapper, construction_ray);

            // The frozen pre-drag geometry gets a SECOND snap pass, limited to
            // its discrete points: a corner can be dropped on the old midpoint
            // of its own edge, or acquired for OTRACK, while nearest/tangent-
            // style snaps can never pull the point back onto the old shape.
            // The grip's own starting point is skipped so it does not stick
            // where the drag began.
            let reference_candidates = Scene::interaction_candidates_with_index(
                crate::scene::resident::ResidentWires::new(Arc::clone(&self.grip_reference_wires.wires)),
                &self.grip_reference_wires.index,
                raw,
                view_rot,
                eye,
                bounds,
                self.snapper.osnap_radius_px,
            );
            let reference_query =
                self.snapper
                    .prepare_snap(raw, p, &reference_candidates, view_rot, eye, bounds, go, gr);
            let reference_snap_hit = if !self.grip_reference_wires.is_empty() {
                reference_query.snap(&self.snapper, None).filter(|hit| {
                    matches!(
                        hit.snap_type,
                        crate::snap::SnapType::Endpoint
                            | crate::snap::SnapType::Midpoint
                            | crate::snap::SnapType::Center
                            | crate::snap::SnapType::Node
                            | crate::snap::SnapType::Quadrant
                            | crate::snap::SnapType::Intersection
                            | crate::snap::SnapType::Insertion
                            | crate::snap::SnapType::ApparentIntersection
                    ) && hit.world.distance(grip.origin_world) > 1e-9
                })
            } else {
                None
            };

            // A real object snap on the rest of the drawing wins; otherwise the
            // reference point both shows and places the grip, so the marker is
            // always the point the grip lands on.
            let snap_hit = match snap_hit {
                Some(hit) if hit.snap_type != crate::snap::SnapType::Grid => Some(hit),
                _ => reference_snap_hit.or(snap_hit),
            };

            self.tabs[i].snap_result = snap_hit;

            // Prefer a genuine drawing snap when it is an acquisition-capable point.
            // Otherwise let the frozen-reference snap drive the dwell acquisition.
            // OTRACK reads the directions of a dwell point from the geometry its
            // hit came from, borrowed in place (SN1-005).
            let normal_tracking_hit = snap_hit.filter(|hit| {
                matches!(
                    hit.snap_type,
                    crate::snap::SnapType::Endpoint
                        | crate::snap::SnapType::Midpoint
                        | crate::snap::SnapType::Center
                        | crate::snap::SnapType::Node
                        | crate::snap::SnapType::Quadrant
                        | crate::snap::SnapType::Intersection
                        | crate::snap::SnapType::Insertion
                        | crate::snap::SnapType::ApparentIntersection
                )
            });

            let dwell_hit = normal_tracking_hit.or(reference_snap_hit);

            self.sync_polar_tracking(i);
            if normal_tracking_hit.is_some() {
                self.snapper
                    .update_otrack_dwell_prepared(dwell_hit, &snap_query, Instant::now());
            } else {
                self.snapper
                    .update_otrack_dwell_prepared(dwell_hit, &reference_query, Instant::now());
            }

            let axis_lock = self.active_axis_lock(i, raw, base, true);
            let otrack_hit = if axis_lock.is_none() {
                self.active_otrack_hit(i, raw, snap_hit, Some(base), true, view_rot, eye, bounds)
            } else {
                None
            };
            // If OTRACK has no acquired-object hit, expose the current polar/ortho
            // construction ray through the same visual guide.
            let drafting_guide = construction_ray.and_then(|(base, target)| {
                let dir = (target - base).try_normalize()?;
                Some((base, dir))
            });
            self.otrack_active = otrack_hit.map(|hit| (hit.base, hit.dir)).or(drafting_guide);
            self.otrack_cross = otrack_hit.and_then(|hit| hit.cross);

            self.otrack_kind = otrack_hit.map(|hit| hit.kind);
            self.snap_tooltip = snap_hit
                .and_then(|hit| hit.tooltip)
                .or(otrack_hit.and_then(|hit| hit.tooltip));

            let mut snapped = if let Some(dir) = axis_lock {
                axis_lock_apply(snap_hit.map(|hit| hit.world).unwrap_or(raw), base, dir)
            } else if let Some(hit) = otrack_hit {
                hit.aligned
            } else {
                snap_hit.map(|s| s.world).unwrap_or(raw)
            };
            if let Some(s) = self.tabs[i].snap_result.as_mut() {
                s.screen.x += tile_b.x;
                s.screen.y += tile_b.y;
            }

            if axis_lock.is_none()
                && otrack_hit.is_none()
                && !snap_hit.is_some_and(|s| s.snap_type != crate::snap::SnapType::Grid)
            {
                let base = grip.origin_world;
                let ucs_xf = self.tabs[i].ucs_xform();
                if self.ortho_mode {
                    snapped = drafting_constrain(
                        snapped,
                        base,
                        &ucs_xf,
                        self.isometric_drafting,
                        self.iso_plane,
                        self.snap_angle_deg,
                    );
                } else if self.polar_mode {
                    snapped = polar_constrain_near(
                        snapped,
                        base,
                        &self.polar_angles(i, 0.0),
                        view_rot,
                        eye,
                        bounds,
                        self.snapper.osnap_radius_px,
                        &ucs_xf,
                    );
                }
            }

            if let Some(axis) = grip.axis {
                let acquired_point = otrack_hit.is_some()
                    || snap_hit.is_some_and(|hit| hit.snap_type != crate::snap::SnapType::Grid);
                if acquired_point {
                    if let Some(axis) = axis.try_normalize() {
                        // An axis grip still moves on its construction axis, but
                        // an acquired object point supplies the exact coordinate
                        // along that axis. This lets height and draft arrows seat
                        // back onto existing surface/solid geometry.
                        snapped =
                            grip.origin_world + axis * (snapped - grip.origin_world).dot(axis);
                    }
                } else {
                    snapped =
                        cursor_on_projected_axis(p, bounds, view_rot, eye, grip.origin_world, axis)
                            .unwrap_or(snapped);
                }
            }

            if let Some(normal) = grip.plane {
                if snap_hit.is_none_or(|hit| hit.snap_type == crate::snap::SnapType::Grid) {
                    snapped = cursor_on_plane(p, bounds, view_rot, eye, grip.origin_world, normal)
                        .unwrap_or(snapped);
                }
            }
            let mut gizmo_grab = None;
            if grip.gizmo {
                // The cloud follows the cursor by the offset it was grabbed
                // at (measured on the press; the first move as a fallback).
                let grab = match grip.grab {
                    Some(grab) => grab,
                    None => {
                        let grab = snapped - grip.origin_world;
                        if let Some(active) = self.tabs[i].active_grip.as_mut() {
                            active.grab = Some(grab);
                        }
                        grab
                    }
                };
                snapped -= grab;
                gizmo_grab = Some(grab);
            }
            // A control `grip_drag` names its world point exactly, and that point
            // takes the grip's constraint as the pointer result would (KN1-062).
            let exact_grip = GRIP_EXACT_TARGET.with(|target| target.get());
            if let Some(exact) = exact_grip {
                snapped = match gizmo_grab {
                    Some(grab) => exact - grab,
                    None => constrain_typed_grip_point(exact, grip.origin_world, grip.axis, grip.plane),
                };
            }

            let snap_ms = snap_started.elapsed().as_secs_f64() * 1000.0;
            // The overlay builds the active tracking guide from `otrack_active.base`
            // to `last_cursor_world`. Keep it synchronized with the actual point used
            // by the grip, otherwise the guide and the edited geometry diverge.
            self.tabs[i].last_cursor_world = snapped;
            self.tabs[i].last_cursor_screen = p_full;

            // Project the grip's original position into full-canvas coordinates.
            // Dynamic Input uses this as the polar Distance/Angle anchor.
            let anchor_ndc = view_rot.project_point3((grip.origin_world - eye).as_vec3());

            self.tabs[i].last_point_screen = Some(Point::new(
                (anchor_ndc.x + 1.0) * 0.5 * bounds.width + tile_b.x,
                (1.0 - anchor_ndc.y) * 0.5 * bounds.height + tile_b.y,
            ));

            let apply_started = Instant::now();
            if let Some((opposite, width_axis, height_axis)) = grip.rectangle_frame {
                let delta = snapped - opposite;
                let mut width = delta.dot(width_axis);
                let mut height = delta.dot(height_axis);
                for field in &self.tabs[i].dyn_fields {
                    let Some(buffer) = field.buffer.as_ref() else {
                        continue;
                    };
                    let Some(value) = crate::app::expr_eval::typed_length_value(buffer) else {
                        continue;
                    };
                    let explicit = dyn_buffer_has_explicit_sign(Some(buffer));
                    match field.role {
                        crate::command::DynRole::Width => {
                            width = rectangle_extent_signed(value, explicit, width);
                        }
                        crate::command::DynRole::Height => {
                            height = rectangle_extent_signed(value, explicit, height);
                        }
                        _ => {}
                    }
                }
                snapped = opposite + width_axis * width + height_axis * height;
                self.tabs[i].last_cursor_world = snapped;
            }
            let delta = snapped - grip.last_world;
            let menu_action = match grip.mode {
                GripEditMode::Lengthen => {
                    Some(crate::scene::model::object::GripMenuAction::Lengthen)
                }
                GripEditMode::Radius => Some(crate::scene::model::object::GripMenuAction::Radius),
                GripEditMode::ArcLength => {
                    Some(crate::scene::model::object::GripMenuAction::ArcLength)
                }
                GripEditMode::RectangleWidth => {
                    Some(crate::scene::model::object::GripMenuAction::RectangleWidth)
                }
                GripEditMode::RectangleHeight => {
                    Some(crate::scene::model::object::GripMenuAction::RectangleHeight)
                }
                GripEditMode::MoveParallel => {
                    Some(crate::scene::model::object::GripMenuAction::MoveParallel)
                }
                GripEditMode::RectangleResize => None,
                GripEditMode::Stretch => None,
                // A parameter grip moves through its own owner, never this path.
                GripEditMode::DynamicDistance
                | GripEditMode::DynamicTurn
                | GripEditMode::DynamicPoint => None,
            };
            let actions: Vec<_> = if matches!(grip.mode, GripEditMode::RectangleResize) {
                let Some((opposite, width_axis, height_axis)) = grip.rectangle_frame else {
                    return false;
                };
                let opposite_id = (grip.grip_id + 2) % 4;
                let adjacent_ids = [(opposite_id + 1) % 4, (opposite_id + 3) % 4];
                let mut edits = Vec::with_capacity(3);
                for adjacent_id in adjacent_ids {
                    let original = self.tabs[i]
                        .selected_grip_handles
                        .iter()
                        .zip(self.tabs[i].selected_grips.iter())
                        .find(|(owner, candidate)| {
                            **owner == grip.handle && candidate.id == adjacent_id
                        })
                        .map(|(_, candidate)| candidate.world);
                    if let Some(original) = original {
                        let original_delta = original - opposite;
                        let axis = if original_delta.dot(width_axis).abs()
                            >= original_delta.dot(height_axis).abs()
                        {
                            width_axis
                        } else {
                            height_axis
                        };
                        let point = opposite + axis * (snapped - opposite).dot(axis);
                        edits.push((grip.handle, adjacent_id, GripApply::Absolute(point)));
                    }
                }
                edits.push((grip.handle, grip.grip_id, GripApply::Absolute(snapped)));
                edits
            } else if menu_action.is_some() {
                Vec::new()
            } else {
                grip.targets
                    .iter()
                    .map(|target| {
                        let apply = if target.is_translate {
                            GripApply::Translate(delta)
                        } else if exact_grip.is_some() && grip.targets.len() == 1 {
                            GripApply::Absolute(snapped)
                        } else {
                            GripApply::Absolute(target.last_world + delta)
                        };
                        (target.handle, target.grip_id, apply)
                    })
                    .collect()
            };
            if let Some(action) = menu_action {
                let original = self
                    .grip_originals
                    .iter()
                    .find(|(handle, _)| *handle == grip.handle)
                    .map(|(_, entity)| entity.clone());
                if let Some(original) = original {
                    let value = crate::scene::view::dispatch::grip_menu_point_value(
                        &original,
                        grip.grip_id,
                        action,
                        snapped,
                    );
                    if let Some(value) = value {
                        let origin_value = crate::scene::view::dispatch::grip_menu_point_value(
                            &original,
                            grip.grip_id,
                            action,
                            grip.origin_world,
                        );
                        let mut candidate = original.clone();
                        crate::entities::traits::EntityTypeOps::apply_grip_menu_value(
                            &mut candidate,
                            grip.grip_id,
                            action,
                            value,
                        );
                        let returns_to_origin = origin_value.is_some_and(|origin_value| {
                            (value - origin_value).abs()
                                <= 1.0e-9 * value.abs().max(origin_value.abs()).max(1.0)
                        });
                        if let Some(current) =
                            self.tabs[i].scene.document.get_entity_mut(grip.handle)
                        {
                            // Some radius/parallel positions have no geometric
                            // solution. Their entity edit is deliberately a
                            // no-op; retain the last valid preview instead of
                            // flashing back to the drag-start geometry. The
                            // exact origin remains reachable when the cursor
                            // moves back there.
                            if candidate != original || returns_to_origin {
                                *current = candidate;
                            }
                        }
                    }
                }
            }
            // Arc point grips are coupled: moving one point must rebuild the
            // circle from the drag-start start/middle/end set, otherwise the
            // supposedly fixed points drift a little on every mouse event.
            let mut arc_grip_edits: rustc_hash::FxHashMap<Handle, Vec<(usize, glam::DVec3)>> =
                rustc_hash::FxHashMap::default();
            for (handle, grip_id, apply) in &actions {
                if let GripApply::Absolute(point) = apply {
                    if (1..=3).contains(grip_id) {
                        arc_grip_edits
                            .entry(*handle)
                            .or_default()
                            .push((*grip_id, *point));
                    }
                }
            }
            let mut rebuilt_arcs = rustc_hash::FxHashSet::default();
            for (handle, edits) in arc_grip_edits {
                let original = self
                    .grip_originals
                    .iter()
                    .find(|(original_handle, _)| *original_handle == handle)
                    .map(|(_, entity)| entity.clone());
                let Some(original) = original else {
                    continue;
                };
                let Some(current) = self.tabs[i].scene.document.get_entity_mut(handle) else {
                    continue;
                };
                if crate::scene::view::dispatch::refit_arc_grips(current, &original, &edits)
                    .is_some()
                {
                    rebuilt_arcs.insert(handle);
                }
            }
            let refit_arc_targets: Vec<_> = grip
                .targets
                .iter()
                .filter_map(|target| {
                    let original = self
                        .grip_originals
                        .iter()
                        .find(|(handle, _)| *handle == target.handle)
                        .map(|(_, entity)| entity)?;
                    let current = self.tabs[i].scene.document.get_entity(target.handle)?;
                    added_arc_bulge(original, current, target.grip_id)
                        .map(|bulge| (target.handle, target.grip_id, bulge))
                })
                .collect();
            // A live drag step: an open boundary keeps its hatch association
            // until the release. Cleared again below, before any commit can run.
            self.tabs[i].scene.set_association_preview(true);
            for (handle, grip_id, apply) in actions {
                // An associative array shows its candidate as a preview; the
                // drawing changes only at release.
                if !rebuilt_arcs.contains(&handle)
                    && !self.array_grip_step(i, handle, grip_id, &apply)
                {
                    self.tabs[i].scene.apply_grip(handle, grip_id, apply);
                }
            }
            for (handle, vertex_id, original_bulge) in refit_arc_targets {
                if let Some(entity) = self.tabs[i].scene.document.get_entity_mut(handle) {
                    crate::entities::lwpolyline::refit_added_arc_vertex(
                        entity,
                        vertex_id,
                        original_bulge,
                    );
                }
            }
            let pending_path_add = self.active_grip_is_pending_path_add(&grip);
            if !pending_path_add {
                self.solve_grip_constraints(i, &grip);
            }
            if pending_path_add {
                let preview_changes: Vec<_> = self.grip_preview_handles
                    .iter()
                    .copied()
                    .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                    .collect();
                if !preview_changes.is_empty() {
                    self.tabs[i].scene.bump_entities_after_parametric_solve(&preview_changes);
                }
            } else {
                let mesh_changes: Vec<_> = self.grip_preview_handles
                    .iter()
                    .copied()
                    .filter(|handle| self.tabs[i].scene.meshes.contains_key(handle))
                    .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                    .collect();
                if !mesh_changes.is_empty() {
                    self.tabs[i].scene.bump_entities_after_parametric_solve(&mesh_changes);
                }
            }
            self.tabs[i].scene.set_association_preview(false);
            self.tabs[i].scene.set_preview_hatches(&self.grip_preview_handles);
            self.tabs[i].dirty = true;
            if let Some(active) = self.tabs[i].active_grip.as_mut() {
                active.last_world = snapped;
                for target in &mut active.targets {
                    target.last_world += delta;
                }
            }
            let apply_ms = apply_started.elapsed().as_secs_f64() * 1000.0;
            let preview_started = Instant::now();
            // Overlay the moved entity (hidden from the base). Pure text
            // moved as a whole slides its drag-start glyphs — no re-shaping
            // and no wire re-tess. Anything else (wire geometry, or a point
            // grip that reshapes text) is re-tessellated for an exact
            // preview; either way the glyphs ride the preview-text buffer
            // so dragged text never vanishes mid-drag (issue #316).
            if self.grip_text_slide {
                let d = snapped - grip.origin_world;
                let slid = crate::scene::pipeline::text_gpu::translate_verts(
                    &self.grip_text_verts,
                    [d.x, d.y, d.z],
                );
                self.tabs[i].scene.set_preview_text(slid);
                self.tabs[i].scene.set_preview_wires(Vec::new());
            } else {
                // Current deformed geometry.
                let mut preview = self.tabs[i].scene.grip_wire_models_for(&self.grip_preview_handles);

                // Also show the drag-start geometry as a faint ghost.
                //
                // This is display-only. Preview wires never participate in the resident
                // hit-test/snap set, so keeping the original shape visible does not
                // reintroduce self-snapping.
                let keep_reference_overlay = edited_handles
                    .iter()
                    .any(|handle| self.tabs[i].scene.preview_hidden.contains(handle));
                let mut reference = if keep_reference_overlay {
                    self.grip_reference_wires.wires.as_ref().clone()
                } else {
                    Vec::new()
                };

                for wire in &mut reference {
                    wire.selected = false;

                    // Preserve the entity colour but strongly fade it.
                    wire.color[3] *= 0.48;

                    // The original is a positional reference, not another selected object.
                    wire.line_weight_px = wire.line_weight_px.min(1.0);
                }

                // Original first, live/deformed geometry over it.
                reference.append(&mut preview);

                self.tabs[i].scene.set_preview_wires(reference);
            }
            let preview_ms = preview_started.elapsed().as_secs_f64() * 1000.0;
            let geometry_ms = grip_started.elapsed().as_secs_f64() * 1000.0;
            self.refresh_dragged_grips();
            // A history rebuild can clamp a requested value or move a derived
            // construction handle non-linearly. Rebase each active target onto
            // the freshly rebuilt grip so the hot arrow remains attached to the
            // live surface and reverses immediately from a geometric limit.
            let refreshed_targets: Vec<_> = self.tabs[i]
                .selected_grip_handles
                .iter()
                .copied()
                .zip(self.tabs[i].selected_grips.iter())
                .map(|(handle, grip)| ((handle, grip.id), grip.world))
                .collect();
            if let Some(active) = self.tabs[i].active_grip.as_mut() {
                for target in &mut active.targets {
                    if let Some((_, world)) = refreshed_targets
                        .iter()
                        .find(|((handle, id), _)| *handle == target.handle && *id == target.grip_id)
                    {
                        target.last_world = *world;
                    }
                }
            }
            let grips_ms = grip_started.elapsed().as_secs_f64() * 1000.0 - geometry_ms;
            // Properties are refreshed when the grip is committed or cancelled.
            // Rebuilding the inspector on every pointer event adds no drawing
            // value and can monopolize the UI thread during a drag.
            let total_ms = grip_started.elapsed().as_secs_f64() * 1000.0;
            if perf_move && total_ms >= 50.0 {
                crate::perf_record!(
                    "[perf] grip-move          {:>7.1}ms setup={:.1} snap={:.1} apply={:.1} preview={:.1} grips={:.1}",
                    total_ms,
                    setup_ms,
                    snap_ms,
                    apply_ms,
                    preview_ms,
                    grips_ms,
                );
            }
            return false;
        }

        // Keep the coordinate readout live on every move, even with no
        // active command. When a command is running the snap path below
        // overwrites this with the snapped point.
        {
            let bounds = iced::Rectangle {
                x: 0.0,
                y: 0.0,
                width: vp_size.0,
                height: vp_size.1,
            };
            let world = self.cursor_model_point(i, &edit_cam, p, bounds);
            self.tabs[i].last_cursor_world = world;
        }

        // A pending client pick (`getpoint` or `user_select`) is a command-grade
        // pick without a command: run the object-snap engine here too, so the
        // snap marker shows while the person aims. `getpoint` answers with the
        // snapped point (`on_viewport_left_press` resolves from
        // `last_cursor_world`); for `user_select` the marker is aiming feedback
        // — the click still selects the entity under the cursor. Inputs mirror
        // the command snap path below; OTRACK/polar/axis locks stay command-only.
        if self.tabs[i].active_cmd.is_none() && self.client_pick_pending(i) {
            let bounds = iced::Rectangle {
                x: 0.0,
                y: 0.0,
                width: vp_size.0,
                height: vp_size.1,
            };
            let cursor_world = self.cursor_model_point(i, &edit_cam, p, bounds);
            let (view_rot, eye, grid_spacing) = self.pointer_view(i, &edit_cam, bounds);
            self.snapper.grid_spacing = grid_spacing;
            let all_wires =
                if let (Some(_), Some(h)) = (&edit_cam, self.tabs[i].scene.active_viewport) {
                    self.tabs[i].scene.model_wires_for_viewport_arc(h, bounds.height)
                } else {
                    self.tabs[i].scene.hit_test_wires()
                };
            let snap_candidates = self.snap_interaction_candidates_near(
                i, all_wires, cursor_world, view_rot, eye, bounds,
            );
            // The same stage a command point uses, with no command: the marker is
            // the point the pick answers with.
            let input = PointerInput {
                cursor: cursor_world,
                local: p,
                canvas: p_full,
                canvas_size: vp_size,
                candidates: &snap_candidates,
                view_rot,
                eye,
                bounds,
                paper: edit_cam.is_none(),
            };
            let stage = self.command_point_snap(i, &input, false);
            self.tabs[i].snap_result = stage.marker;
            self.tabs[i].last_cursor_world = stage.marker.map_or(cursor_world, |hit| hit.world);
        }

        // Rollover highlight: when idle (no active command, no
        // drag), defer the pick until the cursor stops. The full
        // pick (wires + hatches + block hatches + shaded meshes) is
        // O(N) per frame and stalls the cursor on large drawings,
        // so each move resets the dwell timer — `HoverDwellTick` runs the hit-test only
        // once the cursor has been still for `HOVER_DWELL_MS`.
        let deferred_command_hover = self.tabs[i].active_cmd.as_ref().is_some_and(|command| {
            command.needs_entity_pick() && command.entity_pick_deferred_hover()
        });
        let selecting = {
            let selection = self.tabs[i].scene.selection.borrow();
            selection.gesture.poly_active || selection.gesture.box_anchor.is_some()
        };
        if selecting {
            self.selection_preview_in_command
                .get_or_insert(self.tabs[i].active_cmd.is_some());
            self.tabs[i].scene.set_rollover_highlight(None);
            // The existing frame subscription coalesces all moves into one
            // exact selection query, without waiting for the rollover dwell.
            self.hover_dwell = Some(crate::app::HoverDwell {
                last_move_at: Instant::now(),
                point: p,
                tile_size: vp_size,
                tab: i,
            });
        } else if !dragging && (self.tabs[i].active_cmd.is_none() || deferred_command_hover) {
            // On dense drawings, clearing a rollover immediately schedules a
            // second full scene frame just as motion resumes. Keep the previous
            // highlight until the next settled pick replaces it.
            if self.tabs[i].scene.last_tess_wires.get() < crate::app::HOVER_DWELL_DENSE_WIRES {
                self.tabs[i].scene.set_rollover_highlight(None);
            }
            self.hover_dwell = Some(crate::app::HoverDwell {
                last_move_at: Instant::now(),
                point: p,
                tile_size: vp_size,
                tab: i,
            });
        } else {
            // Suppress the rollover during a command or a drag.
            self.tabs[i].scene.set_rollover_highlight(None);
            self.hover_dwell = None;
        }

        if self.tabs[i].active_cmd.is_some() {
            let (vw, vh) = vp_size;
            let bounds = iced::Rectangle {
                x: 0.0,
                y: 0.0,
                width: vw,
                height: vh,
            };
            // Inside a floating viewport the cursor, camera and wires are
            // all model-space (the viewport's own camera draws the
            // content), so snap / hit-test / preview run exactly like the
            // main model view — no paper projection, tracks pan/zoom/twist.
            let cursor_world = self.cursor_model_point(i, &edit_cam, p, bounds);
        let (view_rot, eye, grid_spacing) = self.pointer_view(i, &edit_cam, bounds);
            // Sync the adaptive visible-grid step. It drives display and
            // snap-aperture tolerances — grid *snap* itself locks to the
            // fixed SNAPUNIT X/Y spacing from the Drafting Settings dialog.
            self.snapper.grid_spacing = grid_spacing;
            // Cursor and wires are model-space; the snap result is model.
            let snap_cursor = cursor_world;

            let all_wires =
                if let (Some(_), Some(h)) = (&edit_cam, self.tabs[i].scene.active_viewport) {
                    self.tabs[i]
                        .scene
                        .model_wires_for_viewport_arc(h, bounds.height)
                } else {
                    self.tabs[i].scene.hit_test_wires()
                };
            let snap_candidates = self.snap_interaction_candidates_near(
                i, all_wires, snap_cursor, view_rot, eye, bounds,
            );
            let needs_entity = self.tabs[i]
                .active_cmd
                .as_ref()
                .map(|c| c.needs_entity_pick())
                .unwrap_or(false);
            let needs_structure = self.tabs[i]
                .active_cmd
                .as_ref()
                .map(|c| c.needs_structure_point_pick())
                .unwrap_or(false);
            // A selection-window corner (STRETCH crossing window) is a
            // free point — Ortho/Polar must not pin it to an axis through
            // the first corner, or the rectangle collapses to a line
            // (#291).
            let is_window_corner = self.tabs[i]
                .active_cmd
                .as_ref()
                .map(|c| c.window_corner_pick())
                .unwrap_or(false);
            // An entity pick that also takes points (constraint point picks)
            // keeps object snap: the point is only recognised when the pick
            // lands exactly on it, and the markers show where that is. (#1526)
            let entity_pick_takes_points = needs_entity
                && self.tabs[i]
                    .active_cmd
                    .as_ref()
                    .is_some_and(|command| command.entity_pick_accepts_points());
            // The object-snap stage: the marker, and the OTRACK and axis state the
            // accepted point is built from. The move samples the hover state first
            // (dwell and parallel reference), so the click that follows resolves the
            // same stage.
            let input = PointerInput {
                cursor: snap_cursor,
                local: p,
                canvas: p_full,
                canvas_size: vp_size,
                candidates: &snap_candidates,
                view_rot,
                eye,
                bounds,
                paper: edit_cam.is_none(),
            };
            let stage = self.command_point_snap(i, &input, advance);
            self.vp_snap_frame = stage.frame;
            self.tabs[i].snap_result = stage.marker;
            let otrack_hit = stage.otrack;
            self.otrack_active = otrack_hit.map(|hit| (hit.base, hit.dir));
            self.otrack_cross = otrack_hit.and_then(|hit| hit.cross);
            self.otrack_kind = otrack_hit.map(|hit| hit.kind);
            self.snap_tooltip = stage
                .marker
                .and_then(|hit| hit.tooltip)
                .or(otrack_hit.and_then(|hit| hit.tooltip));
            // A parallel lock draws its alignment guide along the reference line.
            if stage
                .marker
                .is_some_and(|hit| hit.snap_type == crate::snap::SnapType::Parallel)
            {
                if let (Some(base), Some((dir, _))) = (self.last_point, self.snapper.parallel_ref) {
                    self.otrack_active = Some((base, dir));
                    self.otrack_cross = None;
                }
            }
            let effective = if needs_entity && entity_pick_takes_points {
                cursor_world
            } else {
                self.command_point_world(i, &input, &stage)
            };
            // The POLAR tooltip names the distance and angle of a point locked to a
            // polar ray, when no object snap or tracking lock already names one.
            if self.snap_tooltip.is_none()
                && stage.marker.is_none()
                && self.axis_lock_dir.is_none()
                && self.polar_mode
                && !self.ortho_mode
            {
                if let Some(base) = self.last_point {
                    let angles = self.polar_angles(i, 0.0);
                    let ucs = self.tabs[i].ucs_xform();
                    let locked = polar_constrain_if_near(
                        snap_cursor,
                        base,
                        &angles,
                        view_rot,
                        eye,
                        bounds,
                        self.snapper.osnap_radius_px,
                        &ucs,
                    );
                    self.snap_tooltip = locked
                        .and_then(|point| self.polar_tag(i, base, point))
                        .map(crate::snap::SnapTooltip::Path);
                }
            }
            // Dynamic-input locked fields constrain the preview point
            // (#356): a typed angle pins the direction, a typed
            // distance pins the radius — the same resolution the Enter
            // commit uses, so preview and commit agree. The lock wins
            // over osnap/ortho/polar.
            // An invalid DYN entry or pointer point clears the preview but
            // keeps the cursor tracked, so the overlay and later input still
            // see where the pointer is.
            let mut point_error = false;
            let pointer_candidate = effective;
            let effective = {
                let locked = !needs_entity
                    && self.tabs[i].active_cmd.is_some()
                    && self.tabs[i].dyn_fields.iter().any(|f| {
                        f.buffer.as_deref().is_some_and(|value| !value.trim().is_empty())
                    });
                let checked = if needs_entity {
                    Ok(None)
                } else if locked {
                    self.tabs[i].last_cursor_world = effective;
                    self.dyn_checked_point()
                } else {
                    self.checked_pointer_point(i, effective).map(Some)
                };
                match checked {
                    Ok(Some(point)) => {
                        self.tabs[i].point_preview = Some(point);
                        point.world
                    }
                    Ok(None) => {
                        self.tabs[i].point_preview = None;
                        effective
                    }
                    Err(_) => {
                        self.tabs[i].point_preview = None;
                        point_error = true;
                        effective
                    }
                }
            };
            self.tabs[i].last_cursor_world = pointer_candidate;
            self.tabs[i].last_cursor_screen = p_full;
            // Project the step anchor (an explicit `dyn_anchor` or the
            // last point) so the dynamic-input overlay can place its
            // guide geometry and labels.
            // `proj` returns a pane-local pixel; shift by the active pane
            // origin (`tile_b`, the viewport rect inside a viewport) so
            // the DYN guide/labels share the canvas frame with
            // `last_cursor_screen` (= p_full, canvas space).
            let proj = |bp: glam::DVec3| {
                let ndc = view_rot.project_point3((bp - eye).as_vec3());
                iced::Point::new(
                    (ndc.x + 1.0) * 0.5 * bounds.width + tile_b.x,
                    (1.0 - ndc.y) * 0.5 * bounds.height + tile_b.y,
                )
            };
            // Anchors are stored in model coords and `proj` (view_rot /
            // eye) is the model→screen view — the viewport camera inside
            // a viewport, the model/paper camera otherwise — so feed them
            // straight through; no paper mapping needed.
            let anchor = self.tabs[i].dyn_anchor.or(self.last_point);
            let dyn_ref = self.tabs[i].dyn_ref;
            let lps = anchor.map(|a| proj(a));
            let drs = dyn_ref.map(|r| proj(r));
            self.tabs[i].last_point_screen = lps;
            self.tabs[i].dyn_ref_screen = drs;

            // Point-picked selection window (STRETCH): draw a filled
            // crossing marquee from the first corner to the cursor so it
            // reads like a normal box selection, not a bare outline (#291).
            let window_first = self.tabs[i]
                .active_cmd
                .as_ref()
                .and_then(|c| c.window_first_corner());
            self.tabs[i].scene.selection.borrow_mut().gesture.preview_box = if is_window_corner {
                window_first.map(|c1| (proj(c1), p_full, true))
            } else {
                None
            };

            // Entity-pick previews (TRIM/EXTEND/FILLET…) compare the
            // cursor against WCS document entities and return WCS wires.
            // `effective` is offset-relative, so build a WCS copy for
            // the click and shift the returned wires back to the
            // offset-relative frame the renderer expects (model space
            // only; paper-space entities use sheet coordinates).
            let wo_local = if self.tabs[i].scene.current_layout == "Model" {
                [0.0_f64; 3]
            } else {
                [0.0; 3]
            };
            let wo_f = glam::DVec3::new(wo_local[0], wo_local[1], wo_local[2]);
            let effective_wcs = effective + wo_f;

            // Orange object snap (plugin commands implement resolve_object_pick).
            if needs_structure {
                use crate::snap::{SnapResult, SnapType};
                let pick = self.tabs[i].active_cmd.as_ref().and_then(|c| {
                    c.resolve_object_pick(
                        &self.tabs[i].scene,
                        effective.x as f64,
                        effective.y as f64,
                    )
                });
                if let Some(pick) = pick {
                    let world = glam::DVec3::new(pick.x, pick.y, effective.z);
                    let ndc = view_rot.project_point3((world - eye).as_vec3());
                    let screen = iced::Point::new(
                        (ndc.x + 1.0) * 0.5 * bounds.width,
                        (1.0 - ndc.y) * 0.5 * bounds.height,
                    );
                    self.tabs[i].snap_result = Some(SnapResult {
                        world,
                        screen,
                        snap_type: SnapType::ObjectPick,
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
                    });
                    if let Some(cmd) = self.tabs[i].active_cmd.as_mut() {
                        cmd.set_acquisition_hint(Some(pick.label));
                    }
                } else if let Some(cmd) = self.tabs[i].active_cmd.as_mut() {
                    cmd.set_acquisition_hint(None);
                }
            }

            // Snap glyph is positioned in canvas space; shift the
            // tile-local snap screen point back to the full canvas.
            if let Some(s) = self.tabs[i].snap_result.as_mut() {
                s.screen.x += tile_b.x;
                s.screen.y += tile_b.y;
            }

            // Give the command the current UCS + Ctrl state before it
            // builds its rubber-band preview (and, by persistence, its
            // commit).
            self.push_ucs_to_cmd(i);
            self.push_ctrl_to_cmd(i);
            // A typed value for a text step previews what it would commit.
            let text_wires = self.dyn_text_preview(i);
            let mut previews = if let Some(wires) = text_wires {
                wires
            } else if point_error {
                Vec::new()
            } else if needs_structure {
                let mut p = self.tabs[i]
                    .active_cmd
                    .as_ref()
                    .map(|c| c.object_pick_hover_previews(&self.tabs[i].scene, effective))
                    .unwrap_or_default();
                let live_tangent = self.tabs[i].snap_result.and_then(|s| {
                    if s.snap_type == crate::snap::SnapType::Tangent {
                        s.tangent_obj
                    } else {
                        None
                    }
                });
                if let Some(cmd) = self.tabs[i].active_cmd.as_mut() {
                    p.extend(cmd.on_preview_wires_with_tangent(effective, live_tangent));
                }
                p
            } else if needs_entity && deferred_command_hover {
                // The dwell callback resolves and outlines bounded areas once.
                // Moving the cursor clears that outline without rebuilding it.
                Vec::new()
            } else if needs_entity {
                let include_fills = self.tabs[i]
                    .active_cmd
                    .as_ref()
                    .map(|c| c.entity_pick_includes_fills())
                    .unwrap_or(false);
                let candidate_handles = if include_fills {
                    self.tabs[i]
                        .scene
                        .interaction_candidate_handles(&snap_candidates)
                } else {
                    None
                };
                let hovered = scene::pick::hit_test::click_hit(
                    p,
                    &snap_candidates,
                    view_rot,
                    eye,
                    bounds,
                    self.tabs[i].scene.document.header.lineweight_display,
                    crate::ui::overlay::pick_box_aperture_px(self.pick_box),
                    &self.tabs[i].scene.draw_depth_map(),
                    Some(&self.tabs[i].scene.screen_picks(view_rot, eye, bounds)),
                )
                .and_then(|s| Scene::handle_from_wire_name(s))
                .or_else(|| {
                    if !include_fills {
                        return None;
                    }
                    scene::pick::hit_test::click_hit_hatch(
                        p,
                        &self.tabs[i]
                            .scene
                            .visible_hatches_for_click(candidate_handles.as_ref()),
                        view_rot,
                        eye,
                        bounds,
                        candidate_handles.as_ref(),
                    )
                })
                .or_else(|| {
                    include_fills.then(|| {
                        scene::pick::hit_test::click_hit_insert_hatch(
                            p,
                            self.tabs[i].scene.insert_hatches_for_click().as_ref(),
                            view_rot,
                            eye,
                            bounds,
                            candidate_handles.as_ref(),
                        )
                    })?
                })
                .or_else(|| {
                    include_fills.then(|| {
                        self.tabs[i].scene.solid_hover_hit(
                            p,
                            view_rot,
                            eye,
                            bounds,
                            candidate_handles.as_ref(),
                        )
                    })?
                });
                let preview_in_command = (self.model_space.selection_preview & 2) != 0;
                let highlights_hover = preview_in_command
                    && self.tabs[i]
                        .active_cmd
                        .as_ref()
                        .map(|c| c.entity_pick_highlights_hover())
                        .unwrap_or(false);
                if highlights_hover {
                    self.tabs[i].scene.set_hover_highlight(hovered);
                } else {
                    self.tabs[i].scene.set_rollover_highlight(None);
                }
                let hover_handle = hovered.unwrap_or(codec::Handle::NULL);
                let wants_entity = self.tabs[i]
                    .active_cmd
                    .as_ref()
                    .is_some_and(|command| command.wants_hover_entity(hover_handle));
                if wants_entity {
                    let tab = &mut self.tabs[i];
                    if let Some(entity) = tab.scene.document.get_entity(hover_handle)
                    {
                        if let Some(command) = tab.active_cmd.as_mut() {
                            command.inject_borrowed_hover_entity(hover_handle, entity, effective_wcs);
                        }
                    }
                }
                let shift = self.shift_down;
                let mut p = self.tabs[i]
                    .active_cmd
                    .as_mut()
                    .map(|c| {
                        // Live shift state drives TRIM/EXTEND's
                        // shift-swap preview (#336).
                        c.set_shift(shift);
                        c.on_hover_entity(hover_handle, effective_wcs)
                    })
                    .unwrap_or_default();
                // on_hover_entity returns WCS wires; shift to the
                // offset-relative frame so the preview lands on the
                // geometry on large-coordinate drawings.
                if wo_f != glam::DVec3::ZERO {
                    for w in p.iter_mut() {
                        for pt in w.points.iter_mut() {
                            pt[0] -= wo_f.x as f32;
                            pt[1] -= wo_f.y as f32;
                            pt[2] -= wo_f.z as f32;
                        }
                    }
                }
                // DIM previews the dimension it would make (line placement, circle
                // diameter) with the styled dimension preview while it waits for an
                // entity pick, so the preview is the one a dimension commit draws.
                if self.tabs[i]
                    .active_cmd
                    .as_ref()
                    .is_some_and(|c| c.name() == "DIM")
                {
                    if let Some(styled) = self.dimension_preview_wires(i, effective) {
                        p.extend(styled);
                    }
                }
                if !hover_handle.is_null() {
                    if let Some(cmd) = self.tabs[i].active_cmd.as_ref() {
                        p.extend(
                            cmd.entity_pick_acquire_previews(&self.tabs[i].scene, hover_handle),
                        );
                    }
                    if let Some(cmd) = self.tabs[i].active_cmd.as_mut() {
                        if let Some(hint) = cmd.entity_pick_acquire_hint(hover_handle) {
                            cmd.set_acquisition_hint(Some(hint));
                        }
                    }
                }
                p
            } else if let Some(wires) = self.dimension_preview_wires(i, effective) {
                wires
            } else {
                self.dyn_command_preview_wires(i, effective)
            };
            // Polar tracking guide line: dotted line from last_point along
            // the snapped angle direction, extending across the drawing.
            if self.polar_mode && !needs_entity {
                if let Some(base) = self.last_point {
                    // Screen-space dotted guide with f64 world coordinates.
                    let dx = effective.x - base.x;
                    let dy = effective.y - base.y;
                    // Only show the guide while POLAR is actually engaged
                    // — i.e. the point is snapped onto a polar ray, not
                    // floating free near no angle (issue #70).
                    let step = (self.polar_increment_deg as f64).to_radians();
                    let angle = dy.atan2(dx);
                    let snapped = crate::snap::valid_polar_increment(self.polar_increment_deg)
                        && ((angle / step).round() * step - angle).abs() < 1e-3;
                    if snapped && (dx * dx + dy * dy).sqrt() > 1e-4 {
                        let far = 1e5_f64;
                        let dir = glam::DVec3::new(dx, dy, 0.0).normalize();
                        let far_pos = base + dir * far;
                        let far_neg = base - dir * far;
                        let mut guide = crate::scene::WireModel::solid_f64(
                            "__polar_guide__".into(),
                            vec![far_neg.to_array(), far_pos.to_array()],
                            [0.2, 0.7, 0.9, 0.6],
                            false,
                        );
                        guide.pattern_length = 0.8;
                        guide.pattern = [0.5, -0.3, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
                        previews.push(guide);
                    }
                }
            }
            // OTRACK alignment guide: dashed ray through the tracking
            // point along the aligned direction (issue #69).
            if let Some(h) = otrack_hit {
                if !needs_entity {
                    let far = 1e5_f64;
                    let far_pos = h.base + h.dir * far;
                    let far_neg = h.base - h.dir * far;
                    let mut guide = crate::scene::WireModel::solid_f64(
                        "__otrack_guide__".into(),
                        vec![
                            [far_neg.x, far_neg.y, far_neg.z],
                            [far_pos.x, far_pos.y, far_pos.z],
                        ],
                        [0.2, 0.9, 0.5, 0.6],
                        false,
                    );
                    guide.pattern_length = 0.8;
                    guide.pattern = [0.5, -0.3, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
                    previews.push(guide);
                }
            }
            self.refresh_active_preview_hidden(i);
            self.tabs[i]
                .scene
                .set_preview_wires(if point_error { Vec::new() } else { previews });
            // HATCH and GRADIENT show the region under the cursor as a pattern fill.
            self.refresh_hover_hatch_preview(i);
        } else if !self.client_pick_pending(i) {
            // Idle (no command, no pending client pick): the snap marker is
            // command-only, so clear it — a pending client pick keeps the
            // marker its move-time snap block above computed.
            self.tabs[i].snap_result = None;
        }

        self.sync_dyn_fields();
        let move_ms = move_started.elapsed().as_secs_f64() * 1000.0;
        if perf_move
            && (self.tabs[i].active_cmd.is_some() || self.tabs[i].scene.active_viewport.is_some())
            && move_ms >= 16.7
        {
            let mode = if self.tabs[i].active_cmd.is_some() {
                "command"
            } else {
                "MSPACE"
            };
            crate::perf_record!("[perf] pointer-move mode={mode:<7} {:>7.1}ms", move_ms,);
        }
        false
    }

    /// Re-resolve the active command's pointer candidate at the current pointer
    /// after the view or a drafting setting changed what that point resolves to.
    /// One pass, with no navigation and no hover sampling.
    pub(in crate::app) fn refresh_command_pointer(&mut self) {
        let i = self.active_tab;
        if self.tabs[i].active_cmd.is_none() {
            return;
        }
        let Some(p) = self.tabs[i].scene.selection.borrow().input.last_move_pos else {
            return;
        };
        self.on_viewport_move_pass(p, false, false);
    }

    pub(crate) fn on_viewport_exit(&mut self) -> Task<Message> {
        let i = self.active_tab;
        self.hover_dwell = None;
        if self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.entity_pick_deferred_hover())
        {
            self.tabs[i].scene.clear_preview_wire();
        }
        let mut sel = self.tabs[i].scene.selection.borrow_mut();
        sel.input.left_down = false;
        sel.input.left_press_pos = None;
        sel.input.left_press_time = None;
        sel.input.left_dragging = false;
        sel.input.right_down = false;
        sel.input.right_press_pos = None;
        sel.input.right_press_time = None;
        sel.input.right_last_pos = None;
        sel.input.right_dragging = false;
        sel.input.right_click_entered = false;
        sel.input.middle_down = false;
        sel.input.middle_last_pos = None;
        sel.orbit.pivot = None;
        sel.gesture.box_anchor = None;
        sel.gesture.box_anchor_world = None;
        sel.gesture.box_current = None;
        sel.gesture.box_crossing = false;
        sel.gesture.box_crossing_locked = false;
        sel.gesture.poly_active = false;
        sel.gesture.poly_points.clear();
        sel.gesture.poly_crossing = false;
        drop(sel);
        // Clear the rollover highlight when the cursor leaves the
        // viewport so it doesn't stick while the mouse is over the
        // ribbon / panels.
        self.tabs[i].scene.set_rollover_highlight(None);
        self.tabs[i].scene.set_constraint_hover_highlights(&[]);
        // Don't touch `context_menu` here. ViewportExit also fires
        // when an upper overlay (the right-click menu panel) takes
        // the cursor, so clearing the menu state on every exit
        // would close the menu the moment it opens. Outside-click
        // dismiss is handled in `ViewportLeftPress`.
        Task::none()
    }

    /// Screen positions of the UCS-icon grips (origin + axis tips, absolute px)
    /// for the active pane, or `None` when the icon is not shown / not anchored
    /// at its on-screen origin / a command is active. The single source of truth
    /// for both hover and grip hit-testing, so they match what is drawn.
    fn ucs_icon_hit_info(
        &self,
        i: usize,
        vw: f32,
        vh: f32,
    ) -> Option<crate::ui::overlay::UcsIconHit> {
        if !self.show_ucs_icon || self.tabs[i].active_cmd.is_some() {
            return None;
        }
        let tab = &self.tabs[i];
        let (_, ux, uy, uz) = tab.ucs_xform().axes();
        // Project through whichever pane owns the icon — a floating viewport's
        // own camera, else the active model tile. Bare paper space shows none.
        let (cam, bounds) = if let Some((c, full)) = tab.scene.viewport_edit_frame((vw, vh)) {
            (c, full)
        } else if tab.scene.current_layout == "Model" {
            (
                tab.scene.camera.borrow().clone(),
                tab.scene.active_model_tile_bounds(vw, vh),
            )
        } else {
            return None;
        };
        // Mirror the draw: anchor at the projected origin only when ORigin mode
        // is on AND the origin is on-screen; otherwise `None` parks it in the
        // corner — still selectable/draggable there.
        let os = if self.ucs_icon_at_origin {
            cam.project(tab.ucs_origin_world(), bounds)
                .map(|q| Point::new(bounds.x + q.x, bounds.y + q.y))
        } else {
            None
        };
        crate::ui::overlay::ucs_icon_hit(
            cam.view_proj_rte(bounds),
            bounds,
            (ux.as_vec3(), uy.as_vec3(), uz.as_vec3()),
            os,
        )
    }

    /// The object snap the cursor would get over `world` in the model view,
    /// through the same candidate gathering and snapper as a cursor move
    /// (automation's `snap` query).
    pub(in crate::app) fn snap_query(
        &mut self,
        i: usize,
        world: glam::DVec3,
        from: Option<glam::DVec3>,
    ) -> Option<crate::snap::SnapResult> {
        let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
        if vw <= 1.0 || vh <= 1.0 {
            return None;
        }
        let tile_b = self.tabs[i].scene.active_model_tile_bounds(vw, vh);
        let bounds = iced::Rectangle {
            x: 0.0,
            y: 0.0,
            width: tile_b.width,
            height: tile_b.height,
        };
        let (view_rot, eye, px) = {
            let cam = self.tabs[i].scene.camera.borrow();
            (cam.view_proj_rte(bounds), cam.eye(), cam.project(world, bounds)?)
        };
        let p = Point::new(px.x, px.y);
        let raw = self.cursor_model_point(i, &None, p, bounds);
        let all_wires = self.tabs[i].scene.hit_test_wires();
        let candidates = self.tabs[i].scene.interaction_candidates_near(
            all_wires,
            raw,
            view_rot,
            eye,
            bounds,
            self.snapper.osnap_radius_px,
        );
        // Perpendicular and tangent measure from `from`, else the running
        // command's last point; the live cursor's base point is restored.
        let live_from = self.snapper.from_point;
        self.snapper.from_point = from.or(self.last_point);
        let (go, gr) = self.drafting_grid_basis(i);
        let hit = self
            .snapper
            .snap(raw, p, &candidates, view_rot, eye, bounds, go, gr, None);
        self.snapper.from_point = live_from;
        hit
    }

    /// The object and grid snap of a free drag that no command runs (a UCS icon
    /// grip, a dynamic-block point grip): the shared snapper over the indexed
    /// interaction candidates, with the marker published in `snap_result`.
    /// `p` and `bounds` are pane-local, `tile` lifts the marker to canvas px.
    /// `from` is the rubber-band base for perpendicular/tangent feet; `skip`
    /// leaves out one entity's own wires (a reference whose geometry follows the
    /// drag). Returns the snapped point, or `raw` when nothing snaps.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn free_drag_snap(
        &mut self,
        i: usize,
        edit_cam: &Option<crate::scene::view::camera::Camera>,
        p: Point,
        raw: glam::DVec3,
        bounds: iced::Rectangle,
        tile: iced::Rectangle,
        from: Option<glam::DVec3>,
        skip: Option<Handle>,
    ) -> glam::DVec3 {
        let (dgx, dgy, dadaptive) =
            (self.grid_spacing_x, self.grid_spacing_y, self.grid_adaptive);
        let dvisible_step = |distance: f32, fov_y: f32| {
            let (sx, sy) = crate::ui::overlay::compute_grid_steps(
                dgx, dgy, distance, fov_y, bounds, dadaptive,
            );
            sx.max(sy)
        };
        let (view_rot, eye, grid_spacing) = match edit_cam {
            Some(cam) => (
                cam.view_proj_rte(bounds),
                cam.eye(),
                dvisible_step(cam.distance, cam.fov_y),
            ),
            None => {
                let cam = self.tabs[i].scene.camera.borrow();
                (
                    cam.view_proj_rte(bounds),
                    cam.eye(),
                    dvisible_step(cam.distance, cam.fov_y),
                )
            }
        };
        let all_wires = if let (Some(_), Some(h)) = (edit_cam, self.tabs[i].scene.active_viewport)
        {
            self.tabs[i]
                .scene
                .model_wires_for_viewport_arc(h, bounds.height)
        } else {
            self.tabs[i].scene.hit_test_wires()
        };
        let snap_candidates = self.snap_interaction_candidates_near(
            i, all_wires, raw, view_rot, eye, bounds,
        );
        self.snapper.grid_spacing = grid_spacing;
        let live_from = self.snapper.from_point;
        self.snapper.from_point = from;
        let (go, gr) = self.drafting_grid_basis(i);
        let snap_hit = match skip {
            None => self.snapper.snap(
                raw,
                p,
                &snap_candidates,
                view_rot,
                eye,
                bounds,
                go,
                gr,
                None,
            ),
            Some(skip) => {
                let kept: Vec<_> = snap_candidates
                    .iter()
                    .filter(|wire| {
                        crate::snap::wire_source(wire).map(|source| source.handle) != Some(skip)
                    })
                    .map(|wire| wire.wire().into_owned())
                    .collect();
                self.snapper
                    .snap(raw, p, &kept, view_rot, eye, bounds, go, gr, None)
            }
        };
        self.snapper.from_point = live_from;
        let world = snap_hit.map(|s| s.world).unwrap_or(raw);
        self.tabs[i].snap_result = snap_hit;
        if let Some(s) = self.tabs[i].snap_result.as_mut() {
            // Snap marker and its extension anchors are pane-local; lift them to
            // absolute canvas px.
            s.screen.x += tile.x;
            s.screen.y += tile.y;
            if let Some(base) = s.extension_base.as_mut() {
                base.x += tile.x;
                base.y += tile.y;
            }
            if let Some(base) = s.extension_base2.as_mut() {
                base.x += tile.x;
                base.y += tile.y;
            }
        }
        world
    }

    /// Apply one frame of a UCS-icon grip drag: map the cursor onto the active
    /// UCS plane (so the move stays in-plane) and either slide the origin there
    /// or rotate the chosen axis to point at it, keeping a right-handed frame
    /// with Z fixed. Live — the commit (persist) happens on release.
    fn drag_ucs_grip(&mut self, i: usize, kind: crate::app::UcsGripKind, p_full: Point) {
        let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
        if vw <= 1.0 || vh <= 1.0 {
            return;
        }
        // Same pane framing as the rest of the move handler: pane-local cursor
        // and origin-zero bounds, with the floating-viewport camera when inside
        // one. `cursor_model_point` handles the paper→model round-trip.
        let edit_frame = self.tabs[i].scene.viewport_edit_frame((vw, vh));
        let tile_b = match &edit_frame {
            Some((_, full)) => *full,
            None => self.tabs[i].scene.active_model_tile_bounds(vw, vh),
        };
        let edit_cam = edit_frame.map(|(cam, _)| cam);
        let p = Point::new(p_full.x - tile_b.x, p_full.y - tile_b.y);
        let bounds = iced::Rectangle {
            x: 0.0,
            y: 0.0,
            width: tile_b.width,
            height: tile_b.height,
        };
        let raw = self.cursor_model_point(i, &edit_cam, p, bounds);

        // Object/grid snap, same path as an entity grip or command drag: the
        // dragged UCS point sticks to endpoints/midpoints/grid under the cursor.
        // No rubber-band origin (perp/extension feet don't apply to a free drag).
        let world = self.free_drag_snap(i, &edit_cam, p, raw, bounds, tile_b, None, None);

        use codec::types::Vector3;
        let v3 = |d: glam::DVec3| Vector3::new(d.x, d.y, d.z);
        {
            let ucs = self.tabs[i]
                .active_ucs
                .get_or_insert_with(|| codec::tables::Ucs::new("*ACTIVE*"));
            match kind {
                crate::app::UcsGripKind::Origin => {
                    ucs.origin = v3(world);
                }
                crate::app::UcsGripKind::XAxis | crate::app::UcsGripKind::YAxis => {
                    let o = glam::dvec3(ucs.origin.x, ucs.origin.y, ucs.origin.z);
                    let x = glam::dvec3(ucs.x_axis.x, ucs.x_axis.y, ucs.x_axis.z);
                    let y = glam::dvec3(ucs.y_axis.x, ucs.y_axis.y, ucs.y_axis.z);
                    let z = x.cross(y).normalize_or(glam::DVec3::Z);
                    // Direction from origin to cursor, flattened into the UCS
                    // plane; bail on a degenerate (cursor on the origin).
                    let dir = world - o;
                    let d = dir - z * dir.dot(z);
                    if d.length_squared() < 1e-12 {
                        return;
                    }
                    let d = d.normalize();
                    // Z fixed; the dragged axis = d, the other = right-handed
                    // completion (z×x = y, y×z = x).
                    let (nx, ny) = match kind {
                        crate::app::UcsGripKind::XAxis => (d, z.cross(d)),
                        _ => (d.cross(z), d),
                    };
                    ucs.x_axis = v3(nx);
                    ucs.y_axis = v3(ny);
                }
            }
        }
        self.tabs[i].sync_ucs_to_scene();
        self.tabs[i].scene.camera_generation += 1;
    }

    /// Commit the live UCS to its owning space. Model/viewport panes persist
    /// their normal UCS fields. A BEDIT pane has no persistent UCS of its own:
    /// its transient origin and axes are baked into the block definition, then
    /// the editor returns to canonical local coordinates.
    pub(in crate::app) fn commit_active_ucs_change(&mut self, i: usize, label: &'static str) {
        if let Some((session_index, block_record)) =
            self.tabs[i].active_block_edit.and_then(|index| {
                self.tabs[i]
                    .block_edits
                    .get(index)
                    .map(|session| (index, session.br_handle))
            })
        {
            let frame = self.tabs[i].ucs_xform();
            if !frame.is_identity() {
                self.push_undo_snapshot(i, label);
                let local_from_old = frame.to_ucs_transform();
                let changed = self.tabs[i]
                    .scene
                    .reframe_block_definition(block_record, &local_from_old);
                if changed > 0 {
                    // Carry the editor camera through the same rigid transform
                    // so changing the block coordinate frame does not make its
                    // contents jump on screen.
                    self.tabs[i]
                        .scene
                        .camera
                        .borrow_mut()
                        .apply_rigid_transform(&local_from_old);
                    self.tabs[i].scene.camera_generation += 1;
                    self.tabs[i].dirty = true;
                }
            }

            // Blocks do not own a saved UCS. The chosen frame has now become
            // their identity coordinates.
            self.tabs[i].active_ucs = None;
            let editor_camera = self.tabs[i].scene.camera.borrow().clone();
            if let Some(session) = self.tabs[i].block_edits.get_mut(session_index) {
                session.editor_ucs = None;
                session.editor_camera = editor_camera;
            }
            self.tabs[i].sync_ucs_to_scene();
            return;
        }

        let persisted = if let Some(handle) = self.tabs[i].scene.active_viewport {
            self.tabs[i].ucs_from_viewport(handle)
        } else if self.tabs[i].scene.current_layout == "Model" {
            self.tabs[i].model_ucs_from_header()
        } else {
            None
        };
        let same_basis =
            |a: Option<&codec::tables::Ucs>, b: Option<&codec::tables::Ucs>| match (a, b) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    a.origin == b.origin
                        && a.x_axis == b.x_axis
                        && a.y_axis == b.y_axis
                        && a.handle == b.handle
                        && a.name.eq_ignore_ascii_case(&b.name)
                }
                _ => false,
            };
        if !same_basis(self.tabs[i].active_ucs.as_ref(), persisted.as_ref()) {
            self.push_undo_snapshot(i, label);
            self.tabs[i].persist_active_ucs();
            self.tabs[i].dirty = true;
        }
        self.tabs[i].sync_ucs_to_scene();
    }

    // ── Per-pane Model viewport (pane_grid) ───────────────────────────────

    /// Focus Model pane `idx` (cursor entered it): swap in its camera, sync the
    /// render-mode / grid display. No-op if already active.
    pub(super) fn focus_model_pane(&mut self, idx: usize) {
        let i = self.active_tab;
        if self.tabs[i].scene.set_active_model_tile(idx) {
            self.tabs[i].scene.camera_generation += 1;
            self.sync_render_mode_to_active_tile(i);
            self.adopt_view_display(i);
        }
    }

    /// Convert a pane-local cursor point (from the pane's `mouse_area`) to the
    /// canvas-relative point the viewport handlers expect.
    pub(super) fn pane_canvas_point(&self, idx: usize, local: Point) -> Point {
        let i = self.active_tab;
        let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
        let o = self.tabs[i].scene.pane_origin_px(idx, vw, vh);
        Point::new(o.x + local.x, o.y + local.y)
    }

    pub(super) fn on_pane_resized(
        &mut self,
        ev: iced::widget::pane_grid::ResizeEvent,
    ) -> Task<Message> {
        let i = self.active_tab;
        self.tabs[i].scene.model_panes.resize(ev.split, ev.ratio);
        let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
        self.tabs[i].scene.sync_tiles_from_panes(vw, vh);
        self.tabs[i].scene.camera_generation += 1;
        Task::none()
    }

    pub(super) fn on_pane_clicked(&mut self, pane: iced::widget::pane_grid::Pane) -> Task<Message> {
        let i = self.active_tab;
        if let Some(&idx) = self.tabs[i].scene.model_panes.get(pane) {
            self.focus_model_pane(idx);
        }
        Task::none()
    }

    pub(super) fn on_pane_dragged(
        &mut self,
        ev: iced::widget::pane_grid::DragEvent,
    ) -> Task<Message> {
        if let iced::widget::pane_grid::DragEvent::Dropped { pane, target } = ev {
            let i = self.active_tab;
            self.tabs[i].scene.model_panes.drop(pane, target);
            let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
            self.tabs[i].scene.sync_tiles_from_panes(vw, vh);
            self.tabs[i].scene.camera_generation += 1;
        }
        Task::none()
    }

    fn constraint_glyph_under(
        &self,
        i: usize,
        cursor: iced::Point,
    ) -> Option<(
        crate::scene::parametric_constraints::ConstraintKind,
        Vec<crate::scene::parametric_constraints::ParametricRef>,
    )> {
        if self.tabs[i].scene.current_layout != "Model" {
            return None;
        }
        let vp_size = self.tabs[i].scene.selection.borrow().view.vp_size;
        let scope = self.tabs[i].current_parametric_scope();
        let id = self.tabs[i].scene.constraint_glyph_hit(
            scope,
            vp_size,
            self.show_constraint_values,
            self.constraint_bar_display,
            self.constraint_bar_mode,
            cursor,
        )?;
        let set = self.tabs[i].scene.parametric_constraint_set(scope)?;
        let constraint = set.get(id)?;
        Some((constraint.kind, constraint.refs.clone()))
    }

    pub(in crate::app) fn on_viewport_left_press(&mut self) -> Task<Message> {
        let selecting = {
            let selection = self.tabs[self.active_tab].scene.selection.borrow();
            selection.gesture.poly_active || selection.gesture.box_anchor.is_some()
        };
        if !selecting {
            self.selection_preview_sample = None;
            self.selection_preview_hits.clear();
            self.selection_preview_in_command = None;
        }
        // The in-place MText editor takes the press first. A press inside its box
        // places the caret; a press outside commits the text and is not passed on
        // as a pick, as AutoCAD closes its text editor on the click. Both the single
        // viewport and the model panes deliver their presses here.
        if self.mtext_editor.is_some() {
            let pointer = self.mtext_editor.as_ref().and_then(|ed| ed.pointer);
            return match pointer.and_then(|p| self.mtext_text_offset_at(p)) {
                Some(off) => self.update(Message::MTextSelStart(off)),
                None => self.update(Message::MTextOk),
            };
        }
        let i = self.active_tab;
        // An ordinary MMB pan/orbit owns the whole chord, including any LMB
        // press while it is held. Its cached world point predates navigation.
        if self.tabs[i].scene.selection.borrow().input.middle_down {
            return Task::none();
        }
        if !self.tabs[i].orbit_mode && !self.tabs[i].pan_mode && !self.tabs[i].zoom_dynamic_mode
            && (self.tabs[i].active_cmd.is_some() || self.tabs[i].active_grip.is_some())
        {
            if let Err(error) = self.validated_dyn_values() {
                return self.reject_point_input(error);
            }
        }
        self.block_palette.pressed = None;
        self.design_center.pressed = None;
        if let Some(command) = self.tabs[i].active_cmd.as_mut() {
            command.set_ctrl(self.ctrl_down);
            command.set_shift(self.shift_down);
        }
        // A left-click during a command resets the right-click cycle, so
        // the next right-click acts as Enter again rather than opening
        // the context menu.
        self.tabs[i]
            .scene
            .selection
            .borrow_mut()
            .input.right_click_entered = false;
        // A click in the viewport dismisses any open ribbon dropdown
        // (e.g. the annotation style combo), which has no backdrop of
        // its own to catch outside clicks.
        self.ribbon.close_dropdown();
        // Likewise dismiss the Properties color dropdowns — a viewport
        // press starts a box selection, so without this they'd only
        // close on the second click (issue #104).
        self.tabs[i].properties.color_picker_open = false;
        // Click anywhere outside the popup dismisses it. A hover popup must
        // not swallow a grip click beneath it; a pinned popup was opened by an
        // explicit click, so its outside click only dismisses the menu.
        if let Some(popup) = self.grip_popup.take() {
            self.grip_hover = None;
            if popup.pinned {
                return Task::none();
            }
        }
        // Outside-click dismiss for the visibility-state dropdown
        // (its buttons sit above this mouse_area).
        if self.visibility_popup.take().is_some() {
            return Task::none();
        }
        // Same dismiss-on-outside-click for the right-click
        // context menu: its panel is opaque, so a press that
        // reaches here is outside the menu.
        {
            let mut sel = self.tabs[i].scene.selection.borrow_mut();
            if sel.menu.open_at.take().is_some() {
                return Task::none();
            }
        }
        // A pending client `getpoint` request turns this click into the
        // answer: the snapped world point under the cursor. The pick must
        // not change the selection while the person is answering, and only
        // the pinned document's viewport may answer.
        if self.tabs[i].active_cmd.is_none()
            && !self.tabs[i].orbit_mode && !self.tabs[i].pan_mode && !self.tabs[i].zoom_dynamic_mode
        {
            let answers = self
                .control
                .get_point
                .as_ref()
                .is_some_and(|session| session.document_id == self.tabs[i].id);
            if answers {
                let world = self.tabs[i].last_cursor_world;
                self.resolve_get_point(Some([world.x, world.y, world.z]));
                return Task::none();
            }
        }
        let (p, vp_size) = {
            let sel = self.tabs[i].scene.selection.borrow();
            let p = match sel.input.last_move_pos {
                Some(p) => p,
                None => return Task::none(),
            };
            (p, sel.view.vp_size)
        };
        let (vw, vh) = vp_size;

        // Interactive navigation tools reuse the middle-button movement path,
        // so no selection/pick logic runs while the left button drives them.
        if self.tabs[i].orbit_mode || self.tabs[i].pan_mode || self.tabs[i].zoom_dynamic_mode {
            self.clear_navigation_hover(i);
            self.tabs[i].scene.remember_current_view();
            let mut sel = self.tabs[i].scene.selection.borrow_mut();
            sel.input.middle_down = true;
            sel.input.middle_last_pos = Some(p);
            if self.tabs[i].zoom_dynamic_mode {
                sel.gesture.box_anchor = Some(p);
                sel.gesture.box_current = Some(p);
                sel.gesture.box_crossing = false;
                sel.gesture.box_crossing_locked = true;
                // A fresh drag starts neutral: the magnifier shows "+" until
                // the pointer has actually moved far enough to mean zoom out.
                sel.input.zoom_dir_out = false;
            }
            return Task::none();
        }

        if self.tabs[i].active_cmd.is_none() {
            if let Some((kind, references)) = self.constraint_glyph_under(i, p) {
                let mut handles: Vec<_> = references.iter().map(|reference| reference.entity).collect();
                handles.sort_unstable_by_key(|handle| handle.value());
                handles.dedup();
                self.tabs[i].scene.deselect_all();
                self.tabs[i].scene.select_entities(&handles);
                self.refresh_selected_grips();
                self.refresh_properties();
                self.command_line
                    .push_info(&format!("{kind:?} constraint selected."));
                self.tabs[i]
                    .scene
                    .selection
                    .borrow_mut()
                    .clear_left_selection_gesture();
                return Task::none();
            }
        }

        // An engaged grip owns the next left press (click-move-click placement
        // or the release of a press-drag). Do not let the same press arm the
        // normal box/lasso state or trigger another viewport control; the
        // release path below will commit the grip.
        if self.tabs[i].active_grip.is_some() {
            self.tabs[i]
                .scene
                .selection
                .borrow_mut()
                .clear_left_selection_gesture();
            return Task::none();
        }

        if vw > 1.0 && vh > 1.0 {
            let rot = self.tabs[i].scene.active_view_rotation_mat();
            // Map the cursor into whichever area owns the cube (active
            // viewport rect in paper, active tile in model) so the
            // consume-check lines up with the gizmo — same framing as
            // ViewportClick's snap hit-test.
            let (cx, cy, w, h) = match self.tabs[i]
                .scene
                .active_viewport
                .and_then(|hndl| self.tabs[i].scene.viewport_screen_rect(hndl, (vw, vh)))
            {
                Some(rect) => (p.x - rect.x, p.y - rect.y, rect.width, rect.height),
                None => {
                    let tb = self.tabs[i].scene.active_model_tile_bounds(vw, vh);
                    (p.x - tb.x, p.y - tb.y, tb.width, tb.height)
                }
            };
            if scene::hit_test(cx, cy, w, h, rot, VIEWCUBE_PX).is_some() {
                return Task::none();
            }
        }

        // UCS icon: click to select (grips appear), then drag a grip to
        // move/rotate. A click off the icon clears the selection. Works
        // in the corner too (parked icon), not just at the origin.
        if self.show_ucs_icon && self.tabs[i].active_cmd.is_none() {
            if let Some(hit) = self.ucs_icon_hit_info(i, vw, vh) {
                // Already selected → a press on a grip starts the drag.
                if self.ucs_icon_selected {
                    if let Some(kind) = ucs_grip_under(p, &hit) {
                        self.ucs_grip_drag = Some(kind);
                        return Task::none();
                    }
                }
                // Press on the icon body selects it (and shows grips). A
                // selected grip drawn on the icon (one at the origin) takes
                // the press instead, as AutoCAD lets it be picked there.
                if over_ucs_icon(p, &hit) && self.press_grip_hit(i, p, vw, vh).is_none() {
                    self.ucs_icon_selected = true;
                    self.ucs_icon_hover = true;
                    return Task::none();
                }
            }
            // Press elsewhere drops the selection, then falls through to
            // the normal pick / box-select so the click still lands.
            self.ucs_icon_selected = false;
        }

        // Divider resize is handled natively by the input pane_grid
        // (`on_resize`); the active pane already follows the cursor via
        // `focus_model_pane`. So a press here goes straight to picking.

        // From here the click targets the active tile: map the
        // cursor into it and use the tile's size for picking, so
        // grip / selection hit-tests land in the right pane.
        let p_full = p;
        let (vw_full, vh_full) = (vw, vh);
        // Inside a floating viewport the pane is the viewport's own rect
        // + camera (matches the GPU); otherwise the active model tile.
        let edit_frame = self.tabs[i].scene.viewport_edit_frame((vw, vh));
        let tile_b = match &edit_frame {
            Some((_, full)) => *full,
            None => self.tabs[i].scene.active_model_tile_bounds(vw, vh),
        };
        let edit_cam = edit_frame.map(|(cam, _)| cam);
        let p = iced::Point {
            x: p_full.x - tile_b.x,
            y: p_full.y - tile_b.y,
        };
        let (vw, vh) = (tile_b.width, tile_b.height);
        let bounds = iced::Rectangle {
            x: 0.0,
            y: 0.0,
            width: vw,
            height: vh,
        };

        if self.grip_pick_available(i)
            && self.tabs[i].active_grip.is_none()
            && !self.client_pick_pending(i)
            && !self.tabs[i].selected_grips.is_empty()
        {
            {
                let grip_hit = self.press_grip_hit(i, p_full, vw_full, vh_full);
                if let Some((grip_index, grip_id, is_translate, world)) = grip_hit {
                    let Some(&handle) = self.tabs[i].selected_grip_handles.get(grip_index) else {
                        return Task::none();
                    };
                    let grip_shape = self.tabs[i].selected_grips[grip_index].shape;
                    if matches!(
                        grip_shape,
                        crate::scene::model::object::GripShape::Dropdown
                            | crate::scene::model::object::GripShape::DropdownAdjacent
                    ) {
                        use crate::entities::traits::EntityTypeOps;
                        let items = self.tabs[i]
                            .scene
                            .document
                            .get_entity(handle)
                            .map(|entity| entity.grip_menu(grip_id))
                            .unwrap_or_default();
                        if !items.is_empty() {
                            let selected = items
                                .iter()
                                .position(|item| item.label.starts_with('✓'))
                                .unwrap_or(0);
                            self.grip_popup = Some(crate::app::GripPopup {
                                handle,
                                grip_id,
                                anchor: p_full,
                                items,
                                selected,
                                pinned: true,
                            });
                        }
                        self.grip_hover = None;
                        return Task::none();
                    }
                    // The visibility (lookup) grip opens a state
                    // dropdown instead of starting a stretch drag.
                    if self.open_reference_popup(grip_id, p) {
                        self.grip_hover = None;
                        self.grip_popup = None;
                        return Task::none();
                    }
                    // A parameter grip of a dynamic reference: a flip grip toggles
                    // its flip, a distance or turn grip starts a live drag.
                    if crate::app::dynamic_params::is_reference_grip(grip_id) {
                        let active = self.active_tab;
                        self.press_reference_grip(active, handle, grip_id, world);
                        self.grip_hover = None;
                        self.grip_popup = None;
                        return Task::none();
                    }
                    if self.shift_down {
                        let key = (handle, grip_id);
                        if !self.tabs[i].hot_grips.remove(&key) {
                            self.tabs[i].hot_grips.insert(key);
                            self.tabs[i].hot_grip_last = Some(key);
                        }
                        self.grip_hover = None;
                        self.grip_popup = None;
                        return Task::none();
                    }
                    let mut edit = self.grip_edit_for_hit(i, handle, grip_id, is_translate, world);
                    if edit.gizmo {
                        // Where the gizmo part was grabbed: the drag keeps
                        // that offset from the cloud's insertion point.
                        let (view_rot, eye) = match &edit_cam {
                            Some(cam) => (cam.view_proj_rte(bounds), cam.eye()),
                            None => {
                                let cam = self.tabs[i].scene.camera.borrow();
                                (cam.view_proj_rte(bounds), cam.eye())
                            }
                        };
                        let grabbed = match (edit.axis, edit.plane) {
                            (Some(axis), _) => cursor_on_projected_axis(p, bounds, view_rot, eye, world, axis),
                            (_, Some(normal)) => cursor_on_plane(p, bounds, view_rot, eye, world, normal),
                            _ => None,
                        };
                        edit.grab = grabbed.map(|point| point - world);
                    }
                    self.tabs[i].active_grip = Some(edit);
                    self.grip_hover = None;
                    self.grip_popup = None;
                    self.tabs[i]
                        .scene
                        .selection
                        .borrow_mut()
                        .clear_left_selection_gesture();

                    // A grip edit is not a CAD command, so explicitly seed the shared
                    // dynamic-input fields for the newly engaged grip.
                    self.sync_dyn_fields();

                    return Task::none();
                }
            }
        }

        // Navigation, overlays and grips retain priority over document hyperlinks.
        if self.ctrl_down
            && self.tabs[i].active_cmd.is_none()
            && self.tabs[i].scene.current_layout == "Model"
        {
            // The same nearby candidates the selection click uses, so the exact
            // pick never sees more than the wires around the cursor.
            let (view_rot, eye, all_wires) = self.pick_view(i, &None, bounds);
            let cursor_world = self.cursor_model_point(i, &None, p, bounds);
            let candidates = self.tabs[i].scene.interaction_pick_candidates_near(
                all_wires,
                cursor_world,
                view_rot,
                eye,
                bounds,
                crate::ui::overlay::pick_box_aperture_px(self.pick_box) * 2.0,
            );
            let url = scene::pick::hit_test::click_hit(
                p,
                &candidates,
                view_rot,
                eye,
                bounds,
                self.tabs[i].scene.document.header.lineweight_display,
                crate::ui::overlay::pick_box_aperture_px(self.pick_box),
                &self.tabs[i].scene.draw_depth_map(),
                Some(&self.tabs[i].scene.screen_picks(view_rot, eye, bounds)),
            )
            .and_then(Scene::handle_from_wire_name)
            .and_then(|handle| self.tabs[i].scene.document.get_entity(handle))
            .and_then(scene::pe_url_of)
            .and_then(crate::sys::web_hyperlink);
            if let Some(url) = url {
                self.tabs[i]
                    .scene
                    .selection
                    .borrow_mut()
                    .clear_left_selection_gesture();
                self.command_line
                    .push_info(&format!("{}: {url}", crate::t!("Hyperlink")));
                return crate::sys::open_url(&url, self.main_window);
            }
        }

        // Ctrl+click on a composite solid picks the solid of it under the
        // cursor — the one the Properties palette and grips then edit.
        if self.ctrl_down
            && self.tabs[i].active_cmd.is_none()
            && self.tabs[i].scene.current_layout == "Model"
        {
            let (view_rot, eye) = {
                let cam = self.tabs[i].scene.camera.borrow();
                (cam.view_proj_rte(bounds), cam.eye())
            };
            let hit = self.tabs[i].scene.solid_click_hit_point(p, view_rot, eye, bounds);
            if let Some((handle, _)) = hit.filter(|(handle, point)| {
                crate::scene::model::solid_history::select_operand_at(
                    &self.tabs[i].scene.document,
                    *handle,
                    *point,
                )
            }) {
                self.tabs[i]
                    .scene
                    .selection
                    .borrow_mut()
                    .clear_left_selection_gesture();
                self.tabs[i].scene.deselect_all();
                self.tabs[i].scene.select_entity(handle, false);
                self.refresh_properties();
                return Task::none();
            }
        }

        // A command step that takes a point or a pick commits on the press,
        // so the cursor moving before the button comes up cannot move it.
        // Selection steps and drag-fence picks still wait for the release.
        let picks_on_press = self.tabs[i].active_cmd.as_ref().is_some_and(|command| {
            !command.is_selection_gathering() && !command.accepts_drag_selection()
        }) && self.tabs[i].scene.selection.borrow().gesture.box_anchor.is_none();
        let mut sel = self.tabs[i].scene.selection.borrow_mut();
        sel.input.left_down = true;
        // Stored in full-canvas space (like ViewportMove's cursor and
        // the overlay box / lasso drawing); release maps it into the
        // active tile. Tile-local here would double-offset the anchor.
        sel.input.left_press_pos = Some(p_full);
        sel.input.left_press_time = Some(Instant::now());
        sel.input.left_dragging = false;
        drop(sel);
        if picks_on_press {
            // The command path clears `left_down`, so the real release
            // that follows finds nothing pressed and does nothing.
            return self.on_viewport_left_release();
        }
        Task::none()
    }

    pub(in crate::app) fn on_viewport_left_release(&mut self) -> Task<Message> {
        let i = self.active_tab;
        self.tabs[i].scene.set_selection_preview(&[]);
        self.selection_preview_sample = None;
        self.selection_preview_hits.clear();
        self.selection_preview_in_command = None;
        if self.tabs[i].scene.selection.borrow().input.middle_down
            && !self.tabs[i].orbit_mode && !self.tabs[i].pan_mode && !self.tabs[i].zoom_dynamic_mode
        {
            return Task::none();
        }
        // A block dragged from the Blocks palette lands here.
        if let Some(item) = self.take_block_drop() {
            return self.drop_block(item);
        }
        // A Design Center item dragged from the palette lands here.
        if let Some(item) = self.take_design_center_drop() {
            return self.drop_design_center_item(item);
        }
        if let Some(command) = self.tabs[i].active_cmd.as_mut() {
            command.set_ctrl(self.ctrl_down);
            command.set_shift(self.shift_down);
        }

        // Navigation mode: end this drag but keep the tool armed for the next
        // left drag (exit is Esc / another command). Mirror of the press.
        if self.tabs[i].orbit_mode || self.tabs[i].pan_mode || self.tabs[i].zoom_dynamic_mode {
            let mut sel = self.tabs[i].scene.selection.borrow_mut();
            sel.input.middle_down = false;
            sel.input.middle_last_pos = None;
            sel.orbit.pivot = None;
            sel.gesture.box_anchor = None;
            sel.gesture.box_anchor_world = None;
            sel.gesture.box_current = None;
            sel.gesture.box_crossing_locked = false;
            sel.input.zoom_dir_out = false;
            drop(sel);
            self.arm_hover_after_navigation(i);
            return Task::none();
        }

        // Commit a UCS icon grip drag: persist the new UCS so it
        // round-trips, and clear the lingering press state. In BEDIT this
        // rebases only the block; elsewhere it writes the model/viewport UCS.
        if self.ucs_grip_drag.take().is_some() {
            self.commit_active_ucs_change(i, "UCS");
            self.tabs[i].snap_result = None;
            self.snapper.from_point = None;
            let mut sel = self.tabs[i].scene.selection.borrow_mut();
            sel.input.left_down = false;
            sel.input.left_press_pos = None;
            sel.input.left_dragging = false;
            return Task::none();
        }

        let (p, is_click, is_down) = {
            let sel = self.tabs[i].scene.selection.borrow();
            let p = match sel.input.last_move_pos {
                Some(p) => p,
                None => return Task::none(),
            };
            (p, !sel.input.left_dragging, sel.input.left_down)
        };

        // Grip editing: click-move-click (plus legacy press-drag).
        // The grip engages on press (active_grip set). This release
        // commits only if the grip has actually moved, or if it was a
        // press-drag. A bare engaging click (no movement yet) keeps the
        // grip hot so the user can move the cursor and click again to
        // place it. Escape cancels (handled elsewhere).
        if let Some(grip) = self.tabs[i].active_grip.clone() {
            // Reset mouse state so the lingering press from the engaging
            // click doesn't read as an in-progress drag on later moves.
            {
                let mut sel = self.tabs[i].scene.selection.borrow_mut();
                sel.clear_left_selection_gesture();
            }
            // Grip-menu Base Point: this click re-bases the gesture at the
            // cursor instead of placing anything.
            if self.tabs[i].grip_base_pending {
                self.tabs[i].grip_base_pending = false;
                if let Some(active) = self.tabs[i].active_grip.as_mut() {
                    active.origin_world = active.last_world;
                }
                return Task::none();
            }
            let moved = grip.last_world != grip.origin_world;
            if is_click && !moved {
                // Engaging click — stay hot, wait for the placement click.
                return Task::none();
            }
            return self.commit_active_grip_edit();
        }

        // Map the release point into the active Model tile so the
        // click's pick / on_point / selection use the active pane's
        // camera + bounds. `p_full` keeps the canvas point for the
        // box/poly selection rectangle (drawn in canvas space).
        let p_full = p;
        // Inside a floating viewport the pane is the viewport's own rect
        // and camera (see the MoveCursor path); pick / snap then run in
        // model space exactly where the GPU draws the content.
        let canvas_sz = self.tabs[i].scene.selection.borrow().view.vp_size;
        let edit_frame = self.tabs[i].scene.viewport_edit_frame(canvas_sz);
        let (tile_vw, tile_vh, tile_off) = match &edit_frame {
            Some((_, full)) => (full.width, full.height, iced::Point::new(full.x, full.y)),
            None => {
                let tb = self.tabs[i]
                    .scene
                    .active_model_tile_bounds(canvas_sz.0, canvas_sz.1);
                (tb.width, tb.height, iced::Point::new(tb.x, tb.y))
            }
        };
        let edit_cam = edit_frame.map(|(cam, _)| cam);
        let p = iced::Point {
            x: p_full.x - tile_off.x,
            y: p_full.y - tile_off.y,
        };

        let is_gathering = self.tabs[i]
            .active_cmd
            .as_ref()
            .map(|c| c.is_selection_gathering())
            .unwrap_or(false);
        let selection_box_active = self.tabs[i].scene.selection.borrow().gesture.box_anchor.is_some();
        let selection_pick_add = self.pick_add
            || self.tabs[i]
                .active_cmd
                .as_ref()
                .is_some_and(|command| command.selection_forces_add());

        if is_down
            && is_click
            && self.tabs[i].active_cmd.is_some()
            && !is_gathering
            && !selection_box_active
        {
            let (vw, vh) = (tile_vw, tile_vh);
            let bounds = iced::Rectangle {
                x: 0.0,
                y: 0.0,
                width: vw,
                height: vh,
            };

            // The click resolves the object-snap stage the move showed at this
            // pointer (see `command_point_snap`), so the point it accepts is the
            // marker. The marker is consumed here, as it always was.
            self.tabs[i].snap_result = None;
            let (world_pt, tangent_obj_at_click, perpendicular_obj_at_click, typed_dyn) = {
                // Cursor → model point (viewport camera inside a viewport,
                // else paper sheet → model). Model space throughout.
                let raw = self.cursor_model_point(i, &edit_cam, p, bounds);
                let (view_rot, eye, grid_spacing) = self.pointer_view(i, &edit_cam, bounds);
                self.snapper.grid_spacing = grid_spacing;
                let all_wires =
                    if let (Some(_), Some(h)) = (&edit_cam, self.tabs[i].scene.active_viewport) {
                        self.tabs[i]
                            .scene
                            .model_wires_for_viewport_arc(h, bounds.height)
                    } else {
                        self.tabs[i].scene.hit_test_wires()
                    };
                let snap_candidates = self.snap_interaction_candidates_near(
                    i, all_wires, raw, view_rot, eye, bounds,
                );
                let input = PointerInput {
                    cursor: raw,
                    local: p,
                    canvas: p_full,
                    canvas_size: (vw, vh),
                    candidates: &snap_candidates,
                    view_rot,
                    eye,
                    bounds,
                    paper: edit_cam.is_none(),
                };
                let stage = self.command_point_snap(i, &input, false);
                self.pending_click_snap = stage.marker.map(|hit| (hit, stage.frame));
                let tangent_obj = stage.marker.and_then(|hit| hit.tangent_obj);
                let perpendicular_obj = stage.marker.and_then(|hit| hit.perpendicular_obj);
                let pick = self.point_pick(i);
                // Snap runs in model space; the stage's point is already model.
                let mut pt = self.command_point_world(i, &input, &stage);
                // Typed dynamic-input values make this click Enter with this
                // pointer: the unlocked fields read the snapped pointer, and the
                // commit is taken below by the resolver Enter uses (#356).
                let typed_dyn = !pick.entity
                    && self.tabs[i].active_cmd.is_some()
                    && self.dyn_has_typed_value(i);
                if typed_dyn {
                    self.tabs[i].last_cursor_world = pt;
                    self.pending_click_snap = None;
                } else if !pick.entity && self.tabs[i].active_cmd.is_some() {
                    let checked = match self.checked_pointer_point(i, pt) {
                        Ok(point) => point,
                        Err(error) => return self.reject_point_input(error),
                    };
                    pt = checked.world;
                    if checked.source != crate::app::helpers::PointSource::Pointer {
                        self.pending_click_snap = None;
                    }
                    self.tabs[i].point_preview = Some(checked);
                }
                let committed = if pick.takes_points {
                    stage.marker.map_or(raw, |hit| hit.world)
                } else {
                    pt
                };
                (committed, tangent_obj, perpendicular_obj, typed_dyn)
            };
            if typed_dyn {
                if let Some(task) = self.try_dyn_commit() {
                    let mut sel = self.tabs[i].scene.selection.borrow_mut();
                    sel.input.left_down = false;
                    sel.input.left_press_pos = None;
                    sel.input.left_press_time = None;
                    sel.input.left_dragging = false;
                    return task;
                }
            }

            // `world_pt` is in offset-relative (local) space, matching
            // the camera and the point-creation commands. Entity-pick /
            // tangent / structure-pick commands instead compare the
            // click against WCS document entities, so they need the
            // world_offset added back (model space only — paper-space
            // entities are already in sheet coordinates). Without this,
            // TRIM/EXTEND/FILLET pick the wrong side on UTM-scale files.
            let pick_wcs = {
                let wo = if self.tabs[i].scene.current_layout == "Model" {
                    [0.0_f64; 3]
                } else {
                    [0.0; 3]
                };
                world_pt + glam::DVec3::new(wo[0], wo[1], wo[2])
            };

            if let Some(command) = self.tabs[i].active_cmd.as_mut() {
                command.set_ctrl(self.ctrl_down);
                command.set_shift(self.shift_down);
            }
            let result = if self.tabs[i]
                .active_cmd
                .as_ref()
                .map(|c| c.needs_structure_point_pick())
                .unwrap_or(false)
            {
                let pick = self.tabs[i].active_cmd.as_ref().and_then(|c| {
                    c.resolve_object_pick(&self.tabs[i].scene, pick_wcs.x as f64, pick_wcs.y as f64)
                });
                if let Some(pick) = pick {
                    let center = glam::DVec3::new(pick.x, pick.y, pick_wcs.z);
                    let result = self.tabs[i]
                        .active_cmd
                        .as_mut()
                        .map(|c| c.on_structure_pick(pick.handle, center));
                    self.command_line
                        .push_info(crate::tf!("{} acquired.", pick.label).as_ref());
                    result
                } else {
                    let msg = self.tabs[i]
                        .active_cmd
                        .as_ref()
                        .map(|c| c.object_pick_miss_message())
                        .unwrap_or("No object near click.");
                    self.command_line.push_error(msg);
                    None
                }
            } else if self.tabs[i]
                .active_cmd
                .as_ref()
                .map(|c| c.needs_entity_pick())
                .unwrap_or(false)
            {
                let (view_rot2, eye2, drawing_wires) = self.pick_view(i, &edit_cam, bounds);
                // An array's items are picked one by one: each item's own wires stand in
                // for the drawing's, so the pick reports the item INSERT it hit.
                let all_wires2 = match self.tabs[i]
                    .active_cmd
                    .as_ref()
                    .and_then(|c| c.entity_pick_array_items())
                {
                    Some(array) => crate::scene::resident::ResidentWires::new(std::sync::Arc::new(
                        self.tabs[i]
                            .scene
                            .array_item_pick_wires(array)
                            .unwrap_or_default(),
                    )),
                    None => drawing_wires,
                };
                let click_candidates = self.tabs[i].scene.interaction_pick_candidates_near(
                    all_wires2,
                    world_pt,
                    view_rot2,
                    eye2,
                    bounds,
                    crate::ui::overlay::pick_box_aperture_px(self.pick_box) * 2.0,
                );
                let include_fills = self.tabs[i]
                    .active_cmd
                    .as_ref()
                    .map(|c| c.entity_pick_includes_fills())
                    .unwrap_or(false);
                let candidate_handles = if include_fills {
                    self.tabs[i]
                        .scene
                        .interaction_candidate_handles(&click_candidates)
                } else {
                    None
                };
                let hit = scene::pick::hit_test::click_hit(
                    p,
                    &click_candidates,
                    view_rot2,
                    eye2,
                    bounds,
                    self.tabs[i].scene.document.header.lineweight_display,
                    crate::ui::overlay::pick_box_aperture_px(self.pick_box),
                    &self.tabs[i].scene.draw_depth_map(),
                    Some(&self.tabs[i].scene.screen_picks(view_rot2, eye2, bounds)),
                )
                .and_then(|s| Scene::handle_from_wire_name(s))
                .or_else(|| {
                    if !include_fills {
                        return None;
                    }
                    scene::pick::hit_test::click_hit_hatch(
                        p,
                        &self.tabs[i]
                            .scene
                            .visible_hatches_for_click(candidate_handles.as_ref()),
                        view_rot2,
                        eye2,
                        bounds,
                        candidate_handles.as_ref(),
                    )
                })
                .or_else(|| {
                    include_fills.then(|| {
                        scene::pick::hit_test::click_hit_insert_hatch(
                            p,
                            self.tabs[i].scene.insert_hatches_for_click().as_ref(),
                            view_rot2,
                            eye2,
                            bounds,
                            candidate_handles.as_ref(),
                        )
                    })?
                })
                .or_else(|| {
                    include_fills.then(|| {
                        self.tabs[i].scene.solid_click_hit(
                            p,
                            view_rot2,
                            eye2,
                            bounds,
                            candidate_handles.as_ref(),
                        )
                    })?
                });
                if let Some(handle) = hit {
                    let uses_surface_point = self.tabs[i]
                        .active_cmd
                        .as_ref()
                        .is_some_and(|command| command.entity_pick_uses_surface_point());
                    let entity_pick_point = if uses_surface_point {
                        self.tabs[i]
                            .scene
                            .solid_click_point_for(p, view_rot2, eye2, bounds, handle)
                            .or_else(|| {
                                self.tabs[i]
                                    .active_cmd
                                    .as_ref()
                                    .is_some_and(|command| command.entity_pick_deferred_hover())
                                    .then(|| {
                                        self.profile_pick_point(i, handle, &edit_cam, p, bounds)
                                    })
                                    .flatten()
                            })
                            .unwrap_or_else(|| {
                                let bounded_pick = self.tabs[i]
                                    .active_cmd
                                    .as_ref()
                                    .is_some_and(|command| command.entity_pick_deferred_hover());
                                if bounded_pick
                                    && matches!(
                                        self.tabs[i].scene.document.get_entity(handle),
                                        Some(codec::EntityType::Solid3D(_)),
                                    )
                                {
                                    // The aperture caught an edge outside its face.
                                    // Do not reinterpret the working-plane point as
                                    // a hit on another cap of the same body.
                                    glam::DVec3::NAN
                                } else {
                                    pick_wcs
                                }
                            })
                    } else {
                        pick_wcs
                    };
                    let entity_pick_direction =
                        if uses_surface_point && entity_pick_point.is_finite() {
                            if matches!(
                                self.tabs[i].scene.document.get_entity(handle),
                                Some(codec::EntityType::Solid3D(_))
                            ) {
                                self.tabs[i]
                                    .scene
                                    .solid_planar_face_normal_at(handle, entity_pick_point)
                            } else {
                                self.tabs[i]
                                    .scene
                                    .document
                                    .get_entity(handle)
                                    .and_then(crate::entities::curve::entity_curve)
                                    .and_then(|curve| curve.plane.normal())
                                    .map(glam::DVec3::from_array)
                            }
                        } else {
                            None
                        };
                    // Some commands (e.g. SS_CATCHMENT) need the entity
                    // body before `on_entity_pick` can advance.
                    let inject_first = self.tabs[i]
                        .active_cmd
                        .as_ref()
                        .map(|c| c.inject_before_entity_pick())
                        .unwrap_or(false);
                    if inject_first {
                        let surface_area = self.tabs[i]
                            .scene
                            .meshes
                            .get(&handle)
                            .or_else(|| self.tabs[i].scene.block_meshes.get(&handle))
                            .map(|mesh| mesh.metrics.surface_area);
                        if let Some(entity) =
                            self.tabs[i].scene.document.get_entity(handle).cloned()
                        {
                            if let Some(cmd) = self.tabs[i].active_cmd.as_mut() {
                                cmd.inject_picked_entity(entity);
                                if let Some(area) = surface_area {
                                    cmd.inject_picked_surface_area(area);
                                }
                            }
                        }
                    }

                    if !self.dimension_acquisition_allowed(i, None) {
                        self.finish_command_click(i);
                        return Task::none();
                    }
                    // BREAK refuses an object on a locked layer at the pick and keeps asking.
                    if self.tabs[i].active_cmd.as_ref().is_some_and(|c| c.name() == "BREAK")
                        && self.reject_locked_edit(i, handle)
                    {
                        if let Some(prompt) = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt()) {
                            self.command_line.push_info(&prompt);
                        }
                        self.finish_command_click(i);
                        return Task::none();
                    }
                    let shift = self.shift_down;
                    let result = self.tabs[i].active_cmd.as_mut().map(|c| {
                        // Shift-swap state for TRIM/EXTEND (#336).
                        c.set_shift(shift);
                        c.set_entity_pick_direction(entity_pick_direction);
                        c.on_entity_pick(handle, entity_pick_point)
                    });
                    self.record_dimension_entity_points(i, None, handle, Vec::new());
                    // HATCHEDIT: after pick, inject hatch model data into the command.
                    if self.tabs[i]
                        .active_cmd
                        .as_ref()
                        .map(|c| c.name() == "HATCHEDIT")
                        .unwrap_or(false)
                    {
                        if let Some(model) = self.tabs[i].scene.hatches.get(&handle).cloned() {
                            let entity = self.tabs[i].scene.document.get_entity(handle);
                            let annotative = entity.is_some_and(|entity| {
                                crate::scene::annotative::is_annotative(
                                    &self.tabs[i].scene.document,
                                    entity,
                                )
                            });
                            let (scale, angle) = match entity {
                                Some(codec::EntityType::Hatch(hatch)) => (
                                    hatch.pattern_scale as f32,
                                    hatch.pattern_angle.to_degrees() as f32,
                                ),
                                _ => (model.scale, model.angle_offset.to_degrees()),
                            };
                            use crate::command::CadCommand;
                            use crate::modules::draw::draw::hatchedit::HatcheditCommand;
                            let current_color =
                                self.tabs[i].scene.document.header.current_entity_color;
                            let current_transparency =
                                self.tabs[i].scene.document.current_entity_transparency();
                            let current_origin = self.tabs[i].scene.document.hatch_origin();
                            let cmd: Box<dyn CadCommand> = Box::new(
                                HatcheditCommand::with_handle(
                                    handle,
                                    model.name.clone(),
                                    scale,
                                    angle,
                                    annotative,
                                )
                                .with_appearance(entity, current_color, current_transparency)
                                .with_current_layer(self.tabs[i].scene.document.header.current_layer_name.clone())
                                .with_origin(current_origin),
                            );
                            self.command_line.push_info(&cmd.prompt());
                            self.tabs[i].active_cmd = Some(cmd);
                        } else {
                            self.command_line
                                .push_error(crate::t!("HATCHEDIT: not a hatch entity.").as_ref());
                            self.tabs[i].active_cmd = None;
                        }
                    }
                    // DIMTEDIT / MLEADERADD / MLEADERREMOVE: inject cloned entity via trait.
                    {
                        let needs_inject = self.tabs[i]
                            .active_cmd
                            .as_ref()
                            .map(|c| {
                                matches!(c.name(), "DIMTEDIT" | "MLEADERADD" | "MLEADERREMOVE")
                            })
                            .unwrap_or(false);
                        if needs_inject {
                            if let Some(entity) =
                                self.tabs[i].scene.document.get_entity(handle).cloned()
                            {
                                if let Some(cmd) = self.tabs[i].active_cmd.as_mut() {
                                    cmd.inject_picked_entity(entity);
                                    let prompt = cmd.prompt();
                                    self.command_line.push_info(&prompt);
                                }
                            }
                        }
                    }
                    result
                } else if let Some(result) = {
                    let dimension = self.tabs[i]
                        .active_cmd
                        .as_ref()
                        .is_some_and(|c| c.measures_through_viewports());
                    if dimension {
                        let per_px = self.tabs[i].scene.camera.borrow().ortho_size() as f64 * 2.0
                            / (bounds.height as f64).max(1.0);
                        self.try_dimension_viewport_entity_pick(
                            i,
                            pick_wcs,
                            crate::ui::overlay::pick_box_aperture_px(self.pick_box) as f64 * per_px,
                        )
                    } else {
                        None
                    }
                } {
                    Some(result)
                } else if self.tabs[i]
                    .active_cmd
                    .as_ref()
                    .is_some_and(|command| command.entity_pick_accepts_points())
                {
                    let pending = self.pending_click_snap.take();
                    if !self.record_accepted_snap(
                        i,
                        pending.map(|(hit, _)| hit),
                        pending.and_then(|(_, frame)| frame),
                        pick_wcs,
                    ) {
                        self.finish_command_click(i);
                        return Task::none();
                    }
                    self.refresh_command_point_pick_context(i);
                    self.tabs[i]
                        .active_cmd
                        .as_mut()
                        .map(|command| command.on_point(pick_wcs))
                } else if self.tabs[i]
                    .active_cmd
                    .as_ref()
                    .is_some_and(|command| command.accepts_drag_selection())
                {
                    let anchor_world = self.cursor_model_point(i, &edit_cam, p, bounds);
                    let mut selection = self.tabs[i].scene.selection.borrow_mut();
                    selection.gesture.box_anchor = Some(p_full);
                    selection.gesture.box_current = Some(p_full);
                    selection.gesture.box_anchor_world = Some(anchor_world);
                    if !selection.gesture.box_crossing_locked {
                        selection.gesture.box_crossing = false;
                    }
                    None
                } else {
                    self.command_line
                        .push_info(crate::t!("Nothing found at that point.").as_ref());
                    None
                }
            } else if self.tabs[i]
                .active_cmd
                .as_ref()
                .map(|c| c.needs_tangent_pick())
                .unwrap_or(false)
            {
                if let Some(obj) = tangent_obj_at_click {
                    self.tabs[i]
                        .active_cmd
                        .as_mut()
                        .map(|c| c.on_tangent_point(obj, pick_wcs))
                } else {
                    self.command_line
                        .push_info(crate::t!("Select a tangent object.").as_ref());
                    None
                }
            } else if !self.command_point_allowed(
                i,
                world_pt,
                self.tabs[i]
                    .point_preview
                    .filter(|point| point.world == world_pt)
                    .map_or(crate::app::helpers::PointSource::Pointer, |point| point.source),
            ) {
                None
            } else {
                // Record what this point step accepted, alongside the point
                // itself: paper point, model point, viewport, frame and
                // geometry identity. Commands that don't care keep consuming
                // `world_pt` exactly as before.
                let pending = self.pending_click_snap.take();
                if !self.record_accepted_snap(
                    i,
                    pending.map(|(hit, _)| hit),
                    pending.and_then(|(_, frame)| frame),
                    world_pt,
                ) {
                    self.finish_command_click(i);
                    return Task::none();
                }
                self.set_accepted_point(i, world_pt);
                // The accepted point ends the cycle: the next point starts from its best candidate.
                self.snap_cycle = None;
                if let Some(point) = self.tabs[i].point_preview {
                    self.tabs[i].last_point_input = Some(point);
                    if let Some(command) = self.tabs[i].active_cmd.as_mut() {
                        command.set_working_plane(point.context.plane);
                    }
                }
                self.tabs[i].point_angle_override = None;
                self.tabs[i].dyn_coord_relative_explicit = false;
                for field in &mut self.tabs[i].dyn_fields { field.buffer = None; }
                // The one-shot snap override is spent by this pick —
                // restore the running osnap configuration (#337).
                self.snapper.clear_override();
                self.dyn_user_reshaped = false;
                self.dyn_coord_absolute = false;
                self.sync_dyn_fields();
                self.reset_tracking_after_point();
                // A running Tangent snap may carry a tangent object; a
                // command can consume it to resolve a deferred tangent
                // (LINE tangent to two circles, which needs both). When
                // it does, sync last_point to the command's resolved
                // anchor since it replaced the picked coordinate.
                self.refresh_command_point_pick_context(i);
                let handled = match self.tabs[i].active_cmd.as_mut() {
                    Some(c) => c
                        .on_point_with_tangent(world_pt, tangent_obj_at_click)
                        .or_else(|| {
                            c.on_point_with_perpendicular(world_pt, perpendicular_obj_at_click)
                        }),
                    None => None,
                };
                if handled.is_some() {
                    if let Some(a) = self.tabs[i]
                        .active_cmd
                        .as_ref()
                        .and_then(|c| c.resolved_anchor())
                    {
                        self.set_accepted_point(i, a);
                    }
                    handled
                } else {
                    self.tabs[i]
                        .active_cmd
                        .as_mut()
                        .map(|c| c.on_point(world_pt))
                }
            };

            self.sync_dimension_snaps(i);
            if let Some(r) = result {
                let task = self.apply_cmd_result(r);
                let mut sel = self.tabs[i].scene.selection.borrow_mut();
                sel.input.left_down = false;
                sel.input.left_press_pos = None;
                sel.input.left_press_time = None;
                sel.input.left_dragging = false;
                return task;
            }
            let mut sel = self.tabs[i].scene.selection.borrow_mut();
            sel.input.left_down = false;
            sel.input.left_press_pos = None;
            sel.input.left_press_time = None;
            sel.input.left_dragging = false;
            return Task::none();
        }

        let (is_down2, is_dragging, box_anchor, box_crossing, _vp_size, poly_drag) = {
            let sel = self.tabs[i].scene.selection.borrow();
            (
                sel.input.left_down,
                sel.input.left_dragging,
                sel.gesture.box_anchor,
                sel.gesture.box_crossing,
                sel.view.vp_size,
                sel.gesture.poly_active,
            )
        };

        let mut selection_just_completed = false;

        // Active-tile-local selection: tile-sized bounds and the box
        // anchor mapped into the tile, so box / crossing selection
        // matches the active pane (p is already tile-local).
        let vp_size = (tile_vw, tile_vh);
        let box_anchor = box_anchor.map(|a| iced::Point {
            x: a.x - tile_off.x,
            y: a.y - tile_off.y,
        });

        if is_down2 {
            let bounds = iced::Rectangle {
                x: 0.0,
                y: 0.0,
                width: vp_size.0,
                height: vp_size.1,
            };

            if is_dragging {
                let drag_geometry = if poly_drag {
                    let mut points: Vec<iced::Point> = self.tabs[i]
                        .scene
                        .selection
                        .borrow()
                        .gesture.poly_points
                        .iter()
                        .map(|point| iced::Point {
                            x: point.x - tile_off.x,
                            y: point.y - tile_off.y,
                        })
                        .collect();
                    if points.last().is_none_or(|last| {
                        (last.x - p.x).abs() > f32::EPSILON || (last.y - p.y).abs() > f32::EPSILON
                    }) {
                        points.push(p);
                    }
                    if let Some(first) = points.first().copied() {
                        points.push(first);
                    }
                    let fence = points
                        .into_iter()
                        .map(|point| {
                            let world = self.cursor_model_point(i, &edit_cam, point, bounds);
                            [world.x, world.y]
                        })
                        .collect::<Vec<_>>();
                    Some((fence, None))
                } else if let Some(anchor) = box_anchor {
                    let points = [
                        anchor,
                        iced::Point::new(anchor.x, p.y),
                        p,
                        iced::Point::new(p.x, anchor.y),
                        anchor,
                    ];
                    let fence = points
                        .into_iter()
                        .map(|point| {
                            let world = self.cursor_model_point(i, &edit_cam, point, bounds);
                            [world.x, world.y]
                        })
                        .collect::<Vec<_>>();
                    let (min, max) = fence.iter().fold(
                        (
                            [f64::INFINITY, f64::INFINITY],
                            [f64::NEG_INFINITY, f64::NEG_INFINITY],
                        ),
                        |(mut min, mut max), point| {
                            min[0] = min[0].min(point[0]);
                            min[1] = min[1].min(point[1]);
                            max[0] = max[0].max(point[0]);
                            max[1] = max[1].max(point[1]);
                            (min, max)
                        },
                    );
                    Some((fence, Some((min, max))))
                } else {
                    None
                };

                if let Some((fence, window)) = drag_geometry {
                    if self.tabs[i].active_cmd.is_none() {
                        self.tabs[i].last_crossing_window = window.filter(|_| box_crossing);
                    }
                    let result = self.tabs[i].active_cmd.as_mut().and_then(|command| {
                        command.set_shift(self.shift_down);
                        command.on_drag_selection(&fence, window)
                    });
                    if let Some(result) = result {
                        let mut selection = self.tabs[i].scene.selection.borrow_mut();
                        selection.input.left_down = false;
                        selection.input.left_press_pos = None;
                        selection.input.left_press_time = None;
                        selection.input.left_dragging = false;
                        selection.gesture.poly_active = false;
                        selection.gesture.poly_points.clear();
                        selection.gesture.poly_crossing = false;
                        selection.gesture.box_anchor = None;
                        selection.gesture.box_anchor_world = None;
                        selection.gesture.box_current = None;
                        selection.gesture.box_crossing = false;
                        selection.gesture.box_crossing_locked = false;
                        drop(selection);
                        return self.apply_cmd_result(result);
                    }
                }

                if !poly_drag {
                    // PICKDRAG 1 (#226): the press-drag spanned a
                    // rectangle through the box machinery — complete
                    // it here on release.
                    if let Some(a) = box_anchor {
                        let crossing = box_crossing;
                        let (mut handles, timing) =
                            self.box_selection_handles(i, &edit_cam, bounds, a, p, crossing);
                        // The drag gesture applies the selection filter as the click one does.
                        handles.retain(|&h| self.tabs[i].scene.passes_selection_filter(h));
                        let cand_ms = timing.candidates;
                        // Box/lasso accumulates like individual picks
                        // (issue #83): a plain box adds to the current
                        // selection, Shift+box removes the boxed
                        // entities. Esc / empty-space click still clears.
                        // PICKADD 0 (#226): a plain box REPLACES.
                        let hit_ms = timing.hit;
                        let t_apply = crate::perf::enabled().then(Instant::now);
                        if self.shift_down || self.select_remove_mode {
                            self.tabs[i].scene.deselect_entities(&handles);
                        } else {
                            if !selection_pick_add && !handles.is_empty() {
                                self.tabs[i].scene.deselect_all();
                            }
                            self.tabs[i].scene.select_entities(&handles);
                            self.tabs[i].scene.expand_selection_for_groups(&handles);
                        }
                        let apply_ms = t_apply.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
                        let t_props = crate::perf::enabled().then(Instant::now);
                        self.refresh_properties();
                        if crate::perf::enabled() {
                            crate::perf_record!(
                                "[perf] select-commit kind=drag-box crossing={crossing} \
candidates={cand_ms:.1}ms hit={hit_ms:.1}ms apply={apply_ms:.1}ms \
properties={:.1}ms picked={}",
                                t_props.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0),
                                handles.len(),
                            );
                        }
                        self.select_action_hits = handles.clone();
                        selection_just_completed = true;
                    }
                } else {
                    let (poly_pts, crossing) = {
                        let sel = self.tabs[i].scene.selection.borrow();
                        // Map lasso points into the active tile.
                        let pts: Vec<iced::Point> = sel
                            .gesture.poly_points
                            .iter()
                            .map(|pp| iced::Point {
                                x: pp.x - tile_off.x,
                                y: pp.y - tile_off.y,
                            })
                            .collect();
                        (pts, sel.gesture.poly_crossing)
                    };
                    let (view_rot, eye, all_wires) = self.pick_view(i, &edit_cam, bounds);
                    let handles = self.tabs[i].scene.path_hit_handles(
                        &poly_pts,
                        crossing,
                        false,
                        all_wires,
                        view_rot,
                        eye,
                        bounds,
                        |point| self.cursor_model_point(i, &edit_cam, point, bounds),
                    );
                    // Accumulate like the box path (issue #83): plain
                    // lasso adds, Shift+lasso removes. An empty lasso
                    // leaves the current selection untouched so a stray
                    // drag never discards hard-won picks.
                    if self.shift_down || self.select_remove_mode {
                        self.tabs[i].scene.deselect_entities(&handles);
                    } else {
                        // PICKADD 0 (#226): a plain marquee REPLACES
                        // the selection (empty results still leave it
                        // alone, matching the box rule).
                        if !selection_pick_add && !handles.is_empty() {
                            self.tabs[i].scene.deselect_all();
                        }
                        self.tabs[i].scene.select_entities(&handles);
                        self.tabs[i].scene.expand_selection_for_groups(&handles);
                    }
                    self.refresh_properties();
                    self.select_action_hits = handles.clone();
                    selection_just_completed = true;
                }
                let mut sel = self.tabs[i].scene.selection.borrow_mut();
                sel.gesture.poly_active = false;
                sel.gesture.poly_points.clear();
                sel.gesture.poly_crossing = false;
                sel.gesture.box_anchor = None;
                sel.gesture.box_anchor_world = None;
                sel.gesture.box_current = None;
            } else {
                // A click while a selection window waits for its corners is that
                // corner (AutoCAD), not a pick of the object under it.
                if box_anchor.is_none() && self.select_window.is_some() {
                    let corner = self.cursor_model_point(i, &edit_cam, p, bounds);
                    if let Some(task) = self.select_window_corner(i, corner) {
                        let mut sel = self.tabs[i].scene.selection.borrow_mut();
                        sel.input.left_down = false;
                        sel.input.left_press_pos = None;
                        sel.input.left_press_time = None;
                        sel.input.left_dragging = false;
                        drop(sel);
                        return task;
                    }
                }
                if box_anchor.is_none() {
                    // A parametric-constraint glyph draws above its geometry
                    // and takes click priority over the entity beneath it.
                    let glyph_hit = (self.tabs[i].scene.current_layout == "Model")
                        .then(|| {
                            let scope = self.tabs[i].current_parametric_scope();
                            self.tabs[i].scene.constraint_glyph_hit(
                                scope,
                                canvas_sz,
                                self.show_constraint_values,
                                self.constraint_bar_display,
                                self.constraint_bar_mode,
                                p_full,
                            )
                        })
                        .flatten();
                    if let Some(id) = glyph_hit {
                        self.tabs[i].scene.deselect_all();
                        self.tabs[i].scene.selected_constraint = Some(id);
                        self.refresh_properties();
                        selection_just_completed = true;
                    }
                    if glyph_hit.is_none() {
                        let (view_rot, eye, all_wires) = self.pick_view(i, &edit_cam, bounds);
                        let click_world = self.cursor_model_point(i, &edit_cam, p, bounds);
                        let t_arm = crate::perf::enabled().then(Instant::now);
                        let prior_selection = self.tabs[i].scene.selected.len();
                        let click_candidates = self.tabs[i].scene.interaction_pick_candidates_near(
                            all_wires,
                            click_world,
                            view_rot,
                            eye,
                            bounds,
                            crate::ui::overlay::pick_box_aperture_px(self.pick_box) * 2.0,
                        );
                        let candidate_handles = self.tabs[i]
                            .scene
                            .interaction_candidate_handles(&click_candidates);

                        // Selection cycling: where two or more objects
                        // overlap, open a list box to pick which one; a
                        // single object falls through to the normal click.
                        // Gated behind the toggle, so default picking is
                        // unchanged when off.
                        let mut handled_by_cycling = false;
                        if self.selection_cycling {
                            let cands: Vec<Handle> = scene::pick::hit_test::click_hits_all(
                                p,
                                &click_candidates,
                                view_rot,
                                eye,
                                bounds,
                                self.tabs[i].scene.document.header.lineweight_display,
                                crate::ui::overlay::pick_box_aperture_px(self.pick_box),
                                Some(&self.tabs[i].scene.screen_picks(view_rot, eye, bounds)),
                            )
                            .into_iter()
                            .filter_map(|s| Scene::handle_from_wire_name(s))
                            .filter(|&h| self.tabs[i].scene.passes_selection_filter(h))
                            .collect();
                            if cands.len() >= 2 {
                                // Overlap: open the list box at the cursor.
                                self.cycle_candidates = Some((p_full, cands));
                                handled_by_cycling = true;
                            }
                        }

                        if !handled_by_cycling {
                            // The selection filter applies to every candidate: a pick
                            // of an excluded type yields to the nearest pickable one
                            // (PK1-008).
                            let pass = |h: Handle| self.tabs[i].scene.passes_selection_filter(h);
                            let hit = scene::pick::hit_test::click_hit(
                                p,
                                &click_candidates,
                                view_rot,
                                eye,
                                bounds,
                                self.tabs[i].scene.document.header.lineweight_display,
                                crate::ui::overlay::pick_box_aperture_px(self.pick_box),
                                &self.tabs[i].scene.draw_depth_map(),
                                Some(&self.tabs[i].scene.screen_picks(view_rot, eye, bounds)),
                            )
                            .and_then(|s| Scene::handle_from_wire_name(s))
                            .filter(|&h| pass(h))
                            .or_else(|| {
                                scene::pick::hit_test::click_hits_all(
                                    p,
                                    &click_candidates,
                                    view_rot,
                                    eye,
                                    bounds,
                                    self.tabs[i].scene.document.header.lineweight_display,
                                    crate::ui::overlay::pick_box_aperture_px(self.pick_box),
                                    Some(&self.tabs[i].scene.screen_picks(view_rot, eye, bounds)),
                                )
                                .into_iter()
                                .filter_map(|s| Scene::handle_from_wire_name(s))
                                .find(|&h| pass(h))
                            })
                            .or_else(|| {
                                scene::pick::hit_test::click_hit_hatch(
                                    p,
                                    &self.tabs[i]
                                        .scene
                                        .visible_hatches_for_click(candidate_handles.as_ref()),
                                    view_rot,
                                    eye,
                                    bounds,
                                    candidate_handles.as_ref(),
                                )
                                .filter(|&h| pass(h))
                            })
                            .or_else(|| {
                                // Block-internal hatch: resolve to the parent Insert.
                                scene::pick::hit_test::click_hit_insert_hatch(
                                    p,
                                    self.tabs[i].scene.insert_hatches_for_click().as_ref(),
                                    view_rot,
                                    eye,
                                    bounds,
                                    candidate_handles.as_ref(),
                                )
                                .filter(|&h| pass(h))
                            })
                            .or_else(|| {
                                // Normal 3D selection follows the displayed B-rep
                                // edges. Face-interior picking remains reserved for
                                // modelling commands that explicitly request it.
                                self.tabs[i]
                                    .scene
                                    .solid_edge_click_hit(
                                        p,
                                        view_rot,
                                        eye,
                                        bounds,
                                        candidate_handles.as_ref(),
                                        crate::ui::overlay::pick_box_aperture_px(self.pick_box),
                                    )
                                    .filter(|&h| pass(h))
                            });
                            let hit = self.structural_click_target(
                                i,
                                hit,
                                p,
                                candidate_handles.as_ref(),
                                &click_candidates,
                                view_rot,
                                eye,
                                bounds,
                            );
                            if let Some(handle) = hit {
                                // Individual picks accumulate (issue #47):
                                // each plain click adds to the selection,
                                // Shift+click removes the picked entity.
                                // PICKADD 0 (#226): a plain click
                                // REPLACES the selection instead and
                                // Shift+click toggles membership.
                                if self.shift_down || self.select_remove_mode {
                                    // Remove was asked for by name, so it only
                                    // ever takes away — the toggle below is
                                    // Shift's PICKADD-0 behaviour, not its.
                                    if !self.select_remove_mode
                                        && !selection_pick_add
                                        && !self.tabs[i].scene.selected.contains(&handle)
                                    {
                                        self.tabs[i].scene.select_entity(handle, false);
                                        self.tabs[i].scene.expand_selection_for_groups(&[handle]);
                                    } else {
                                        self.tabs[i].scene.deselect_entity(handle);
                                    }
                                } else {
                                    self.tabs[i]
                                        .scene
                                        .select_entity(handle, !selection_pick_add);
                                    self.tabs[i].scene.expand_selection_for_groups(&[handle]);
                                }
                                self.refresh_properties();
                                self.select_action_hits = vec![handle];
                                selection_just_completed = true;
                            } else {
                                // Empty-space click only ARMS a box here; it
                                // no longer clears the selection, so a box can
                                // add to it (issue #83). The box completion
                                // (or Esc) decides what happens to the
                                // selection.
                                // PICKADD 0 (#226): OS convention — the
                                // empty click also drops the selection.
                                if !selection_pick_add && !self.shift_down {
                                    self.tabs[i].scene.deselect_all();
                                    self.refresh_properties();
                                }
                                // Pin the anchor to the world point under it
                                // so a zoom/pan mid-drag re-projects it
                                // instead of leaving it frozen in pixels
                                // (#234). Computed before the selection
                                // borrow so the &self projection can't clash.
                                let anchor_world = self.cursor_model_point(i, &edit_cam, p, bounds);
                                if let Some(t) = t_arm {
                                    let arm_ms = t.elapsed().as_secs_f64() * 1000.0;
                                    if arm_ms >= 5.0 {
                                        crate::perf_record!(
                                            "[perf] select-arm {arm_ms:>7.1}ms pick+clear, \
was_selected={}",
                                            prior_selection,
                                        );
                                    }
                                }
                                // PICKAUTO 0: a press on empty space arms no
                                // automatic window, so a drag selects nothing.
                                if self.pick_auto {
                                    let mut sel = self.tabs[i].scene.selection.borrow_mut();
                                    // Full-canvas space: ViewportMove updates
                                    // box_current in canvas coords and the overlay
                                    // draws there; release maps back into the tile.
                                    sel.gesture.box_anchor = Some(p_full);
                                    sel.gesture.box_current = Some(p_full);
                                    sel.gesture.box_anchor_world = Some(anchor_world);
                                    if !sel.gesture.box_crossing_locked {
                                        sel.gesture.box_crossing = false;
                                    }
                                }
                            }
                        }
                    }
                } else {
                    let a = box_anchor.unwrap();
                    let box_points = [
                        a,
                        iced::Point::new(a.x, p.y),
                        p,
                        iced::Point::new(p.x, a.y),
                        a,
                    ];
                    let command_fence = box_points
                        .into_iter()
                        .map(|point| {
                            let world = self.cursor_model_point(i, &edit_cam, point, bounds);
                            [world.x, world.y]
                        })
                        .collect::<Vec<_>>();
                    let (command_min, command_max) = command_fence.iter().fold(
                        (
                            [f64::INFINITY, f64::INFINITY],
                            [f64::NEG_INFINITY, f64::NEG_INFINITY],
                        ),
                        |(mut min, mut max), point| {
                            min[0] = min[0].min(point[0]);
                            min[1] = min[1].min(point[1]);
                            max[0] = max[0].max(point[0]);
                            max[1] = max[1].max(point[1]);
                            (min, max)
                        },
                    );
                    let command_result = self.tabs[i].active_cmd.as_mut().and_then(|command| {
                        command.set_shift(self.shift_down);
                        command.on_drag_selection(&command_fence, Some((command_min, command_max)))
                    });
                    if let Some(result) = command_result {
                        let mut selection = self.tabs[i].scene.selection.borrow_mut();
                        selection.input.left_down = false;
                        selection.input.left_press_pos = None;
                        selection.input.left_press_time = None;
                        selection.input.left_dragging = false;
                        selection.gesture.box_anchor = None;
                        selection.gesture.box_anchor_world = None;
                        selection.gesture.box_current = None;
                        selection.gesture.box_crossing = false;
                        selection.gesture.box_crossing_locked = false;
                        drop(selection);
                        return self.apply_cmd_result(result);
                    }

                    let crossing = box_crossing;
                    let (mut handles, timing) =
                        self.box_selection_handles(i, &edit_cam, bounds, a, p, crossing);
                    let (cand_ms, hit_ms) = (timing.candidates, timing.hit);
                    let (m_handles, m_wires, m_hatch) =
                        (Some(timing.handles), Some(timing.wires), Some(timing.hatch));
                    let t_filter = crate::perf::enabled().then(Instant::now);
                    // Selection filter: keep only allowed types.
                    handles.retain(|&h| self.tabs[i].scene.passes_selection_filter(h));
                    let filter_ms = t_filter.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
                    let t_apply = crate::perf::enabled().then(Instant::now);
                    // Accumulate (issue #83): a plain box adds to the
                    // current selection, Shift+box removes the boxed
                    // entities. An empty box leaves the selection alone
                    // so an accidental empty drag never discards it.
                    // PICKADD 0 (#226): a plain box REPLACES instead.
                    if self.shift_down || self.select_remove_mode {
                        self.tabs[i].scene.deselect_entities(&handles);
                    } else {
                        if !selection_pick_add && !handles.is_empty() {
                            self.tabs[i].scene.deselect_all();
                        }
                        self.tabs[i].scene.select_entities(&handles);
                        self.tabs[i].scene.expand_selection_for_groups(&handles);
                    }
                    let apply_ms = t_apply.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
                    let t_props = crate::perf::enabled().then(Instant::now);
                    self.refresh_properties();
                    if crate::perf::enabled() {
                        crate::perf_record!(
                            "[perf] select-commit kind=window crossing={crossing} \
candidates={cand_ms:.1}ms hit={hit_ms:.1}ms [handles={:.1} wires={:.1} \
hatch={:.1} mesh={:.1}] filter={filter_ms:.1}ms apply={apply_ms:.1}ms \
properties={:.1}ms picked={}",
                            m_handles.unwrap_or(0.0),
                            m_wires.unwrap_or(0.0) - m_handles.unwrap_or(0.0),
                            m_hatch.unwrap_or(0.0) - m_wires.unwrap_or(0.0),
                            hit_ms - m_hatch.unwrap_or(0.0),
                            t_props.map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0),
                            handles.len(),
                        );
                    }
                    let mut sel = self.tabs[i].scene.selection.borrow_mut();
                    sel.gesture.box_anchor = None;
                    sel.gesture.box_anchor_world = None;
                    sel.gesture.box_current = None;
                    sel.gesture.box_crossing = false;
                    sel.gesture.box_crossing_locked = false;
                    self.select_action_hits = handles.clone();
                    selection_just_completed = true;
                }
            }

            let mut sel = self.tabs[i].scene.selection.borrow_mut();
            sel.input.left_down = false;
            sel.input.left_press_pos = None;
            sel.input.left_press_time = None;
            sel.input.left_dragging = false;
        }

        let action_hits = std::mem::take(&mut self.select_action_hits);
        if selection_just_completed {
            self.quick_properties_anchor = p_full;
        }

        if is_gathering && selection_just_completed {
            // A dragged window or box is a completed selection: it ends any window
            // still waiting for typed or picked corners.
            self.select_window = None;
            let handles: Vec<Handle> = self.tabs[i]
                .scene
                .selected_entities()
                .into_iter()
                .map(|(h, _)| h)
                .collect();
            let removing = self.select_remove_mode || self.shift_down;
            self.push_selection_action_count(i, &action_hits, removing);
            return self.feed_command(crate::command::StepInput::SelectionComplete(handles));
        }

        // ── Double-click in Model Space: DDEDIT for Text/MText ────
        if is_click
            && is_down
            && self.tabs[i].active_cmd.is_none()
            && self.tabs[i].scene.current_layout == "Model"
        {
            let now = Instant::now();
            let is_double_model = self
                .last_vp_click_time
                .map(|t| {
                    let dt = now.duration_since(t).as_millis();
                    let last = self.last_vp_click_pos.unwrap_or(p);
                    let d = (p.x - last.x).hypot(p.y - last.y);
                    dt < 400 && d < 8.0
                })
                .unwrap_or(false);

            self.last_vp_click_time = Some(now);
            self.last_vp_click_pos = Some(p);

            if is_double_model {
                // `p` is tile-local, so it is read in the tile's frame, as the
                // single click reads it (PK1-004).
                let bounds = iced::Rectangle {
                    x: 0.0,
                    y: 0.0,
                    width: tile_vw,
                    height: tile_vh,
                };
                let (view_rot, eye, _) = self.pointer_view(i, &edit_cam, bounds);
                let all_wires =
                    if let (Some(_), Some(h)) = (&edit_cam, self.tabs[i].scene.active_viewport) {
                        self.tabs[i]
                            .scene
                            .model_wires_for_viewport_arc(h, bounds.height)
                    } else {
                        self.tabs[i].scene.hit_test_wires()
                    };
                let click_world = self.cursor_model_point(i, &edit_cam, p, bounds);
                let click_candidates = self.tabs[i].scene.interaction_pick_candidates_near(
                    all_wires,
                    click_world,
                    view_rot,
                    eye,
                    bounds,
                    crate::ui::overlay::pick_box_aperture_px(self.pick_box) * 2.0,
                );
                let candidate_handles = self.tabs[i]
                    .scene
                    .interaction_candidate_handles(&click_candidates);
                // Resolve the double-clicked object — its wire, or (for a
                // block/solid with no wire under the cursor) its shaded
                // body, which maps to the parent INSERT.
                let hit = scene::pick::hit_test::click_hit(
                    p,
                    &click_candidates,
                    view_rot,
                    eye,
                    bounds,
                    self.tabs[i].scene.document.header.lineweight_display,
                    crate::ui::overlay::pick_box_aperture_px(self.pick_box),
                    &self.tabs[i].scene.draw_depth_map(),
                    Some(&self.tabs[i].scene.screen_picks(view_rot, eye, bounds)),
                )
                .and_then(|s| Scene::handle_from_wire_name(s))
                .or_else(|| {
                    self.tabs[i].scene.solid_edge_click_hit(
                        p,
                        view_rot,
                        eye,
                        bounds,
                        candidate_handles.as_ref(),
                        crate::ui::overlay::pick_box_aperture_px(self.pick_box),
                    )
                });
                if let Some(handle) = hit {
                    // A locked object opens no editor (text / attribute /
                    // in-place block edit): the one lock check refuses it.
                    if self.tabs[i].scene.is_layer_locked(handle) {
                        self.reject_locked_edit(i, handle);
                        return Task::none();
                    }
                    // Table double-click: shared TABLEDIT editor setup. A
                    // grid miss returns NoCell and falls through to the
                    // other text/entity editors below; an editable cell or
                    // a locked cell (indicator armed, no editor) ends the
                    // double-click handling here.
                    if self.begin_table_cell_edit(i, handle, click_world)
                        != crate::modules::annotate::table_cmd::TableCellEditStart::NoCell
                    {
                        if self.text_inline.is_some() {
                            return iced::widget::operation::focus(iced::widget::Id::new(
                                crate::app::view::overlay::TEXT_INLINE_ID,
                            ));
                        }
                        return Task::none();
                    }
                    // A constraint dimension edits its parameter from the
                    // command line, standing in for the reference's in-place
                    // value editor.
                    if let Some(prompt) = self.dynamic_dimension_value_command(i, handle) {
                        use crate::command::CadCommand;
                        self.command_line.push_info(&prompt.prompt());
                        self.tabs[i].active_cmd = Some(Box::new(prompt));
                        return Task::none();
                    }
                    // Any text-bearing entity opens its in-place editor
                    // (plain box or rich MText editor, per type). A
                    // Leader resolves to the entity it annotates.
                    let is_editable_text = self.tabs[i]
                        .scene
                        .document
                        .get_entity(handle)
                        .is_some_and(|e| {
                            crate::app::text_inline::read_text_field(e).is_some()
                                || matches!(e, AcadEntityType::Leader(_))
                        });
                    if is_editable_text {
                        return self.begin_text_edit(handle);
                    }
                    // Double-clicking a block with attributes opens the
                    // attribute editor (edit its values). For blocks without
                    // attributes, Options > Drawing chooses BEDIT (default)
                    // or in-place REFEDIT. (#136, #192, #261)
                    let insert_has_attrs = matches!(
                        self.tabs[i].scene.document.get_entity(handle),
                        Some(AcadEntityType::Insert(ins)) if !ins.attributes.is_empty()
                    );
                    if insert_has_attrs
                        && self.double_click_block_attedit
                        && self.tabs[i].active_block_edit.is_none()
                    {
                        return Task::done(Message::AttrEditorOpen(handle));
                    }
                    // An associative array opens ARRAYEDIT, as AutoCAD does.
                    if matches!(
                        self.tabs[i].scene.document.get_entity(handle),
                        Some(AcadEntityType::Insert(_))
                    ) && self.tabs[i].scene.associative_array(handle).is_some()
                    {
                        return Task::done(Message::ArrayEditOpen(handle));
                    }
                    let is_insert = matches!(
                        self.tabs[i].scene.document.get_entity(handle),
                        Some(AcadEntityType::Insert(_))
                    );
                    if is_insert && self.tabs[i].refedit_session.is_none() {
                        let command = if self.double_click_block_refedit {
                            "REFEDIT_BEGIN"
                        } else {
                            "BEDIT_BEGIN"
                        };
                        return Task::done(Message::Command(format!(
                            "{}:{}",
                            command,
                            handle.value()
                        )));
                    }
                }
            }
        }

        // ── Double-click: enter/exit MSPACE ───────────────────────
        // Only when no command is running, no drag, and we're in paper space.
        if is_click
                    && is_down   // ensures there was a matching left-press
                    && self.tabs[i].active_cmd.is_none()
                    && self.tabs[i].scene.current_layout != "Model"
        {
            let now = Instant::now();
            let is_double = self
                .last_vp_click_time
                .map(|t| {
                    let dt = now.duration_since(t).as_millis();
                    let last = self.last_vp_click_pos.unwrap_or(p);
                    let d = (p.x - last.x).hypot(p.y - last.y);
                    dt < 400 && d < 8.0
                })
                .unwrap_or(false);

            self.last_vp_click_time = Some(now);
            self.last_vp_click_pos = Some(p);

            if is_double {
                let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
                let bounds = iced::Rectangle {
                    x: 0.0,
                    y: 0.0,
                    width: vw,
                    height: vh,
                };

                let (view_rot, eye) = {
                    let c = self.tabs[i].scene.camera.borrow();
                    (c.view_proj_rte(bounds), c.eye())
                };

                let all_wires = self.tabs[i].scene.hit_test_wires();
                let click_world = self.cursor_model_point(i, &edit_cam, p, bounds);
                let click_candidates = self.tabs[i].scene.interaction_pick_candidates_near(
                    all_wires,
                    click_world,
                    view_rot,
                    eye,
                    bounds,
                    crate::ui::overlay::pick_box_aperture_px(self.pick_box) * 2.0,
                );

                let raw_wire_hit = scene::pick::hit_test::click_hit(
                    p,
                    &click_candidates,
                    view_rot,
                    eye,
                    bounds,
                    self.tabs[i].scene.document.header.lineweight_display,
                    crate::ui::overlay::pick_box_aperture_px(self.pick_box),
                    &self.tabs[i].scene.draw_depth_map(),
                    Some(&self.tabs[i].scene.screen_picks(view_rot, eye, bounds)),
                )
                .and_then(|s| Scene::handle_from_wire_name(s));

                // In paper space, text editing takes precedence over entering MSPACE.
                // This mirrors the model-space double-click behaviour.
                if let Some(handle) = raw_wire_hit {
                    let is_editable_text = self.tabs[i]
                        .scene
                        .document
                        .get_entity(handle)
                        .is_some_and(|entity| {
                            crate::app::text_inline::read_text_field(entity).is_some()
                                || matches!(entity, AcadEntityType::Leader(_))
                        });

                    if is_editable_text {
                        if self.tabs[i].scene.is_layer_locked(handle) {
                            self.reject_locked_edit(i, handle);
                            return Task::none();
                        }

                        return self.begin_text_edit(handle);
                    }
                }

                // If the double-click was not on editable text, keep the existing
                // paper-space behaviour and try to enter the clicked viewport.
                let wire_hit: Option<codec::Handle> = raw_wire_hit.and_then(|h| {
                    if let Some(AcadEntityType::Viewport(vp)) =
                        self.tabs[i].scene.document.get_entity(h)
                    {
                        if !Scene::is_sheet_viewport(&self.tabs[i].scene.document, vp) {
                            Some(h)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                });

                // 2) Decide which viewport (if any) the click enters,
                //    keyed on the *visible* on-screen rectangle. Screen-space
                //    (not the full paper rect) so a click on the empty area
                //    beside an off-screen viewport doesn't match its
                //    partly-off-canvas rect and switch to it by mistake.
                //    The wire hit only refines *which* visible viewport
                //    (border precision / overlap), and only when the click
                //    actually lands inside THAT viewport's visible rect —
                //    otherwise its border-wire pick tolerance could match a
                //    far viewport whose edge merely passes near the cursor
                //    (e.g. clicking the overlap of two viewports while a
                //    third's border runs nearby) and enter the wrong one.
                let screen_hit = self.tabs[i]
                    .scene
                    .viewport_at_screen_point(p.x, p.y, (vw, vh));
                let wire_in_visible = wire_hit.filter(|&h| {
                    self.tabs[i]
                        .scene
                        .viewport_screen_rect(h, (vw, vh))
                        .is_some_and(|r| {
                            let x0 = r.x.max(0.0);
                            let y0 = r.y.max(0.0);
                            let x1 = (r.x + r.width).min(vw);
                            let y1 = (r.y + r.height).min(vh);
                            p.x >= x0 && p.x <= x1 && p.y >= y0 && p.y <= y1
                        })
                });
                let hit_vp = wire_in_visible.or(screen_hit);

                if let Some(handle) = hit_vp {
                    // A double-click on the viewport's own outline maximizes it (VPMAX);
                    // inside it, the double-click enters the viewport (MSPACE).
                    let on_border = self.tabs[i]
                        .scene
                        .viewport_screen_rect(handle, (vw, vh))
                        .is_some_and(|rect| {
                            point_on_rect_border(
                                p,
                                rect,
                                crate::ui::overlay::pick_box_aperture_px(self.pick_box),
                            )
                        });
                    let enter = Task::done(Message::EnterViewport(handle));
                    return if on_border {
                        enter.chain(Task::done(Message::ViewportMaximize))
                    } else {
                        enter
                    };
                } else if self.tabs[i].scene.active_viewport.is_some() {
                    // Double-clicked outside all viewports while in MSPACE → exit.
                    return Task::done(Message::ExitViewport);
                }
            }
        }

        Task::none()
    }

    /// Remove cursor-derived highlights and cancel a queued rollover pick before
    /// moving the camera. A later idle cursor move re-arms hover normally.
    pub(in crate::app) fn clear_navigation_hover(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        self.tabs[i].scene.set_rollover_highlight(None);
        self.hover_dwell = None;
        self.constraint_glyph_tooltip = None;
        self.grip_hover = None;
        self.ucs_icon_hover = false;
    }

    /// Queue a fresh rollover pick at the stationary cursor after camera motion
    /// ends. Repeated wheel events replace this timestamp, so the pick runs only
    /// after the final zoom step settles.
    pub(in crate::app) fn arm_hover_after_navigation(&mut self, i: usize) {
        if i >= self.tabs.len()
            || self.tabs[i]
                .active_cmd
                .as_ref()
                .is_some_and(|command| !command.entity_pick_deferred_hover())
        {
            return;
        }
        let (cursor, canvas_size) = {
            let selection = self.tabs[i].scene.selection.borrow();
            (selection.input.last_move_pos, selection.view.vp_size)
        };
        let Some(cursor) = cursor else {
            return;
        };
        let tile = self.tabs[i]
            .scene
            .viewport_edit_frame(canvas_size)
            .map(|(_, rect)| rect)
            .unwrap_or_else(|| {
                self.tabs[i]
                    .scene
                    .active_model_tile_bounds(canvas_size.0, canvas_size.1)
            });
        self.hover_dwell = Some(crate::app::HoverDwell {
            last_move_at: Instant::now(),
            point: Point::new(cursor.x - tile.x, cursor.y - tile.y),
            tile_size: (tile.width, tile.height),
            tab: i,
        });
    }

    pub(super) fn on_viewport_middle_press(&mut self) -> Task<Message> {
        let i = self.active_tab;
        self.clear_navigation_hover(i);
        self.ribbon.close_dropdown();
        // A new press starts a new pan drag, which records its own view (PK1-011).
        self.pan_drag_recorded = false;
        let now = Instant::now();
        let is_double = {
            let sel = self.tabs[i].scene.selection.borrow();
            sel.input.middle_last_press_time
                .map(|t| now.duration_since(t).as_millis() < 300)
                .unwrap_or(false)
        };
        {
            let mut sel = self.tabs[i].scene.selection.borrow_mut();
            let Some(p) = sel.input.last_move_pos else {
                return Task::none();
            };
            sel.input.middle_down = true;
            sel.input.middle_last_pos = Some(p);
            sel.input.middle_last_press_time = Some(now);
        }
        if is_double {
            // A double middle click is Zoom Extents, a view change ZOOM Previous returns to.
            self.tabs[i].scene.remember_current_view();
            self.tabs[i].scene.fit_all();
            self.tabs[i]
                .scene
                .record_nav_perf(crate::scene::NavPerfOp::Zoom, now);
            self.command_line
                .push_output(crate::t!("Zoom Extents").as_ref());
        }
        Task::none()
    }

    /// Starts or continues a navigation burst at `now`. A wheel, pinch or
    /// trackpad-pan step records the view only when it starts a burst: the first
    /// step, or one at least `NAV_BURST_GAP` after the previous one. The whole burst
    /// is one ZOOM Previous entry, as AutoCAD records it (PK1-011).
    fn begin_nav_burst_at(&mut self, i: usize, now: Instant) {
        const NAV_BURST_GAP: std::time::Duration = std::time::Duration::from_millis(750);
        let continues = self.nav_step.is_some_and(|(tab, last)| {
            tab == i && now.saturating_duration_since(last) < NAV_BURST_GAP
        });
        if !continues {
            self.tabs[i].scene.remember_current_view();
        }
        self.nav_step = Some((i, now));
    }

    /// A wheel notch zooms; a trackpad's two fingers pan. Which one a delta
    /// means is `scroll_intent`'s call.
    pub(super) fn on_viewport_scroll(&mut self, delta: mouse::ScrollDelta) -> Task<Message> {
        self.on_viewport_scroll_at(delta, Instant::now())
    }

    /// `on_viewport_scroll` at the time `now`, so a burst of steps can be replayed
    /// with explicit timestamps (PK1-011).
    pub(crate) fn on_viewport_scroll_at(
        &mut self,
        delta: mouse::ScrollDelta,
        now: Instant,
    ) -> Task<Message> {
        let i = self.active_tab;
        match scroll_intent(delta, self.touchpad_pan, self.ctrl_down) {
            ScrollIntent::Zoom { notches } => {
                crate::perf::note_scroll_zoom();
                let mut s =
                    notches * crate::app::settings::zoom_notch_steps(self.zoom_factor);
                if self.zoom_wheel_reversed {
                    s = -s;
                }
                self.begin_nav_burst_at(i, now);
                self.zoom_view_at_cursor(s)
            }
            ScrollIntent::Pan { dx, dy } => {
                self.clear_navigation_hover(i);
                self.begin_nav_burst_at(i, now);
                self.pan_active_view(i, dx, dy, now);
                self.refresh_command_pointer();
                self.arm_hover_after_navigation(i);
                Task::none()
            }
        }
    }

    /// Pinch the active view to zoom, as reported by the trackpad monitor
    /// (`src/input/trackpad.rs`). The pivot is the cursor, like the wheel, and
    /// the direction is the fingers' own, so ZOOMWHEEL does not apply to it.
    pub(super) fn on_pinch_zoom(&mut self, magnification: f32) -> Task<Message> {
        if magnification == 0.0 {
            return Task::none();
        }
        let i = self.active_tab;
        self.begin_nav_burst_at(i, Instant::now());
        self.zoom_view_at_cursor(pinch_zoom_steps(magnification))
    }

    /// Pan the active view by `dx`/`dy` screen pixels: the body shared by the
    /// middle-button drag and the two-finger gesture.
    fn pan_active_view(&mut self, i: usize, dx: f32, dy: f32, started: Instant) {
        // Pan scale uses the active tile's size (ortho size is relative to
        // viewport height), so a tiled pane pans at the correct rate.
        let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
        let bounds = self.tabs[i].scene.active_model_tile_bounds(vw, vh);
        if self.tabs[i].scene.active_viewport.is_some() {
            self.tabs[i].scene.pan_active_viewport(dx, dy, bounds);
            // Bump so the GPU re-uploads the viewport's re-culled wire set —
            // otherwise newly-revealed lines stay invisible until MSPACE is
            // exited.
            self.tabs[i].scene.camera_generation += 1;
        } else {
            // `bounds` is the active tile; pan by its height so the point
            // under the cursor tracks correctly.
            self.tabs[i]
                .scene
                .camera
                .borrow_mut()
                .pan_screen(dx, dy, bounds.height);
            self.tabs[i].scene.camera_generation += 1;
            // Keep an in-progress box selection pinned to the drawing as the
            // view pans under it (#234).
            self.reproject_box_anchor(i, vw, vh);
        }
        self.tabs[i]
            .scene
            .record_nav_perf(crate::scene::NavPerfOp::Pan, started);
    }

    /// Zoom the active view by `s`, in the camera's own steps
    /// (`Camera::zoom`: `distance *= ZOOM_STEP.powf(s)`). Shared by the
    /// wheel and the pinch.
    fn zoom_view_at_cursor(&mut self, s: f32) -> Task<Message> {
        let nav_started = Instant::now();
        let i = self.active_tab;
        // The view a wheel or pinch burst leaves is recorded by `begin_nav_burst_at`
        // before this step (PK1-011); the step itself records nothing.
        self.clear_navigation_hover(i);
        let cursor = self.tabs[i].scene.selection.borrow().input.last_move_pos;
        let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
        let bounds = iced::Rectangle {
            x: 0.0,
            y: 0.0,
            width: vw,
            height: vh,
        };
        if self.tabs[i].scene.active_viewport.is_some() {
            // In MSPACE: zoom the active viewport's model-space view,
            // keeping the model point under the cursor stationary.
            let cursor_paper = cursor.map(|cp| {
                let pt = self.tabs[i]
                    .scene
                    .camera
                    .borrow()
                    .pick_on_target_plane(cp, bounds);
                glam::Vec2::new(pt.x as f32, pt.y as f32)
            });
            self.tabs[i].scene.zoom_active_viewport(s, cursor_paper);
            // Bump so the GPU re-uploads the viewport's re-culled wire
            // set after zooming inside it.
            self.tabs[i].scene.camera_generation += 1;
        } else {
            // Model space: zoom about the cursor within the active
            // tile so the point under it stays put in that pane.
            let tile_b = self.tabs[i].scene.active_model_tile_bounds(vw, vh);
            let mut cam = self.tabs[i].scene.camera.borrow_mut();
            if let Some(cursor) = cursor {
                let local = iced::Point {
                    x: cursor.x - tile_b.x,
                    y: cursor.y - tile_b.y,
                };
                let tb = iced::Rectangle {
                    x: 0.0,
                    y: 0.0,
                    width: tile_b.width,
                    height: tile_b.height,
                };
                cam.zoom_about_point(local, tb, s);
            } else {
                cam.zoom(s);
            }
            drop(cam);
            self.tabs[i].scene.camera_generation += 1;
            // Keep an in-progress box selection pinned to the drawing
            // as the view zooms under it (#234).
            self.reproject_box_anchor(i, vw, vh);
        }
        self.tabs[i]
            .scene
            .record_nav_perf(crate::scene::NavPerfOp::Zoom, nav_started);
        self.refresh_command_pointer();
        self.arm_hover_after_navigation(i);
        Task::none()
    }

    /// Re-pin an active box-selection anchor to its stored world point after the
    /// model-space view moves (zoom/pan), so the selection rectangle tracks the
    /// drawing instead of staying frozen at its original pixel. No-op when no
    /// box is in progress. (#234)
    pub(in crate::app) fn reproject_box_anchor(&mut self, i: usize, vw: f32, vh: f32) {
        let world = self.tabs[i].scene.selection.borrow().gesture.box_anchor_world;
        let Some(world) = world else { return };
        let tile_b = self.tabs[i].scene.active_model_tile_bounds(vw, vh);
        let tile_local = iced::Rectangle {
            x: 0.0,
            y: 0.0,
            width: tile_b.width,
            height: tile_b.height,
        };
        if let Some(sp) = self.tabs[i]
            .scene
            .camera
            .borrow()
            .project(world, tile_local)
        {
            self.tabs[i].scene.selection.borrow_mut().gesture.box_anchor =
                Some(iced::Point::new(sp.x + tile_b.x, sp.y + tile_b.y));
        }
    }

    pub(super) fn on_viewport_click(
        &mut self,
        expected_viewport: Option<codec::Handle>,
    ) -> Task<Message> {
        let i = self.active_tab;
        if self.tabs[i].scene.active_viewport != expected_viewport
            || (expected_viewport.is_none() && self.tabs[i].scene.current_layout != "Model")
        {
            return Task::none();
        }
        let rot = self.tabs[i].scene.active_view_rotation_mat();
        let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
        // The ViewCube draws in the top-right of whichever area
        // owns it: the full canvas in model space, or the active
        // viewport's screen rectangle in a paper layout. Map the
        // cursor into that area before hit-testing so paper-space
        // picks line up with the gizmo.
        let (cx, cy, w, h) = match self.tabs[i]
            .scene
            .active_viewport
            .and_then(|hndl| self.tabs[i].scene.viewport_screen_rect(hndl, (vw, vh)))
        {
            Some(rect) => (
                self.cursor_pos.x - rect.x,
                self.cursor_pos.y - rect.y,
                rect.width,
                rect.height,
            ),
            None => {
                // Model layout: hit-test within the active tile.
                let tb = self.tabs[i].scene.active_model_tile_bounds(vw, vh);
                (
                    self.cursor_pos.x - tb.x,
                    self.cursor_pos.y - tb.y,
                    tb.width,
                    tb.height,
                )
            }
        };
        // Prefer the currently-highlighted region: hover is recomputed
        // on every move straight from the cube's own overlay, so it is
        // immune to `cursor_pos` being overwritten by the viewport's
        // move handler between the last move and this press.
        if let Some(id) = self.tabs[i].scene.viewcube_hover.get() {
            let region = if id < 6 {
                scene::CubeRegion::Face(id)
            } else if id < 18 {
                scene::CubeRegion::Edge(id)
            } else {
                scene::CubeRegion::Corner(id)
            };
            return self.on_view_cube_snap(region);
        }
        if let Some(region) = scene::hit_test(cx, cy, w, h, rot, VIEWCUBE_PX) {
            return self.on_view_cube_snap(region);
        }
        // Compass cardinals are world-fixed: hit-test through the camera-
        // only rotation (strip the UCS) so the target matches the drawn
        // N/E/S/W, and snap in world frame.
        let rot_world = rot * self.tabs[i].scene.viewcube_ucs_mat().inverse();
        if let Some(card) = scene::hit_test_cardinal(cx, cy, w, h, rot_world, VIEWCUBE_PX) {
            return self.on_view_cube_snap_world(card.face_region());
        }
        Task::none()
    }

    pub(super) fn on_view_cube_snap(&mut self, region: CubeRegion) -> Task<Message> {
        // The cube is oriented in the active UCS, so snap in the UCS frame.
        let r_ucs = self.tabs[self.active_tab].scene.viewcube_ucs_mat();
        self.snap_view_region(region, r_ucs, true)
    }

    /// Compass cardinals are world-fixed, so they snap in the world frame
    /// (no UCS composition).
    pub(super) fn on_view_cube_snap_world(&mut self, region: CubeRegion) -> Task<Message> {
        self.snap_view_region(region, glam::Mat4::IDENTITY, true)
    }

    /// A VIEW command preset (`VIEW TOP`, `VIEW SWISO` ...). It lands on the named
    /// view even when the camera is already there: only ViewCube clicks flip to the
    /// opposite view. `in_ucs` snaps in the active UCS frame (the isometric presets);
    /// the face presets snap in the world frame.
    pub(in crate::app) fn on_view_preset(
        &mut self,
        region: CubeRegion,
        in_ucs: bool,
    ) -> Task<Message> {
        let r_ucs = if in_ucs {
            self.tabs[self.active_tab].scene.viewcube_ucs_mat()
        } else {
            glam::Mat4::IDENTITY
        };
        self.snap_view_region(region, r_ucs, false)
    }

    /// Snaps the active view to `region`. With `flip_if_current` (ViewCube clicks), a
    /// region the camera already looks at flips to its opposite.
    fn snap_view_region(
        &mut self,
        region: CubeRegion,
        r_ucs: glam::Mat4,
        flip_if_current: bool,
    ) -> Task<Message> {
        let i = self.active_tab;
        self.clear_navigation_hover(i);
        self.tabs[i].scene.remember_current_view();
        let mut region = region;
        if flip_if_current {
            // "Already there → flip to opposite" check: compare the
            // current gaze direction with the region's target gaze.
            let target_dir = r_ucs.transform_vector3(region.snap_direction());
            let cur_dir = self.tabs[i].scene.active_gaze_dir();
            if cur_dir.dot(target_dir) > 0.9999 {
                region = region.opposite();
            }
        }
        let eye_dir = r_ucs.transform_vector3(region.snap_direction());

        // Faces and edges/corners all snap deterministically (world +Z
        // horizon, north +Y for top/bottom) so a cube click is repeatable
        // and matches the turntable orbit; snap_to_direction preserves an
        // intentional upside-down sense by sign-flipping only.
        let is_face = matches!(region, scene::CubeRegion::Face(_));
        if self.tabs[i].scene.active_viewport.is_some() {
            if is_face {
                self.tabs[i]
                    .scene
                    .mutate_active_viewport_camera(|c| c.snap_to_face(eye_dir, r_ucs));
            } else {
                self.tabs[i]
                    .scene
                    .snap_active_viewport_to_direction(eye_dir, r_ucs);
            }
        } else {
            self.tabs[i].scene.refresh_projection_bounds();
            let mut cam = self.tabs[i].scene.camera.borrow_mut();
            if is_face {
                cam.snap_to_face(eye_dir, r_ucs);
            } else {
                cam.snap_to_direction(eye_dir, r_ucs);
            }
        }
        self.tabs[i].scene.camera_generation += 1;
        self.command_line
            .push_output(crate::tf!("View: {}", crate::t!(region.label())).as_ref());
        Task::none()
    }

    pub(super) fn on_hover_dwell_tick(&mut self) -> Task<Message> {
        if self.update_selection_preview() {
            return Task::none();
        }
        let Some(dwell) = self.hover_dwell.clone() else {
            return Task::none();
        };
        let dwell_ms = crate::app::HOVER_DWELL_MS;
        if Instant::now()
            .duration_since(dwell.last_move_at)
            .as_millis()
            < dwell_ms
        {
            return Task::none();
        }
        let perf = crate::perf::enabled();
        let hover_started = Instant::now();
        let i = dwell.tab;
        // Re-check the gate — drag / command may have started
        // between the move that armed the dwell and this tick.
        if i >= self.tabs.len() || i != self.active_tab {
            self.hover_dwell = None;
            return Task::none();
        }
        self.push_ucs_to_cmd(i);
        if let Some(command) = self.tabs[i].active_cmd.as_mut() {
            command.set_ctrl(self.ctrl_down);
            command.set_shift(self.shift_down);
        }
        let deferred_command = self.tabs[i].active_cmd.as_ref().is_some_and(|command| {
            command.needs_entity_pick() && command.entity_pick_deferred_hover()
        });
        let navigating = self.tabs[i].scene.selection.borrow().input.middle_down;
        if (self.tabs[i].active_cmd.is_some() && !deferred_command) || navigating {
            self.clear_navigation_hover(i);
            return Task::none();
        }
        let cursor = self.tabs[i].scene.selection.borrow().input.last_move_pos;
        self.constraint_glyph_tooltip = cursor.and_then(|point| {
            self.constraint_glyph_under(i, point).map(|(kind, _)| kind)
        });
        let bounds = iced::Rectangle {
            x: 0.0,
            y: 0.0,
            width: dwell.tile_size.0,
            height: dwell.tile_size.1,
        };
        let p = dwell.point;
        // Inside a viewport, hover-pick through the viewport camera +
        // model wires so the rollover highlights the entity under the
        // cursor (dwell.point / dwell.tile_size are already pane-local).
        let canvas_sz = self.tabs[i].scene.selection.borrow().view.vp_size;
        let edit_cam = self.tabs[i]
            .scene
            .viewport_edit_frame(canvas_sz)
            .map(|(cam, _)| cam);
        let (view_rot, eye, all_wires) = self.pick_view(i, &edit_cam, bounds);
        if let Some(task) =
            self.prepare_interaction_index_task(i, all_wires.clone(), bounds.height)
        {
            // Keep the dwell armed. While the index is pending later timer
            // ticks return immediately; once installed, the next tick performs
            // the exact pick at the latest cursor position.
            return task;
        }
        let hover_world = self.cursor_model_point(i, &edit_cam, p, bounds);
        let candidate_started = Instant::now();
        let hover_candidates = self.tabs[i].scene.interaction_hover_candidates_near(
            all_wires,
            hover_world,
            view_rot,
            eye,
            bounds,
            crate::ui::overlay::pick_box_aperture_px(self.pick_box) * 2.0,
        );
        let candidate_ms = candidate_started.elapsed().as_secs_f64() * 1000.0;
        let candidate_count = hover_candidates.len();
        let handles_started = Instant::now();
        let candidate_handles = self.tabs[i]
            .scene
            .interaction_candidate_handles(&hover_candidates);
        let handles_ms = handles_started.elapsed().as_secs_f64() * 1000.0;
        // Mirror the click-selection pick order so the rollover
        // highlights every selectable object: wire → hatch →
        // block-internal hatch → shaded 3D solid body.
        let wire_started = Instant::now();
        let mut hovered = scene::pick::hit_test::click_hit(
            p,
            &hover_candidates,
            view_rot,
            eye,
            bounds,
            self.tabs[i].scene.document.header.lineweight_display,
            crate::ui::overlay::pick_box_aperture_px(self.pick_box),
            &self.tabs[i].scene.draw_depth_map(),
            Some(&self.tabs[i].scene.screen_picks(view_rot, eye, bounds)),
        )
        .and_then(Scene::handle_from_wire_name);
        let wire_ms = wire_started.elapsed().as_secs_f64() * 1000.0;
        let mut hatch_ms = 0.0;
        let mut insert_ms = 0.0;
        let mut solid_ms = 0.0;
        if hovered.is_none() {
            let started = Instant::now();
            hovered = scene::pick::hit_test::click_hit_hatch(
                p,
                &self.tabs[i]
                    .scene
                    .visible_hatches_for_click(candidate_handles.as_ref()),
                view_rot,
                eye,
                bounds,
                candidate_handles.as_ref(),
            );
            hatch_ms = started.elapsed().as_secs_f64() * 1000.0;
        }
        if hovered.is_none() {
            let started = Instant::now();
            hovered = scene::pick::hit_test::click_hit_insert_hatch(
                p,
                self.tabs[i].scene.insert_hatches_for_click().as_ref(),
                view_rot,
                eye,
                bounds,
                candidate_handles.as_ref(),
            );
            insert_ms = started.elapsed().as_secs_f64() * 1000.0;
        }
        if hovered.is_none() {
            let started = Instant::now();
            hovered = if deferred_command {
                self.tabs[i].scene.solid_click_hit(
                    p,
                    view_rot,
                    eye,
                    bounds,
                    candidate_handles.as_ref(),
                )
            } else {
                self.tabs[i].scene.solid_edge_hover_hit(
                    p,
                    view_rot,
                    eye,
                    bounds,
                    candidate_handles.as_ref(),
                    crate::ui::overlay::pick_box_aperture_px(self.pick_box),
                )
            };
            solid_ms = started.elapsed().as_secs_f64() * 1000.0;
        }
        if deferred_command {
            let surface_point = hovered.and_then(|handle| {
                self.tabs[i]
                    .scene
                    .solid_click_point_for(p, view_rot, eye, bounds, handle)
                    .or_else(|| self.profile_pick_point(i, handle, &edit_cam, p, bounds))
            });
            let point = surface_point.unwrap_or(hover_world);
            let is_solid = hovered.is_some_and(|handle| {
                matches!(
                    self.tabs[i].scene.document.get_entity(handle),
                    Some(codec::EntityType::Solid3D(_)),
                )
            });
            // An aperture may catch an edge beside, rather than on, a face.
            // Never send its XY-plane fallback as a 3D face pick.
            if is_solid && surface_point.is_none() {
                self.tabs[i].scene.set_rollover_highlight(None);
                self.tabs[i].scene.clear_preview_wire();
                self.hover_dwell = None;
                return Task::none();
            }
            let handles = self.tabs[i]
                .scene
                .document
                .entities()
                .filter_map(|entity| {
                    matches!(entity, codec::EntityType::Solid3D(_))
                        .then_some(entity.common().handle)
                })
                .collect::<Vec<_>>();
            self.tabs[i].scene.restore_solid_models(&handles);
            let show = (self.model_space.selection_preview & 2) != 0;
            let previews = if show {
                let tab = &mut self.tabs[i];
                tab.active_cmd
                    .as_mut()
                    .map(|command| command.on_deferred_entity_hover(&tab.scene, hovered, point))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            self.tabs[i].scene.set_rollover_highlight(None);
            self.tabs[i].scene.set_preview_wires(previews);
            self.hover_dwell = None;
            return Task::none();
        }
        let preview_idle = (self.model_space.selection_preview & 1) != 0;
        if preview_idle {
            self.tabs[i].scene.set_hover_highlight(hovered);
        } else {
            self.tabs[i].scene.set_rollover_highlight(None);
        }
        self.hover_dwell = None;
        let hover_ms = hover_started.elapsed().as_secs_f64() * 1000.0;
        if perf && hover_ms >= 5.0 {
            crate::perf_record!(
                "[perf] hover-detail       query={candidate_ms:.1} handles={handles_ms:.1} wire={wire_ms:.1} hatch={hatch_ms:.1} insert={insert_ms:.1} solid={solid_ms:.1} candidates={candidate_count}",
            );
            crate::perf_record!(
                "[perf] hover-dwell        {:>7.1}ms wires={} hit={}",
                hover_ms,
                self.tabs[i].scene.last_tess_wires.get(),
                hovered.is_some(),
            );
        }
        Task::none()
    }

    /// Sample only the latest gesture on a frame, using the release owners.
    fn update_selection_preview(&mut self) -> bool {
        let i = self.active_tab;
        let command = self.tabs[i].active_cmd.as_ref();
        let enabled = match command {
            Some(command) => {
                command.is_selection_gathering() && (self.model_space.selection_preview & 2) != 0
            }
            None => (self.model_space.selection_preview & 1) != 0,
        };
        let sample = {
            let selection = self.tabs[i].scene.selection.borrow();
            let gesture = &selection.gesture;
            if gesture.poly_active {
                gesture
                    .poly_points
                    .first()
                    .zip(gesture.poly_points.last())
                    .map(|(&anchor, &point)| SelectionPreviewSample {
                        tab: i,
                        anchor,
                        point,
                        points: gesture.poly_points.len(),
                        crossing: gesture.poly_crossing,
                        removing: self.shift_down || self.select_remove_mode,
                    })
            } else {
                gesture
                    .box_anchor
                    .zip(gesture.box_current)
                    .map(|(anchor, point)| SelectionPreviewSample {
                        tab: i,
                        anchor,
                        point,
                        points: 0,
                        crossing: gesture.box_crossing,
                        removing: self.shift_down || self.select_remove_mode,
                    })
            }
        };
        let Some(sample) = sample else {
            self.tabs[i].scene.set_selection_preview(&[]);
            self.selection_preview_sample = None;
            self.selection_preview_hits.clear();
            self.selection_preview_in_command = None;
            return false;
        };
        if !enabled
            || self.selection_preview_in_command
                .is_some_and(|in_command| in_command != command.is_some())
        {
            self.tabs[i].scene.set_selection_preview(&[]);
            self.selection_preview_sample = None;
            return true;
        }
        let geometry_unchanged = self.selection_preview_sample.is_some_and(|previous| {
            previous.tab == sample.tab
                && previous.points == sample.points
                && previous.crossing == sample.crossing
                && (previous.point.x - sample.point.x).hypot(previous.point.y - sample.point.y) < 1.0
                && (previous.anchor.x - sample.anchor.x).hypot(previous.anchor.y - sample.anchor.y) < 1.0
        });
        if geometry_unchanged
            && self.selection_preview_sample
                .is_some_and(|previous| previous.removing == sample.removing)
            // An unrelated hover clear (undo, a command step) may have wiped a
            // shown preview while the box stood still; show it again.
            && !(self.selection_preview_shown
                && self.tabs[i].scene.selection_preview_handles().is_empty())
        {
            return true;
        }
        let mut handles = if geometry_unchanged {
            self.selection_preview_hits.clone()
        } else {
            let canvas_size = self.tabs[i].scene.selection.borrow().view.vp_size;
            let edit_frame = self.tabs[i].scene.viewport_edit_frame(canvas_size);
            let tile = edit_frame.as_ref().map_or_else(
                || self.tabs[i].scene.active_model_tile_bounds(canvas_size.0, canvas_size.1),
                |(_, tile)| *tile,
            );
            let edit_cam = edit_frame.map(|(camera, _)| camera);
            let bounds = iced::Rectangle::with_size(iced::Size::new(tile.width, tile.height));
            let local = |point: iced::Point| iced::Point::new(point.x - tile.x, point.y - tile.y);
            let handles = if sample.points == 0 {
                self.box_selection_handles(
                    i,
                    &edit_cam,
                    bounds,
                    local(sample.anchor),
                    local(sample.point),
                    sample.crossing,
                )
                .0
            } else {
                let points = self.tabs[i].scene.selection.borrow().gesture.poly_points
                    .iter().copied().map(local).collect::<Vec<_>>();
                let (view_rot, eye, wires) = self.pick_view(i, &edit_cam, bounds);
                self.tabs[i].scene.path_hit_handles(
                    &points,
                    sample.crossing,
                    false,
                    wires,
                    view_rot,
                    eye,
                    bounds,
                    |point| self.cursor_model_point(i, &edit_cam, point, bounds),
                )
            };
            self.selection_preview_hits = handles.clone();
            handles
        };
        let scene = &self.tabs[i].scene;
        handles.retain(|&handle| scene.passes_selection_filter(handle));
        if sample.removing {
            handles.retain(|handle| scene.selected.contains(handle));
        } else {
            handles = scene.handles_expanded_for_pick_style(&handles).into_iter().collect();
        }
        if !sample.removing
            && command.is_some_and(|command| command.selection_entities_exclude_locked())
        {
            handles.retain(|&handle| !scene.is_layer_locked(handle));
        }
        if !sample.removing {
            handles.retain(|&handle| self.command_selection_keeps(i, handle));
        }
        self.tabs[i].scene.set_selection_preview(&handles);
        self.selection_preview_shown = !handles.is_empty();
        if geometry_unchanged {
            if let Some(previous) = self.selection_preview_sample.as_mut() {
                previous.removing = sample.removing;
            }
        } else {
            self.selection_preview_sample = Some(sample);
        }
        true
    }

    pub(in crate::app) fn prepare_interaction_index_task(
        &mut self,
        i: usize,
        wires: crate::scene::resident::ResidentWires,
        screen_height_px: f32,
    ) -> Option<Task<Message>> {
        let (epoch, source) = self.tabs[i]
            .scene
            .interaction_index_build_key(wires.ordinary_arc(), screen_height_px)?;
        let tab_id = self.tabs[i].id;
        let key = (tab_id, epoch, source);
        if let Some(active) = self.active_interaction_index {
            if active != key {
                self.queue_snap_interaction_index(i, wires, screen_height_px);
            }
            return Some(Task::none());
        }
        Some(self.start_interaction_index_task(i, wires, epoch, source))
    }

    fn start_interaction_index_task(
        &mut self,
        i: usize,
        wires: crate::scene::resident::ResidentWires,
        epoch: u64,
        source: usize,
    ) -> Task<Message> {
        let tab_id = self.tabs[i].id;
        self.tabs[i]
            .scene
            .mark_interaction_index_pending(epoch, source);
        self.active_interaction_index = Some((tab_id, epoch, source));
        let weak = Arc::downgrade(wires.ordinary_arc());
        // The index reads the logical set, so its members and holes come with the set itself.
        Task::perform(
            async move {
                let started = iced::time::Instant::now();
                let set = wires;
                let index = Arc::new(
                    crate::scene::pick::interaction_index::InteractionIndex::build_set(&set),
                );
                index.prepare_screen();
                Message::InteractionIndexReady {
                    tab_id,
                    epoch,
                    source,
                    wires: weak,
                    index,
                    build_ms: started.elapsed().as_secs_f64() * 1000.0,
                }
            },
            |message| message,
        )
    }

    pub(in crate::app) fn queue_snap_interaction_index(
        &mut self,
        i: usize,
        wires: crate::scene::resident::ResidentWires,
        screen_height_px: f32,
    ) {
        let epoch = self.tabs[i].scene.geometry_epoch;
        let source = Arc::as_ptr(wires.ordinary_arc()) as usize;
        let tab_id = self.tabs[i].id;
        if self.active_interaction_index == Some((tab_id, epoch, source))
            || self.queued_interaction_indices.iter().any(
                |(tab, queued_epoch, queued_source, ..)| {
                    (*tab, *queued_epoch, *queued_source) == (tab_id, epoch, source)
                },
            )
        {
            return;
        }
        self.queued_interaction_indices
            .retain(|(tab, queued_epoch, queued_source, ..)| {
                *tab != tab_id || (*queued_epoch == epoch && *queued_source != source)
            });
        self.queued_interaction_indices
            .push_back((tab_id, epoch, source, wires, screen_height_px));
    }

    pub(super) fn snap_interaction_candidates_near(
        &mut self,
        i: usize,
        wires: crate::scene::resident::ResidentWires,
        cursor: glam::DVec3,
        view_rot: glam::Mat4,
        eye: glam::DVec3,
        bounds: iced::Rectangle,
    ) -> scene::pick::interaction_index::InteractionCandidates {
        let key = (
            self.tabs[i].id,
            self.tabs[i].scene.geometry_epoch,
            Arc::as_ptr(wires.ordinary_arc()) as usize,
        );
        let pending = self.active_interaction_index == Some(key)
            || self
                .queued_interaction_indices
                .iter()
                .any(|(tab, epoch, source, ..)| (*tab, *epoch, *source) == key);
        let (candidates, needs_build) = self.tabs[i].scene.snap_interaction_candidates_near(
            wires.clone(),
            cursor,
            view_rot,
            eye,
            bounds,
            self.snapper.osnap_radius_px,
            !pending,
        );
        if needs_build {
            self.queue_snap_interaction_index(i, wires, bounds.height);
        }
        candidates
    }

    pub(crate) fn on_layout_switch(&mut self, name: String) -> Task<Message> {
        self.on_layout_switch_inner(name, false)
    }

    pub(crate) fn on_block_edit_switch(&mut self, name: String) -> Task<Message> {
        let i = self.active_tab;
        if self.tabs[i].is_start {
            return Task::none();
        }
        let Some(target_index) = self.tabs[i]
            .block_edits
            .iter()
            .position(|session| session.block_name == name)
        else {
            self.command_line.push_error(
                crate::tf!("BEDIT: block tab \"{name}\" is not open.", name = name).as_ref(),
            );
            return Task::none();
        };
        if self.tabs[i].active_block_edit == Some(target_index) {
            return Task::none();
        }

        let cancel_task = self.cancel_active_command_for_space_change();
        let current_camera = self.tabs[i].scene.camera.borrow().clone();
        let current_ucs = self.tabs[i].active_ucs.clone();
        if let Some(active_index) = self.tabs[i].active_block_edit {
            if let Some(session) = self.tabs[i].block_edits.get_mut(active_index) {
                session.editor_camera = current_camera;
                session.editor_ucs = current_ucs;
            }
        } else {
            self.tabs[i].scene.sync_camera_to_document();
        }

        let (br_handle, editor_camera) = {
            let session = &self.tabs[i].block_edits[target_index];
            (session.br_handle, session.editor_camera.clone())
        };
        self.layout_rename_state = None;
        self.tabs[i].scene.active_viewport = None;
        self.tabs[i].scene.set_current_layout("Model".to_string());
        self.tabs[i].scene.block_edit_block = Some(br_handle);
        self.tabs[i].active_block_edit = Some(target_index);
        *self.tabs[i].scene.camera.borrow_mut() = editor_camera;
        self.tabs[i].scene.camera_generation += 1;
        self.tabs[i].last_synced_camera_gen = self.tabs[i].scene.camera_generation;
        self.tabs[i].scene.deselect_all();
        self.tabs[i].active_grip = None;
        self.grip_hover = None;
        self.grip_popup = None;
        self.visibility_popup = None;
        self.tabs[i].refresh_active_ucs();
        self.tabs[i].scene.bump_geometry_no_blocks();
        self.refresh_properties();
        self.adopt_view_display(i);
        self.sync_dyn_fields();
        cancel_task
    }

    /// MVIEW's "Insert view > New" flow deliberately visits Model space to
    /// define a view and then returns to its paper layout. This is the only
    /// layout transition allowed to preserve an active command.
    pub(crate) fn on_layout_switch_preserving_command(&mut self, name: String) -> Task<Message> {
        self.on_layout_switch_inner(name, true)
    }

    fn on_layout_switch_inner(
        &mut self,
        name: String,
        preserve_active_command: bool,
    ) -> Task<Message> {
        let i = self.active_tab;
        if self.tabs[i].is_start {
            self.command_line
                .push_info(crate::t!("Open or create a drawing to switch layouts.").as_ref());
            return Task::none();
        }
        // The first activation of a paper layout the drawing never set up gets
        // AutoCAD's default layout before it is current: page setup, sheet and
        // the default viewport. A layout with its own data is left alone.
        if name != "Model" {
            let plot_style = self.active_plot_style_name();
            let with_viewport = self.layout_create_viewport;
            self.tabs[i]
                .scene
                .initialize_unset_layout(&name, &plot_style, with_viewport);
        }
        let perf = crate::perf::enabled();
        let perf_total = Instant::now();
        let leaving_block_edit = self.tabs[i].active_block_edit.is_some();
        let perf_from = self.tabs[i]
            .active_block_edit_session()
            .map(|session| session.block_name.clone())
            .unwrap_or_else(|| self.tabs[i].scene.current_layout.clone());
        let context_changed = leaving_block_edit
            || self.tabs[i].scene.current_layout != name
            || self.tabs[i].scene.active_viewport.is_some();
        let preserve_active_command = preserve_active_command
            && self.tabs[i]
                .active_cmd
                .as_ref()
                .is_some_and(|command| command.name() == "MVIEW");
        if context_changed {
            if preserve_active_command {
                // MVIEW keeps its command-owned step data, but all host-owned
                // cursor/snap/dynamic-input state belongs to the old space.
                self.reset_space_interaction_state();
            }
        }
        let cancel_task = if context_changed && !preserve_active_command {
            self.cancel_active_command_for_space_change()
        } else {
            Task::none()
        };
        if let Some(active_index) = self.tabs[i].active_block_edit.take() {
            let camera = self.tabs[i].scene.camera.borrow().clone();
            let editor_ucs = self.tabs[i].active_ucs.clone();
            let (return_layout, return_camera) = {
                let session = &mut self.tabs[i].block_edits[active_index];
                session.editor_camera = camera;
                session.editor_ucs = editor_ucs;
                (session.return_layout.clone(), session.return_camera.clone())
            };
            let return_layout = if self.tabs[i].scene.layout_names().contains(&return_layout) {
                return_layout
            } else {
                "Model".to_string()
            };
            self.tabs[i].scene.block_edit_block = None;
            self.tabs[i].scene.set_current_layout(return_layout);
            *self.tabs[i].scene.camera.borrow_mut() = return_camera;
            self.tabs[i].scene.camera_generation += 1;
            self.tabs[i].scene.bump_geometry_no_blocks();
        }
        let going_to_paper = name != "Model";
        // Persist the camera of the layout we're leaving BEFORE switching
        // so returning to it restores where the user left off (the
        // periodic sync only fires on a tick, which may not have run
        // since the last pan/zoom).
        let perf_phase = Instant::now();
        self.tabs[i].scene.sync_camera_to_document();
        self.tabs[i].last_synced_camera_gen = self.tabs[i].scene.camera_generation;
        let sync_ms = perf_phase.elapsed().as_secs_f64() * 1000.0;
        // Cancel any pending rename and active viewport when switching.
        self.layout_rename_state = None;
        self.tabs[i].scene.active_viewport = None;
        let perf_phase = Instant::now();
        self.tabs[i].scene.set_current_layout(name.clone());
        self.tabs[i].scene.deselect_all();
        let switch_ms = perf_phase.elapsed().as_secs_f64() * 1000.0;
        // UCS follows the active model, layout, or floating viewport pane.
        let perf_phase = Instant::now();
        self.tabs[i].refresh_active_ucs();
        self.tabs[i].scene.restore_saved_camera();
        self.tabs[i].last_synced_camera_gen = self.tabs[i].scene.camera_generation;
        // `deselect_all` invalidates the scene highlight, but grips and the
        // Properties panel are separate caches owned by the app.
        self.refresh_properties();
        // Grid/snap are per-view: load the layout we just entered (its
        // sheet viewport in paper space, the model tile in model space)
        // so model and each layout keep independent grid state.
        self.adopt_view_display(i);
        let restore_ms = perf_phase.elapsed().as_secs_f64() * 1000.0;
        // Paper-space tools live in the right-edge side toolbar now, so
        // entering/leaving a layout no longer hijacks the ribbon tab.
        let _ = going_to_paper;
        // Refresh VP freeze columns for the new layout.
        let perf_phase = Instant::now();
        let doc_layers = self.tabs[i].scene.document.layers.clone();
        let vp_info = self.tabs[i].scene.viewport_list();
        self.tabs[i]
            .layers
            .sync_with_viewports(&doc_layers, vp_info);
        let layers_ms = perf_phase.elapsed().as_secs_f64() * 1000.0;
        // Give the layout rebuild a visible notice first.
        self.layout_settling = true;
        if perf {
            crate::perf_record!(
                "[perf] layout-switch from={} to={} total={:.2}ms sync={:.2}ms switch={:.2}ms restore={:.2}ms layers={:.2}ms epoch={}",
                perf_from,
                name,
                perf_total.elapsed().as_secs_f64() * 1000.0,
                sync_ms,
                switch_ms,
                restore_ms,
                layers_ms,
                self.tabs[i].scene.geometry_epoch,
            );
        }
        if context_changed {
            self.sync_dyn_fields();
        }
        cancel_task
    }

    /// Name of the active plot style table, or empty when none is set. A new
    /// layout attaches it.
    pub(crate) fn active_plot_style_name(&self) -> String {
        self.active_plot_style
            .as_ref()
            .map(|style| style.name.clone())
            .unwrap_or_default()
    }

    pub(super) fn on_layout_create(&mut self) -> Task<Message> {
        let i = self.active_tab;
        if self.tabs[i].is_start {
            self.command_line
                .push_info(crate::t!("Open or create a drawing to add a layout.").as_ref());
            return Task::none();
        }
        let cancel_task = self.cancel_active_command_for_space_change();
        // Find a unique name (e.g. Layout2, Layout3, ...), without regard to case.
        let mut idx = self.tabs[i].scene.layout_names().len();
        let new_name = loop {
            let candidate = format!("Layout{}", idx);
            if !self.tabs[i]
                .scene
                .document
                .layout_name_in_use(&candidate, None)
            {
                break candidate;
            }
            idx += 1;
        };
        self.push_undo_snapshot(i, "LAYOUT");
        let plot_style = self.active_plot_style_name();
        let with_viewport = self.layout_create_viewport;
        match self.tabs[i]
            .scene
            .create_layout(&new_name, &plot_style, with_viewport)
        {
            Ok(_) => {
                let switch_task = self.on_layout_switch(new_name.clone());
                self.tabs[i].scene.fit_all();
                // The option that greets every new layout with its page setup.
                let switch_task = if self.plot_dialog.page_setup_on_new_layout {
                    Task::batch([switch_task, self.on_plot_dialog_open()])
                } else {
                    switch_task
                };
                self.tabs[i].dirty = true;
                return Task::batch([cancel_task, switch_task]);
            }
            Err(e) => {
                self.cancel_pending_undo(i);
                self.command_line
                    .push_error(crate::tf!("Failed to create layout: {e}", e = e).as_ref());
            }
        }
        cancel_task
    }

    pub(super) fn on_layout_rename_commit(&mut self) -> Task<Message> {
        if let Some((orig, new_name)) = self.layout_rename_state.take() {
            let new_name = new_name.trim().to_string();
            if !new_name.is_empty() && new_name != orig {
                let i = self.active_tab;
                // BEDIT block tab: renaming it renames the BLOCK itself —
                // its record, marker and every INSERT reference. (#261)
                let is_block_tab = self.tabs[i]
                    .active_block_edit_session()
                    .is_some_and(|session| session.block_name == orig);
                if is_block_tab {
                    if self.tabs[i]
                        .scene
                        .document
                        .block_records
                        .get(&new_name)
                        .is_some()
                    {
                        self.command_line.push_error(
                            crate::tf!("\"{}\" name already in use", new_name).as_ref(),
                        );
                    } else {
                        self.push_undo_snapshot(i, "BLOCK RENAME");
                        if self.tabs[i].scene.rename_block(&orig, &new_name) {
                            if let Some(session) = self.tabs[i].active_block_edit_session_mut() {
                                session.block_name = new_name.clone();
                            }
                            for session in &mut self.tabs[i].block_edits {
                                if session.return_block.as_deref() == Some(orig.as_str()) {
                                    session.return_block = Some(new_name.clone());
                                }
                            }
                            self.tabs[i].dirty = true;
                            self.command_line.push_output(
                                crate::tf!(
                                    "Block \"{orig}\" → \"{new_name}\"",
                                    orig = orig,
                                    new_name = new_name
                                )
                                .as_ref(),
                            );
                        } else {
                            self.command_line.push_error(
                                crate::tf!("Could not rename block \"{orig}\"", orig = orig)
                                    .as_ref(),
                            );
                        }
                    }
                    return Task::none();
                }
                let exists = self.tabs[i]
                    .scene
                    .document
                    .layout_name_in_use(&new_name, Some(&orig));
                if exists {
                    self.command_line
                        .push_error(crate::tf!("\"{}\" name already in use", new_name).as_ref());
                } else {
                    self.push_undo_snapshot(i, "LAYOUT RENAME");
                    self.tabs[i].scene.rename_layout(&orig, &new_name);
                    // The renamed tab keeps its place in the layout selection.
                    for picked in self.tabs[i].layout_selection.iter_mut() {
                        if *picked == orig {
                            *picked = new_name.clone();
                        }
                    }
                    if self.tabs[i].layout_anchor.as_deref() == Some(orig.as_str()) {
                        self.tabs[i].layout_anchor = Some(new_name.clone());
                    }
                    if self.tabs[i].scene.current_layout == orig {
                        self.tabs[i].scene.set_current_layout(new_name.clone());
                    }
                    self.tabs[i].dirty = true;
                    self.command_line.push_output(
                        crate::tf!(
                            "Layout \"{orig}\" → \"{new_name}\"",
                            orig = orig,
                            new_name = new_name
                        )
                        .as_ref(),
                    );
                }
            }
        }
        Task::none()
    }

    /// True only while an Add Vertex grip is still placing the provisional
    /// vertex inserted from the original path image. Its stored subentity refs
    /// intentionally remain on pre-insertion ordinals until accepted commit.
    pub(in crate::app) fn active_grip_is_pending_path_add(&self, grip: &GripEdit) -> bool {
        let i = self.active_tab;
        grip.targets.iter().any(|target| {
            let original = self
                .grip_originals
                .iter()
                .find(|(handle, _)| *handle == target.handle)
                .map(|(_, entity)| entity);
            let current = self.tabs[i].scene.document.get_entity(target.handle);
            match (original, current) {
                (Some(original), Some(current)) => {
                    is_added_polyline_vertex(original, current, target.grip_id)
                }
                _ => false,
            }
        })
    }

    /// Commit the active grip edit at its current (already applied) position:
    /// one undoable group per gesture, every edited entity back into the
    /// resident tessellation. With the grip-menu Copy toggle on, the
    /// originals are put back and the moved shapes are added as new
    /// entities, and the grip stays hot for the next copy.
    pub(in crate::app) fn commit_active_grip_edit(&mut self) -> Task<Message> {
        let i = self.active_tab;
        if self.array_grip.is_some() {
            self.commit_array_grip(i);
            return Task::none();
        }
        let Some(grip) = self.tabs[i].active_grip.clone() else {
            return Task::none();
        };
        if grip.last_world == grip.origin_world {
            // Nothing placed yet — the grip simply stays hot.
            return Task::none();
        }
        if grip.mode.is_dynamic_parameter() {
            self.finish_reference_grip_edit(i);
            return Task::none();
        }
        if self.tabs[i].grip_copy {
            if self.active_grip_is_pending_path_add(&grip) {
                return self.commit_pending_path_add_as_copy(grip);
            }
            return self.commit_active_grip_edit_as_copy(grip);
        }
        self.tabs[i].grip_base_pending = false;
        if matches!(
            grip.mode,
            GripEditMode::Lengthen
                | GripEditMode::Radius
                | GripEditMode::ArcLength
                | GripEditMode::RectangleWidth
                | GripEditMode::RectangleHeight
                | GripEditMode::MoveParallel
        ) {
            self.grip_pending = None;
            self.command_line.input.clear();
        }
        let added_vertex_target = grip.targets.iter().find_map(|target| {
            let original = self
                .grip_originals
                .iter()
                .find(|(handle, _)| *handle == target.handle)
                .map(|(_, entity)| entity)?;
            let current = self.tabs[i].scene.document.get_entity(target.handle)?;
            is_added_polyline_vertex(original, current, target.grip_id)
                .then_some((target.handle, target.grip_id))
        });
        let added_vertex_focus = added_vertex_target.as_ref().map(|(_, grip_id)| *grip_id);
        // Keep originals available until every history shape has a valid
        // final display. A rejected rebuild cancels the entire gesture.
        let history_handles: Vec<_> = self
            .grip_preview_handles
            .iter()
            .copied()
            .filter(|handle| {
                self.tabs[i]
                    .scene
                    .document
                    .solid_history_operation(*handle)
                    .is_some()
            })
            .collect();
        for handle in history_handles {
            if !self.tabs[i].scene.finalize_solid_history(handle) {
                self.cancel_active_grip_edit();
                self.command_line.push_error(crate::t!("The edited shape could not be displayed; the original geometry was restored.").as_ref());
                self.refresh_properties();
                return Task::none();
            }
        }

        // Add Vertex keeps its insertion provisional during placement. Reconcile
        // that accepted topology change once, from the pre-insertion grip image;
        // mouse-move previews deliberately stay on the existing fast live path.
        let mut checked_grip_handles = Vec::new();
        if let Some((topology_handle, _)) = added_vertex_target {
            let mut updates = Vec::new();
            let mut before_images = Vec::new();
            for (handle, original) in &self.grip_originals {
                let Some(current) = self.tabs[i].scene.document.get_entity(*handle).cloned() else {
                    continue;
                };
                if current != *original {
                    checked_grip_handles.push(*handle);
                    updates.push(current);
                    before_images.push((*handle, std::sync::Arc::new(original.clone())));
                }
            }
            if !checked_grip_handles.contains(&topology_handle) {
                self.command_line
                    .push_error("GRIP: the provisional path edit lost its original image.");
                self.cancel_active_grip_edit();
                self.refresh_properties();
                return Task::none();
            }
            // The provisional insertion marked the tab dirty at menu-pick time.
            // Let the accepted helper capture the pre-gesture dirty state so a
            // single undo returns a previously clean drawing to clean.
            let dirty_before = self.grip_dirty_before.unwrap_or(self.tabs[i].dirty);
            self.tabs[i].dirty = dirty_before;
            let topology_before = self
                .grip_originals
                .iter()
                .find(|(handle, _)| *handle == topology_handle)
                .map(|(_, original)| original.clone());
            if let Err(error) = self.apply_checked_entity_updates_with_before_images(
                i,
                "GRIP",
                updates,
                before_images,
            ) {
                self.command_line.push_error(&format!("GRIP: {error}"));
                self.cancel_active_grip_edit();
                self.refresh_properties();
                return Task::none();
            }
            if let (Some(before), Some(after)) = (
                topology_before,
                self.tabs[i].scene.document.get_entity(topology_handle).cloned(),
            ) {
                self.remap_path_ui_refs(i, topology_handle, &before, &after);
            }
            // The checked helper owns this gesture's history and dependency
            // before-images; do not add the legacy entity-only grip delta too.
            self.grip_originals.clear();
            self.grip_history_originals.clear();
        }
        let mut structural_before = Vec::new();
        let mut structural_structure = None;
        let mut structural_selection = None;
        let structural = self.grip_originals.iter().any(|(_, entity)| matches!(
            crate::structural::StructRecord::from_xdata(&entity.common().extended_data),
            Ok(Some(crate::structural::StructRecord::Object(_)))
        ));
        if structural && !self.grip_originals.is_empty() {
            let followed = (|| {
                let mut old_bounds = Vec::new();
                for (handle, image) in &self.grip_originals {
                    for bound in crate::structural::follow::support_bounds(&self.tabs[i].scene.document, image).map_err(|error| error.to_string())? {
                        old_bounds.push((*handle, bound));
                    }
                }
                let mut originals = self.grip_originals.clone();
                originals.extend(self.grip_hatch_originals.clone());
                let handles = self.grip_preview_handles.clone();
                self.tabs[i].scene.set_association_preview(false);
                self.tabs[i].scene.refresh_structural_dependents_for_grip(&handles, old_bounds, &originals)
            })();
            match followed {
                Ok(report) => {
                    structural_before = report.before;
                    structural_structure = Some(report.structure_before);
                    structural_selection = Some(report.selected_before);
                }
                Err(message) => {
                    self.cancel_active_grip_edit();
                    self.command_line.push_error(&message);
                    self.refresh_properties();
                    return Task::none();
                }
            }
            for notice in self.tabs[i].scene.take_structural_follow_notices() {
                self.command_line.push_error(&notice);
            }
        }
        self.tabs[i].active_grip = None;
        // The committed refresh: a boundary that is open now detaches its hatch
        // (a live drag step never does). It runs before the history below takes
        // the after-images, so one undo restores the edited entity and the
        // hatch association together.
        self.tabs[i].scene.set_association_preview(false);
        let committed: Vec<_> = self
            .grip_preview_handles
            .iter()
            .map(|handle| (*handle, crate::scene::ChangeKind::Modified))
            .collect();
        let hatch_changes = self.tabs[i].scene.refresh_associative_hatches(&committed);
        if !hatch_changes.is_empty() {
            self.tabs[i].scene.bump_entities(&hatch_changes);
        }
        let hatch_originals = std::mem::take(&mut self.grip_hatch_originals);
        // Commit the grip drag as one undoable group, then put every
        // edited entity back into the resident tessellation.
        let handles = std::mem::take(&mut self.grip_preview_handles);
        let originals = std::mem::take(&mut self.grip_originals);
        let history_originals = std::mem::take(&mut self.grip_history_originals);
        let dirty_before = self.grip_dirty_before.take().unwrap_or(self.tabs[i].dirty);
        if !handles.is_empty() {
            if !originals.is_empty() {
                // Dimensions whose baked block the drag cleared: the block is
                // removed inside this grip's undo step.
                use crate::modules::draw::modify::explode::is_anonymous_dimension_block;
                let dim_blocks: Vec<(codec::Handle, String)> = originals
                    .iter()
                    .filter_map(|(handle, original)| match original {
                        codec::EntityType::Dimension(dimension)
                            if is_anonymous_dimension_block(&dimension.base().block_name) =>
                        {
                            Some((*handle, dimension.base().block_name.clone()))
                        }
                        _ => None,
                    })
                    .collect();
                // Solid history keeps its own group path; annotation leaves alone
                // do not change which path a dimension takes.
                let solid_history = history_originals.iter().any(|(handle, _)| {
                    self.tabs[i].scene.document.solid_history_graph(*handle).is_some()
                });
                let history_objects: Vec<(codec::Handle, codec::objects::ObjectType)> =
                    history_originals
                        .into_iter()
                        .flat_map(|(_, objects)| objects)
                        .collect();
                if !dim_blocks.is_empty() && !solid_history {
                    let before: Vec<(codec::Handle, codec::EntityType)> =
                        originals.into_iter().chain(hatch_originals).collect();
                    self.commit_grip_dim_block_history(
                        i,
                        before,
                        dim_blocks,
                        dirty_before,
                        history_objects,
                    );
                } else {
                    let mut before: Vec<(codec::Handle, std::sync::Arc<codec::EntityType>)> =
                        originals
                            .into_iter()
                            .map(|(handle, entity)| (handle, std::sync::Arc::new(entity)))
                            .collect();
                    before.extend(
                        hatch_originals
                            .into_iter()
                            .map(|(handle, entity)| (handle, std::sync::Arc::new(entity))),
                    );
                    if structural_before.is_empty() {
                        self.push_entity_group_history(i, "GRIP", before, history_objects, dirty_before);
                    } else {
                        let mut seen = structural_before.iter().map(|(handle, _)| *handle).collect::<std::collections::HashSet<_>>();
                        structural_before.extend(before.into_iter()
                            .filter(|(handle, _)| seen.insert(*handle))
                            .map(|(handle, entity)| (handle, Some(entity))));
                        self.push_entity_group_history_changes(i, "GRIP", structural_before, history_objects, dirty_before, structural_structure, structural_selection);
                    }
                }
                self.tabs[i].dirty = true;
            }
            self.grip_reference_wires.clear();
            self.grip_text_verts = Vec::new();
            self.grip_text_slide = false;
            for &handle in &handles {
                self.tabs[i].scene.preview_hidden.remove(&handle);
            }
            self.tabs[i].scene.clear_preview_wire();
            let changes: Vec<_> = handles
                .into_iter()
                .filter(|handle| !checked_grip_handles.contains(handle))
                .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                .collect();
            if !changes.is_empty() {
                self.tabs[i].scene.bump_entities_after_parametric_solve(&changes);
            }
        }
        // Placement confirmed — keep the just-added leader.
        self.grip_add_provisional = None;
        self.tabs[i].snap_result = None;
        if let Some(vertex_id) = added_vertex_focus {
            self.tabs[i].properties.prop_vertex = vertex_id;
            self.tabs[i].properties.prop_vertex_indicator_active = true;
            crate::scene::view::dispatch::set_prop_current_vertex(vertex_id);
        }
        self.refresh_properties();
        Task::none()
    }

    /// Accept a copy of the provisional path while leaving the source's
    /// accepted geometry, identities and dependents on their pre-gesture image.
    fn commit_pending_path_add_as_copy(&mut self, grip: GripEdit) -> Task<Message> {
        let i = self.active_tab;
        let insertion = grip.targets.iter().find_map(|target| {
            let original = self.grip_originals.iter()
                .find(|(handle, _)| *handle == target.handle)
                .map(|(_, entity)| entity)?;
            let current = self.tabs[i].scene.document.get_entity(target.handle)?;
            is_added_polyline_vertex(original, current, target.grip_id)
                .then_some((target.handle, target.grip_id.checked_sub(1)?))
        });
        let Some((source_handle, source_grip)) = insertion else {
            self.command_line.push_error("GRIP: the provisional path edit lost its source target.");
            self.cancel_active_grip_edit();
            return Task::none();
        };

        // All fallible identity work precedes any accepted write. The source
        // still carries its pre-insertion dependent ordinals during preview.
        let copies = self.grip_originals.iter().map(|(handle, original)| {
            let mut copy = self.tabs[i].scene.document.get_entity(*handle)
                .cloned().ok_or_else(|| "source entity no longer exists".to_string())?;
            codec::entities::reconcile_path_replacement(original, &mut copy)?;
            if let Some(app_id) = self.tabs[i].scene.document.app_ids
                .get(codec::entities::PATH_ID_XDATA_APPLICATION)
            {
                copy.common_mut().extended_data.raw_dwg_eed
                    .retain(|(owner, _)| *owner != app_id.handle.value());
            }
            Ok(copy)
        }).collect::<Result<Vec<_>, String>>();
        let copies = match copies {
            Ok(copies) => copies,
            Err(error) => {
                self.command_line.push_error(&format!("GRIP: {error}"));
                self.cancel_active_grip_edit();
                return Task::none();
            }
        };

        // Resolve the preview through its existing cancellation owner before
        // history captures the accepted source. Copies get fresh entity handles,
        // so their usable path IDs live in a distinct entity namespace.
        let owns_group = std::mem::take(&mut self.tabs[i].grip_owns_history_group);
        self.cancel_active_grip_edit();
        self.tabs[i].grip_owns_history_group = owns_group;
        self.begin_grip_copy_history_group(i);
        self.push_undo_snapshot(i, "GRIP");
        for copy in copies {
            self.tabs[i].scene.add_entity_clone(copy);
        }
        self.tabs[i].dirty = true;
        self.finish_pending_history(i);

        // Reuse Add Vertex placement for the next copy rather than treating the
        // new vertex ordinal as an existing vertex on the restored source.
        self.grip_popup = Some(crate::app::GripPopup {
            handle: source_handle,
            grip_id: source_grip,
            anchor: iced::Point::ORIGIN,
            items: vec![crate::scene::model::object::GripMenuItem {
                label: "Add Vertex",
                action: crate::scene::model::object::GripMenuAction::AddVertex,
            }],
            selected: 0,
            pinned: false,
        });
        let task = self.on_grip_menu_pick(0);
        self.tabs[i].grip_copy = self.tabs[i].active_grip.is_some();
        task
    }

    /// Grip-menu Copy: leave the originals where they were and add the
    /// edited shapes as new entities, then re-arm the same grip at its
    /// origin so the next placement makes another copy (grip Copy, as in commercial solutions).
    fn commit_active_grip_edit_as_copy(&mut self, grip: GripEdit) -> Task<Message> {
        let i = self.active_tab;
        let handles = std::mem::take(&mut self.grip_preview_handles);
        let originals = std::mem::take(&mut self.grip_originals);
        let history_originals = std::mem::take(&mut self.grip_history_originals);
        // The source's restore below refreshes its hatches on committed geometry.
        let _ = std::mem::take(&mut self.grip_hatch_originals);
        self.grip_dirty_before = None;
        self.grip_add_provisional = None;
        self.grip_reference_wires.clear();
        self.grip_text_verts = Vec::new();
        self.grip_text_slide = false;
        for &handle in &handles {
            self.tabs[i].scene.preview_hidden.remove(&handle);
        }
        self.tabs[i].scene.clear_preview_wire();
        if !originals.is_empty() {
            // The drag wrote the source's displayed annotation leaves; put their
            // pre-drag state back before the snapshot, so the source keeps its
            // placements and the copy takes its own from the moved entity. (M3-017)
            for (_, objects) in history_originals {
                for (object_handle, object) in objects {
                    self.tabs[i].scene.document.objects.insert(object_handle, object);
                }
            }
            self.begin_grip_copy_history_group(i);
            self.push_undo_snapshot(i, "GRIP");
            let mut restored = Vec::with_capacity(originals.len());
            for (handle, original) in &originals {
                let Some(moved) = self.tabs[i].scene.document.get_entity(*handle).cloned() else {
                    continue;
                };
                // The copy gets its own annotation contexts, one per scale the
                // source is placed at (as COPY does). Read the source's scales
                // before it is restored. (M3-010)
                let source_scales = crate::scene::annotative::annotation_scale_handles_for_entity(
                    &self.tabs[i].scene.document,
                    *handle,
                );
                if self.tabs[i].scene.update_entity(original.clone()) {
                    restored.push((*handle, crate::scene::ChangeKind::Modified));
                }
                self.tabs[i].scene.add_entity_clone_with_contexts(moved, &source_scales);
            }
            self.tabs[i].scene.bump_entities_after_parametric_solve(&restored);
            self.finish_pending_history(i);
            self.tabs[i].dirty = true;
        }
        self.tabs[i].snap_result = None;
        // Re-arm: the grip sits at its origin again over the restored shape.
        let mut again = grip;
        let delta = again.last_world - again.origin_world;
        again.last_world = again.origin_world;
        for target in &mut again.targets {
            target.last_world -= delta;
        }
        self.tabs[i].active_grip = Some(again);
        self.refresh_properties();
        Task::none()
    }

}

#[cfg(test)]
mod scroll_intent_tests {
    use super::{pinch_zoom_steps, scroll_intent, ScrollIntent};
    use crate::scene::view::camera::Camera;
    use iced::mouse::ScrollDelta;

    /// With the touchpad option, a scroll pans (wheel lines as pixels) and
    /// Ctrl+scroll — a pinch — still zooms.
    #[test]
    fn touchpad_pan_scrolls_pan_and_ctrl_zooms() {
        assert_eq!(
            scroll_intent(ScrollDelta::Lines { x: 0.5, y: -0.25 }, true, false),
            ScrollIntent::Pan { dx: 20.0, dy: -10.0 }
        );
        assert_eq!(
            scroll_intent(ScrollDelta::Lines { x: 0.0, y: 1.0 }, true, true),
            ScrollIntent::Zoom { notches: 1.0 }
        );
    }

    #[test]
    fn wheel_notches_zoom() {
        assert_eq!(
            scroll_intent(ScrollDelta::Lines { x: 0.0, y: 1.0 }, false, false),
            ScrollIntent::Zoom { notches: 1.0 }
        );
    }

    /// Both axes of the gesture have to reach the pan, and the drawing has to
    /// follow the fingers rather than run away from them.
    #[cfg(target_os = "macos")]
    #[test]
    fn two_finger_scroll_pans() {
        assert_eq!(
            scroll_intent(ScrollDelta::Pixels { x: 4.0, y: 6.0 }, false, false),
            ScrollIntent::Pan { dx: 4.0, dy: 6.0 }
        );
    }

    /// A pinch is a scale factor, so the view has to end up exactly that much
    /// closer: fingers 5% apart divide the camera distance by 1.05.
    ///
    /// Asked of the camera, not of the formula the step was derived from. The
    /// version that recomputed `1 - step / 10` here kept passing when the
    /// camera moved to an exponential zoom and the pinch quietly stopped
    /// being 1:1.
    #[test]
    fn pinch_is_one_to_one() {
        for magnification in [0.01_f32, 0.05, 0.2, 0.5, 1.0] {
            let mut camera = Camera::default();
            let before = camera.distance;
            camera.zoom(pinch_zoom_steps(magnification));
            let want = before / (1.0 + magnification);
            assert!(
                (camera.distance - want).abs() < 1e-4 * want,
                "m = {magnification}: {} wanted {want}",
                camera.distance
            );
        }
        assert!(pinch_zoom_steps(-0.05) < 0.0, "pinching in zooms out");
        // No pinch, no step: a zero delta must not divide the view away.
        assert_eq!(pinch_zoom_steps(0.0), 0.0);
        let mut camera = Camera::default();
        let before = camera.distance;
        camera.zoom(pinch_zoom_steps(0.0));
        assert_eq!(camera.distance, before);
    }

    /// A gesture the platform should never send must not be able to throw the
    /// camera out of the world.
    #[test]
    fn a_degenerate_pinch_stays_finite() {
        for magnification in [-1.0_f32, -2.0, f32::NAN, f32::INFINITY] {
            let mut camera = Camera::default();
            camera.zoom(pinch_zoom_steps(magnification));
            assert!(
                camera.distance.is_finite() && camera.distance > 0.0,
                "m = {magnification} left distance at {}",
                camera.distance
            );
        }
    }
}

#[cfg(test)]
mod zoom_dynamic_cursor_tests {
    use crate::app::test_outcome::{succeeds};
    use super::*;
    use crate::app::OpenCADStudio;
    use crate::ui::overlay::NavCursor;

    fn zoom_armed_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.tabs[0].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        succeeds(&mut app, |a| a.dispatch_command("ZOOM DYNAMIC"));
        app
    }

    fn drag_to(app: &mut OpenCADStudio, y: f32) {
        let _ = app.update(Message::ViewportMove(Point::new(400.0, y)));
    }

    fn zoom_dir_out(app: &OpenCADStudio) -> bool {
        app.tabs[0].scene.selection.borrow().input.zoom_dir_out
    }

    /// The magnifier has to carry the sign of the zoom actually under way:
    /// dragging up zooms in, dragging back down zooms out.
    #[test]
    fn the_magnifier_follows_the_drag_direction() {
        let mut app = zoom_armed_app();
        assert!(app.tabs[0].zoom_dynamic_mode);
        drag_to(&mut app, 300.0);
        let _ = app.update(Message::ViewportLeftPress);
        // A fresh drag starts neutral — "+" until told otherwise.
        assert!(!zoom_dir_out(&app));

        drag_to(&mut app, 200.0);
        assert!(!zoom_dir_out(&app), "dragging up zooms in");

        drag_to(&mut app, 400.0);
        assert!(zoom_dir_out(&app), "dragging down zooms out");

        drag_to(&mut app, 250.0);
        assert!(!zoom_dir_out(&app), "dragging up again zooms in");

        // Releasing disarms the direction, so the next hover shows "+".
        let _ = app.update(Message::ViewportLeftRelease);
        assert!(!zoom_dir_out(&app));
    }

    /// Sub-pixel wobble while a hand holds still must not strobe the glyph.
    #[test]
    fn jitter_below_the_dead_zone_does_not_flip_the_glyph() {
        let mut app = zoom_armed_app();
        drag_to(&mut app, 300.0);
        let _ = app.update(Message::ViewportLeftPress);
        drag_to(&mut app, 400.0);
        assert!(zoom_dir_out(&app));

        // Back up by less than ZOOM_DIR_FLIP_PX: still zooming out.
        drag_to(&mut app, 399.0);
        assert!(zoom_dir_out(&app), "1 px of wobble must not flip the sign");
    }

    /// Each navigation tool owns its own cursor. They used to share the pan
    /// hand, which read as "drag the sheet" during a zoom and an orbit.
    #[test]
    fn each_navigation_tool_reports_its_own_mode() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        for (command, want) in [
            ("PAN", NavCursor::Pan),
            ("ORBIT", NavCursor::Orbit),
            ("ZOOM DYNAMIC", NavCursor::Zoom),
        ] {
            succeeds(&mut app, |a| a.dispatch_command(command));
            assert_eq!(
                crate::app::view::nav_cursor(&app.tabs[0]),
                want,
                "{command} must have its own cursor"
            );
            let _ = app.update(Message::CommandEscape);
            assert_eq!(
                crate::app::view::nav_cursor(&app.tabs[0]),
                NavCursor::None,
                "Esc must disarm {command}"
            );
        }
    }
}

#[cfg(test)]
mod snap_elevation_tests {
    use super::snap_keeps_elevation;
    use crate::snap::SnapType;

    #[test]
    fn only_object_snaps_keep_elevation() {
        assert!(!snap_keeps_elevation(None), "a miss stays on the plane");
        assert!(!snap_keeps_elevation(Some(SnapType::Grid)), "grid stays planar");
        for t in [
            SnapType::Endpoint,
            SnapType::Midpoint,
            SnapType::Center,
            SnapType::Node,
            SnapType::Quadrant,
            SnapType::Intersection,
            SnapType::Insertion,
            SnapType::Perpendicular,
            SnapType::Tangent,
            SnapType::Nearest,
            SnapType::ApparentIntersection,
            SnapType::Extension,
            SnapType::Parallel,
            SnapType::ObjectPick,
        ] {
            assert!(snap_keeps_elevation(Some(t)), "{t:?} must keep its Z");
        }
    }
}

#[cfg(test)]
mod selection_preview_tests {
    use crate::app::test_outcome::{succeeds, reply_ok};
    use super::*;
    use crate::app::{HoverDwell, OpenCADStudio, HOVER_DWELL_MS};

    #[test]
    fn lower_endpoint_drag_previews_connected_tangent_profile_and_keeps_top_fixed() {
        use crate::scene::parametric_constraints::{ConstraintKind, ParametricRef, ParametricScope};
        use codec::{entities::{Arc, Line}, types::Vector3, EntityType};

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.snapper.snap_enabled = false;
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.constraint_solve_mode = true;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        let scene = &mut app.tabs[i].scene;
        let [outer, inner, upper, lower] = [
            ([0.0, 0.0], [0.0, 5.0]),
            ([-1.0, -1.0], [-1.0, 5.0]),
            ([4.0, 0.0], [0.0, 0.0]),
            ([4.0, -1.0], [-1.0, -1.0]),
        ].map(|(a, b)| scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(a[0], a[1], 0.0), Vector3::new(b[0], b[1], 0.0),
        ))));
        let top = scene.add_entity(EntityType::Arc(Arc::from_coords(
            -0.5, 5.0, 0.0, 0.5, 0.0, std::f64::consts::PI,
        )));
        let right = scene.add_entity(EntityType::Arc(Arc::from_coords(
            4.0, -0.5, 0.0, 0.5, -std::f64::consts::FRAC_PI_2,
            std::f64::consts::FRAC_PI_2,
        )));
        let set = scene.parametric_constraint_set_mut(ParametricScope::ModelSpace);
        for (a, ai, b, bi) in [
            (outer, 1, top, 0), (top, 1, inner, 1),
            (outer, 0, upper, 1), (upper, 0, right, 1),
            (inner, 0, lower, 1), (right, 0, lower, 0),
        ] {
            set.add(ConstraintKind::Coincident,
                vec![ParametricRef::point(a, ai), ParametricRef::point(b, bi)], None);
        }
        for (kind, a, b) in [
            (ConstraintKind::Parallel, outer, inner),
            (ConstraintKind::Parallel, upper, lower),
            (ConstraintKind::Tangent, outer, top),
            (ConstraintKind::Tangent, inner, top),
            (ConstraintKind::Tangent, upper, right),
            (ConstraintKind::Tangent, lower, right),
            (ConstraintKind::Equal, top, right),
        ] {
            set.add(kind, vec![ParametricRef::whole(a), ParametricRef::whole(b)], None);
        }
        set.add(ConstraintKind::Horizontal, vec![ParametricRef::whole(lower)], None);
        let handles = if let Ok(path) = std::env::var("OCS_GRIP_TEST_DRAWING") {
            let result = app.automation_op(&serde_json::json!({"op":"open","path":path}).to_string());
            assert_eq!(result["ok"], true, "{result}");
            app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
            [0x57F, 0x57D, 0x57C, 0x57A, 0x57E, 0x57B].map(Handle::new)
        } else {
            [outer, inner, upper, lower, top, right]
        };
        let inner = handles[1];
        let geometry = |app: &OpenCADStudio| handles.map(|handle|
            app.tabs[i].scene.document.get_entity(handle).unwrap().clone());
        let before = geometry(&app);
        let EntityType::Line(original_line) = &before[1] else { panic!("line") };
        let lower_endpoint = original_line.start;
        let upper_endpoint = original_line.end;
        let EntityType::Arc(original_arc) = &before[4] else { panic!("arc") };
        let radius = original_arc.radius;
        app.tabs[i].scene.selected.insert(inner);
        app.refresh_selected_grips();
        app.tabs[i].active_grip = Some(GripEdit::single(
            inner, 0, false, glam::DVec3::new(lower_endpoint.x, lower_endpoint.y, 0.0),
        ));
        let check_profile = |app: &OpenCADStudio| {
            let entities = geometry(app);
            let EntityType::Line(line) = &entities[1] else { panic!("line") };
            assert_eq!(line.end, upper_endpoint, "top endpoint drifted");
            let EntityType::Arc(arc) = &entities[4] else { panic!("arc") };
            assert!((arc.end_point() - line.end).length() < 1e-7, "top arc detached");
            for index in [4, 5] {
                let EntityType::Arc(arc) = &entities[index] else { panic!("arc") };
                assert!((arc.radius - radius).abs() < 1e-7, "parallel gap changed");
            }
            for (line_index, arc_index, marker) in [(0, 4, 0), (1, 4, 1), (2, 5, 1), (3, 5, 0)] {
                let EntityType::Line(line) = &entities[line_index] else { panic!("line") };
                let EntityType::Arc(arc) = &entities[arc_index] else { panic!("arc") };
                let contact = if marker == 0 { arc.start_point() } else { arc.end_point() };
                let endpoint = if line_index < 2 { line.end } else { line.start };
                assert!((contact - endpoint).length() < 1e-7, "tangent contact detached");
                let direction = line.end - line.start;
                assert!(direction.dot(&(contact - arc.center)).abs() < 1e-7,
                    "tangency lost: line={line:?}, arc={arc:?}, error={}", direction.dot(&(contact - arc.center)));
            }
        };
        for offset in [[-0.4, -0.5], [-1.0, -1.0], [-1.0, -1.0], [0.3, 0.4]] {
            let target = [lower_endpoint.x + offset[0], lower_endpoint.y + offset[1]];
            let cursor = app.tabs[i].scene.camera.borrow().project(
                glam::DVec3::new(target[0], target[1], 0.0),
                iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
            ).unwrap();
            let _ = app.on_viewport_move(Point::new(cursor.x, cursor.y));
            check_profile(&app);
            let EntityType::Line(line) = app.tabs[i].scene.document.get_entity(inner).unwrap()
                else { panic!("line") };
            assert!((line.start - Vector3::new(target[0], target[1], 0.0)).length() < 1e-5);
            for handle in handles {
                assert!(app.tabs[i].scene.preview_wires.iter().any(|wire|
                    wire.name == handle.value().to_string() && wire.color[3] > 0.9),
                    "connected entity {handle:?} missing from preview");
            }
        }
        let preview = geometry(&app);
        let _ = app.on_viewport_left_release();
        check_profile(&app);
        assert_eq!(geometry(&app), preview, "release changed the preview solution");
        app.undo_steps(1);
        assert_eq!(geometry(&app), before);
        app.redo_steps(1);
        assert_eq!(geometry(&app), preview);
    }

    #[test]
    fn grip_moves_keep_perpendicular_constraints_live_and_undoable() {
        use crate::scene::parametric_constraints::{ConstraintKind, ParametricRef};
        use codec::{entities::Line, types::Vector3, EntityType};

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.snapper.snap_enabled = false;
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        let a = app.tabs[i]
            .scene
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::new(-10.0, 0.0, 0.0),
                Vector3::new(10.0, 0.0, 0.0),
            )));
        let b = app.tabs[i]
            .scene
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::new(15.0, -10.0, 0.0),
                Vector3::new(15.0, 10.0, 0.0),
            )));
        let _ = app.apply_cmd_result(crate::command::CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Perpendicular,
            refs: vec![ParametricRef::whole(a), ParametricRef::whole(b)],
            driving_param: None,
            label: "Perpendicular constraint",
        });
        let geometry = |app: &OpenCADStudio| {
            [a, b].map(
                |handle| match app.tabs[i].scene.document.get_entity(handle).unwrap() {
                    EntityType::Line(line) => [line.start, line.end],
                    _ => panic!("expected line"),
                },
            )
        };
        let before = geometry(&app);
        app.tabs[i].active_grip = Some(GripEdit::single(
            a,
            1,
            false,
            glam::DVec3::new(10.0, 0.0, 0.0),
        ));
        for cursor in [Point::new(520.0, 220.0), Point::new(490.0, 180.0)] {
            let _ = app.on_viewport_move(cursor);
            let current = geometry(&app);
            for point in current.iter().flatten() {
                assert_eq!(point.z, 0.0, "grip left the drawing plane: {point:?}");
            }
            let direction = |ends: [Vector3; 2]| {
                glam::DVec3::new(
                    ends[1].x - ends[0].x,
                    ends[1].y - ends[0].y,
                    ends[1].z - ends[0].z,
                )
                .normalize()
            };
            assert!(direction(current[0]).dot(direction(current[1])).abs() < 1e-8);
            assert_ne!(
                current[1], before[1],
                "the constrained neighbor must follow the edited line"
            );
            assert_eq!(
                current[0][0], before[0][0],
                "the endpoint opposite the dragged grip must stay fixed"
            );
        }
        let _ = app.on_viewport_left_release();
        assert!(app.tabs[i].active_grip.is_none());
        let after = geometry(&app);
        app.undo_steps(1);
        assert_eq!(geometry(&app), before);
        app.redo_steps(1);
        assert_eq!(geometry(&app), after);
    }

    #[test]
    fn review_r2_add_vertex_copy_keeps_pre_gesture_source_through_escape_undo_redo() {
        use crate::app::{GripPopup, Message};
        use crate::scene::model::object::{GripMenuAction, GripMenuItem};
        use crate::scene::parametric_constraints::{ConstraintKind, ParametricRef, ParametricScope};
        use codec::entities::{LwPolyline, PathSubentityKind};
        use codec::types::Vector2;

        for user_escape in [false, true] {
            let mut app = OpenCADStudio::new_for_test();
            reply_ok(&app.automation_op(r#"{"op":"new"}"#));
            let i = app.active_tab;
            app.snapper.snap_enabled = false;
            app.snapper.grid_snap_on = false;
            app.snapper.otrack_enabled = false;
            app.ortho_mode = false;
            app.polar_mode = false;
            app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
            let mut entity = codec::EntityType::LwPolyline(LwPolyline::from_points(vec![
                Vector2::new(0.0, 0.0), Vector2::new(2.0, 0.0),
                Vector2::new(6.0, 0.0), Vector2::new(8.0, 2.0),
            ]));
            assert!(codec::entities::ensure_path_identity(&mut entity).is_some());
            let handle = app.tabs[i].scene.add_entity(entity);
            let original = app.tabs[i].scene.document.get_entity(handle).unwrap().clone();
            let last_vertex = codec::entities::path_reference(&original, PathSubentityKind::Vertex, 3).unwrap();
            let set = app.tabs[i].scene.parametric_constraint_set_mut(ParametricScope::ModelSpace);
            set.add(ConstraintKind::Horizontal, vec![ParametricRef::segment(handle, 1)], None);
            set.constraints.last_mut().unwrap().enabled = false;
            app.tabs[i].scene.replace_selection_exact(&[handle]);
            app.refresh_selected_grips();
            app.grip_popup = Some(GripPopup {
                handle, grip_id: 1, anchor: iced::Point::ORIGIN,
                items: vec![GripMenuItem { label: "Add Vertex", action: GripMenuAction::AddVertex }],
                selected: 0, pinned: false,
            });
            let _ = app.on_grip_menu_pick(0);
            let cursor = app.tabs[i].scene.camera.borrow().project(
                glam::DVec3::new(4.0, 3.0, 0.0),
                iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
            ).unwrap();
            let _ = app.on_viewport_move(iced::Point::new(cursor.x, cursor.y));
            app.tabs[i].grip_copy = true;
            let _ = app.commit_active_grip_edit();
            assert!(app.tabs[i].active_grip.is_some(), "Copy remains armed");
            assert!(app.tabs[i].grip_copy, "the re-armed placement remains in Copy mode");
            let placements = if user_escape { 2 } else { 1 };
            if user_escape {
                let cursor = app.tabs[i].scene.camera.borrow().project(
                    glam::DVec3::new(4.0, 5.0, 0.0),
                    iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
                ).unwrap();
                let _ = app.on_viewport_move(iced::Point::new(cursor.x, cursor.y));
                let _ = app.commit_active_grip_edit();
                assert!(app.tabs[i].active_grip.is_some() && app.tabs[i].grip_copy,
                    "a second copy also re-arms placement");
                let _ = app.update(Message::CommandEscape);
                assert!(app.tabs[i].active_grip.is_none(), "user Escape exits Copy");
                assert_eq!(app.tabs[i].scene.document.get_entity(handle), Some(&original));
            }
            // The grip copy session is one undo, however many copies it placed.
            app.undo_steps(1);
            assert_eq!(app.tabs[i].scene.document.get_entity(handle), Some(&original),
                "Copy Undo must restore the pre-gesture source; user_escape={user_escape}");
            assert_eq!(app.tabs[i].scene.document.entities().filter(|e| matches!(e, codec::EntityType::LwPolyline(_))).count(), 1);
            app.redo_steps(1);
            let source = app.tabs[i].scene.document.get_entity(handle).unwrap();
            assert_eq!(source, &original);
            assert_eq!(codec::entities::resolve_path_reference(source, last_vertex), Some(3));
            let copy = app.tabs[i].scene.document.entities().find(|e| {
                matches!(e, codec::EntityType::LwPolyline(_)) && e.common().handle != handle
            }).expect("Redo restores the accepted copy");
            assert!(matches!(copy, codec::EntityType::LwPolyline(path) if path.vertices.len() == 5));
            assert!(codec::entities::read_path_identity(copy).is_some(), "copy identity is usable");
            assert_eq!(app.tabs[i].scene.document.entities().filter(|e| matches!(e, codec::EntityType::LwPolyline(_))).count(), placements + 1);
            let reference = app.tabs[i].scene.parametric_constraint_set(ParametricScope::ModelSpace).unwrap().constraints[0].refs[0];
            assert_eq!(reference.segment_index(), Some(1), "source dependent is unchanged");
            for extension in ["dxf", "dwg"] {
                let snapshot = app.tabs[i].scene.document_for_save();
                let bytes = crate::io::save_to_bytes(&snapshot, extension, snapshot.version).unwrap();
                let reopened = crate::io::load_bytes(&format!("grip-copy.{extension}"), bytes).unwrap();
                let saved_source = reopened.get_entity(handle).unwrap();
                assert_eq!(codec::entities::resolve_path_reference(saved_source, last_vertex), Some(3),
                    "source identity after {extension} reopen");
                for saved_copy in reopened.entities().filter(|entity| {
                    matches!(entity, codec::EntityType::LwPolyline(_)) && entity.common().handle != handle
                }) {
                    assert!(matches!(saved_copy, codec::EntityType::LwPolyline(path) if path.vertices.len() == 5));
                    assert!(codec::entities::read_path_identity(saved_copy).is_some(),
                        "copy identity after {extension} reopen");
                }
            }
        }
    }

    #[test]
    fn add_vertex_grip_commit_remaps_durable_vertex_refs_and_undoes_as_one_edit() {
        use crate::app::{GripPopup, OpenCADStudio};
        use crate::scene::model::object::{GripMenuAction, GripMenuItem};
        use crate::scene::parametric_constraints::{
            ConstraintKind, ParametricRef, ParametricScope,
        };
        use codec::{entities::{Line, LwPolyline}, types::{Vector2, Vector3}, EntityType};

        fn without_path_identity(mut entity: EntityType) -> EntityType {
            entity
                .common_mut()
                .extended_data
                .remove_record(codec::entities::PATH_ID_XDATA_APPLICATION);
            entity
        }

        fn add_vertex_via_grip(app: &mut OpenCADStudio, handle: codec::Handle, target: glam::DVec3) {
            let i = app.active_tab;
            app.tabs[i].scene.selected.insert(handle);
            app.refresh_selected_grips();
            app.grip_popup = Some(GripPopup {
                handle,
                grip_id: 1,
                anchor: iced::Point::new(0.0, 0.0),
                items: vec![GripMenuItem {
                    label: "Add Vertex",
                    action: GripMenuAction::AddVertex,
                }],
                selected: 0,
                pinned: false,
            });
            let _ = app.on_grip_menu_pick(0);
            assert!(app.tabs[i].active_grip.is_some(), "Add Vertex starts placement");
            let cursor = app.tabs[i]
                .scene
                .camera
                .borrow()
                .project(
                    target,
                    iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
                )
                .expect("the placement point projects into the viewport");
            let _ = app.on_viewport_move(iced::Point::new(cursor.x, cursor.y));
            let _ = app.on_viewport_left_release();
        }

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.snapper.snap_enabled = false;
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);

        let handle = app.tabs[i].scene.add_entity(EntityType::LwPolyline(
            LwPolyline::from_points(vec![
                Vector2::new(0.0, 0.0),
                Vector2::new(2.0, 0.0),
                Vector2::new(6.0, 0.0),
                Vector2::new(8.0, 2.0),
            ]),
        ));
        let anchor = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(8.0, 2.0, 0.0),
            Vector3::new(10.0, 2.0, 0.0),
        )));
        let mut identified = app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .expect("the path was added")
            .clone();
        assert!(codec::entities::ensure_path_identity(&mut identified).is_some());
        assert!(app.tabs[i].scene.update_entity(identified));
        let original = app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .expect("the identified path remains present")
            .clone();
        let old_vertex = codec::entities::path_reference(
            &original,
            codec::entities::PathSubentityKind::Vertex,
            3,
        )
        .expect("the last source vertex has a durable reference");

        let scope = ParametricScope::ModelSpace;
        let constraint_id = app
            .tabs[i]
            .scene
            .parametric_constraint_set_mut(scope)
            .add(
                ConstraintKind::Coincident,
                vec![ParametricRef::point(handle, 3), ParametricRef::point(anchor, 0)],
                None,
            );
        add_vertex_via_grip(&mut app, handle, glam::DVec3::new(4.0, 3.0, 0.0));

        let updated = app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .expect("the committed path remains present");
        assert_eq!(
            codec::entities::resolve_path_reference(updated, old_vertex),
            Some(4),
            "the old last-vertex reference follows its source vertex after insertion"
        );
        let constraint = app.tabs[i]
            .scene
            .parametric_constraint_set(scope)
            .unwrap()
            .constraints
            .iter()
            .find(|constraint| constraint.id == constraint_id)
            .expect("the existing constraint remains present");
        assert_eq!(constraint.refs[0].marker, Some(4));
        assert!(constraint.enabled);
        let EntityType::LwPolyline(updated_path) = updated else {
            panic!("the committed entity is still an LWPOLYLINE");
        };
        let EntityType::LwPolyline(original_path) = &original else {
            panic!("the before-image is an LWPOLYLINE");
        };
        for (old_index, new_index) in [(0, 0), (1, 1), (2, 3), (3, 4)] {
            let before = original_path.vertices[old_index];
            let after = updated_path.vertices[new_index];
            assert_eq!(
                after.vertex_id, before.vertex_id,
                "old vertex {old_index} must retain its identity"
            );
            assert!(
                (after.location.x - before.location.x).abs() < 1.0e-9
                    && (after.location.y - before.location.y).abs() < 1.0e-9,
                "old vertex {old_index} moved during provisional Add Vertex: {after:?} vs {before:?}"
            );
        }
        assert!(
            (updated_path.vertices[2].location.x - 4.0).abs() < 1.0e-5
                && (updated_path.vertices[2].location.y - 3.0).abs() < 1.0e-5,
            "the inserted vertex should follow the placement point: {:?}",
            updated_path.vertices[2].location
        );
        let first_inserted_vertex = codec::entities::path_reference(
            updated,
            codec::entities::PathSubentityKind::Vertex,
            2,
        )
        .expect("the inserted vertex has a durable identity");
        let first_committed_next_id = codec::entities::read_path_identity(updated)
            .expect("the committed path identity is readable")
            .next_id;

        app.undo_steps(1);
        let undone = app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .expect("undo restores the original path");
        assert_eq!(
            without_path_identity(undone.clone()),
            without_path_identity(original.clone()),
            "undo restores all source geometry, vertex IDs, and entity properties"
        );
        assert_eq!(codec::entities::resolve_path_reference(undone, old_vertex), Some(3));
        let undone_identity = codec::entities::read_path_identity(undone)
            .expect("undo keeps the path identity readable");
        assert!(
            undone_identity.next_id >= first_committed_next_id,
            "undo must not recycle the inserted vertex ID"
        );
        assert_eq!(
            codec::entities::resolve_path_reference(undone, first_inserted_vertex),
            None,
            "the undone vertex's durable ID stays retired"
        );
        let constraint = app.tabs[i]
            .scene
            .parametric_constraint_set(scope)
            .unwrap()
            .constraints
            .iter()
            .find(|constraint| constraint.id == constraint_id)
            .expect("undo restores the original constraint");
        assert_eq!(constraint.refs[0].marker, Some(3));

        app.redo_steps(1);
        let redone = app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .expect("redo restores the inserted path");
        assert_eq!(codec::entities::resolve_path_reference(redone, old_vertex), Some(4));
        let constraint = app.tabs[i]
            .scene
            .parametric_constraint_set(scope)
            .unwrap()
            .constraints
            .iter()
            .find(|constraint| constraint.id == constraint_id)
            .expect("redo restores the remapped constraint");
        assert_eq!(constraint.refs[0].marker, Some(4));

        app.undo_steps(1);
        add_vertex_via_grip(&mut app, handle, glam::DVec3::new(4.0, -3.0, 0.0));
        let reinserted = app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .expect("the new insertion keeps the path");
        let second_inserted_vertex = codec::entities::path_reference(
            reinserted,
            codec::entities::PathSubentityKind::Vertex,
            2,
        )
        .expect("the replacement vertex has a durable identity");
        let second_identity = codec::entities::read_path_identity(reinserted)
            .expect("the replacement path identity is readable");
        assert_ne!(second_inserted_vertex.id, first_inserted_vertex.id);
        assert!(second_identity.next_id > first_committed_next_id);
        assert_eq!(
            codec::entities::resolve_path_reference(reinserted, old_vertex),
            Some(4),
            "the original last vertex still resolves after a new insertion"
        );
        assert_eq!(
            codec::entities::resolve_path_reference(reinserted, first_inserted_vertex),
            None,
            "a later insertion must not resurrect the retired reference"
        );
        let constraint = app.tabs[i]
            .scene
            .parametric_constraint_set(scope)
            .unwrap()
            .constraints
            .iter()
            .find(|constraint| constraint.id == constraint_id)
            .expect("the constraint remains present after reinsertion");
        assert_eq!(constraint.refs[0].marker, Some(4));
    }

    #[test]
    fn remove_vertex_grip_menu_remaps_survivors_and_invalidates_removed_refs() {
        use crate::app::{GripPopup, OpenCADStudio};
        use crate::scene::model::object::{GripMenuAction, GripMenuItem};
        use crate::scene::parametric_constraints::{
            ConstraintKind, ParametricRef, ParametricScope,
        };
        use codec::{entities::{Line, LwPolyline}, types::{Vector2, Vector3}, EntityType};

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(EntityType::LwPolyline(
            LwPolyline::from_points(vec![
                Vector2::new(0.0, 0.0),
                Vector2::new(2.0, 0.0),
                Vector2::new(6.0, 0.0),
                Vector2::new(8.0, 2.0),
            ]),
        ));
        let anchor = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(12.0, 0.0, 0.0),
            Vector3::new(14.0, 0.0, 0.0),
        )));
        let mut identified = app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .expect("the path was added")
            .clone();
        assert!(codec::entities::ensure_path_identity(&mut identified).is_some());
        assert!(app.tabs[i].scene.update_entity(identified));
        let old_vertex = codec::entities::path_reference(
            app.tabs[i].scene.document.get_entity(handle).unwrap(),
            codec::entities::PathSubentityKind::Vertex,
            3,
        )
        .expect("the last source vertex has a durable reference");
        let scope = ParametricScope::ModelSpace;
        let set = app.tabs[i].scene.parametric_constraint_set_mut(scope);
        let surviving_constraint = set.add(
            ConstraintKind::Coincident,
            vec![ParametricRef::point(handle, 3), ParametricRef::point(anchor, 0)],
            None,
        );
        let removed_constraint = set.add(
            ConstraintKind::Coincident,
            vec![ParametricRef::point(handle, 1), ParametricRef::point(anchor, 0)],
            None,
        );
        app.tabs[i].scene.selected.insert(handle);
        app.refresh_selected_grips();
        app.grip_popup = Some(GripPopup {
            handle,
            grip_id: 1,
            anchor: iced::Point::new(0.0, 0.0),
            items: vec![GripMenuItem {
                label: "Remove Vertex",
                action: GripMenuAction::RemoveVertex,
            }],
            selected: 0,
            pinned: false,
        });

        let _ = app.on_grip_menu_pick(0);

        let edited = app.tabs[i].scene.document.get_entity(handle).unwrap();
        assert_eq!(codec::entities::resolve_path_reference(edited, old_vertex), Some(2));
        let set = app.tabs[i].scene.parametric_constraint_set(scope).unwrap();
        let surviving = set
            .constraints
            .iter()
            .find(|constraint| constraint.id == surviving_constraint)
            .unwrap();
        assert_eq!(surviving.refs[0].marker, Some(2));
        assert!(surviving.enabled);
        let removed = set
            .constraints
            .iter()
            .find(|constraint| constraint.id == removed_constraint)
            .unwrap();
        assert!(!removed.enabled);

        app.undo_steps(1);
        let undone = app.tabs[i].scene.document.get_entity(handle).unwrap();
        assert_eq!(codec::entities::resolve_path_reference(undone, old_vertex), Some(3));
        let set = app.tabs[i].scene.parametric_constraint_set(scope).unwrap();
        assert_eq!(
            set.constraints.iter().find(|c| c.id == surviving_constraint).unwrap().refs[0].marker,
            Some(3)
        );
        assert!(set.constraints.iter().find(|c| c.id == removed_constraint).unwrap().enabled);

        app.redo_steps(1);
        let redone = app.tabs[i].scene.document.get_entity(handle).unwrap();
        assert_eq!(codec::entities::resolve_path_reference(redone, old_vertex), Some(2));
        let set = app.tabs[i].scene.parametric_constraint_set(scope).unwrap();
        assert_eq!(
            set.constraints.iter().find(|c| c.id == surviving_constraint).unwrap().refs[0].marker,
            Some(2)
        );
        assert!(!set.constraints.iter().find(|c| c.id == removed_constraint).unwrap().enabled);
    }

    #[test]
    fn constrained_rectangle_grips_distinguish_perpendicular_corner_and_free_ends() {
        use crate::scene::parametric_constraints::{ConstraintKind, ParametricRef, ParametricScope};
        use codec::{entities::LwPolyline, types::Vector2, EntityType};

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.snapper.snap_enabled = false;
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.constraint_solve_mode = true;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        let mut rectangle = LwPolyline::from_points(vec![
            Vector2::new(0.0, 0.0),
            Vector2::new(4.0, 0.0),
            Vector2::new(4.0, 2.0),
            Vector2::new(0.0, 2.0),
        ]);
        rectangle.is_closed = true;
        let handle = app.tabs[i].scene.add_entity(EntityType::LwPolyline(rectangle));
        let set = app.tabs[i].scene.parametric_constraint_set_mut(ParametricScope::ModelSpace);
        set.add(ConstraintKind::Parallel, vec![ParametricRef::segment(handle, 0), ParametricRef::segment(handle, 2)], None);
        set.add(ConstraintKind::Parallel, vec![ParametricRef::segment(handle, 1), ParametricRef::segment(handle, 3)], None);
        set.add(ConstraintKind::Perpendicular, vec![ParametricRef::segment(handle, 3), ParametricRef::segment(handle, 2)], None);
        set.add(ConstraintKind::Horizontal, vec![ParametricRef::segment(handle, 2)], None);
        let handle = if let Ok(path) = std::env::var("OCS_GRIP_TEST_DRAWING") {
            let result = app.automation_op(&serde_json::json!({"op":"open","path":path}).to_string());
            assert_eq!(result["ok"], true, "{result}");
            app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
            Handle::new(0x556)
        } else {
            handle
        };
        let vertices = |app: &OpenCADStudio| {
            let EntityType::LwPolyline(polyline) =
                app.tabs[i].scene.document.get_entity(handle).unwrap()
            else {
                panic!("expected polyline")
            };
            polyline.vertices.iter().map(|vertex| vertex.location).collect::<Vec<_>>()
        };
        let before = vertices(&app);
        let height = before[3].y - before[0].y;
        let width = before[1].x - before[0].x;
        for grip_id in 0..8 {
        let vertex = if grip_id < 4 { before[grip_id] }
            else { (before[grip_id - 4] + before[(grip_id - 3) % 4]) * 0.5 };
        let origin = glam::DVec3::new(vertex.x, vertex.y, 0.0);
        app.tabs[i].active_grip = Some(GripEdit::single(handle, grip_id, grip_id >= 4, origin));
        for offset in [[-1.0, height], [-1.0, 3.0], [-2.0, 6.0], [-2.0, 6.0], [1.0, -4.0]] {
            let target = origin + glam::DVec3::new(offset[0], offset[1], 0.0);
            let cursor = app.tabs[i].scene.camera.borrow().project(target,
                iced::Rectangle::with_size(iced::Size::new(800.0, 600.0))).unwrap();
            let _ = app.on_viewport_move(Point::new(cursor.x, cursor.y));
            let after = vertices(&app);
            let (left, right, bottom, top) = match grip_id {
                0 => (target.x, target.x + width, target.y, before[3].y),
                1 => (before[0].x, target.x, target.y, before[3].y),
                2 => (before[0].x, target.x, target.y - height, target.y),
                3 => (target.x, target.x + width, target.y - height, target.y),
                4 => (before[0].x + offset[0], before[1].x + offset[0], target.y, before[3].y),
                5 => (before[0].x, target.x, before[0].y + offset[1], before[3].y + offset[1]),
                6 => (before[0].x + offset[0], before[1].x + offset[0], before[0].y, target.y),
                7 => (target.x, before[1].x, before[0].y + offset[1], before[3].y + offset[1]),
                _ => unreachable!(),
            };
            let expected = [Vector2::new(left, bottom), Vector2::new(right, bottom),
                Vector2::new(right, top), Vector2::new(left, top)];
            for (actual, expected) in after.iter().zip(expected) {
                assert!((*actual - expected).length_squared() < 1e-10,
                    "grip {grip_id}: rectangle collapsed or drifted: {after:?}, expected {expected:?}");
            }
        }
        let preview = vertices(&app);
        let _ = app.on_viewport_left_release();
        assert_eq!(vertices(&app), preview);
        app.undo_steps(1);
        assert_eq!(vertices(&app), before);
        app.redo_steps(1);
        assert_eq!(vertices(&app), preview);
        app.undo_steps(1);
        }
    }

    #[test]
    fn axis_constrained_line_grip_changes_length_and_translates_normal_to_axis() {
        use crate::scene::parametric_constraints::{ConstraintKind, ParametricRef, ParametricScope};
        use codec::{entities::Line, types::Vector3, EntityType};

        for vertical in [false, true] {
            let mut app = OpenCADStudio::new_for_test();
            app.automation_op(r#"{"op":"new"}"#);
            let i = app.active_tab;
            app.snapper.snap_enabled = false;
            app.snapper.grid_snap_on = false;
            app.snapper.otrack_enabled = false;
            app.ortho_mode = false;
            app.polar_mode = false;
            app.constraint_solve_mode = true;
            app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
            let end = if vertical { Vector3::new(0.0, 4.0, 0.0) } else { Vector3::new(4.0, 0.0, 0.0) };
            let handle = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(Vector3::ZERO, end)));
            app.tabs[i].scene.parametric_constraint_set_mut(ParametricScope::ModelSpace).add(
                if vertical { ConstraintKind::Vertical } else { ConstraintKind::Horizontal },
                vec![ParametricRef::whole(handle)], None);
            app.tabs[i].active_grip = Some(GripEdit::single(handle, 0, false, glam::DVec3::ZERO));
            for target in [glam::DVec3::new(-1.0, 3.0, 0.0), glam::DVec3::new(2.0, -2.0, 0.0)] {
                let cursor = app.tabs[i].scene.camera.borrow().project(target,
                    iced::Rectangle::with_size(iced::Size::new(800.0, 600.0))).unwrap();
                let _ = app.on_viewport_move(Point::new(cursor.x, cursor.y));
                let EntityType::Line(line) = app.tabs[i].scene.document.get_entity(handle).unwrap()
                    else { panic!("line") };
                let opposite = if vertical { Vector3::new(target.x, end.y, 0.0) }
                    else { Vector3::new(end.x, target.y, 0.0) };
                assert!((line.start - Vector3::new(target.x, target.y, 0.0)).length() < 1e-5);
                assert!((line.end - opposite).length() < 1e-5, "{line:?}");
            }
        }
    }

    #[test]
    fn a_point_step_takes_the_point_where_the_button_went_down() {
        use codec::EntityType;
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        let bounds = iced::Rectangle::with_size(iced::Size::new(800.0, 600.0));
        let cursor = |app: &OpenCADStudio, x: f64, y: f64| {
            let at = app.tabs[i].scene.camera.borrow().project(glam::DVec3::new(x, y, 0.0), bounds);
            let at = at.unwrap();
            iced::Point::new(at.x, at.y)
        };
        succeeds(&mut app, |a| a.run_command_line("LINE"));
        // Away from the origin, where the UCS icon takes presses.
        for (down, up) in [((40.0, 30.0), (45.0, 34.0)), ((80.0, 30.0), (86.0, 25.0))] {
            let _ = app.on_viewport_move(cursor(&app, down.0, down.1));
            let _ = app.on_viewport_left_press();
            // The hand moves before the button comes up.
            let _ = app.on_viewport_move(cursor(&app, up.0, up.1));
            let _ = app.on_viewport_left_release();
        }
        succeeds(&mut app, |a| a.feed_command(crate::command::StepInput::Enter));
        let lines: Vec<_> = app.tabs[i]
            .scene
            .document
            .entities()
            .filter_map(|entity| match entity {
                EntityType::Line(line) => Some(line.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 1, "one point per click, not one per press and release");
        let line = &lines[0];
        assert!((line.start.x - 40.0).abs() < 0.5 && (line.start.y - 30.0).abs() < 0.5, "{line:?}");
        assert!((line.end.x - 80.0).abs() < 0.5 && (line.end.y - 30.0).abs() < 0.5, "{line:?}");
    }

    #[test]
    fn xline_direction_grip_drag_changes_direction() {
        use codec::{types::Vector3, EntityType};
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        // Base away from the model origin so the UCS icon cannot swallow
        // the press (it sits at the origin in a fresh drawing).
        let handle = app.tabs[i].scene.add_entity(EntityType::XLine(
            codec::entities::XLine::new(
                Vector3::new(100.0, 50.0, 0.0),
                Vector3::new(0.0, 1.0, 0.0),
            ),
        ));
        app.tabs[i].scene.selected.insert(handle);
        app.refresh_selected_grips();
        assert_eq!(app.tabs[i].selected_grips.len(), 2);
        // Press on grip 1 (direction handle) and drag it to point along +X.
        let bounds = iced::Rectangle::with_size(iced::Size::new(800.0, 600.0));
        let g1world = app.tabs[i].selected_grips[1].world;
        let g1cursor = app.tabs[i].scene.camera.borrow().project(g1world, bounds).unwrap();
        app.tabs[i].scene.selection.borrow_mut().input.last_move_pos =
            Some(iced::Point::new(g1cursor.x, g1cursor.y));
        let _ = app.on_viewport_left_press();
        assert_eq!(
            app.tabs[i].active_grip.as_ref().map(|g| g.grip_id),
            Some(1),
            "press on the direction grip must engage grip 1"
        );
        let dir_target = glam::DVec3::new(200.0, 50.0, 0.0);
        let dir_cursor = app.tabs[i].scene.camera.borrow().project(dir_target, bounds).unwrap();
        let _ = app.on_viewport_move(iced::Point::new(dir_cursor.x, dir_cursor.y));
        let EntityType::XLine(moved) = app.tabs[i].scene.document.get_entity(handle).unwrap()
        else { panic!("expected xline") };
        assert!(
            (moved.direction.x - 1.0).abs() < 1e-6 && moved.direction.y.abs() < 1e-6,
            "direction grip drag must point the xline along +X, got {:?}",
            moved.direction
        );
    }

    #[test]
    fn constraint_glyph_tooltip_appears_after_hover_dwell() {
        use crate::scene::parametric_constraints::{ConstraintKind, ParametricRef, ParametricScope};
        use codec::{entities::Line, types::Vector3, EntityType};

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        let handle = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(-1.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
        )));
        app.constraint_bar_display = 3;
        let _ = app.apply_cmd_result(crate::command::CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Horizontal,
            refs: vec![ParametricRef::whole(handle)],
            driving_param: None,
            label: "Horizontal constraint",
        });
        let anchor = app.tabs[i].scene.constraint_glyph_placements_screen(
            ParametricScope::ModelSpace,
            (800.0, 600.0),
            true,
            3,
            4095,
        )[0].1;
        let point = (-30..=30).find_map(|y| {
            (-30..=30).find_map(|x| {
                let point = Point::new(anchor.x + x as f32, anchor.y + y as f32);
                app.constraint_glyph_under(i, point).is_some().then_some(point)
            })
        }).expect("projected constraint glyph should be hit-testable");

        let _ = app.on_viewport_move(point);
        assert_eq!(app.constraint_glyph_tooltip, None);
        app.hover_dwell.as_mut().unwrap().last_move_at =
            Instant::now()
                - std::time::Duration::from_millis(crate::app::HOVER_DWELL_MS as u64 + 1);
        let _ = app.on_hover_dwell_tick();

        assert_eq!(app.constraint_glyph_tooltip, Some(ConstraintKind::Horizontal));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn hyperlink_click_respects_existing_pointer_owners() {
        use codec::entities::Line;
        use codec::types::Vector3;
        use codec::xdata::{ExtendedDataRecord, XDataValue};
        use codec::EntityType;
        use glam::DVec3;

        for mode in ["link", "plain", "pan", "orbit", "zoom", "grip", "command"] {
            let mut app = OpenCADStudio::new_for_test();
            app.automation_op(r#"{"op":"new"}"#);
            let i = app.active_tab;
            app.show_ucs_icon = false;
            // Keep the browser-opening window task deferred during this test.
            app.main_window = Some(iced::window::Id::unique());
            let mut line =
                Line::from_points(Vector3::new(-10.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
            let mut record = ExtendedDataRecord::new("PE_URL");
            record.add_value(XDataValue::String("https://example.com/linked".into()));
            line.common.extended_data.add_record(record);
            let handle = app.tabs[i].scene.add_entity(EntityType::Line(line));
            app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
            succeeds(&mut app, |a| a.run_command_line("ZOOM EXTENTS"));
            app.tabs[i].scene.selection.borrow_mut().input.last_move_pos = Some(Point::new(400.0, 300.0));
            app.ctrl_down = mode != "plain";
            match mode {
                "pan" => app.tabs[i].pan_mode = true,
                "orbit" => app.tabs[i].orbit_mode = true,
                "zoom" => app.tabs[i].zoom_dynamic_mode = true,
                "grip" => {
                    app.tabs[i].active_grip = Some(GripEdit::single(handle, 0, false, DVec3::ZERO))
                }
                "command" => {
                    succeeds(&mut app, |a| a.run_command_line("LINE"));
                }
                _ => {}
            }
            let task = app.on_viewport_left_press();
            let opened = app
                .command_line
                .history
                .iter()
                .any(|entry| entry.text.contains("https://example.com/linked"));
            assert_eq!(opened, mode == "link", "{mode}");
            if mode == "link" {
                assert!(task.units() > 0);
                let selection = app.tabs[i].scene.selection.borrow();
                assert!(!selection.input.left_down && selection.gesture.box_anchor.is_none());
            } else if matches!(mode, "pan" | "orbit" | "zoom") {
                assert!(app.tabs[i].scene.selection.borrow().input.middle_down, "{mode}");
            }
        }
    }

    /// Drive one settled rollover pick over a line and report what the scene
    /// ended up highlighting.
    fn rollover_hits(preview: u8) -> bool {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.model_space.selection_preview = preview;
        succeeds(&mut app, |a| a.run_command_line("LINE 0,0 10,10"));
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        succeeds(&mut app, |a| a.run_command_line("ZOOM EXTENTS"));

        // A moving cursor has no rollover; a 50 ms still cursor does.
        assert_eq!(HOVER_DWELL_MS, 50);
        app.hover_dwell = Some(HoverDwell {
            last_move_at: Instant::now(),
            point: iced::Point::new(400.0, 300.0),
            tile_size: (800.0, 600.0),
            tab: i,
        });
        assert!(app.tabs[i].scene.hover_highlight.is_none());
        app.hover_dwell.as_mut().unwrap().last_move_at = Instant::now()
            - std::time::Duration::from_millis(50);
        let _ = app.update(crate::app::Message::HoverDwellTick);
        app.tabs[i].scene.hover_highlight.is_some()
    }

    /// Bit 1 of `SELECTIONPREVIEW` is the rollover that runs with no command
    /// active, and the Options card gives it a checkbox. The config comment
    /// used to describe the bits the wrong way round, so which bit does what
    /// is worth asserting rather than reading.
    #[test]
    fn the_idle_rollover_follows_bit_one() {
        assert!(
            rollover_hits(1),
            "bit 1 set: the line under the cursor must be highlighted",
        );
        assert!(rollover_hits(3), "both bits set: still highlighted",);
        assert!(!rollover_hits(0), "preview off: nothing may be highlighted",);
        assert!(
            !rollover_hits(2),
            "only the in-command bit: the idle rollover stays off",
        );
    }

    /// Snapping the first LINE point to a 3D vertex must keep its elevation:
    /// the marker, the preview point and (via the click path) the committed
    /// point all carry the snapped Z instead of dropping to the XY plane.
    #[test]
    fn line_snap_to_3d_endpoint_keeps_elevation() {
        use codec::{entities::Line, types::Vector3, EntityType};
        use crate::snap::SnapType;

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.snapper.snap_enabled = true;
        app.snapper.enabled.insert(SnapType::Endpoint);
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 25.0),
        )));
        succeeds(&mut app, |a| a.run_command_line("ZOOM EXTENTS"));
        succeeds(&mut app, |a| a.run_command_line("LINE"));
        assert!(app.tabs[i].active_cmd.is_some(), "LINE did not start");

        let cursor = app.tabs[i]
            .scene
            .camera
            .borrow()
            .project(
                glam::DVec3::new(10.0, 0.0, 25.0),
                iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
            )
            .unwrap();
        let _ = app.on_viewport_move(Point::new(cursor.x, cursor.y));

        let hit = app.tabs[i]
            .snap_result
            .expect("endpoint snap missed the 3D vertex");
        assert_eq!(hit.snap_type, SnapType::Endpoint);
        assert!(
            (hit.world.z - 25.0).abs() < 1e-6,
            "snap landed off-elevation: {:?}",
            hit.world
        );
        let preview = app.tabs[i].last_cursor_world;
        assert!(
            (preview.z - 25.0).abs() < 1e-6,
            "command point lost its elevation: {preview:?}"
        );
    }

    /// The user's repro: BOX, then LINE snapping its first point to a box
    /// corner. Solid B-rep corners snap as 3D Vertex points, gated by the
    /// separate 3D master toggle — the 2D Node mode must not catch them.
    #[test]
    fn line_snaps_to_box_corner() {
        use codec::{entities::Solid3D, EntityType};
        use crate::snap::SnapType;

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        // 2D osnap fully off: only the 3D system may fire.
        app.snapper.snap_enabled = false;
        app.snapper.snap3d_enabled = true;
        app.snapper.enabled3d.insert(SnapType::Vertex);
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);

        // In-app BOX equivalent: kernel box committed as a SAT solid.
        let base =
            crate::scene::model::solid_model::box_solid([0.0, 0.0, 2.5], 10.0, 10.0, 5.0)
                .expect("kernel box");
        let placed = crate::scene::model::solid_model::placed(
            &base,
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
        )
        .expect("place box");
        let sat = crate::scene::convert::acis_export::solid_to_sat(&placed).expect("sat");
        let mut entity = Solid3D::new();
        entity.set_sat_document(&sat);
        entity.wires = crate::scene::model::solid_model::edge_wires(&placed);
        let h = app.tabs[i].scene.add_entity(EntityType::Solid3D(entity));

        // A real corner straight from the solid's edge data: the topmost
        // one, since coincident corners resolve to the nearer eye.
        let target = {
            let set = app.tabs[i].scene.meshes.get(&h).expect("box mesh");
            let (edges, lows) = set.geometry_edges();
            assert!(edges.len() >= 2, "box mesh has no B-rep edges");
            let at = |index: usize| {
                let hi = edges[index];
                let lo = lows.get(index).copied().unwrap_or([0.0; 3]);
                glam::DVec3::new(
                    hi[0] as f64 + lo[0] as f64,
                    hi[1] as f64 + lo[1] as f64,
                    hi[2] as f64 + lo[2] as f64,
                )
            };
            (0..edges.len())
                .map(at)
                .max_by(|a, b| a.z.total_cmp(&b.z))
                .expect("box mesh has no endpoints")
        };

        succeeds(&mut app, |a| a.run_command_line("ZOOM EXTENTS"));
        succeeds(&mut app, |a| a.run_command_line("LINE"));
        assert!(app.tabs[i].active_cmd.is_some(), "LINE did not start");
        let cursor = app.tabs[i]
            .scene
            .camera
            .borrow()
            .project(
                target,
                iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
            )
            .unwrap();
        let _ = app.on_viewport_move(Point::new(cursor.x, cursor.y));

        let hit = app.tabs[i]
            .snap_result
            .expect("no snap point on the box corner");
        assert_eq!(
            hit.snap_type,
            SnapType::Vertex,
            "expected a box-corner vertex, got {:?} at {:?}",
            hit.snap_type,
            hit.world
        );
        assert!(
            (hit.world - target).length() < 1e-6,
            "snap missed the corner: {:?} vs {target:?}",
            hit.world
        );
        let preview = app.tabs[i].last_cursor_world;
        assert!(
            (preview - target).length() < 1e-6,
            "command point left the corner: {preview:?} vs {target:?}"
        );
    }

    /// With the 3D master off, solid corners are invisible even when the
    /// Vertex mode is configured — and the 2D system must not catch them.
    #[test]
    fn box_corner_ignores_3d_master_off() {
        use codec::{entities::Solid3D, EntityType};
        use crate::snap::SnapType;

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.snapper.snap_enabled = true;
        app.snapper.snap3d_enabled = false;
        app.snapper.enabled3d.insert(SnapType::Vertex);
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);

        let base =
            crate::scene::model::solid_model::box_solid([0.0, 0.0, 2.5], 10.0, 10.0, 5.0)
                .expect("kernel box");
        let placed = crate::scene::model::solid_model::placed(
            &base,
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
        )
        .expect("place box");
        let sat = crate::scene::convert::acis_export::solid_to_sat(&placed).expect("sat");
        let mut entity = Solid3D::new();
        entity.set_sat_document(&sat);
        entity.wires = crate::scene::model::solid_model::edge_wires(&placed);
        let h = app.tabs[i].scene.add_entity(EntityType::Solid3D(entity));

        let target = {
            let set = app.tabs[i].scene.meshes.get(&h).expect("box mesh");
            let (edges, lows) = set.geometry_edges();
            let hi = edges[0];
            let lo = lows.first().copied().unwrap_or([0.0; 3]);
            glam::DVec3::new(
                hi[0] as f64 + lo[0] as f64,
                hi[1] as f64 + lo[1] as f64,
                hi[2] as f64 + lo[2] as f64,
            )
        };

        succeeds(&mut app, |a| a.run_command_line("ZOOM EXTENTS"));
        succeeds(&mut app, |a| a.run_command_line("LINE"));
        let cursor = app.tabs[i]
            .scene
            .camera
            .borrow()
            .project(
                target,
                iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
            )
            .unwrap();
        let _ = app.on_viewport_move(Point::new(cursor.x, cursor.y));

        assert!(
            app.tabs[i].snap_result.is_none(),
            "3D master off must hide solid corners, got {:?}",
            app.tabs[i].snap_result.map(|s| (s.snap_type, s.world))
        );
    }

    /// Face centres snap as their own 3D type at the loop average (exact
    /// for the box's planar faces).
    #[test]
    fn line_snaps_to_box_face_center() {
        use codec::{entities::Solid3D, EntityType};
        use crate::snap::SnapType;

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.snapper.snap_enabled = false;
        app.snapper.snap3d_enabled = true;
        app.snapper.enabled3d.insert(SnapType::FaceCenter);
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);

        let base =
            crate::scene::model::solid_model::box_solid([0.0, 0.0, 2.5], 10.0, 10.0, 5.0)
                .expect("kernel box");
        let placed = crate::scene::model::solid_model::placed(
            &base,
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
        )
        .expect("place box");
        let sat = crate::scene::convert::acis_export::solid_to_sat(&placed).expect("sat");
        let mut entity = Solid3D::new();
        entity.set_sat_document(&sat);
        entity.wires = crate::scene::model::solid_model::edge_wires(&placed);
        app.tabs[i].scene.add_entity(EntityType::Solid3D(entity));

        // Top-face centre of the 10×10×5 box.
        let target = glam::DVec3::new(0.0, 0.0, 5.0);
        succeeds(&mut app, |a| a.run_command_line("ZOOM EXTENTS"));
        succeeds(&mut app, |a| a.run_command_line("LINE"));
        let cursor = app.tabs[i]
            .scene
            .camera
            .borrow()
            .project(
                target,
                iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
            )
            .unwrap();
        let _ = app.on_viewport_move(Point::new(cursor.x, cursor.y));

        let hit = app.tabs[i]
            .snap_result
            .expect("no snap point on the box face");
        assert_eq!(
            hit.snap_type,
            SnapType::FaceCenter,
            "expected a face centre, got {:?} at {:?}",
            hit.snap_type,
            hit.world
        );
        assert!(
            (hit.world - target).length() < 1e-6,
            "snap missed the face centre: {:?} vs {target:?}",
            hit.world
        );
    }

    /// Nearest-to-face catches an interior face point with no base point.
    #[test]
    fn line_snaps_to_box_face_nearest() {
        use codec::{entities::Solid3D, EntityType};
        use crate::snap::SnapType;

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.snapper.snap_enabled = false;
        app.snapper.snap3d_enabled = true;
        app.snapper.enabled3d.insert(SnapType::NearestFace);
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);

        let base =
            crate::scene::model::solid_model::box_solid([0.0, 0.0, 2.5], 10.0, 10.0, 5.0)
                .expect("kernel box");
        let placed = crate::scene::model::solid_model::placed(
            &base,
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
        )
        .expect("place box");
        let sat = crate::scene::convert::acis_export::solid_to_sat(&placed).expect("sat");
        let mut entity = Solid3D::new();
        entity.set_sat_document(&sat);
        entity.wires = crate::scene::model::solid_model::edge_wires(&placed);
        app.tabs[i].scene.add_entity(EntityType::Solid3D(entity));

        // Interior point of the top face (off the diagonal so exactly one
        // mesh triangle owns it).
        let target = glam::DVec3::new(2.0, 3.0, 5.0);
        succeeds(&mut app, |a| a.run_command_line("ZOOM EXTENTS"));
        succeeds(&mut app, |a| a.run_command_line("LINE"));
        let cursor = app.tabs[i]
            .scene
            .camera
            .borrow()
            .project(
                target,
                iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
            )
            .unwrap();
        let _ = app.on_viewport_move(Point::new(cursor.x, cursor.y));

        let hit = app.tabs[i]
            .snap_result
            .expect("no snap point on the box face");
        assert_eq!(
            hit.snap_type,
            SnapType::NearestFace,
            "expected nearest-to-face, got {:?} at {:?}",
            hit.snap_type,
            hit.world
        );
        assert!(
            (hit.world - target).length() < 1e-3,
            "snap missed the face point: {:?} vs {target:?}",
            hit.world
        );
    }

    /// Perpendicular-to-face drops from an explicit base point: exercised
    /// grey-box (real mesh, real helper) since it needs no event plumbing.
    #[test]
    fn face_perpendicular_needs_base_and_interior_foot() {
        use codec::{entities::Solid3D, EntityType};

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);

        let base =
            crate::scene::model::solid_model::box_solid([0.0, 0.0, 2.5], 10.0, 10.0, 5.0)
                .expect("kernel box");
        let placed = crate::scene::model::solid_model::placed(
            &base,
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
        )
        .expect("place box");
        let sat = crate::scene::convert::acis_export::solid_to_sat(&placed).expect("sat");
        let mut entity = Solid3D::new();
        entity.set_sat_document(&sat);
        entity.wires = crate::scene::model::solid_model::edge_wires(&placed);
        app.tabs[i].scene.add_entity(EntityType::Solid3D(entity));
        succeeds(&mut app, |a| a.run_command_line("ZOOM EXTENTS"));

        let scene = &app.tabs[i].scene;
        let bounds = iced::Rectangle::with_size(iced::Size::new(800.0, 600.0));
        let cam = scene.camera.borrow();
        let view_rot = cam.view_proj_rte(bounds);
        let eye = cam.eye();
        let foot = glam::DVec3::new(2.0, 3.0, 5.0);
        let cursor = cam.project(foot, bounds).unwrap();
        drop(cam);
        let cursor = Point::new(cursor.x, cursor.y);

        // Base below the face interior → foot straight above it.
        let hit = app.tabs[i].scene.solid_face_snaps(
            cursor,
            view_rot,
            eye,
            bounds,
            15.0,
            Some(glam::DVec3::new(2.0, 3.0, 0.0)),
            true,
            true,
        );
        let hit = hit.expect("perpendicular foot missed");
        assert_eq!(hit.snap_type, crate::snap::SnapType::FacePerpendicular);
        assert!(
            (hit.world - foot).length() < 1e-3,
            "foot off target: {:?} vs {foot:?}",
            hit.world
        );

        // No base → perpendicular cannot fire (nearest still can).
        let hit = app.tabs[i].scene.solid_face_snaps(
            cursor, view_rot, eye, bounds, 15.0, None, true, false,
        );
        assert!(hit.is_none(), "perp without a base must stay silent");

        // Neither mode wanted → silence.
        let hit = app.tabs[i].scene.solid_face_snaps(
            cursor,
            view_rot,
            eye,
            bounds,
            15.0,
            Some(glam::DVec3::new(2.0, 3.0, 0.0)),
            false,
            false,
        );
        assert!(hit.is_none(), "unwanted modes must stay silent");
    }

    /// Edge midpoints snap as their own 3D type at the segment centre.
    #[test]
    fn line_snaps_to_box_edge_midpoint() {
        use codec::{entities::Solid3D, EntityType};
        use crate::snap::SnapType;

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.snapper.snap_enabled = false;
        app.snapper.snap3d_enabled = true;
        app.snapper.enabled3d.insert(SnapType::EdgeMidpoint);
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);

        let base =
            crate::scene::model::solid_model::box_solid([0.0, 0.0, 2.5], 10.0, 10.0, 5.0)
                .expect("kernel box");
        let placed = crate::scene::model::solid_model::placed(
            &base,
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
        )
        .expect("place box");
        let sat = crate::scene::convert::acis_export::solid_to_sat(&placed).expect("sat");
        let mut entity = Solid3D::new();
        entity.set_sat_document(&sat);
        entity.wires = crate::scene::model::solid_model::edge_wires(&placed);
        let h = app.tabs[i].scene.add_entity(EntityType::Solid3D(entity));

        // Midpoint of a top edge (both ends at max z): bottom edges project
        // onto the same pixels, and coincident points resolve to the eye.
        let target = {
            let set = app.tabs[i].scene.meshes.get(&h).expect("box mesh");
            let (edges, lows) = set.geometry_edges();
            assert!(edges.len() >= 2, "box mesh has no B-rep edges");
            let at = |index: usize| {
                let hi = edges[index];
                let lo = lows.get(index).copied().unwrap_or([0.0; 3]);
                glam::DVec3::new(
                    hi[0] as f64 + lo[0] as f64,
                    hi[1] as f64 + lo[1] as f64,
                    hi[2] as f64 + lo[2] as f64,
                )
            };
            let top = (0..edges.len()).map(at).map(|p| p.z).fold(f64::NEG_INFINITY, f64::max);
            (0..edges.len() / 2)
                .map(|k| (at(2 * k), at(2 * k + 1)))
                .find(|(a, b)| {
                    (a.z - top).abs() < 1e-9 && (b.z - top).abs() < 1e-9
                })
                .map(|(a, b)| (a + b) * 0.5)
                .expect("box mesh has no top edge")
        };

        succeeds(&mut app, |a| a.run_command_line("ZOOM EXTENTS"));
        succeeds(&mut app, |a| a.run_command_line("LINE"));
        let cursor = app.tabs[i]
            .scene
            .camera
            .borrow()
            .project(
                target,
                iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
            )
            .unwrap();
        let _ = app.on_viewport_move(Point::new(cursor.x, cursor.y));

        let hit = app.tabs[i]
            .snap_result
            .expect("no snap point on the box edge");
        assert_eq!(
            hit.snap_type,
            SnapType::EdgeMidpoint,
            "expected an edge midpoint, got {:?} at {:?}",
            hit.snap_type,
            hit.world
        );
        assert!(
            (hit.world - target).length() < 1e-6,
            "snap missed the edge midpoint: {:?} vs {target:?}",
            hit.world
        );
    }
}

/// Where a box selection spent its time, in milliseconds since each step's
/// start (perf builds only; zero otherwise). `handles`, `wires` and `hatch`
/// are cumulative within `hit`.
#[derive(Default)]
pub(in crate::app) struct BoxSelectTiming {
    pub candidates: f64,
    pub handles: f64,
    pub wires: f64,
    pub hatch: f64,
    pub hit: f64,
}

#[cfg(test)]
mod viewport_border_tests {
    use super::*;

    #[test]
    fn a_point_on_a_viewports_outline_is_its_border_and_its_inside_is_not() {
        let rect = iced::Rectangle {
            x: 100.0,
            y: 100.0,
            width: 200.0,
            height: 100.0,
        };
        // On the left side, and within the tolerance of the bottom side.
        assert!(point_on_rect_border(Point::new(100.0, 150.0), rect, 4.0));
        assert!(point_on_rect_border(Point::new(202.0, 100.0), rect, 4.0));
        // Well inside, and well outside.
        assert!(!point_on_rect_border(Point::new(200.0, 150.0), rect, 4.0));
        assert!(!point_on_rect_border(Point::new(50.0, 150.0), rect, 4.0));
    }
}

#[cfg(test)]
mod constrained_typed_grip_tests {
    use super::constrain_typed_grip_point;
    use glam::DVec3;

    /// KN1-062: a typed point on an axis grip is projected onto the axis, the
    /// projection the pointer path makes (the axis passes through the grip origin).
    #[test]
    fn a_typed_point_on_an_axis_grip_lands_on_the_axis() {
        let origin = DVec3::new(1.0, 1.0, 0.0);
        let placed = constrain_typed_grip_point(DVec3::new(3.0, 4.0, 0.0), origin, Some(DVec3::X), None);
        assert_eq!(placed, DVec3::new(3.0, 1.0, 0.0));
    }

    /// A typed point on a plane grip is projected onto the plane through the origin.
    #[test]
    fn a_typed_point_on_a_plane_grip_lands_on_the_plane() {
        let origin = DVec3::new(1.0, 1.0, 2.0);
        let placed = constrain_typed_grip_point(DVec3::new(3.0, 4.0, 5.0), origin, None, Some(DVec3::Z));
        assert_eq!(placed, DVec3::new(3.0, 4.0, 2.0));
    }

    /// A grip with no constraint takes the typed point as it is.
    #[test]
    fn a_free_grip_keeps_the_typed_point() {
        let typed = DVec3::new(3.0, 4.0, 5.0);
        assert_eq!(constrain_typed_grip_point(typed, DVec3::ZERO, None, None), typed);
    }
}

#[cfg(test)]
mod nav_burst_zoom_previous_tests {
    use crate::app::test_outcome::{refused, succeeds};
    use crate::app::{Message, OpenCADStudio};
    use glam::DVec3;
    use iced::mouse::ScrollDelta;
    use iced::Point;
    use std::time::{Duration, Instant};

    /// The target and distance of the active model-space camera.
    fn view(app: &OpenCADStudio) -> (DVec3, f32) {
        let i = app.active_tab;
        let camera = app.tabs[i].scene.camera.borrow();
        (camera.target, camera.distance)
    }

    /// A drawing at a fixed view size, then one ZOOM window (view size 100). Returns
    /// the app and the view before that window: the entry the window itself records.
    fn windowed() -> (OpenCADStudio, (DVec3, f32)) {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let i = app.active_tab;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        let initial = view(&app);
        app.handle_zoom_to_window(DVec3::ZERO, DVec3::new(100.0, 100.0, 0.0));
        (app, initial)
    }

    fn wheel_tick() -> ScrollDelta {
        ScrollDelta::Lines { x: 0.0, y: 1.0 }
    }

    fn zoom_previous(app: &mut OpenCADStudio) {
        succeeds(app, |a| a.run_command_line("ZOOM PREVIOUS"));
    }

    /// Three wheel ticks 100 ms apart are one burst: one ZOOM PREVIOUS returns to the
    /// view before the first tick, and the next returns to the view before the window.
    #[test]
    fn a_three_tick_burst_is_one_zoom_previous_entry() {
        let (mut app, initial) = windowed();
        let before = view(&app);
        let t0 = Instant::now();
        for k in 0..3 {
            let _ = app.on_viewport_scroll_at(wheel_tick(), t0 + Duration::from_millis(100 * k));
        }
        assert_ne!(view(&app), before, "the ticks zoomed");
        zoom_previous(&mut app);
        assert_eq!(view(&app), before, "one ZOOM PREVIOUS returns to the pre-burst view");
        zoom_previous(&mut app);
        assert_eq!(view(&app), initial, "the burst added exactly one entry");
    }

    /// Two ticks 500 ms apart are one burst.
    #[test]
    fn two_ticks_half_a_second_apart_are_one_entry() {
        let (mut app, initial) = windowed();
        let before = view(&app);
        let t0 = Instant::now();
        let _ = app.on_viewport_scroll_at(wheel_tick(), t0);
        let _ = app.on_viewport_scroll_at(wheel_tick(), t0 + Duration::from_millis(500));
        zoom_previous(&mut app);
        assert_eq!(view(&app), before, "one entry for the 500 ms pair");
        zoom_previous(&mut app);
        assert_eq!(view(&app), initial);
    }

    /// Two ticks a second apart are two bursts: ZOOM PREVIOUS steps back through the
    /// view after the first tick, then the view before it.
    #[test]
    fn two_ticks_a_second_apart_are_two_entries() {
        let (mut app, initial) = windowed();
        let before = view(&app);
        let t0 = Instant::now();
        let _ = app.on_viewport_scroll_at(wheel_tick(), t0);
        let after_first = view(&app);
        let _ = app.on_viewport_scroll_at(wheel_tick(), t0 + Duration::from_millis(1000));
        assert_ne!(view(&app), after_first, "the second tick zoomed");
        zoom_previous(&mut app);
        assert_eq!(view(&app), after_first, "ZOOM PREVIOUS returns to the view after the first tick");
        zoom_previous(&mut app);
        assert_eq!(view(&app), before, "and the next to the view before the first tick");
        zoom_previous(&mut app);
        assert_eq!(view(&app), initial);
    }

    /// One middle-button pan drag, from press to release over several moves, is one
    /// entry: one ZOOM PREVIOUS returns to the view before the drag.
    #[test]
    fn a_pan_drag_is_one_zoom_previous_entry() {
        let (mut app, initial) = windowed();
        let before = view(&app);
        let _ = app.update(Message::ViewportMove(Point::new(400.0, 300.0)));
        let _ = app.update(Message::ViewportMiddlePress);
        for x in [420.0_f32, 450.0, 480.0] {
            let _ = app.update(Message::ViewportMove(Point::new(x, 300.0)));
        }
        let _ = app.update(Message::ViewportMiddleRelease);
        assert_ne!(view(&app), before, "the drag panned the view");
        zoom_previous(&mut app);
        assert_eq!(view(&app), before, "one ZOOM PREVIOUS returns to the view before the drag");
        zoom_previous(&mut app);
        assert_eq!(view(&app), initial, "the drag added exactly one entry");
    }

    /// The history holds ten views: after eleven recorded zooms the oldest is dropped,
    /// so ten ZOOM PREVIOUS steps reach the second view and an eleventh does nothing.
    #[test]
    fn eleven_recorded_views_drop_the_oldest() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let i = app.active_tab;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        let mut views = vec![view(&app)];
        for k in 1..=11 {
            let size = 100.0 / (k as f64 + 1.0);
            app.handle_zoom_to_window(DVec3::ZERO, DVec3::new(size, size, 0.0));
            views.push(view(&app));
        }
        for expected in views[1..=10].iter().rev() {
            zoom_previous(&mut app);
            assert_eq!(view(&app), *expected);
        }
        refused(&mut app, "ZOOM: no previous view.", |a| a.run_command_line("ZOOM PREVIOUS"));
        assert_eq!(
            view(&app),
            views[1],
            "the first view was dropped; the eleventh step is refused"
        );
    }
}

#[cfg(test)]
mod modify_preview_tests {
    use crate::app::test_outcome::{reply_ok, succeeds};
    use crate::app::{Message, OpenCADStudio};
    use crate::command::StepInput;
    use codec::{entities::Line, types::Vector3, EntityType};
    use glam::DVec3;
    use iced::{Point, Rectangle, Size};

    fn point_at(app: &mut OpenCADStudio, world: DVec3) {
        let i = app.active_tab;
        let pixel = app.tabs[i]
            .scene
            .camera
            .borrow()
            .project(world, Rectangle::with_size(Size::new(800.0, 600.0)))
            .expect("point in view");
        succeeds(app, |app| {
            app.update(Message::ViewportMove(Point::new(pixel.x, pixel.y)))
        });
    }

    fn click(app: &mut OpenCADStudio) {
        succeeds(app, |app| app.update(Message::ViewportLeftPress));
        succeeds(app, |app| app.update(Message::ViewportLeftRelease));
    }

    fn preview_app() -> (OpenCADStudio, codec::Handle) {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let i = app.active_tab;
        app.snapper.snap_enabled = false;
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::new(0.0, 0.0, 0.0),
                Vector3::new(10.0, 0.0, 0.0),
            )));
        succeeds(&mut app, |app| app.run_command_line("ZOOM EXTENTS"));
        (app, handle)
    }

    #[test]
    fn offset_pointer_preview_borrows_targets_and_matches_commit() {
        use crate::modules::draw::modify::offset::TARGET_ENTITY_CLONES;
        let (mut app, source) = preview_app();
        let i = app.active_tab;
        succeeds(&mut app, |app| app.run_command_line("OFFSET"));
        succeeds(&mut app, |app| app.feed_active_cmd("T"));
        point_at(&mut app, DVec3::new(5.0, 0.0, 0.0));
        click(&mut app);
        for y in [1.0, 2.0] {
            let before = TARGET_ENTITY_CLONES.with(std::cell::Cell::get);
            point_at(&mut app, DVec3::new(5.0, y, 0.0));
            assert_eq!(TARGET_ENTITY_CLONES.with(std::cell::Cell::get), before);
        }
        let wire = app.tabs[i].scene.preview_wires.iter()
            .find(|wire| wire.name == "offset_preview_0_0")
            .expect("OFFSET preview");
        let shown = [wire.point_world(0, 1.0), wire.point_world(1, 1.0)];
        click(&mut app);
        let committed = app.tabs[i].scene.document.entities()
            .find_map(|entity| match entity {
                EntityType::Line(line) if line.common.handle != source => Some(line),
                _ => None,
            })
            .expect("OFFSET creates a line");
        for (shown, committed) in shown.into_iter().zip([committed.start, committed.end]) {
            assert!(shown.abs_diff_eq(
                DVec3::new(committed.x, committed.y, committed.z),
                1e-6,
            ));
        }
    }

    #[test]
    fn shift_rebuilds_fillet_and_chamfer_preview_without_pointer_motion() {
        for command in ["FILLET", "CHAMFER"] {
            let (mut app, _) = preview_app();
            let i = app.active_tab;
            app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
                Vector3::new(0.0, 0.0, 0.0), Vector3::new(0.0, 10.0, 0.0),
            )));
            succeeds(&mut app, |app| app.run_command_line("ZOOM EXTENTS"));
            for setting in ["SETVAR FILLETRAD 2", "SETVAR CHAMFERA 2", "SETVAR CHAMFERB 2"] {
                succeeds(&mut app, |app| app.run_command_line(setting));
            }
            crate::modules::draw::defaults::set_fillet_trim(true);
            crate::modules::draw::defaults::set_chamfer_by_angle(false);
            succeeds(&mut app, |app| app.run_command_line(command));
            point_at(&mut app, DVec3::new(5.0, 0.0, 0.0));
            click(&mut app);
            point_at(&mut app, DVec3::new(0.0, 5.0, 0.0));
            let name = if command == "FILLET" { "fillet_arc" } else { "chamfer_line" };
            assert!(app.tabs[i].scene.preview_wires.iter().any(|wire| wire.name == name));
            // The rebuild is the ViewportMove task the modifier change returns.
            let task = app.update(Message::SetModifiers { shift: true, ctrl: false });
            app.drive_headless_task(task).expect("preview rebuild");
            if command == "FILLET" {
                assert!(!app.tabs[i].scene.preview_wires.iter().any(|wire| wire.name == name));
            } else {
                let wire = app.tabs[i].scene.preview_wires.iter().find(|wire| wire.name == name).unwrap();
                // The two axis-aligned objects meet at (0,0); a zero chamfer has both ends there.
                assert!(wire.point_world(0, 1.0).abs_diff_eq(DVec3::ZERO, 1e-9));
                assert!(wire.point_world(1, 1.0).abs_diff_eq(DVec3::ZERO, 1e-9));
            }
            // The rebuild is the ViewportMove task the modifier change returns.
            let task = app.update(Message::SetModifiers { shift: false, ctrl: false });
            app.drive_headless_task(task).expect("preview rebuild");
            let wire = app.tabs[i].scene.preview_wires.iter().find(|wire| wire.name == name).unwrap();
            assert_ne!(wire.point_world(0, 1.0), wire.point_world(1, 1.0));
            assert_eq!(app.tabs[i].scene.document.entities().count(), 2);
        }
    }

    #[test]
    fn stretch_pointer_preview_clones_each_source_once_and_matches_commit() {
        use crate::modules::draw::modify::stretch::PREVIEW_SOURCE_CLONES;
        let (mut app, handle) = preview_app();
        let i = app.active_tab;
        succeeds(&mut app, |app| app.run_command_line("STRETCH"));
        for input in [
            StepInput::Text("C".to_string()),
            StepInput::Point(DVec3::new(11.0, 1.0, 0.0)),
            StepInput::Point(DVec3::new(5.0, -1.0, 0.0)),
            StepInput::Enter,
            StepInput::Point(DVec3::ZERO),
        ] {
            succeeds(&mut app, |app| app.feed_command(input));
        }
        for x in [1.0, 2.0] {
            let before = PREVIEW_SOURCE_CLONES.with(std::cell::Cell::get);
            point_at(&mut app, DVec3::new(x, 0.0, 0.0));
            assert_eq!(PREVIEW_SOURCE_CLONES.with(std::cell::Cell::get) - before, 1);
        }
        let wire = app.tabs[i].scene.preview_wires.iter()
            .find(|wire| wire.name == handle.value().to_string())
            .expect("STRETCH preview");
        let shown = [wire.point_world(0, 1.0), wire.point_world(1, 1.0)];
        click(&mut app);
        let Some(EntityType::Line(committed)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("STRETCH keeps the line");
        };
        for (shown, committed) in shown.into_iter().zip([committed.start, committed.end]) {
            assert!(shown.abs_diff_eq(
                DVec3::new(committed.x, committed.y, committed.z),
                1e-6,
            ));
        }
    }

    #[test]
    fn pointer_moves_with_unchanged_hidden_handles_do_not_rebuild_the_set() {
        struct HiddenPreview(Vec<codec::Handle>);
        impl crate::command::CadCommand for HiddenPreview {
            fn name(&self) -> &'static str {
                "LINE"
            }
            fn prompt(&self) -> String {
                String::new()
            }
            fn on_point(&mut self, _: DVec3) -> crate::command::CmdResult {
                crate::command::CmdResult::NeedPoint
            }
            fn on_enter(&mut self) -> crate::command::CmdResult {
                crate::command::CmdResult::Cancel
            }
            fn preview_hidden_handles(&self) -> &[codec::Handle] {
                &self.0
            }
        }
        let (mut app, handle) = preview_app();
        let i = app.active_tab;
        app.tabs[i].active_cmd = Some(Box::new(HiddenPreview(vec![handle])));
        point_at(&mut app, DVec3::new(5.0, 1.0, 0.0));
        let before = crate::scene::layer_visibility_index_tests::hidden_set_builds();
        for y in [2.0, 3.0] {
            point_at(&mut app, DVec3::new(5.0, y, 0.0));
        }
        assert_eq!(
            crate::scene::layer_visibility_index_tests::hidden_set_builds(),
            before,
        );
        succeeds(&mut app, |app| app.update(Message::CommandEscape));
        assert_eq!(
            crate::scene::layer_visibility_index_tests::hidden_set_builds(),
            before + 1,
        );
    }

    #[test]
    fn group_rollover_pointer_moves_reuse_expansion_until_a_group_change() {
        let (mut app, a) = preview_app();
        let i = app.active_tab;
        let b = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 2.0, 0.0), Vector3::new(10.0, 2.0, 0.0),
        )));
        let group = app.tabs[i].scene.create_group("Preview".to_string(), vec![a, b]).expect("group");
        app.tabs[i].scene.document.header.pick_style = 1;
        app.model_space.selection_preview = 1;
        succeeds(&mut app, |app| app.run_command_line("ZOOM EXTENTS"));
        let before = crate::scene::layer_visibility_index_tests::group_expansion_builds();
        for handle in [a, b, a] {
            let y = if handle == a { 0.0 } else { 2.0 };
            point_at(&mut app, DVec3::new(5.0, y, 0.0));
            app.hover_dwell.as_mut().expect("pointer dwell").last_move_at = iced::time::Instant::now()
                - std::time::Duration::from_millis(crate::app::HOVER_DWELL_MS as u64);
            succeeds(&mut app, |app| app.update(Message::HoverDwellTick));
            assert_eq!(app.tabs[i].scene.hover_highlight_handles(), [a, b].into_iter().collect::<rustc_hash::FxHashSet<_>>());
        }
        assert_eq!(crate::scene::layer_visibility_index_tests::group_expansion_builds(), before + 1);
        app.tabs[i].scene.group_set_selectable(group, false).expect("group");
        assert_eq!(app.tabs[i].scene.hover_highlight_handles(), [a].into_iter().collect::<rustc_hash::FxHashSet<_>>());
        assert_eq!(crate::scene::layer_visibility_index_tests::group_expansion_builds(), before + 2);
    }

    fn assert_preview_matches_commit(command: &str, cursor: DVec3) {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let i = app.active_tab;
        app.snapper.snap_enabled = false;
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        let first = Vector3::new(512345.678, 3123456.789, 0.0);
        let second = Vector3::new(512355.678, 3123456.789, 0.0);
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::Line(Line::from_points(first, second)));
        let source_name = app.tabs[i].scene.wire_models_for(&[handle])[0].name.clone();
        succeeds(&mut app, |app| app.run_command_line("ZOOM EXTENTS"));

        // Pick the midpoint: (512345.678 + 512355.678)/2 = 512350.678.
        point_at(&mut app, DVec3::new(512350.678, 3123456.789, 0.0));
        click(&mut app);
        assert_eq!(app.tabs[i].scene.selected_handles_in_order(), vec![handle]);
        if command == "STRETCH" {
            // STRETCH takes a crossing window, not the pick: the window spans
            // midpoint.x..second.x+1 and y+/-1, so only the second endpoint moves.
            app.tabs[i].scene.deselect_all();
            succeeds(&mut app, |app| app.run_command_line(command));
            for input in [
                StepInput::Text("C".to_string()),
                StepInput::Point(DVec3::new(512356.678, 3123457.789, 0.0)),
                StepInput::Point(DVec3::new(512350.678, 3123455.789, 0.0)),
                StepInput::Enter,
            ] {
                succeeds(&mut app, |app| app.feed_command(input));
            }
        } else {
            succeeds(&mut app, |app| app.run_command_line(command));
        }
        app.snapper.snap_enabled = true;
        app.snapper.enabled = [crate::snap::SnapType::Endpoint].into_iter().collect();
        point_at(&mut app, DVec3::new(first.x, first.y, first.z));
        click(&mut app);
        app.snapper.snap_enabled = false;
        point_at(&mut app, cursor);
        let wire = app.tabs[i]
            .scene
            .preview_wires
            .iter()
            .find(|wire| wire.name == source_name || wire.name == format!("preview_{source_name}"))
            .expect("the command previews the selected line");
        assert_eq!(wire.points.len(), 2);
        let shown = [wire.point_world(0, 1.0), wire.point_world(1, 1.0)];
        click(&mut app);
        let Some(EntityType::Line(committed)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("the committed entity is a line");
        };
        for (shown, committed) in shown.into_iter().zip([committed.start, committed.end]) {
            let committed = DVec3::new(committed.x, committed.y, committed.z);
            assert!(shown.abs_diff_eq(committed, 1e-6), "{shown:?} != {committed:?}");
        }
        assert_ne!(committed.end, second, "the click committed the edit");
    }

    #[test]
    fn move_preview_matches_commit_at_large_coordinates() {
        // Base + (.123,.456) = (512345.801,3123457.245); a free pointer is
        // pixel-quantized, so compare the displayed wire to that same click's entity.
        assert_preview_matches_commit("MOVE", DVec3::new(512345.801, 3123457.245, 0.0));
    }

    #[test]
    fn rotate_preview_matches_commit_at_large_coordinates() {
        // Cursor one unit along +Y gives +90 degrees about the first point:
        // the second endpoint's (10,0) offset becomes (0,10).
        assert_preview_matches_commit("ROTATE", DVec3::new(512345.678, 3123457.789, 0.0));
    }

    #[test]
    fn stretch_preview_matches_commit_at_large_coordinates() {
        // Base + (1,0) makes second.x = 512355.678 + 1 = 512356.678;
        // the same pixel-quantized pointer drives both preview and click.
        assert_preview_matches_commit("STRETCH", DVec3::new(512346.678, 3123456.789, 0.0));
    }
}
