// Array dropdown — ribbon definition + interactive commands.
//
// ARRAYRECT, ARRAYPOLAR and ARRAYPATH follow AutoCAD 2027's GUI flow (probed
// against the GUI screenshots): after the objects are selected (and the centre
// for ARRAYPOLAR, the path for ARRAYPATH) the array is made at once with
// AutoCAD's defaults. With Associative Yes it is one associative object and the
// command continues at the grip-edit prompt (array_edit.rs); with No the items
// are separate copies made at once.
//
// Defaults: rectangular 4 columns x 3 rows, 1 level, spacing 1.5 times the source
// extent along each axis; polar 6 items over 360 degrees, 1.5 times the source
// height between rows; path 6 items, 1.5 times the source width apart, measured.

use codec::{EntityType, Handle};
use glam::DVec3;
use crate::t;

use crate::command::{CadCommand, CmdOption, CmdResult, EntityTransform, WorkingPlane};
use crate::modules::draw::defaults;
use crate::modules::IconKind;
use crate::scene::array_assoc::{
    polar_placements, rectangular_placements, ArrayLayout, ArrayParams,
};
use crate::scene::model::wire_model::WireModel;

// ── Dropdown constants ─────────────────────────────────────────────────────

pub const DROPDOWN_ID: &str = "array_type";
pub const ICON: IconKind = IconKind::Svg(include_bytes!("../../../../assets/icons/array_rect.svg"));

pub const DROPDOWN_ITEMS: &[(&str, &str, IconKind)] = &[
    (
        "ARRAYRECT",
        "Rectangular Array",
        IconKind::Svg(include_bytes!("../../../../assets/icons/array_rect.svg")),
    ),
    (
        "ARRAYPATH",
        "Path Array",
        IconKind::Svg(include_bytes!("../../../../assets/icons/array_path.svg")),
    ),
    (
        "ARRAYPOLAR",
        "Polar Array",
        IconKind::Svg(include_bytes!("../../../../assets/icons/array_polar.svg")),
    ),
];

pub struct ArrayTypeCommand {
    handles: Vec<Handle>,
}

impl ArrayTypeCommand {
    pub fn new(handles: Vec<Handle>) -> Self {
        Self { handles }
    }
}

impl CadCommand for ArrayTypeCommand {
    fn name(&self) -> &'static str {
        "ARRAY"
    }

    fn prompt(&self) -> String {
        "Enter array type [Rectangular/PAth/POlar] <Rectangular>:".to_string()
    }

    fn options(&self) -> Vec<CmdOption> {
        vec![
            CmdOption::new("Rectangular", "R"),
            CmdOption::new("Path", "PA"),
            CmdOption::new("Polar", "PO"),
        ]
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let command = match text.trim().to_ascii_uppercase().as_str() {
            "" | "R" | "RECTANGULAR" => "ARRAYRECT",
            "PA" | "PATH" => "ARRAYPATH",
            "PO" | "POLAR" => "ARRAYPOLAR",
            _ => {
                return Some(CmdResult::ReportError(
                    crate::t!("Invalid option keyword.").into_owned(),
                ))
            }
        };
        Some(CmdResult::Relaunch(command.to_string(), self.handles.clone()))
    }

    fn on_point(&mut self, _point: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Relaunch("ARRAYRECT".to_string(), self.handles.clone())
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

// ── Item limit ─────────────────────────────────────────────────────────────

/// Most items one array may create, including the source. Every item becomes
/// a transform and then a copy of each selected object, so an unbounded typed
/// count exhausts memory before anything is drawn.
pub(crate) const MAX_ARRAY_ITEMS: u64 = 100_000;

/// Whether an array of `counts` (rows, columns, levels, ...) stays in bounds.
pub(crate) fn array_items_within_limit(counts: &[u64]) -> bool {
    counts
        .iter()
        .try_fold(1u64, |total, &count| total.checked_mul(count))
        .is_some_and(|total| total <= MAX_ARRAY_ITEMS)
}

pub(crate) fn array_limit_error() -> CmdResult {
    CmdResult::ReportError(
        crate::tf!("Array size exceeds the limit of {} items.", MAX_ARRAY_ITEMS).into_owned(),
    )
}

/// A count typed at an array prompt: a whole number of at least `minimum`.
/// Anything else (`3.5`, `abc`, `0`) is not a count and is refused, never
/// read as a default.
fn parse_array_count(text: &str, minimum: u32) -> Option<u32> {
    text.trim().parse::<u32>().ok().filter(|count| *count >= minimum)
}

fn array_count_error(minimum: u32) -> CmdResult {
    CmdResult::ReportError(crate::tf!("Enter a whole number of {} or more.", minimum).into_owned())
}

fn array_spacing_error() -> CmdResult {
    CmdResult::ReportError(
        crate::tf!("Enter a spacing as a number, such as 2.5 or 9 1/2.").into_owned(),
    )
}

// ── Source geometry ────────────────────────────────────────────────────────

/// The sources' extent, from their exact geometry: the bounding box centre is
/// the array's base point, and the default spacing is 1.5 times the extent
/// along each axis (AutoCAD's default).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SourceExtent {
    pub base: DVec3,
    pub width: f64,
    pub height: f64,
}

pub(crate) fn source_extent(entities: &[EntityType]) -> Option<SourceExtent> {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for entity in entities {
        let (lo, hi) = crate::scene::convert::tess::entity_bounds(entity);
        for axis in 0..3 {
            min[axis] = min[axis].min(lo[axis]);
            max[axis] = max[axis].max(hi[axis]);
        }
    }
    if !min.iter().chain(max.iter()).all(|v| v.is_finite()) {
        return None;
    }
    Some(SourceExtent {
        base: DVec3::new(
            (min[0] + max[0]) * 0.5,
            (min[1] + max[1]) * 0.5,
            (min[2] + max[2]) * 0.5,
        ),
        width: max[0] - min[0],
        height: max[1] - min[1],
    })
}

/// AutoCAD's default spacing for a source extent of `extent`.
pub(crate) fn default_spacing(extent: f64) -> f64 {
    1.5 * extent
}

/// The sources' entities for `handles`, in the order given.
pub(crate) fn source_entities(document: &codec::CadDocument, handles: &[Handle]) -> Vec<EntityType> {
    handles
        .iter()
        .filter_map(|handle| document.get_entity(*handle).cloned())
        .collect()
}

/// The column-axis angle of a working plane.
fn plane_angle(plane: WorkingPlane) -> f64 {
    plane.x.y.atan2(plane.x.x)
}

/// AutoCAD's GUI defaults for the rectangular array: 4 columns, 3 rows, 1 level.
pub(crate) const RECT_DEFAULT_COLUMNS: u32 = 4;
pub(crate) const RECT_DEFAULT_ROWS: u32 = 3;
/// The polar array's default item count (AutoCAD's GUI: 6 items over 360 degrees).
pub(crate) const POLAR_DEFAULT_ITEMS: u32 = 6;
/// The path array's default item count.
pub(crate) const PATH_DEFAULT_ITEMS: u32 = 6;

/// Rectangular copies (Associative No) for the array the defaults describe, or
/// the one associative array, made at once from the selected objects.
pub(crate) fn rectangular_array_result(
    handles: &[Handle],
    entities: &[EntityType],
    plane: WorkingPlane,
    associative: bool,
) -> CmdResult {
    let Some(extent) = source_extent(entities) else {
        return CmdResult::ReportError(
            crate::t!("ARRAYRECT: the selected objects have no extent to array.").into_owned(),
        );
    };
    let (columns, rows) = (RECT_DEFAULT_COLUMNS, RECT_DEFAULT_ROWS);
    let row_sp = default_spacing(extent.height);
    let col_sp = default_spacing(extent.width);
    if !array_items_within_limit(&[u64::from(columns), u64::from(rows)]) {
        return array_limit_error();
    }
    if !associative {
        return CmdResult::BatchCopy(
            handles.to_vec(),
            rectangular_transforms(columns, rows, row_sp, col_sp, plane),
        );
    }
    let angle = plane_angle(plane);
    let params = ArrayParams::Rectangular {
        columns,
        rows,
        levels: 1,
        column_spacing: col_sp,
        row_spacing: row_sp,
        row_elevation: 0.0,
        level_spacing: 1.0,
        angle,
    };
    let placements = rectangular_placements(columns, col_sp, angle, params.stacking(), DVec3::ZERO);
    CmdResult::CreateAssociativeArray {
        command: "ARRAYRECT",
        sources: handles.to_vec(),
        layout: ArrayLayout {
            params,
            base: extent.base,
            anchor: extent.base,
            placements,
        },
    }
}

/// The translations of the rectangular copies along the working plane's axes.
fn rectangular_transforms(
    columns: u32,
    rows: u32,
    row_sp: f64,
    col_sp: f64,
    plane: WorkingPlane,
) -> Vec<EntityTransform> {
    let mut t = Vec::new();
    for r in 0..rows {
        for c in 0..columns {
            if r == 0 && c == 0 {
                continue;
            }
            t.push(EntityTransform::Translate(plane.vector_to_world(DVec3::new(
                col_sp * c as f64,
                row_sp * r as f64,
                0.0,
            ))));
        }
    }
    t
}

/// The polar array about `center` for the sources: one associative array with
/// the sources' base point (or `base`, when given), or copies turned about the
/// centre, made at once with AutoCAD's defaults.
pub(crate) fn polar_array_result(
    handles: &[Handle],
    entities: &[EntityType],
    center: DVec3,
    base: Option<DVec3>,
    associative: bool,
    axis: DVec3,
) -> CmdResult {
    let Some(extent) = source_extent(entities) else {
        return CmdResult::ReportError(
            crate::t!("ARRAYPOLAR: the selected objects have no extent to array.").into_owned(),
        );
    };
    let items = POLAR_DEFAULT_ITEMS;
    let fill = std::f64::consts::TAU;
    if !associative {
        let step_rad = fill / f64::from(items);
        let transforms = (1..items)
            .map(|n| EntityTransform::Rotate {
                center,
                axis,
                angle_rad: step_rad * f64::from(n),
            })
            .collect();
        return CmdResult::BatchCopy(handles.to_vec(), transforms);
    }
    // An associative item is an INSERT whose normal is its turned Z axis, so any
    // axis of rotation is stored, as the item transforms and the BaseNormal.
    let base = base.unwrap_or(extent.base);
    let params = ArrayParams::Polar {
        items,
        fill_angle: fill,
        rows: 1,
        row_spacing: default_spacing(extent.height),
        row_elevation: 0.0,
        levels: 1,
        level_spacing: 1.0,
        rotate_items: true,
        axis,
    };
    let placements = polar_placements(items, fill, true, center, base, axis, params.stacking());
    CmdResult::CreateAssociativeArray {
        command: "ARRAYPOLAR",
        sources: handles.to_vec(),
        layout: ArrayLayout {
            params,
            base,
            anchor: center,
            placements,
        },
    }
}

// ── Rectangular Array ──────────────────────────────────────────────────────

// ARRAYRECT has no prompt of its own: the array is made at once (see
// `rectangular_array_result`), and the grip-edit prompt continues it.

// ── Polar Array ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
enum PolarStep {
    Center,
    BasePoint,
    /// The axis of rotation: X, Y or Z, or the first of its two points.
    Axis,
    /// The second point of the axis, after its first point.
    AxisSecond(DVec3),
}

/// ARRAYPOLAR: the centre point is picked, then the array is made at once.
pub struct ArrayPolarCommand {
    handles: Vec<Handle>,
    entities: Vec<EntityType>,
    base: Option<DVec3>,
    step: PolarStep,
    plane: WorkingPlane,
    associative: bool,
    /// The chosen axis of rotation; `None` turns about the UCS Z.
    axis: Option<DVec3>,
}

impl ArrayPolarCommand {
    pub fn new(handles: Vec<Handle>) -> Self {
        Self {
            handles,
            entities: Vec::new(),
            base: None,
            step: PolarStep::Center,
            plane: WorkingPlane::default(),
            associative: defaults::get_array_associative(),
            axis: None,
        }
    }

    /// The command for `entities` as the sources.
    pub(crate) fn with_sources(mut self, entities: &[EntityType]) -> Self {
        self.entities = entities.to_vec();
        self
    }

    /// Turns the array about the UCS direction `axis`; the centre is picked next.
    fn choose_axis(&mut self, axis: DVec3) -> CmdResult {
        self.axis = Some(axis);
        self.step = PolarStep::Center;
        CmdResult::NeedPoint
    }
}

impl CadCommand for ArrayPolarCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "ARRAYPOLAR"
    }

    fn prompt(&self) -> String {
        match self.step {
            PolarStep::Center => {
                crate::tf!("ARRAYPOLAR  Specify center point of array or [Base point/Axis of rotation]:")
                    .into_owned()
            }
            PolarStep::BasePoint => crate::tf!("ARRAYPOLAR  Specify base point:").into_owned(),
            PolarStep::Axis => {
                crate::tf!("ARRAYPOLAR  Specify first point on axis of rotation:").into_owned()
            }
            PolarStep::AxisSecond(_) => {
                crate::tf!("ARRAYPOLAR  Specify second point on axis of rotation:").into_owned()
            }
        }
    }

    fn wants_text_input(&self) -> bool {
        matches!(self.step, PolarStep::Center | PolarStep::Axis)
    }

    fn dyn_field(&self) -> crate::command::DynField {
        crate::command::DynField::Point
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match (self.step, text.trim().to_ascii_uppercase().as_str()) {
            (PolarStep::Center, "B" | "BASE" | "BASE POINT") => {
                self.step = PolarStep::BasePoint;
                Some(CmdResult::NeedPoint)
            }
            (PolarStep::Center, "A" | "AXIS" | "AXIS OF ROTATION") => {
                self.step = PolarStep::Axis;
                Some(CmdResult::NeedPoint)
            }
            (PolarStep::Axis, "X") => Some(self.choose_axis(self.plane.x)),
            (PolarStep::Axis, "Y") => Some(self.choose_axis(self.plane.y)),
            (PolarStep::Axis, "Z") => Some(self.choose_axis(self.plane.z)),
            _ => None,
        }
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        // Rubber-band from the source base to the cursor while picking the centre.
        if self.step != PolarStep::Center {
            return vec![];
        }
        let mut out = Vec::new();
        if let Some(extent) = source_extent(&self.entities) {
            let base = extent.base;
            out.push(WireModel::solid_f64(
                "rubber_band".into(),
                vec![[base.x, base.y, base.z], [pt.x, pt.y, pt.z]],
                WireModel::PREVIEW,
                false,
            ));
        }
        out
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            PolarStep::BasePoint => {
                self.base = Some(pt);
                self.step = PolarStep::Center;
                CmdResult::NeedPoint
            }
            PolarStep::Center => {
                let axis = self.axis.unwrap_or(self.plane.z);
                polar_array_result(
                    &self.handles,
                    &self.entities,
                    pt,
                    self.base,
                    self.associative,
                    axis,
                )
            }
            PolarStep::Axis => {
                self.step = PolarStep::AxisSecond(pt);
                CmdResult::NeedPoint
            }
            PolarStep::AxisSecond(first) => {
                // AutoCAD turns the items about the axis from the second point
                // toward the first (measured: (0,0,0)-(0,1,0) turns item 1 by -90
                // degrees about +Y), so the turn direction is `first - pt`.
                let direction = first - pt;
                if !(direction.length() > 1e-12) {
                    return CmdResult::ReportError(
                        crate::t!("ARRAYPOLAR: the two axis points must differ.").into_owned(),
                    );
                }
                self.axis = Some(direction.normalize());
                self.step = PolarStep::Center;
                CmdResult::NeedPoint
            }
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

use crate::entities::curve::entity_curve;
use std::f64::consts::PI as FPI;
use std::f64::consts::TAU as FTAU;

// ── Path geometry helpers ──────────────────────────────────────────────────

/// A turn smaller than this is no turn: the copy is a plain translation, which
/// is within 1e-9 of its size of the exact aligned copy.
const ALIGNED_TURN_EPSILON: f64 = 1e-9;

/// One sample along a path: where it is, and the direction of travel there as
/// the angle of the path tangent in the XY plane. The point comes from the
/// curve's own arc-length parameterisation and the heading from its derivative,
/// not from differences between neighbouring samples.
#[derive(Clone, Copy)]
struct PathSample {
    point: DVec3,
    heading: f64,
}

/// `angle` wrapped into `[−π, π)`.
fn wrap_to_half_turn(angle: f64) -> f64 {
    (angle + FPI).rem_euclid(FTAU) - FPI
}

/// `count` samples spaced evenly **by distance** along `entity`.
///
/// By distance, not by parameter. The two agree on a line, a circle and a
/// circular arc, which is how a per-type version got away with confusing
/// them; on an ellipse or a spline they do not, and copies laid out at even
/// parameters bunch up wherever the parameter runs slow. The path's own OCS
/// is honoured too, so an arc carrying a mirrored normal is walked along the
/// side it is drawn on.
///
/// `None` when `entity` is not a path that can be walked: it has no curve (a
/// point, text, a dimension), or its length is not finite (a ray or a
/// construction line) or is zero. Nothing is sampled for such a path, rather
/// than copies stacked on one point.
fn path_samples(entity: &EntityType, count: usize) -> Option<Vec<PathSample>> {
    if count == 0 {
        return Some(Vec::new());
    }
    let curve = entity_curve(entity)?;
    let total = curve.length();
    if !total.is_finite() || total <= 0.0 {
        return None;
    }
    // A closed path has no far end to stop short of, so the last copy must
    // not land on top of the first.
    let steps = if curve.is_closed() {
        count as f64
    } else {
        (count - 1).max(1) as f64
    };
    Some(
        (0..count)
            .map(|i| {
                let t = curve.parameter_at_distance(total * (i as f64 / steps));
                let p = curve.point_at(t);
                let d = curve.tangent_at(t);
                PathSample {
                    point: DVec3::new(p[0], p[1], p[2]),
                    heading: d[1].atan2(d[0]),
                }
            })
            .collect(),
    )
}

/// Samples at the distances `from_base` measured along `entity` from the end
/// nearest `base` (AutoCAD's base point of a path array is that end). `None`
/// when the path has no length, or when an item falls beyond an open path's
/// far end (the items do not fit).
fn path_samples_from(entity: &EntityType, base: DVec3, distances: &[f64]) -> Option<Vec<PathSample>> {
    let curve = entity_curve(entity)?;
    let total = curve.length();
    if !total.is_finite() || total <= 0.0 {
        return None;
    }
    let closed = curve.is_closed();
    let start = curve.point_at(curve.parameter_at_distance(0.0));
    let end = curve.point_at(curve.parameter_at_distance(total));
    let start = DVec3::new(start[0], start[1], start[2]);
    let end = DVec3::new(end[0], end[1], end[2]);
    let reversed = !closed && base.distance_squared(end) < base.distance_squared(start);
    let mut samples = Vec::with_capacity(distances.len());
    for &distance in distances {
        let along = if closed {
            distance.rem_euclid(total)
        } else if distance <= total + 1e-9 {
            distance.max(0.0)
        } else {
            return None;
        };
        let measured = if reversed { total - along } else { along };
        let t = curve.parameter_at_distance(measured);
        let p = curve.point_at(t);
        let d = curve.tangent_at(t);
        let mut heading = d[1].atan2(d[0]);
        if reversed {
            heading = wrap_to_half_turn(heading + FPI);
        }
        samples.push(PathSample {
            point: DVec3::new(p[0], p[1], p[2]),
            heading,
        });
    }
    Some(samples)
}

/// The heading of the path at its end nearest `base`, the direction an aligned
/// array item of the origin is measured from. `None` for a path with no length.
pub(crate) fn path_start_heading(entity: &EntityType, base: DVec3) -> Option<f64> {
    path_samples_from(entity, base, &[0.0])?
        .first()
        .map(|sample| sample.heading)
}

/// The most items a Measure path array of `spacing` fits on an open path: one at
/// each end and one every `spacing` between. `None` on a closed path or for a
/// spacing that is not positive; AutoCAD's count on a closed path is not measured.
pub(crate) fn path_max_items(entity: &EntityType, spacing: f64) -> Option<u32> {
    let curve = entity_curve(entity)?;
    let total = curve.length();
    if curve.is_closed() || !total.is_finite() || total <= 0.0 || !(spacing > 0.0) {
        return None;
    }
    let steps = (total / spacing + 1e-9).floor();
    let count = steps + 1.0;
    (count <= MAX_ARRAY_ITEMS as f64).then_some(count as u32)
}

/// The placements of a path array's items, the origin item first, along `entity`
/// from `base`. Each aligned item turns by its heading less `tangent`, the
/// direction the items are oriented to; the origin turns by the start heading less
/// `tangent`. With `tangent` at the start heading the origin is not turned. Used by
/// creation and by regeneration.
pub(crate) fn path_array_placements(
    entity: &EntityType,
    base: DVec3,
    anchor: DVec3,
    items: u32,
    spacing: f64,
    align: bool,
    tangent: f64,
    stacking: crate::scene::array_assoc::Stacking,
) -> Option<Vec<crate::scene::array_assoc::ArrayPlacement>> {
    let distances: Vec<f64> = (0..items).map(|k| f64::from(k) * spacing).collect();
    let samples = path_samples_from(entity, base, &distances)?;
    let poses: Vec<(f64, DVec3)> = samples
        .iter()
        .map(|sample| {
            let turn = if align {
                wrap_to_half_turn(sample.heading - tangent)
            } else {
                0.0
            };
            (turn, sample.point)
        })
        .collect();
    Some(crate::scene::array_assoc::path_placements_at(
        &poses, anchor, stacking,
    ))
}

/// The transforms that carry the origin item along the path, one per item after
/// the origin. Aligned items turn with the path tangent: the rigid motion
/// `x' = p + R(x - p0)`, a pure rotation by the tangent change about its fixed
/// point. Without alignment, or on a straight stretch, an item is a translation.
fn path_motions(samples: &[PathSample], align: bool) -> Vec<EntityTransform> {
    let Some((first, rest)) = samples.split_first() else {
        return vec![];
    };
    rest.iter()
        .map(|sample| {
            let turn = if align {
                wrap_to_half_turn(sample.heading - first.heading)
            } else {
                0.0
            };
            if turn.abs() < ALIGNED_TURN_EPSILON {
                EntityTransform::Translate(sample.point - first.point)
            } else {
                EntityTransform::Rotate {
                    center: rigid_center(first.point, sample.point, turn),
                    axis: DVec3::Z,
                    angle_rad: turn,
                }
            }
        })
        .collect()
}

/// Fixed point of the rigid motion `x' = pi + R(dth)·(x - p0)`; rotating an
/// entity by `dth` about this point reproduces that motion exactly.
fn rigid_center(p0: DVec3, pi: DVec3, dth: f64) -> DVec3 {
    let (s, c) = dth.sin_cos();
    // b = pi - R·p0
    let bx = pi.x - (c * p0.x - s * p0.y);
    let by = pi.y - (s * p0.x + c * p0.y);
    // c = (I - R)^{-1} · b,  with (I-R)^{-1} = 1/(2(1-c)) [[1-c, -s],[s, 1-c]].
    // 1 - cos is taken as 2 sin²(dth/2): the subtraction loses every digit
    // for a small turn, which would put the centre at infinity.
    let one_c = 2.0 * (0.5 * dth).sin().powi(2);
    let det = 2.0 * one_c;
    DVec3::new(
        (one_c * bx - s * by) / det,
        (s * bx + one_c * by) / det,
        p0.z,
    )
}

// ── ARRAYPATH command ──────────────────────────────────────────────────────
//
// The path curve is picked; the array is made at once with AutoCAD's defaults
// (6 items, 1.5 times the source width apart, measured from the path end nearest
// the pick). With Associative Yes it continues at the grip-edit prompt.

/// The spacing that divides `entity`'s length evenly over `items` items: the
/// first and last items sit at the two ends of an open path, and on a closed
/// path each item takes an equal share of the loop. `None` for a path without
/// a finite length or with fewer than two items. (M3-015)
pub(crate) fn divided_spacing(entity: &EntityType, items: u32) -> Option<f64> {
    let curve = entity_curve(entity)?;
    let total = curve.length();
    if !total.is_finite() || total <= 0.0 || items < 2 {
        return None;
    }
    let steps = if curve.is_closed() { items } else { items - 1 };
    Some(total / f64::from(steps))
}

/// The path array of `count` items along `path_entity`, from its end nearest
/// `pick`: one associative array, or copies with Associative No. Measure places
/// the items `spacing` apart; Divide (`divide`) shares the whole path between
/// them and ignores `spacing`.
pub(crate) fn path_array_with(
    handles: &[Handle],
    path_entity: &EntityType,
    pick: DVec3,
    associative: bool,
    count: u32,
    spacing: f64,
    row_spacing: f64,
    divide: bool,
    maintain_z: bool,
) -> CmdResult {
    if !array_items_within_limit(&[u64::from(count)]) {
        return array_limit_error();
    }
    if !maintain_z && !path_lies_in_xy_plane(path_entity) {
        return CmdResult::ReportError(
            crate::t!("ARRAYPATH: Z direction No needs a path in the XY plane.").into_owned(),
        );
    }
    let spacing = if divide {
        match divided_spacing(path_entity, count) {
            Some(spacing) => spacing,
            None => {
                return CmdResult::ReportError(
                    crate::t!("ARRAYPATH: Divide needs a path with a length and at least two items.")
                        .into_owned(),
                )
            }
        }
    } else {
        spacing
    };
    let distances: Vec<f64> = (0..count).map(|k| f64::from(k) * spacing).collect();
    let Some(samples) = path_samples_from(path_entity, pick, &distances) else {
        return CmdResult::ReportError(
            crate::t!("ARRAYPATH: the items do not fit along the path; the path is too short for the spacing.")
                .into_owned(),
        );
    };
    let base = samples.first().map_or(pick, |sample| sample.point);
    if !associative {
        let transforms = path_motions(&samples, true);
        if transforms.is_empty() {
            return CmdResult::Cancel;
        }
        return CmdResult::BatchCopy(handles.to_vec(), transforms);
    }
    // At creation the tangent direction is the path's own direction at its start,
    // so the origin item is not turned.
    let Some(tangent) = samples.first().map(|sample| sample.heading) else {
        return CmdResult::ReportError(
            crate::t!("ARRAYPATH: the path cannot carry the items along its length.").into_owned(),
        );
    };
    let params = ArrayParams::Path {
        items: count,
        item_spacing: spacing,
        rows: 1,
        row_spacing,
        row_elevation: 0.0,
        levels: 1,
        level_spacing: 1.0,
        align_items: true,
        divide,
        maintain_z,
        tangent,
        path: path_entity.common().handle,
    };
    // AutoCAD keeps a path array's INSERT at the origin, with an identity transform and
    // item offsets measured from there (its own reference file), so the anchor is the
    // origin and the items carry their full positions.
    let anchor = DVec3::ZERO;
    let Some(placements) = path_array_placements(
        path_entity,
        base,
        anchor,
        count,
        spacing,
        true,
        tangent,
        params.stacking(),
    ) else {
        return CmdResult::ReportError(
            crate::t!("ARRAYPATH: the path cannot carry the items along its length.").into_owned(),
        );
    };
    CmdResult::CreateAssociativeArray {
        command: "ARRAYPATH",
        sources: handles.to_vec(),
        layout: ArrayLayout {
            params,
            base,
            anchor,
            placements,
        },
    }
}

/// Whether `path` lies in the XY plane, the only plane whose Z direction the
/// items can be turned to with Z direction No.
pub(crate) fn path_lies_in_xy_plane(path: &EntityType) -> bool {
    crate::entities::curve::entity_curve(path).is_some_and(|curve| curve.plane.is_xy_aligned())
}

/// The path array made from the sources along `path_entity`, at AutoCAD's
/// defaults: 6 items, 1.5 times the source width apart.
pub(crate) fn path_array_result(
    handles: &[Handle],
    entities: &[EntityType],
    path_entity: &EntityType,
    pick: DVec3,
    associative: bool,
    items: u32,
    divide: bool,
    maintain_z: bool,
) -> CmdResult {
    let Some(extent) = source_extent(entities) else {
        return CmdResult::ReportError(
            crate::t!("ARRAYPATH: the selected objects have no extent to array.").into_owned(),
        );
    };
    path_array_with(
        handles,
        path_entity,
        pick,
        associative,
        items,
        default_spacing(extent.width),
        default_spacing(extent.height),
        divide,
        maintain_z,
    )
}

/// The ARRAYPATH prompts that come before the path is picked.
#[derive(Debug, Clone, Copy, PartialEq)]
enum PathStep {
    /// Select the path curve (Method and Items are options here).
    Path,
    /// Method: Divide or Measure.
    Method,
    /// Items: the number of items.
    Items,
    /// Z direction: whether the items keep the source's Z direction.
    ZDirection,
}

/// ARRAYPATH: the path curve is picked, then the array is made at once. Method
/// (Divide or Measure) and Items are asked before the pick, at AutoCAD's
/// defaults: Measure and 6 items.
pub struct ArrayPathCommand {
    handles: Vec<Handle>,
    entities: Vec<EntityType>,
    all_entities: Vec<EntityType>,
    associative: bool,
    step: PathStep,
    items: u32,
    divide: bool,
    /// Z direction: `true` (AutoCAD's default) keeps the source's Z direction.
    maintain_z: bool,
}

impl ArrayPathCommand {
    pub fn new(handles: Vec<Handle>, all_entities: Vec<EntityType>) -> Self {
        Self {
            handles,
            entities: Vec::new(),
            all_entities,
            associative: defaults::get_array_associative(),
            step: PathStep::Path,
            items: PATH_DEFAULT_ITEMS,
            divide: false,
            maintain_z: true,
        }
    }

    /// The command for `entities` as the sources.
    pub(crate) fn with_sources(mut self, entities: &[EntityType]) -> Self {
        self.entities = entities.to_vec();
        self
    }
}

impl CadCommand for ArrayPathCommand {
    fn name(&self) -> &'static str {
        "ARRAYPATH"
    }

    fn prompt(&self) -> String {
        match self.step {
            PathStep::Path => crate::tf!("ARRAYPATH  Select path curve or [Method/Items]:").into_owned(),
            PathStep::Method => crate::tf!("ARRAYPATH  Enter method [Divide/Measure] <Measure>:").into_owned(),
            PathStep::Items => {
                let items = self.items;
                crate::tf!("ARRAYPATH  Enter number of items <{items}>:", items = items)
                    .into_owned()
            }
            PathStep::ZDirection => {
                crate::tf!("ARRAYPATH  Maintain Z direction of items? [Yes/No] <Yes>:").into_owned()
            }
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        match self.step {
            PathStep::Path => vec![
                CmdOption::new("Method", "M"),
                CmdOption::new("Items", "I"),
                CmdOption::new("Z direction", "Z"),
            ],
            PathStep::Method => vec![CmdOption::new("Divide", "D"), CmdOption::new("Measure", "M")],
            PathStep::Items | PathStep::ZDirection => Vec::new(),
        }
    }

    fn needs_entity_pick(&self) -> bool {
        true
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let typed = text.trim().to_ascii_uppercase();
        match (self.step, typed.as_str()) {
            (PathStep::Path, "M" | "METHOD") => {
                self.step = PathStep::Method;
                Some(CmdResult::NeedPoint)
            }
            (PathStep::Path, "I" | "ITEMS") => {
                self.step = PathStep::Items;
                Some(CmdResult::NeedPoint)
            }
            (PathStep::Path, "Z" | "Z DIRECTION") => {
                self.step = PathStep::ZDirection;
                Some(CmdResult::NeedPoint)
            }
            (PathStep::ZDirection, "") => {
                self.step = PathStep::Path;
                Some(CmdResult::NeedPoint)
            }
            (PathStep::ZDirection, "Y" | "YES") => {
                self.maintain_z = true;
                self.step = PathStep::Path;
                Some(CmdResult::NeedPoint)
            }
            (PathStep::ZDirection, "N" | "NO") => {
                self.maintain_z = false;
                self.step = PathStep::Path;
                Some(CmdResult::NeedPoint)
            }
            (PathStep::ZDirection, _) => Some(CmdResult::ReportError(
                crate::tf!("Enter Yes or No.").into_owned(),
            )),
            (PathStep::Method, "D" | "DIVIDE") => {
                self.divide = true;
                self.step = PathStep::Path;
                Some(CmdResult::NeedPoint)
            }
            (PathStep::Method, "" | "M" | "MEASURE") => {
                self.divide = false;
                self.step = PathStep::Path;
                Some(CmdResult::NeedPoint)
            }
            (PathStep::Method, _) => Some(CmdResult::ReportError(
                crate::tf!("Enter Divide or Measure.").into_owned(),
            )),
            (PathStep::Items, "") => {
                self.step = PathStep::Path;
                Some(CmdResult::NeedPoint)
            }
            (PathStep::Items, _) => {
                let Ok(count) = typed.parse::<u32>() else {
                    return Some(CmdResult::ReportError(crate::tf!(
                        "ARRAYPATH: \"{typed}\" is not a number of items; enter a whole number from 2 up.", typed = typed
                    ).into_owned()));
                };
                if count < 2 {
                    return Some(CmdResult::ReportError(
                        crate::t!("ARRAYPATH: an array needs at least two items.").into_owned(),
                    ));
                }
                if !array_items_within_limit(&[u64::from(count)]) {
                    return Some(array_limit_error());
                }
                self.items = count;
                self.step = PathStep::Path;
                Some(CmdResult::NeedPoint)
            }
            _ => None,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            // Enter takes the default at each of these prompts.
            PathStep::Method => {
                self.divide = false;
                self.step = PathStep::Path;
                CmdResult::NeedPoint
            }
            PathStep::Items | PathStep::ZDirection => {
                self.step = PathStep::Path;
                CmdResult::NeedPoint
            }
            PathStep::Path => CmdResult::Cancel,
        }
    }

    fn dyn_field(&self) -> crate::command::DynField {
        crate::command::DynField::Point
    }

    fn on_entity_pick(&mut self, handle: Handle, pt: DVec3) -> CmdResult {
        if handle.is_null() || self.handles.contains(&handle) {
            return CmdResult::NeedPoint;
        }
        let Some(entity) = self
            .all_entities
            .iter()
            .find(|e| e.common().handle == handle)
            .cloned()
        else {
            return CmdResult::NeedPoint;
        };
        if path_samples(&entity, 2).is_none() {
            return CmdResult::ReportError(
                crate::t!(
                    "ARRAYPATH: that object is not a path to array along; pick a line, arc, circle, ellipse, polyline or spline."
                )
                .into_owned(),
            );
        }
        path_array_result(
            &self.handles,
            &self.entities,
            &entity,
            pt,
            self.associative,
            self.items,
            self.divide,
            self.maintain_z,
        )
    }

    fn on_hover_entity(&mut self, handle: Handle, _pt: DVec3) -> Vec<WireModel> {
        if handle.is_null() || self.handles.contains(&handle) {
            return vec![];
        }
        if let Some(entity) = self
            .all_entities
            .iter()
            .find(|e| e.common().handle == handle)
        {
            if let Some(samples) = path_samples(entity, 64).filter(|s| s.len() >= 2) {
                return vec![WireModel::solid_f64(
                    "arraypath_hover".into(),
                    samples
                        .iter()
                        .map(|s| s.point.to_array())
                        .collect(),
                    WireModel::PREVIEW,
                    false,
                )];
            }
        }
        vec![]
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

// ── 3D Rectangular Array ──────────────────────────────────────────────────

/// ARRAY3D — rectangular array in X (columns), Z (rows in drawing plane), Y (levels up).
/// Prompts: rows → cols → levels → row spacing → col spacing → level spacing
#[derive(Debug, Clone, Copy)]
enum Array3DStep {
    Rows,
    Cols {
        rows: u32,
    },
    Levels {
        rows: u32,
        cols: u32,
    },
    RowSp {
        rows: u32,
        cols: u32,
        levels: u32,
    },
    ColSp {
        rows: u32,
        cols: u32,
        levels: u32,
        row_sp: f64,
    },
    LvlSp {
        rows: u32,
        cols: u32,
        levels: u32,
        row_sp: f64,
        col_sp: f64,
    },
}

pub struct Array3DCommand {
    handles: Vec<Handle>,
    step: Array3DStep,
}

impl Array3DCommand {
    pub fn new(handles: Vec<Handle>) -> Self {
        Self {
            handles,
            step: Array3DStep::Rows,
        }
    }

    fn build_transforms(
        rows: u32,
        cols: u32,
        levels: u32,
        row_sp: f64,
        col_sp: f64,
        lvl_sp: f64,
    ) -> Vec<EntityTransform> {
        let mut t = Vec::new();
        for l in 0..levels {
            for r in 0..rows {
                for c in 0..cols {
                    if l == 0 && r == 0 && c == 0 {
                        continue;
                    }
                    // Drawing plane is world XY: X = col dir, Y = row dir,
                    // Z = level (elevation).
                    t.push(EntityTransform::Translate(DVec3::new(
                        col_sp * c as f64,
                        row_sp * r as f64,
                        lvl_sp * l as f64,
                    )));
                }
            }
        }
        t
    }
}

impl CadCommand for Array3DCommand {
    fn name(&self) -> &'static str {
        "ARRAY3D"
    }

    fn prompt(&self) -> String {
        match self.step {
            Array3DStep::Rows => t!("ARRAY3D  Enter row count:").into_owned(),
            Array3DStep::Cols { rows } => {
                t!("ARRAY3D  Enter column count  [%{rows} rows]:", rows = rows).into_owned()
            }
            Array3DStep::Levels { rows, cols } => t!(
                "ARRAY3D  Enter level count  [%{rows}×%{cols}]:",
                rows = rows,
                cols = cols
            )
            .into_owned(),
            Array3DStep::RowSp { rows, cols, levels } => t!(
                "ARRAY3D  Row spacing  [%{rows}×%{cols}×%{levels}]:",
                rows = rows,
                cols = cols,
                levels = levels
            )
            .into_owned(),
            Array3DStep::ColSp {
                rows,
                cols,
                levels,
                row_sp,
            } => {
                let rs = format!("{:.0}", row_sp);
                t!(
                    "ARRAY3D  Column spacing  [%{rows}×%{cols}×%{levels}, row=%{rs}]:",
                    rows = rows,
                    cols = cols,
                    levels = levels,
                    rs = rs
                )
                .into_owned()
            }
            Array3DStep::LvlSp {
                rows,
                cols,
                levels,
                row_sp,
                col_sp,
            } => {
                let rs = format!("{:.0}", row_sp);
                let cs = format!("{:.0}", col_sp);
                t!(
                    "ARRAY3D  Level spacing  [%{rows}×%{cols}×%{levels}, r=%{rs} c=%{cs}]:",
                    rows = rows,
                    cols = cols,
                    levels = levels,
                    rs = rs,
                    cs = cs
                )
                .into_owned()
            }
        }
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn dyn_field(&self) -> crate::command::DynField {
        crate::command::DynField::Scalar
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let t = text.trim().replace(',', ".");
        let t = t.as_str();
        // An empty entry takes the prompt's default; anything else must be read.
        let count = |default: u32| -> Result<u32, CmdResult> {
            if t.is_empty() {
                Ok(default)
            } else {
                parse_array_count(t, 1).ok_or_else(|| array_count_error(1))
            }
        };
        let spacing = || -> Result<f64, CmdResult> {
            if t.is_empty() {
                Ok(1.0)
            } else {
                crate::entities::common::parse_typed_length(t).ok_or_else(array_spacing_error)
            }
        };
        match self.step {
            Array3DStep::Rows => {
                let v = match count(2) {
                    Ok(v) => v,
                    Err(error) => return Some(error),
                };
                if !array_items_within_limit(&[v as u64]) {
                    return Some(array_limit_error());
                }
                self.step = Array3DStep::Cols { rows: v };
                Some(CmdResult::NeedPoint)
            }
            Array3DStep::Cols { rows } => {
                let v = match count(2) {
                    Ok(v) => v,
                    Err(error) => return Some(error),
                };
                if !array_items_within_limit(&[rows as u64, v as u64]) {
                    return Some(array_limit_error());
                }
                self.step = Array3DStep::Levels { rows, cols: v };
                Some(CmdResult::NeedPoint)
            }
            Array3DStep::Levels { rows, cols } => {
                let v = match count(2) {
                    Ok(v) => v,
                    Err(error) => return Some(error),
                };
                if !array_items_within_limit(&[rows as u64, cols as u64, v as u64]) {
                    return Some(array_limit_error());
                }
                self.step = Array3DStep::RowSp {
                    rows,
                    cols,
                    levels: v,
                };
                Some(CmdResult::NeedPoint)
            }
            Array3DStep::RowSp { rows, cols, levels } => {
                let v = match spacing() {
                    Ok(v) => v,
                    Err(error) => return Some(error),
                };
                self.step = Array3DStep::ColSp {
                    rows,
                    cols,
                    levels,
                    row_sp: v,
                };
                Some(CmdResult::NeedPoint)
            }
            Array3DStep::ColSp {
                rows,
                cols,
                levels,
                row_sp,
            } => {
                let v = match spacing() {
                    Ok(v) => v,
                    Err(error) => return Some(error),
                };
                self.step = Array3DStep::LvlSp {
                    rows,
                    cols,
                    levels,
                    row_sp,
                    col_sp: v,
                };
                Some(CmdResult::NeedPoint)
            }
            Array3DStep::LvlSp {
                rows,
                cols,
                levels,
                row_sp,
                col_sp,
            } => {
                let v = match spacing() {
                    Ok(v) => v,
                    Err(error) => return Some(error),
                };
                let transforms = Self::build_transforms(rows, cols, levels, row_sp, col_sp, v);
                Some(CmdResult::BatchCopy(self.handles.clone(), transforms))
            }
        }
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        self.on_text_input("").map_or(CmdResult::NeedPoint, |r| r)
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_preview_wires(&mut self, _pt: DVec3) -> Vec<WireModel> {
        vec![]
    }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["ARRAY3D", "3DARRAY"] });

#[cfg(test)]
mod item_limit_tests {
    use super::*;

    #[test]
    fn item_limit_counts_every_dimension_without_overflow() {
        assert!(array_items_within_limit(&[MAX_ARRAY_ITEMS]));
        assert!(!array_items_within_limit(&[MAX_ARRAY_ITEMS + 1]));
        assert!(!array_items_within_limit(&[1_000, 1_000]));
        assert!(!array_items_within_limit(&[u32::MAX as u64, u32::MAX as u64, u32::MAX as u64]));
    }

    #[test]
    fn oversized_3d_counts_are_rejected_at_the_prompt() {
        let mut cube = Array3DCommand::new(vec![Handle::new(1)]);
        assert!(matches!(cube.on_text_input("300"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cube.on_text_input("300"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cube.on_text_input("2"), Some(CmdResult::ReportError(_))));
    }
}

#[cfg(test)]
mod path_array_tests {
    use super::*;
    use codec::entities::{Arc as ArcEnt, Line as LineEnt, Ray as RayEnt};
    use codec::types::Vector3;
    use std::f64::consts::FRAC_PI_2;

    fn line(handle: u64, from: (f64, f64), to: (f64, f64)) -> EntityType {
        let mut line = LineEnt::new();
        line.common.handle = Handle::new(handle);
        line.start = Vector3::new(from.0, from.1, 0.0);
        line.end = Vector3::new(to.0, to.1, 0.0);
        EntityType::Line(line)
    }

    /// Counter-clockwise arc of `radius` about the origin from `start` to `end`.
    fn arc(handle: u64, radius: f64, start: f64, end: f64) -> EntityType {
        let mut arc = ArcEnt::new();
        arc.common.handle = Handle::new(handle);
        arc.radius = radius;
        arc.start_angle = start;
        arc.end_angle = end;
        EntityType::Arc(arc)
    }

    /// The point `p` under a copy transform, as the document applies it.
    fn apply(transform: &EntityTransform, p: DVec3) -> DVec3 {
        match transform {
            EntityTransform::Translate(delta) => p + *delta,
            EntityTransform::Rotate { center, angle_rad, .. } => {
                let (s, c) = angle_rad.sin_cos();
                let r = p - *center;
                *center + DVec3::new(c * r.x - s * r.y, s * r.x + c * r.y, r.z)
            }
            _ => panic!("unexpected transform for a path copy"),
        }
    }

    /// Copies of a source line lie on the path at each sample, with their
    /// direction equal to the exact path tangent there, not a difference of
    /// sampled points.
    #[test]
    fn path_copies_on_an_arc_have_exact_tangents() {
        let source = line(1, (10.0, 0.0), (10.0, 1.0));
        let path = arc(2, 10.0, 0.0, FRAC_PI_2);
        let spacing = 10.0 * FRAC_PI_2 / 4.0;
        let result = path_array_with(
            &[Handle::new(1)],
            &path,
            DVec3::new(10.0, 0.0, 0.0),
            false,
            5,
            spacing,
            0.0,
            false,
            true,
        );
        let CmdResult::BatchCopy(_, transforms) = result else {
            panic!("expected path copies");
        };
        assert_eq!(transforms.len(), 4, "five items include the original");
        let EntityType::Line(source) = source else {
            unreachable!();
        };
        for (k, transform) in transforms.iter().enumerate() {
            let phi = (k + 1) as f64 * FRAC_PI_2 / 4.0;
            let start = apply(transform, DVec3::new(source.start.x, source.start.y, 0.0));
            let end = apply(transform, DVec3::new(source.end.x, source.end.y, 0.0));
            let radius = start.x.hypot(start.y);
            assert!((radius - 10.0).abs() <= 1e-9, "copy {k} off the arc: radius {radius}");
            let on_sample = (start.x - 10.0 * phi.cos()).abs() <= 1e-9
                && (start.y - 10.0 * phi.sin()).abs() <= 1e-9;
            assert!(on_sample, "copy {k} not at the sample angle {phi}: {start:?}");
            let direction = (end - start).normalize();
            let tangent = DVec3::new(-phi.sin(), phi.cos(), 0.0);
            assert!(
                (direction - tangent).length() <= 1e-9,
                "copy {k} direction {direction:?} is not the exact tangent {tangent:?}"
            );
        }
    }

    /// A path with no curve to walk (a point), or an unbounded one (a ray),
    /// is refused with a message and nothing is made.
    #[test]
    fn path_array_refuses_an_unsupported_path() {
        let source = line(1, (0.0, 0.0), (1.0, 0.0));
        let mut ray = RayEnt::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(1.0, 0.0, 0.0));
        ray.common.handle = Handle::new(3);
        let mut point = codec::entities::Point::new();
        point.common.handle = Handle::new(4);
        for path in [EntityType::Ray(ray), EntityType::Point(point)] {
            let handle = path.common().handle;
            let mut cmd = ArrayPathCommand::new(vec![Handle::new(1)], vec![source.clone(), path]);
            let result = cmd.on_entity_pick(handle, DVec3::ZERO);
            assert!(
                matches!(&result, CmdResult::ReportError(message) if message.contains("ARRAYPATH")),
                "expected an ARRAYPATH message for {handle:?}"
            );
        }
    }

    /// The default path array: 6 items, 1.5 times the source width apart, from the
    /// path start nearest the pick, as one associative array.
    #[test]
    fn path_array_default_is_six_items_one_and_a_half_widths_apart() {
        let source = line(1, (0.0, 0.0), (4.0, 0.0));
        let path = line(2, (0.0, 20.0), (30.0, 20.0));
        let sources = vec![source.clone()];
        let mut cmd = ArrayPathCommand::new(vec![Handle::new(1)], vec![source, path.clone()]).with_sources(&sources);
        let result = cmd.on_entity_pick(Handle::new(2), DVec3::new(15.0, 20.0, 0.0));
        let CmdResult::CreateAssociativeArray { command, layout, .. } = result else {
            panic!("expected one associative array");
        };
        assert_eq!(command, "ARRAYPATH");
        match layout.params {
            ArrayParams::Path { items, item_spacing, .. } => {
                assert_eq!(items, 6);
                assert!((item_spacing - 6.0).abs() <= 1e-9, "1.5 x width 4 is 6, got {item_spacing}");
            }
            _ => panic!("a path array"),
        }
        assert!((layout.base - DVec3::new(0.0, 20.0, 0.0)).length() <= 1e-9);
        assert_eq!(layout.placements.len(), 6);
    }

    /// Items that do not fit on an open path are refused with a message.
    #[test]
    fn path_array_refuses_items_that_do_not_fit() {
        let source = line(1, (0.0, 0.0), (1.0, 0.0));
        let path = line(2, (0.0, 20.0), (30.0, 20.0));
        let result = path_array_with(
            &[Handle::new(1)],
            &path,
            DVec3::new(15.0, 20.0, 0.0),
            true,
            5,
            10.0,
            0.0,
            false,
            true,
        );
        assert!(matches!(result, CmdResult::ReportError(message) if message.contains("do not fit")));
        let _ = source;
    }

    /// ARRAYPATH with Z direction No makes the array on a path in the XY plane and
    /// stores the choice; on a path that rises out of it the same answer is refused
    /// at the pick, and nothing is made (KN1-046).
    #[test]
    fn arraypath_z_direction_no_is_stored_on_a_flat_path_and_refused_on_a_rising_one() {
        let source = line(1, (0.0, 0.0), (4.0, 0.0));
        let flat = line(2, (0.0, 20.0), (30.0, 20.0));
        let sources = vec![source.clone()];
        let mut cmd = ArrayPathCommand::new(vec![Handle::new(1)], vec![source.clone(), flat])
            .with_sources(&sources);
        assert!(matches!(cmd.on_text_input("Z"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_text_input("N"), Some(CmdResult::NeedPoint)));
        let result = cmd.on_entity_pick(Handle::new(2), DVec3::new(15.0, 20.0, 0.0));
        let CmdResult::CreateAssociativeArray { layout, .. } = result else {
            panic!("a path in the XY plane takes Z direction No");
        };
        assert!(matches!(layout.params, ArrayParams::Path { maintain_z: false, .. }));
        assert_eq!(layout.placements.len(), 6);

        let mut rising_line = LineEnt::new();
        rising_line.common.handle = Handle::new(3);
        rising_line.start = Vector3::new(0.0, 20.0, 0.0);
        rising_line.end = Vector3::new(30.0, 20.0, 10.0);
        let rising = EntityType::Line(rising_line);
        let mut cmd = ArrayPathCommand::new(vec![Handle::new(1)], vec![source, rising])
            .with_sources(&sources);
        assert!(matches!(cmd.on_text_input("Z"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_text_input("N"), Some(CmdResult::NeedPoint)));
        let result = cmd.on_entity_pick(Handle::new(3), DVec3::new(15.0, 20.0, 5.0));
        assert!(
            matches!(
                &result,
                CmdResult::ReportError(message)
                    if message.contains("Z direction No needs a path in the XY plane")
            ),
            "a rising path is refused by name"
        );
    }
}

#[cfg(test)]
mod typed_input_tests {
    use super::*;

    #[test]
    fn array3d_count_that_is_not_a_positive_whole_number_reprompts() {
        for text in ["3.5", "abc", "3,0", "0"] {
            let mut cube = Array3DCommand::new(vec![Handle::new(1)]);
            assert!(
                matches!(cube.on_text_input(text), Some(CmdResult::ReportError(_))),
                "{text:?} must be refused with a message"
            );
            assert!(
                matches!(cube.step, Array3DStep::Rows),
                "{text:?} must keep the row-count prompt, not fall back to a default"
            );
        }
    }

    #[test]
    fn array3d_spacing_that_is_not_a_length_reprompts_and_fractions_read() {
        let mut cube = Array3DCommand::new(vec![Handle::new(1)]);
        cube.step = Array3DStep::RowSp {
            rows: 2,
            cols: 2,
            levels: 2,
        };
        assert!(matches!(cube.on_text_input("abc"), Some(CmdResult::ReportError(_))));
        assert!(matches!(cube.step, Array3DStep::RowSp { .. }));
        assert!(matches!(cube.on_text_input("1 1/2"), Some(CmdResult::NeedPoint)));
        assert!(matches!(
            cube.step,
            Array3DStep::ColSp { row_sp, .. } if (row_sp - 1.5).abs() < 1e-12
        ));
    }
}

#[cfg(test)]
mod creation_tests {
    //! ARRAYRECT, ARRAYPOLAR and ARRAYPATH made at once with AutoCAD's GUI
    //! defaults (probed in the AutoCAD 2027 GUI: 4 columns x 3 rows, spacing 1.5
    //! times the source extent, which is 9.0 for a circle of diameter 6).
    use super::*;
    use codec::entities::{Circle, Line as LineEnt};
    use codec::types::Vector3;

    fn circle(handle: u64, centre: (f64, f64), radius: f64) -> EntityType {
        let mut circle = Circle::new();
        circle.common.handle = Handle::new(handle);
        circle.center = Vector3::new(centre.0, centre.1, 0.0);
        circle.radius = radius;
        EntityType::Circle(circle)
    }

    fn line(handle: u64, from: (f64, f64), to: (f64, f64)) -> EntityType {
        let mut line = LineEnt::new();
        line.common.handle = Handle::new(handle);
        line.start = Vector3::new(from.0, from.1, 0.0);
        line.end = Vector3::new(to.0, to.1, 0.0);
        EntityType::Line(line)
    }

    #[test]
    fn rectangular_array_is_made_at_once_with_the_gui_defaults() {
        let sources = vec![circle(1, (0.0, 0.0), 3.0)];
        let result = rectangular_array_result(&[Handle::new(1)], &sources, WorkingPlane::default(), true);
        let CmdResult::CreateAssociativeArray { command, layout, .. } = result else {
            panic!("one associative array");
        };
        assert_eq!(command, "ARRAYRECT");
        assert_eq!(layout.placements.len(), 4 * 3, "four columns of three rows");
        match layout.params {
            ArrayParams::Rectangular {
                columns,
                rows,
                levels,
                column_spacing,
                row_spacing,
                ..
            } => {
                assert_eq!((columns, rows, levels), (4, 3, 1));
                assert!((column_spacing - 9.0).abs() <= 1e-9, "1.5 x 6 is 9, got {column_spacing}");
                assert!((row_spacing - 9.0).abs() <= 1e-9, "1.5 x 6 is 9, got {row_spacing}");
            }
            _ => panic!("a rectangular array"),
        }
        assert!(layout.base.length() <= 1e-9, "the base is the centre of the circle");
    }

    #[test]
    fn rectangular_default_spacing_follows_the_source_extent() {
        let sources = vec![line(1, (0.0, 0.0), (20.0, 6.0))];
        let result = rectangular_array_result(&[Handle::new(1)], &sources, WorkingPlane::default(), true);
        let CmdResult::CreateAssociativeArray { layout, .. } = result else {
            panic!("one associative array");
        };
        match layout.params {
            ArrayParams::Rectangular { row_spacing, column_spacing, .. } => {
                assert!((row_spacing - 9.0).abs() <= 1e-9, "1.5 x 6");
                assert!((column_spacing - 30.0).abs() <= 1e-9, "1.5 x 20");
            }
            _ => panic!("a rectangular array"),
        }
    }

    #[test]
    fn rectangular_array_with_associative_no_is_copies_made_at_once() {
        let sources = vec![circle(1, (0.0, 0.0), 3.0)];
        let result = rectangular_array_result(&[Handle::new(1)], &sources, WorkingPlane::default(), false);
        assert!(matches!(result, CmdResult::BatchCopy(_, ref t) if t.len() == 11));
    }

    #[test]
    fn polar_array_turns_six_items_about_the_centre_with_the_sources_base() {
        let sources = vec![circle(1, (15.0, 5.0), 3.0)];
        let centre = DVec3::ZERO;
        let result = polar_array_result(&[Handle::new(1)], &sources, centre, None, true, DVec3::Z);
        let CmdResult::CreateAssociativeArray { command, layout, .. } = result else {
            panic!("one associative array");
        };
        assert_eq!(command, "ARRAYPOLAR");
        assert_eq!(layout.placements.len(), 6);
        assert!((layout.anchor - centre).length() <= 1e-9);
        assert!((layout.base - DVec3::new(15.0, 5.0, 0.0)).length() <= 1e-9);
        assert!((layout.placements[1].rotation - std::f64::consts::TAU / 6.0).abs() <= 1e-9);
    }

    #[test]
    fn polar_command_takes_a_base_point_then_the_centre() {
        let sources = vec![circle(1, (15.0, 5.0), 3.0)];
        let mut cmd = ArrayPolarCommand::new(vec![Handle::new(1)]).with_sources(&sources);
        assert!(matches!(cmd.on_text_input("B"), Some(CmdResult::NeedPoint)));
        assert!(cmd.prompt().contains("Specify base point"));
        assert!(matches!(cmd.on_point(DVec3::new(10.0, 4.0, 0.0)), CmdResult::NeedPoint));
        let CmdResult::CreateAssociativeArray { layout, .. } = cmd.on_point(DVec3::ZERO) else {
            panic!("the array is made at the centre");
        };
        assert!((layout.base - DVec3::new(10.0, 4.0, 0.0)).length() <= 1e-9);
        assert!(matches!(cmd.on_text_input("A"), Some(CmdResult::NeedPoint)));
        assert!(cmd.prompt().contains("axis of rotation"));
    }

    /// The axis of rotation given by two points turns the copies about that
    /// line (Associative No). The turn runs from the second point toward the
    /// first, as AutoCAD measured, so the transform's axis is `first - second`.
    /// The centre is picked after the axis.
    #[test]
    fn polar_command_turns_copies_about_a_picked_axis() {
        let sources = vec![circle(1, (15.0, 5.0), 3.0)];
        let mut cmd = ArrayPolarCommand::new(vec![Handle::new(1)]).with_sources(&sources);
        cmd.associative = false;
        assert!(matches!(cmd.on_text_input("A"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_point(DVec3::ZERO), CmdResult::NeedPoint));
        assert!(cmd.prompt().contains("second point on axis"));
        assert!(matches!(cmd.on_point(DVec3::X), CmdResult::NeedPoint));
        let CmdResult::BatchCopy(_, transforms) = cmd.on_point(DVec3::ZERO) else {
            panic!("the copies are made at once");
        };
        assert_eq!(transforms.len(), 5);
        assert!(transforms.iter().all(|t| matches!(
            t,
            EntityTransform::Rotate { axis, .. } if (*axis + DVec3::X).length() <= 1e-12
        )));
    }

    /// AutoCAD 2027, measured by the coordinator (Associative No): a circle at
    /// (10,0,0) arrayed 4 items about the axis (0,0,0)-(0,1,0) gives centres
    /// (10,0,0), (0,0,10), (-10,0,0), (0,0,-10), so each item turns by minus its
    /// step about +Y (item 1 at -90 degrees). The copies here are made by the
    /// command's six-item array, which has no item-count step yet, so the same
    /// sign is checked at -60 degrees, through the command's real transforms.
    #[test]
    fn polar_about_a_picked_axis_turns_each_item_the_way_autocad_measured() {
        let sources = vec![circle(1, (10.0, 0.0), 2.0)];
        let mut cmd = ArrayPolarCommand::new(vec![Handle::new(1)]).with_sources(&sources);
        cmd.associative = false;
        assert!(matches!(cmd.on_text_input("A"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_point(DVec3::ZERO), CmdResult::NeedPoint));
        assert!(matches!(cmd.on_point(DVec3::Y), CmdResult::NeedPoint));
        let CmdResult::BatchCopy(_, transforms) = cmd.on_point(DVec3::ZERO) else {
            panic!("the copies are made at once");
        };
        assert_eq!(transforms.len(), 5);
        let mut centres = vec![[10.0, 0.0, 0.0]];
        let mut normals = vec![[0.0, 0.0, 1.0]];
        for transform in &transforms {
            let mut item = sources[0].clone();
            crate::scene::view::dispatch::apply_transform(&mut item, transform);
            let EntityType::Circle(circle) = item else {
                panic!("a circle copy");
            };
            let centre = circle.center_wcs();
            centres.push([centre.x, centre.y, centre.z]);
            normals.push([circle.normal.x, circle.normal.y, circle.normal.z]);
        }
        // Items 0..=5 at 0, -60, -120, -180, -240 and -300 degrees about +Y.
        let (r, s) = (10.0, 3f64.sqrt() / 2.0);
        let want_centres = [
            [r, 0.0, 0.0],
            [r * 0.5, 0.0, r * s],
            [-r * 0.5, 0.0, r * s],
            [-r, 0.0, 0.0],
            [-r * 0.5, 0.0, -r * s],
            [r * 0.5, 0.0, -r * s],
        ];
        let want_normals = [
            [0.0, 0.0, 1.0],
            [-s, 0.0, 0.5],
            [-s, 0.0, -0.5],
            [0.0, 0.0, -1.0],
            [s, 0.0, -0.5],
            [s, 0.0, 0.5],
        ];
        for (k, (got, want)) in centres.iter().zip(want_centres).enumerate() {
            for axis in 0..3 {
                assert!((got[axis] - want[axis]).abs() <= 1e-9, "item {k} centre {got:?} != {want:?}");
            }
        }
        for (k, (got, want)) in normals.iter().zip(want_normals).enumerate() {
            for axis in 0..3 {
                assert!((got[axis] - want[axis]).abs() <= 1e-9, "item {k} normal {got:?} != {want:?}");
            }
        }
    }

    /// X, Y or Z from the axis prompt picks the UCS axis directly.
    #[test]
    fn polar_command_takes_an_axis_letter() {
        let sources = vec![circle(1, (15.0, 5.0), 3.0)];
        let mut cmd = ArrayPolarCommand::new(vec![Handle::new(1)]).with_sources(&sources);
        cmd.associative = false;
        assert!(matches!(cmd.on_text_input("A"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_text_input("Y"), Some(CmdResult::NeedPoint)));
        let CmdResult::BatchCopy(_, transforms) = cmd.on_point(DVec3::ZERO) else {
            panic!("the copies are made at once");
        };
        assert!(transforms.iter().all(|t| matches!(
            t,
            EntityTransform::Rotate { axis, .. } if (*axis - DVec3::Y).length() <= 1e-12
        )));
    }

    /// An associative array turns about any axis: the axis is stored with the array
    /// and every item turns about it (M3-009).
    #[test]
    fn an_associative_polar_array_about_another_axis_stores_the_axis() {
        let sources = vec![circle(1, (15.0, 5.0), 3.0)];
        let mut cmd = ArrayPolarCommand::new(vec![Handle::new(1)]).with_sources(&sources);
        cmd.associative = true;
        assert!(matches!(cmd.on_text_input("A"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_text_input("X"), Some(CmdResult::NeedPoint)));
        let CmdResult::CreateAssociativeArray { layout, .. } = cmd.on_point(DVec3::ZERO) else {
            panic!("an associative array is made about the axis");
        };
        let crate::scene::array_assoc::ArrayParams::Polar { axis, .. } = layout.params else {
            panic!("a polar array");
        };
        assert!((axis - DVec3::X).length() < 1e-12, "{axis:?}");
        assert!(layout
            .placements
            .iter()
            .all(|p| (p.axis - DVec3::X).length() < 1e-12));
    }

    /// Two equal axis points give no direction and are refused; the prompt stays.
    #[test]
    fn coincident_axis_points_are_refused_and_the_prompt_stays() {
        let sources = vec![circle(1, (15.0, 5.0), 3.0)];
        let mut cmd = ArrayPolarCommand::new(vec![Handle::new(1)]).with_sources(&sources);
        assert!(matches!(cmd.on_text_input("A"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_point(DVec3::ONE), CmdResult::NeedPoint));
        let CmdResult::ReportError(message) = cmd.on_point(DVec3::ONE) else {
            panic!("equal axis points are refused");
        };
        assert!(message.contains("must differ"), "{message}");
        assert!(matches!(cmd.step, PolarStep::AxisSecond(_)));
    }
}
