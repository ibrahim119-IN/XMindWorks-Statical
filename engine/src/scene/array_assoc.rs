//! Associative arrays: the ARRAYRECT, ARRAYPOLAR and ARRAYPATH objects that
//! AutoCAD keeps as one editable array (Associative Yes). Stored the way AutoCAD
//! 2027 writes them (probed in DXF):
//! - `*U<n>`, an anonymous block with the source objects, stored relative to the
//!   array's base point;
//! - `*U<m>`, an anonymous block with one INSERT of `*U<n>` per item (the origin
//!   item first), each at its offset from the anchor and turned by its rotation;
//! - one model-space INSERT of `*U<m>` at the anchor: the array the user sees and
//!   selects;
//! - the network: an action owned by the owner's network, which hangs under the
//!   owner's extension dictionary (`ACAD_ASSOCNETWORK`) and the root network
//!   under the named objects dictionary, as the constraint networks do. The
//!   action holds an array action body (parameter block name, item records,
//!   transform), dependencies on the two blocks, the INSERT and the path curve,
//!   and the action values (Rows, Items, spacings, ...).
//!
//! World placement of item `i` is `anchor + offset_i + R_i (x - base)` for a
//! source point `x`. The base point is `anchor + offset` of the origin item.

use codec::entities::{Block, BlockEnd, Insert};
use codec::objects::{
    AssocAction, AssocActionBody, AssocActionDependency, AssocActionParam, AssocArrayActionBody,
    AssocArrayItem, AssocArrayModifyActionBody, AssocCurveValue, AssocDependency,
    AssocEdgeActionParam, AssocEvalValue, AssocEvalVariant, AssocNetwork,
    AssocSingleDependencyActionParam, AssocSubcurveKind, AssocValueParam, AssocValueParamVariable,
    AssocVertexActionParam, AssociativeData, AssociativeObject, Dictionary, ObjectType,
};
use codec::tables::BlockRecord;
use codec::types::{Handle, Transform, Vector3};
use codec::EntityType;
use glam::DVec3;

use super::dwg_native_constraints::{
    ensure_global_network_dictionary, native_scope_network_handle,
};
use super::Scene;
use crate::command::EntityTransform;
use crate::modules::draw::modify::refedit::insert_placement;

/// Test seam: makes one item INSERT of an array build fail, so the failure path of
/// creation and regeneration runs through the real commands (M3-008).
#[cfg(test)]
pub(crate) mod item_insert_failure {
    use std::cell::Cell;

    thread_local! {
        static FAIL_AT: Cell<Option<usize>> = const { Cell::new(None) };
        static CALLS: Cell<usize> = const { Cell::new(0) };
    }

    /// The next array build fails at its `index`-th item INSERT (0 is the first).
    pub(crate) fn fail_at(index: usize) {
        FAIL_AT.with(|c| c.set(Some(index)));
        CALLS.with(|c| c.set(0));
    }

    /// Counts one item INSERT and says whether this one is the injected failure.
    pub(super) fn next_fails() -> bool {
        let call = CALLS.with(|c| {
            let n = c.get();
            c.set(n + 1);
            n
        });
        if FAIL_AT.with(Cell::get) == Some(call) {
            FAIL_AT.with(|c| c.set(None));
            return true;
        }
        false
    }
}

/// The network key AutoCAD uses for an owner's associative networks.
const NETWORK_KEY: &str = "ACAD_ASSOCNETWORK";

/// Parameter block class names AutoCAD writes into the action body.
const RECT_PARAMETERS: &str = "AcDbAssocArrayRectangularParameters";
const POLAR_PARAMETERS: &str = "AcDbAssocArrayPolarParameters";
const PATH_PARAMETERS: &str = "AcDbAssocArrayPathParameters";

/// The three array types ARRAYRECT, ARRAYPOLAR and ARRAYPATH create.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayKind {
    Rectangular,
    Polar,
    Path,
}

/// Where one item goes, relative to the array's anchor and base point.
#[derive(Debug, Clone, PartialEq)]
pub struct ArrayPlacement {
    /// AutoCAD's item index: `[column, row, level]` for a rectangular array,
    /// `[item, row, level]` for polar and path arrays.
    pub location: [i32; 3],
    /// Rotation of the item about `axis`, in radians.
    pub rotation: f64,
    /// The axis `rotation` turns about: the UCS Z, or a polar array's axis of rotation.
    pub axis: DVec3,
    /// Item offset in the anchor frame (the item INSERT point).
    pub offset: DVec3,
}

/// The rows and levels stacked on each item of an array: AutoCAD's row and
/// level counts and spacings, and the elevation increment per row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stacking {
    pub rows: u32,
    pub row_spacing: f64,
    pub row_elevation: f64,
    pub levels: u32,
    pub level_spacing: f64,
}

/// The parameters ARRAYEDIT shows and edits, one set per array type. Each set
/// is written to the action's values under AutoCAD's names.
#[derive(Debug, Clone, PartialEq)]
pub enum ArrayParams {
    Rectangular {
        columns: u32,
        rows: u32,
        levels: u32,
        column_spacing: f64,
        row_spacing: f64,
        row_elevation: f64,
        level_spacing: f64,
        /// Direction of the column axis in the XY plane, radians.
        angle: f64,
    },
    Polar {
        items: u32,
        /// Total angle filled by the items, radians (negative for clockwise).
        fill_angle: f64,
        rows: u32,
        row_spacing: f64,
        row_elevation: f64,
        levels: u32,
        level_spacing: f64,
        /// Whether each item turns with the array (ROTate items).
        rotate_items: bool,
        /// The axis of rotation the items turn about, a unit vector; the UCS Z
        /// for an array made without an axis.
        axis: DVec3,
    },
    Path {
        items: u32,
        /// Distance between neighbouring items along the path. For a divided
        /// array this is the spacing the divide gave at the last regeneration.
        item_spacing: f64,
        rows: u32,
        row_spacing: f64,
        row_elevation: f64,
        levels: u32,
        level_spacing: f64,
        align_items: bool,
        /// Method Divide: the items share the whole path evenly, so the spacing
        /// follows the path length and the item count. Measure (false) keeps
        /// `item_spacing`.
        divide: bool,
        /// Z direction: `true` keeps the source's Z direction for the items (AutoCAD's
        /// MaintainZ); `false` turns the items to the path's own Z direction, which
        /// only a path in the XY plane allows.
        maintain_z: bool,
        /// The tangent direction the aligned items are oriented to, an absolute
        /// angle in radians (AutoCAD's TangentOrientationAngle). At the path's start
        /// heading the origin item is not turned.
        tangent: f64,
        /// The path curve the items follow.
        path: Handle,
    },
}

/// Everything a command decides about an array: its parameters, the base
/// point, the anchor, and the item placements.
#[derive(Debug, Clone, PartialEq)]
pub struct ArrayLayout {
    pub params: ArrayParams,
    pub base: DVec3,
    pub anchor: DVec3,
    /// One placement per item, the origin item first.
    pub placements: Vec<ArrayPlacement>,
}

/// An existing associative array, read back from the drawing.
#[derive(Debug, Clone)]
pub struct ArrayRecord {
    pub insert: Handle,
    pub action: Handle,
    pub body: Handle,
    pub network: Handle,
    pub params: ArrayParams,
    pub base: DVec3,
    pub anchor: DVec3,
    pub placements: Vec<ArrayPlacement>,
    /// Anonymous block holding the source objects (`*U<n>`).
    pub source_block: String,
    /// Anonymous block holding the item INSERTs (`*U<m>`).
    pub item_block: String,
    /// Per placement: the item INSERT in the item block.
    pub item_inserts: Vec<Handle>,
    /// Per placement: the anonymous block the item INSERT draws, the source
    /// block or the replacement block of an item REPlace changed.
    pub item_blocks: Vec<String>,
}

impl ArrayKind {
    pub fn parameter_block(self) -> &'static str {
        match self {
            ArrayKind::Rectangular => RECT_PARAMETERS,
            ArrayKind::Polar => POLAR_PARAMETERS,
            ArrayKind::Path => PATH_PARAMETERS,
        }
    }
}

impl ArrayParams {
    /// The rows and levels stacked on each item.
    pub fn stacking(&self) -> Stacking {
        match self {
            ArrayParams::Rectangular {
                rows,
                row_spacing,
                row_elevation,
                levels,
                level_spacing,
                ..
            }
            | ArrayParams::Polar {
                rows,
                row_spacing,
                row_elevation,
                levels,
                level_spacing,
                ..
            }
            | ArrayParams::Path {
                rows,
                row_spacing,
                row_elevation,
                levels,
                level_spacing,
                ..
            } => Stacking {
                rows: *rows,
                row_spacing: *row_spacing,
                row_elevation: *row_elevation,
                levels: *levels,
                level_spacing: *level_spacing,
            },
        }
    }

    pub fn kind(&self) -> ArrayKind {
        match self {
            ArrayParams::Rectangular { .. } => ArrayKind::Rectangular,
            ArrayParams::Polar { .. } => ArrayKind::Polar,
            ArrayParams::Path { .. } => ArrayKind::Path,
        }
    }

    /// Total item count, the origin item included.
    pub fn item_count(&self) -> u64 {
        match self {
            ArrayParams::Rectangular {
                columns,
                rows,
                levels,
                ..
            } => u64::from(*columns) * u64::from(*rows) * u64::from(*levels),
            ArrayParams::Polar {
                items,
                rows,
                levels,
                ..
            }
            | ArrayParams::Path {
                items,
                rows,
                levels,
                ..
            } => u64::from(*items) * u64::from(*rows) * u64::from(*levels),
        }
    }
}

/// `v` turned about the Z axis through the origin by `angle` (radians).
pub fn rotate_z(v: DVec3, angle: f64) -> DVec3 {
    let (s, c) = angle.sin_cos();
    DVec3::new(c * v.x - s * v.y, s * v.x + c * v.y, v.z)
}

/// Placements of a rectangular array. `base_offset` is `base - anchor`; the
/// columns run along the column axis at `angle`, the rows along its
/// perpendicular, and levels up the Z axis (rows also rise by the row
/// elevation). Items are ordered column, row, level, the origin item first.
pub fn rectangular_placements(
    columns: u32,
    column_spacing: f64,
    angle: f64,
    stacking: Stacking,
    base_offset: DVec3,
) -> Vec<ArrayPlacement> {
    let (s, c) = angle.sin_cos();
    let column_axis = DVec3::new(c, s, 0.0);
    let row_axis = DVec3::new(-s, c, 0.0);
    let mut out =
        Vec::with_capacity(columns as usize * stacking.rows as usize * stacking.levels as usize);
    for column in 0..columns {
        for row in 0..stacking.rows {
            for level in 0..stacking.levels {
                let grid = column_axis * (column_spacing * f64::from(column))
                    + row_axis * (stacking.row_spacing * f64::from(row))
                    + DVec3::Z
                        * (stacking.row_elevation * f64::from(row)
                            + stacking.level_spacing * f64::from(level));
                out.push(ArrayPlacement {
                    location: [column as i32, row as i32, level as i32],
                    rotation: 0.0,
                    axis: DVec3::Z,
                    offset: base_offset + grid,
                });
            }
        }
    }
    out
}

/// `v` turned about the unit vector `axis` through the origin by `angle` (radians).
pub fn rotate_about(v: DVec3, axis: DVec3, angle: f64) -> DVec3 {
    glam::DQuat::from_axis_angle(axis, angle) * v
}

/// Placements of a polar array about `center`, with the source base point
/// `base`: item `k` turns by `k` steps of the angle between items, about the
/// unit vector `axis`. A turning item is rotated with the array; a non-turning
/// one only moves its base point round the circle. Rows step outward along the
/// item's radius, in the plane normal to `axis`, and levels step along `axis`.
pub fn polar_placements(
    items: u32,
    fill_angle: f64,
    rotate_items: bool,
    center: DVec3,
    base: DVec3,
    axis: DVec3,
    stacking: Stacking,
) -> Vec<ArrayPlacement> {
    let step = polar_angle_between(items, fill_angle);
    let radius = base - center;
    let mut out =
        Vec::with_capacity(items as usize * stacking.rows as usize * stacking.levels as usize);
    for item in 0..items {
        let turn = step * f64::from(item);
        let at = rotate_about(radius, axis, turn);
        let outward = (at - axis * at.dot(axis)).normalize_or_zero();
        for row in 0..stacking.rows {
            for level in 0..stacking.levels {
                out.push(ArrayPlacement {
                    location: [item as i32, row as i32, level as i32],
                    rotation: if rotate_items { turn } else { 0.0 },
                    axis,
                    offset: at
                        + outward * (stacking.row_spacing * f64::from(row))
                        + axis
                            * (stacking.row_elevation * f64::from(row)
                                + stacking.level_spacing * f64::from(level)),
                });
            }
        }
    }
    out
}

/// Placements of a path array from each item's turn about Z and the point its base
/// point lands on, the origin item first. An item sits at its point, measured from
/// `anchor`; its rows step along its own normal and its levels up Z.
pub fn path_placements_at(
    poses: &[(f64, DVec3)],
    anchor: DVec3,
    stacking: Stacking,
) -> Vec<ArrayPlacement> {
    let mut out =
        Vec::with_capacity(poses.len() * stacking.rows as usize * stacking.levels as usize);
    for (item, (rotation, point)) in poses.iter().enumerate() {
        let normal = rotate_z(DVec3::Y, *rotation);
        for row in 0..stacking.rows {
            for level in 0..stacking.levels {
                out.push(ArrayPlacement {
                    location: [item as i32, row as i32, level as i32],
                    rotation: *rotation,
                    axis: DVec3::Z,
                    offset: (*point - anchor)
                        + normal * (stacking.row_spacing * f64::from(row))
                        + DVec3::Z
                            * (stacking.row_elevation * f64::from(row)
                                + stacking.level_spacing * f64::from(level)),
                });
            }
        }
    }
    out
}

/// The action values for `params`, in AutoCAD's order.
pub fn values_for(params: &ArrayParams, base: DVec3, anchor: DVec3) -> Vec<AssocValueParam> {
    match params {
        ArrayParams::Rectangular {
            columns,
            rows,
            levels,
            column_spacing,
            row_spacing,
            row_elevation,
            level_spacing,
            angle,
        } => vec![
            long_value("AlignItems", 0),
            real_value("AxesAngle", 2, angle + std::f64::consts::FRAC_PI_2),
            real_value("ItemSpacing", 1, *column_spacing),
            long_value("Items", *columns as i32),
            real_value("LevelSpacing", 1, *level_spacing),
            long_value("Levels", *levels as i32),
            real_value("RowElevation", 1, *row_elevation),
            real_value("RowSpacing", 1, *row_spacing),
            long_value("Rows", *rows as i32),
        ],
        ArrayParams::Polar {
            items,
            fill_angle,
            rows,
            row_spacing,
            row_elevation,
            levels,
            level_spacing,
            rotate_items,
            ..
        } => {
            let radius_vector = base - anchor;
            vec![
                real_value("FillAngle", 2, *fill_angle),
                real_value("ItemSpacing", 2, polar_angle_between(*items, *fill_angle)),
                long_value("Items", *items as i32),
                real_value("LevelSpacing", 1, *level_spacing),
                long_value("Levels", *levels as i32),
                real_value("RowElevation", 1, *row_elevation),
                real_value("RowSpacing", 1, *row_spacing),
                long_value("Rows", *rows as i32),
                real_value("Radius", 1, radius_vector.truncate().length()),
                real_value("StartAngle", 2, radius_vector.y.atan2(radius_vector.x)),
                long_value("Direction", i32::from(*fill_angle >= 0.0)),
                long_value("RotateItems", i32::from(*rotate_items)),
            ]
        }
        ArrayParams::Path {
            items,
            item_spacing,
            rows,
            row_spacing,
            row_elevation,
            levels,
            level_spacing,
            align_items,
            divide,
            maintain_z,
            tangent,
            path: _,
        } => {
            let mut values = vec![
                real_value("ItemSpacing", 1, *item_spacing),
                long_value("Items", *items as i32),
                real_value("LevelSpacing", 1, *level_spacing),
                long_value("Levels", *levels as i32),
                real_value("RowElevation", 1, *row_elevation),
                real_value("RowSpacing", 1, *row_spacing),
                long_value("Rows", *rows as i32),
                long_value("AlignItems", i32::from(*align_items)),
            ];
            // AutoCAD's Measure record has no Divide value: a Measure array writes
            // the same eleven values AutoCAD does, and only Divide adds one.
            if *divide {
                values.push(long_value("Divide", 1));
            }
            values.extend([
                real_value("MaintainZ", 0, if *maintain_z { 1.0 } else { 0.0 }),
                long_value("Orientation", 1),
                real_value("TangentOrientationAngle", 0, *tangent),
            ]);
            values
        }
    }
}

/// Angle between neighbouring items of a polar array: a full turn shares its
/// angle over the items, a partial one runs from the first item to the last.
pub fn polar_angle_between(items: u32, fill_angle: f64) -> f64 {
    if items == 0 {
        return 0.0;
    }
    if (fill_angle.abs() - std::f64::consts::TAU).abs() <= 1e-9 {
        fill_angle / items as f64
    } else if items == 1 {
        0.0
    } else {
        fill_angle / (items - 1) as f64
    }
}

fn real_value(name: &str, unit_type: i32, value: f64) -> AssocValueParam {
    AssocValueParam {
        class_version: 0,
        name: name.to_string(),
        unit_type,
        variables: vec![AssocValueParamVariable {
            value: AssocEvalVariant {
                code: 40,
                value: AssocEvalValue::Real(value),
            },
            handle: Handle::NULL,
        }],
        controlled_object_dependency: Handle::NULL,
    }
}

fn long_value(name: &str, value: i32) -> AssocValueParam {
    AssocValueParam {
        class_version: 0,
        name: name.to_string(),
        unit_type: 0,
        variables: vec![AssocValueParamVariable {
            value: AssocEvalVariant {
                code: 90,
                value: AssocEvalValue::Long(value),
            },
            handle: Handle::NULL,
        }],
        controlled_object_dependency: Handle::NULL,
    }
}

fn value_real(values: &[AssocValueParam], name: &str) -> Option<f64> {
    let value = values
        .iter()
        .find(|value| value.name.eq_ignore_ascii_case(name))?;
    match value.variables.first()?.value.value {
        AssocEvalValue::Real(real) => Some(real),
        AssocEvalValue::Long(long) => Some(f64::from(long)),
        _ => None,
    }
}

fn value_count(values: &[AssocValueParam], name: &str) -> Option<u32> {
    let value = value_real(values, name)?;
    (value.is_finite() && value >= 0.0 && value <= f64::from(u32::MAX))
        .then(|| value.round() as u32)
}

/// The parameters stored in an action's values, read back for ARRAYEDIT.
pub fn params_from_values(
    kind: ArrayKind,
    values: &[AssocValueParam],
    placements: &[ArrayPlacement],
    path: Handle,
) -> Option<ArrayParams> {
    let rows = value_count(values, "Rows").unwrap_or(1).max(1);
    let levels = value_count(values, "Levels").unwrap_or(1).max(1);
    let row_spacing = value_real(values, "RowSpacing").unwrap_or(0.0);
    let row_elevation = value_real(values, "RowElevation").unwrap_or(0.0);
    let level_spacing = value_real(values, "LevelSpacing").unwrap_or(0.0);
    match kind {
        ArrayKind::Rectangular => {
            let angle = rectangular_angle(placements).unwrap_or(0.0);
            Some(ArrayParams::Rectangular {
                columns: value_count(values, "Items")?.max(1),
                rows,
                levels,
                column_spacing: value_real(values, "ItemSpacing")?,
                row_spacing,
                row_elevation,
                level_spacing,
                angle,
            })
        }
        ArrayKind::Polar => Some(ArrayParams::Polar {
            items: value_count(values, "Items")?.max(1),
            fill_angle: value_real(values, "FillAngle")?,
            rows,
            row_spacing,
            row_elevation,
            levels,
            level_spacing,
            rotate_items: value_count(values, "RotateItems").unwrap_or(1) != 0,
            // The stored axis is read from the BaseNormal parameter by the caller.
            axis: DVec3::Z,
        }),
        ArrayKind::Path => Some(ArrayParams::Path {
            items: value_count(values, "Items")?.max(1),
            item_spacing: value_real(values, "ItemSpacing")?,
            rows,
            row_spacing,
            row_elevation,
            levels,
            level_spacing,
            align_items: value_count(values, "AlignItems").unwrap_or(1) != 0,
            divide: value_count(values, "Divide").unwrap_or(0) != 0,
            maintain_z: value_real(values, "MaintainZ").map_or(true, |z| z != 0.0),
            // Absent from a drawing that stores no tangent: the caller reads it from
            // the path (NaN until then). Arrays from the build before this one stored
            // a fixed 0 here, which is read as the tangent 0 (a known limit).
            tangent: value_real(values, "TangentOrientationAngle").unwrap_or(f64::NAN),
            path,
        }),
    }
}

/// The column-axis angle of a rectangular array's placements.
fn rectangular_angle(placements: &[ArrayPlacement]) -> Option<f64> {
    let origin = placements.first()?.offset;
    let column = placements
        .iter()
        .find(|p| p.location[0] == 1 && p.location[1] == 0 && p.location[2] == 0);
    if let Some(column) = column {
        let d = column.offset - origin;
        return Some(d.y.atan2(d.x));
    }
    let row = placements
        .iter()
        .find(|p| p.location[0] == 0 && p.location[1] == 1 && p.location[2] == 0)?;
    let d = row.offset - origin;
    // The row axis is the column axis turned by a right angle.
    Some(d.y.atan2(d.x) + std::f64::consts::FRAC_PI_2)
}

/// Anonymous block names are `*U<n>`; this is the smallest free one.
fn free_anonymous_block_name(document: &codec::CadDocument) -> String {
    let mut n = 1u64;
    loop {
        let candidate = format!("*U{n}");
        if document.block_records.get(&candidate).is_none() {
            return candidate;
        }
        n += 1;
    }
}

/// Adds an anonymous block record with its BLOCK and ENDBLK markers.
fn add_anonymous_block(document: &mut codec::CadDocument, name: &str) -> Option<Handle> {
    let br_handle = document.allocate_handle();
    let block_handle = document.allocate_handle();
    let end_handle = document.allocate_handle();
    let mut br = BlockRecord::new(name);
    br.handle = br_handle;
    br.block_entity_handle = block_handle;
    br.block_end_handle = end_handle;
    br.flags.anonymous = true;
    document.block_records.add(br).ok()?;
    let mut block = Block::new(name, Vector3::ZERO);
    block.common.handle = block_handle;
    block.common.owner_handle = br_handle;
    document.add_entity(EntityType::Block(block)).ok()?;
    let mut block_end = BlockEnd::new();
    block_end.common.handle = end_handle;
    block_end.common.owner_handle = br_handle;
    document.add_entity(EntityType::BlockEnd(block_end)).ok()?;
    Some(br_handle)
}

fn block_record_handle(document: &codec::CadDocument, name: &str) -> Option<Handle> {
    document.block_records.get(name).map(|br| br.handle)
}

/// Moves `entity` from the model space into the block record `target`.
fn move_into_block(document: &mut codec::CadDocument, entity: Handle, target: Handle) -> bool {
    let model_space = document.header.model_space_block_handle;
    let Some(object) = document.get_entity_mut(entity) else {
        return false;
    };
    object.common_mut().owner_handle = target;
    for br in document.block_records.iter_mut() {
        if br.handle == model_space {
            br.entity_handles.retain(|handle| *handle != entity);
        }
        if br.handle == target && !br.entity_handles.contains(&entity) {
            br.entity_handles.push(entity);
        }
    }
    true
}

fn block_members(document: &codec::CadDocument, block: Handle) -> Vec<Handle> {
    document
        .block_records
        .iter()
        .find(|br| br.handle == block)
        .map(|br| br.entity_handles.clone())
        .unwrap_or_default()
}

fn remove_from_block_list(document: &mut codec::CadDocument, block: Handle, handle: Handle) {
    for br in document.block_records.iter_mut() {
        if br.handle == block {
            br.entity_handles.retain(|member| *member != handle);
        }
    }
}

/// The dictionary entry `key` of `dictionary`, when it is a dictionary itself.
fn dictionary_entry(
    document: &codec::CadDocument,
    dictionary: Handle,
    key: &str,
) -> Option<Handle> {
    match document.objects.get(&dictionary)? {
        ObjectType::Dictionary(dictionary) => dictionary.get(key),
        _ => None,
    }
}

/// Sets `key` in `dictionary` to `target`, replacing an earlier entry.
fn set_dictionary_entry(
    document: &mut codec::CadDocument,
    dictionary: Handle,
    key: &str,
    target: Handle,
) {
    if let Some(ObjectType::Dictionary(dictionary)) = document.objects.get_mut(&dictionary) {
        dictionary
            .entries
            .retain(|(name, _)| !name.eq_ignore_ascii_case(key));
        dictionary.add_entry(key, target);
    }
}

/// The network record AutoCAD writes: its action header (class 2) owned by
/// `owning` and the network's own counts.
fn network_record(owning: Handle, action_index: i32) -> AssocNetwork {
    AssocNetwork {
        action: AssocAction {
            class_version: 2,
            owning_network: owning,
            action_index,
            ..AssocAction::default()
        },
        network_version: 0,
        network_action_index: 0,
        actions: Vec::new(),
        owned_actions: Vec::new(),
    }
}

/// The network of `owner` under its extension dictionary, created when absent.
/// It is owned by the root network, which lists it, as AutoCAD links them.
fn ensure_owner_network(document: &mut codec::CadDocument, owner: Handle) -> Handle {
    if let Some(network) = native_scope_network_handle(document, owner) {
        return network;
    }
    let root = ensure_root_network(document);
    let extension = document.ensure_extension_dictionary(owner);
    let network = document.allocate_handle();
    let scope_dictionary = document.allocate_handle();
    let mut scope = Dictionary::new();
    scope.handle = scope_dictionary;
    scope.owner = extension;
    scope.reactors.push(extension);
    scope.add_entry(NETWORK_KEY, network);
    document
        .objects
        .insert(scope_dictionary, ObjectType::Dictionary(scope));
    set_dictionary_entry(document, extension, NETWORK_KEY, scope_dictionary);
    let object = AssociativeObject {
        handle: network,
        owner: scope_dictionary,
        reactors: vec![scope_dictionary],
        dxf_name: "ACDBASSOCNETWORK".to_string(),
        cpp_class_name: "AcDbAssocNetwork".to_string(),
        data: AssociativeData::Network(network_record(root, 1)),
        source_version: None,
        xdictionary_handle: None,
    };
    document
        .objects
        .insert(network, ObjectType::Associative(object));
    if let Some(ObjectType::Associative(AssociativeObject {
        data: AssociativeData::Network(root_record),
        ..
    })) = document.objects.get_mut(&root)
    {
        if !root_record
            .actions
            .iter()
            .any(|action| action.dependency == network)
        {
            root_record.actions.push(AssocActionDependency {
                is_owned: false,
                dependency: network,
            });
            root_record.network_action_index = root_record.actions.len() as i32;
        }
    }
    network
}

/// The root network under the named objects dictionary's `ACAD_ASSOCNETWORK`,
/// created when absent. The constraint networks share it.
fn ensure_root_network(document: &mut codec::CadDocument) -> Handle {
    let global = ensure_global_network_dictionary(document);
    if let Some(root) = dictionary_entry(document, global, NETWORK_KEY) {
        if matches!(
            document.objects.get(&root),
            Some(ObjectType::Associative(AssociativeObject {
                data: AssociativeData::Network(_),
                ..
            }))
        ) {
            return root;
        }
    }
    let root = document.allocate_handle();
    let object = AssociativeObject {
        handle: root,
        owner: global,
        reactors: vec![global],
        dxf_name: "ACDBASSOCNETWORK".to_string(),
        cpp_class_name: "AcDbAssocNetwork".to_string(),
        data: AssociativeData::Network(network_record(Handle::NULL, 0)),
        source_version: None,
        xdictionary_handle: None,
    };
    document
        .objects
        .insert(root, ObjectType::Associative(object));
    set_dictionary_entry(document, global, NETWORK_KEY, root);
    root
}

/// The owner block of model-space and paper-space entities.
fn owner_block(document: &codec::CadDocument, sources: &[Handle]) -> Handle {
    sources
        .iter()
        .find_map(|handle| {
            document
                .get_entity(*handle)
                .map(|e| e.common().owner_handle)
        })
        .filter(|owner| !owner.is_null())
        .unwrap_or(document.header.model_space_block_handle)
}

/// The action that holds a dependency on each INSERT, read once for a whole
/// listing instead of scanning the object table for every entity.
#[derive(Default)]
pub struct ArrayIndex {
    action_of: std::collections::HashMap<Handle, Handle>,
}

impl ArrayIndex {
    pub fn new(document: &codec::CadDocument) -> Self {
        let mut action_of = std::collections::HashMap::new();
        for object in document.objects.values() {
            if let ObjectType::Associative(AssociativeObject {
                owner,
                data: AssociativeData::Dependency(dependency),
                ..
            }) = object
            {
                action_of.entry(dependency.dependent_on).or_insert(*owner);
            }
        }
        Self { action_of }
    }
}

/// The associative array whose model-space INSERT is `insert`, or `None`
/// for an ordinary INSERT.
pub fn read_associative_array(
    document: &codec::CadDocument,
    insert: Handle,
) -> Option<ArrayRecord> {
    // The action holding a dependency on this INSERT.
    let action = document.objects.values().find_map(|object| match object {
        ObjectType::Associative(AssociativeObject {
            owner,
            data: AssociativeData::Dependency(dependency),
            ..
        }) if dependency.dependent_on == insert => Some(*owner),
        _ => None,
    })?;
    read_array_of_action(document, insert, action)
}

/// As [`read_associative_array`], with the action found through an index built
/// once by the caller.
pub fn read_associative_array_indexed(
    document: &codec::CadDocument,
    index: &ArrayIndex,
    insert: Handle,
) -> Option<ArrayRecord> {
    let action = *index.action_of.get(&insert)?;
    read_array_of_action(document, insert, action)
}

fn read_array_of_action(
    document: &codec::CadDocument,
    insert: Handle,
    action: Handle,
) -> Option<ArrayRecord> {
    let EntityType::Insert(block) = document.get_entity(insert)? else {
        return None;
    };
    let ObjectType::Associative(AssociativeObject {
        data: AssociativeData::Action(action_data),
        ..
    }) = document.objects.get(&action)?
    else {
        return None;
    };
    let body_handle = action_data.action_body;
    let network = action_data.owning_network;
    // AutoCAD keeps an ArrayActionBody here, with the replaced items in the modify
    // action beside it. A modify body on this action (an earlier TYREX layout) holds
    // the same items, so it is read the same way.
    let body: &AssocArrayActionBody = match document.objects.get(&body_handle)? {
        ObjectType::Associative(AssociativeObject {
            data: AssociativeData::ArrayActionBody(body),
            ..
        }) => body,
        ObjectType::Associative(AssociativeObject {
            data: AssociativeData::ArrayModifyActionBody(modify),
            ..
        }) => &modify.body,
        _ => return None,
    };
    let kind = match body.parameter_block.as_str() {
        RECT_PARAMETERS => ArrayKind::Rectangular,
        POLAR_PARAMETERS => ArrayKind::Polar,
        PATH_PARAMETERS => ArrayKind::Path,
        _ => return None,
    };
    let anchor = dvec3(block.insert_point);
    let placements = body
        .items
        .iter()
        .map(placement_from_item)
        .collect::<Option<Vec<_>>>()?;
    // The origin item sits at the base point, offset from the anchor.
    let origin = placements.iter().find(|p| p.location == [0, 0, 0])?;
    let base = anchor + origin.offset;
    // A path array's curve: the action's dependency that is neither block
    // nor the INSERT.
    let path = action_data
        .dependencies
        .iter()
        .filter_map(|link| match document.objects.get(&link.dependency) {
            Some(ObjectType::Associative(AssociativeObject {
                data: AssociativeData::Dependency(dependency),
                ..
            })) => Some(dependency.dependent_on),
            _ => None,
        })
        .find(|target| {
            *target != insert
                && document.get_entity(*target).is_some()
                && document.block_records.iter().all(|br| br.handle != *target)
        })
        .unwrap_or(Handle::NULL);
    let mut params = params_from_values(kind, &action_data.values, &placements, path)?;
    if let ArrayParams::Polar { axis, .. } = &mut params {
        if let Some(base_normal) = base_normal_of_action(document, action) {
            *axis = axis_from_base_normal(base_normal);
        }
    }
    if let ArrayParams::Path {
        tangent,
        path: path_handle,
        ..
    } = &mut params
    {
        if tangent.is_nan() {
            let entity = document.get_entity(*path_handle)?;
            *tangent = crate::modules::draw::modify::array::path_start_heading(entity, base)?;
        }
    }
    let item_block = block.block_name.clone();
    let item_inserts: Vec<Handle> = body
        .items
        .iter()
        .map(|item| item.first_handle)
        .collect::<Option<Vec<_>>>()?;
    let item_blocks: Vec<String> = item_inserts
        .iter()
        .map(|&item| match document.get_entity(item) {
            Some(EntityType::Insert(item)) => Some(item.block_name.clone()),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    // The source block is the block the action reads: its dependency that is
    // neither the item block nor a path. Items can be replaced, so item 0 is only
    // the fallback for a drawing whose action names no source block.
    let source_block = action_data
        .dependencies
        .iter()
        .find_map(|link| match document.objects.get(&link.dependency) {
            Some(ObjectType::Associative(AssociativeObject {
                data: AssociativeData::Dependency(dependency),
                ..
            })) => document
                .block_records
                .iter()
                .find(|br| br.handle == dependency.dependent_on && br.name != item_block)
                .map(|br| br.name.clone()),
            _ => None,
        })
        .or_else(|| item_blocks.first().cloned())?;
    Some(ArrayRecord {
        insert,
        action,
        body: body_handle,
        network,
        params,
        base,
        anchor,
        placements,
        source_block,
        item_block,
        item_inserts,
        item_blocks,
    })
}

/// The body of the array whose action holds `body`, in either body variant.
fn array_body_mut(
    document: &mut codec::CadDocument,
    body: Handle,
) -> Option<&mut AssocArrayActionBody> {
    match document.objects.get_mut(&body)? {
        ObjectType::Associative(AssociativeObject {
            data: AssociativeData::ArrayActionBody(body),
            ..
        }) => Some(body),
        ObjectType::Associative(AssociativeObject {
            data: AssociativeData::ArrayModifyActionBody(modify),
            ..
        }) => Some(&mut modify.body),
        _ => None,
    }
}

/// Flag 16 on an array item: the item is replaced, and its second handle is the
/// modify body that holds its replacement (AutoCAD's replaced item, flags 24).
const REPLACED_ITEM_FLAG: i32 = 16;

/// The modify action of the array at `record`: the action of its network, other
/// than the array action, whose body is a modify body and that reads the array's
/// item block. AutoCAD keeps the replaced items in this second action.
fn replacement_action_of(document: &codec::CadDocument, record: &ArrayRecord) -> Option<Handle> {
    let item_block = block_record_handle(document, &record.item_block)?;
    document.objects.iter().find_map(|(&handle, object)| {
        let ObjectType::Associative(AssociativeObject {
            owner,
            data: AssociativeData::Action(action),
            ..
        }) = object
        else {
            return None;
        };
        if *owner != record.network || handle == record.action {
            return None;
        }
        let modify = matches!(
            document.objects.get(&action.action_body),
            Some(ObjectType::Associative(AssociativeObject {
                data: AssociativeData::ArrayModifyActionBody(_),
                ..
            }))
        );
        let reads_item_block = action.dependencies.iter().any(|link| {
            matches!(
                document.objects.get(&link.dependency),
                Some(ObjectType::Associative(AssociativeObject {
                    data: AssociativeData::Dependency(dependency),
                    ..
                })) if dependency.dependent_on == item_block
            )
        });
        (modify && reads_item_block).then_some(handle)
    })
}

/// The base point of a replacement action: its `basePoint` vertex parameter.
fn action_base_point(document: &codec::CadDocument, action: Handle) -> Option<DVec3> {
    let Some(ObjectType::Associative(AssociativeObject {
        data: AssociativeData::Action(action),
        ..
    })) = document.objects.get(&action)
    else {
        return None;
    };
    action
        .owned_parameters
        .iter()
        .find_map(|param| match document.objects.get(param) {
            Some(ObjectType::Associative(AssociativeObject {
                data: AssociativeData::VertexActionParam(vertex),
                ..
            })) if vertex.single_dependency.action_param.name == "basePoint" => {
                Some(dvec3(vertex.point))
            }
            _ => None,
        })
}

/// The dependency of `action` that writes `target`, or `None`.
fn written_dependency_of(
    document: &codec::CadDocument,
    action: Handle,
    target: Handle,
) -> Option<Handle> {
    let Some(ObjectType::Associative(AssociativeObject {
        data: AssociativeData::Action(action),
        ..
    })) = document.objects.get(&action)
    else {
        return None;
    };
    action
        .dependencies
        .iter()
        .map(|link| link.dependency)
        .find(|&handle| {
            matches!(
                document.objects.get(&handle),
                Some(ObjectType::Associative(AssociativeObject {
                    data: AssociativeData::Dependency(dependency),
                    ..
                })) if dependency.dependent_on == target && dependency.is_write_dependency
            )
        })
}

/// Takes the replacement action `action` out of the document with its body,
/// parameters and dependencies. The array's dependencies stop linking to them,
/// and the network's action index falls back to the highest action left.
fn remove_replacement_action(
    document: &mut codec::CadDocument,
    record: &ArrayRecord,
    action: Handle,
) {
    let owned: Vec<Handle> = document
        .objects
        .iter()
        .filter_map(|(&handle, object)| match object {
            ObjectType::Associative(object) if object.owner == action => Some(handle),
            _ => None,
        })
        .collect();
    for handle in &owned {
        document.objects.remove(handle);
    }
    document.objects.remove(&action);
    let array_links: Vec<Handle> = match document.objects.get(&record.action) {
        Some(ObjectType::Associative(AssociativeObject {
            data: AssociativeData::Action(array),
            ..
        })) => array
            .dependencies
            .iter()
            .map(|link| link.dependency)
            .collect(),
        _ => Vec::new(),
    };
    for handle in array_links {
        if let Some(ObjectType::Associative(AssociativeObject {
            data: AssociativeData::Dependency(link),
            ..
        })) = document.objects.get_mut(&handle)
        {
            if owned.contains(&link.node) {
                link.node = Handle::NULL;
            }
        }
    }
    let remaining: Vec<Handle> = match document.objects.get(&record.network) {
        Some(ObjectType::Associative(AssociativeObject {
            data: AssociativeData::Network(network),
            ..
        })) => network
            .actions
            .iter()
            .map(|link| link.dependency)
            .filter(|&handle| handle != action)
            .collect(),
        _ => return,
    };
    let highest = remaining
        .iter()
        .filter_map(|handle| match document.objects.get(handle) {
            Some(ObjectType::Associative(AssociativeObject {
                data: AssociativeData::Action(remaining),
                ..
            })) => Some(remaining.action_index),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    if let Some(ObjectType::Associative(AssociativeObject {
        data: AssociativeData::Network(network),
        ..
    })) = document.objects.get_mut(&record.network)
    {
        network.actions.retain(|link| link.dependency != action);
        network.network_action_index = highest;
    }
}

/// Writes AutoCAD's replacement action for the replaced items `replaced` of the
/// array at `record`: a modify action in the array's network, after the array
/// action. Its body lists those items (flags 24, the item INSERT and this body as
/// the second handle) with their locations. Its dependencies write-read the item
/// block, the array's write of it being the read dependency, and read each
/// replacement block. Its `basePoint` is `base`. Each replaced item of the array
/// action points at this body, and the array's item-block dependency links to the
/// action's dependency on the item block.
fn build_replacement_action(
    document: &mut codec::CadDocument,
    record: &ArrayRecord,
    replaced: &[usize],
    base: DVec3,
) {
    let Some(item_block) = block_record_handle(document, &record.item_block) else {
        return;
    };
    let Some(array_item_dependency) = written_dependency_of(document, record.action, item_block)
    else {
        return;
    };
    let mut blocks: Vec<Handle> = Vec::new();
    for &slot in replaced {
        if let Some(block) = block_record_handle(document, &record.item_blocks[slot]) {
            if !blocks.contains(&block) {
                blocks.push(block);
            }
        }
    }
    let action = document.allocate_handle();
    let body = document.allocate_handle();
    let base_point = document.allocate_handle();
    let item_dependency = document.allocate_handle();
    let block_dependencies: Vec<Handle> =
        blocks.iter().map(|_| document.allocate_handle()).collect();

    let mut object = AssociativeObject::new("ACDBASSOCDEPENDENCY", "AcDbAssocDependency");
    object.handle = item_dependency;
    object.owner = action;
    object.data = AssociativeData::Dependency(AssocDependency {
        class_version: 2,
        status: 0,
        is_read_dependency: true,
        is_write_dependency: true,
        is_attached_to_object: true,
        is_delegating_to_owning_action: true,
        order: 0,
        dependent_on: item_block,
        read_dependency: array_item_dependency,
        dependency_body_id: 1,
        ..AssocDependency::default()
    });
    document
        .objects
        .insert(item_dependency, ObjectType::Associative(object));
    for (&handle, &block) in block_dependencies.iter().zip(&blocks) {
        let mut object = AssociativeObject::new("ACDBASSOCDEPENDENCY", "AcDbAssocDependency");
        object.handle = handle;
        object.owner = action;
        object.data = AssociativeData::Dependency(AssocDependency {
            class_version: 2,
            status: 0,
            is_read_dependency: true,
            is_write_dependency: false,
            is_attached_to_object: true,
            is_delegating_to_owning_action: true,
            order: 0,
            dependent_on: block,
            dependency_body_id: 2,
            ..AssocDependency::default()
        });
        document
            .objects
            .insert(handle, ObjectType::Associative(object));
    }
    if let Some(ObjectType::Associative(AssociativeObject {
        data: AssociativeData::Dependency(link),
        ..
    })) = document.objects.get_mut(&array_item_dependency)
    {
        link.node = item_dependency;
    }

    // The replaced items of the array body point at the modify body; the modify
    // body keeps copies of them.
    let mut items = Vec::with_capacity(replaced.len());
    if let Some(array) = array_body_mut(document, record.body) {
        for &slot in replaced {
            if let Some(item) = array.items.get_mut(slot) {
                item.flags |= REPLACED_ITEM_FLAG;
                item.second_handle = Some(body);
                items.push(item.clone());
            }
        }
    }
    let modify = AssociativeObject {
        handle: body,
        owner: action,
        reactors: Vec::new(),
        dxf_name: "ACDBASSOCARRAYMODIFYACTIONBODY".to_string(),
        cpp_class_name: "AcDbAssocArrayModifyActionBody".to_string(),
        data: AssociativeData::ArrayModifyActionBody(AssocArrayModifyActionBody {
            body: AssocArrayActionBody {
                action_body: AssocActionBody { version: 2 },
                version: 1,
                parameter_block: "AcDbAssocArrayModifyParameters".to_string(),
                item_list_version: 0,
                item_class: "AcDbAssocArrayItem".to_string(),
                items,
                transform: [
                    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
                ],
                ..AssocArrayActionBody::default()
            },
            status: 0,
            item_locations: replaced
                .iter()
                .map(|&slot| record.placements[slot].location)
                .collect(),
        }),
        source_version: None,
        xdictionary_handle: None,
    };
    document
        .objects
        .insert(body, ObjectType::Associative(modify));

    let mut object =
        AssociativeObject::new("ACDBASSOCVERTEXACTIONPARAM", "AcDbAssocVertexActionParam");
    object.handle = base_point;
    object.owner = action;
    object.data = AssociativeData::VertexActionParam(AssocVertexActionParam {
        single_dependency: AssocSingleDependencyActionParam {
            action_param: AssocActionParam {
                is_r2013: 1,
                version: 0,
                name: "basePoint".to_string(),
            },
            dependency_class_version: 0,
            dependency: Handle::NULL,
            class_version: 0,
        },
        point: vec3(base),
    });
    document
        .objects
        .insert(base_point, ObjectType::Associative(object));

    let dependencies: Vec<Handle> = std::iter::once(item_dependency)
        .chain(block_dependencies.iter().copied())
        .collect();
    let action_index = match document.objects.get(&record.network) {
        Some(ObjectType::Associative(AssociativeObject {
            data: AssociativeData::Network(network),
            ..
        })) => network.network_action_index + 1,
        _ => 1,
    };
    let action_object = AssociativeObject {
        handle: action,
        owner: record.network,
        reactors: Vec::new(),
        dxf_name: "ACDBASSOCACTION".to_string(),
        cpp_class_name: "AcDbAssocAction".to_string(),
        data: AssociativeData::Action(AssocAction {
            class_version: 2,
            geometry_status: 0,
            owning_network: record.network,
            action_body: body,
            action_index,
            max_dependency_index: dependencies.len() as i32,
            dependencies: dependencies
                .iter()
                .map(|&dependency| AssocActionDependency {
                    is_owned: true,
                    dependency,
                })
                .collect(),
            owned_parameters: vec![base_point],
            ..AssocAction::default()
        }),
        source_version: None,
        xdictionary_handle: None,
    };
    document
        .objects
        .insert(action, ObjectType::Associative(action_object));
    if let Some(ObjectType::Associative(AssociativeObject {
        data: AssociativeData::Network(network),
        ..
    })) = document.objects.get_mut(&record.network)
    {
        network.actions.push(AssocActionDependency {
            is_owned: true,
            dependency: action,
        });
        network.network_action_index = action_index;
    }
}

impl Scene {
    /// Brings the replacement action of the array at `insert` in line with its
    /// items: the items a replacement block draws are listed in one modify action,
    /// and an earlier one is replaced whole. `base` is the base point of the REPlace
    /// that just ran; `None` keeps the stored base point.
    fn sync_replacement_action(&mut self, insert: Handle, base: Option<DVec3>) {
        let Some(record) = self.associative_array(insert) else {
            return;
        };
        let document = &mut self.document;
        let old = replacement_action_of(document, &record);
        let stored = old.and_then(|action| action_base_point(document, action));
        if let Some(action) = old {
            remove_replacement_action(document, &record, action);
        }
        if let Some(body) = array_body_mut(document, record.body) {
            for item in &mut body.items {
                item.flags &= !REPLACED_ITEM_FLAG;
                item.second_handle = None;
            }
        }
        let replaced: Vec<usize> = (0..record.item_blocks.len())
            .filter(|&slot| record.item_blocks[slot] != record.source_block)
            .collect();
        if !replaced.is_empty() {
            build_replacement_action(
                document,
                &record,
                &replaced,
                base.or(stored).unwrap_or(DVec3::ZERO),
            );
        }
    }
}

/// The BaseNormal vertex parameter the action owns, or `None` when it has none.
fn base_normal_of_action(document: &codec::CadDocument, action: Handle) -> Option<DVec3> {
    document.objects.values().find_map(|object| match object {
        ObjectType::Associative(AssociativeObject {
            owner,
            data: AssociativeData::VertexActionParam(param),
            ..
        }) if *owner == action && param.single_dependency.action_param.name == "BaseNormal" => {
            Some(dvec3(param.point))
        }
        _ => None,
    })
}

impl Scene {
    /// Creates the associative array of `sources` described by `layout`, one
    /// INSERT in place of the sources. Returns the INSERT handle, or `None` when
    /// the drawing cannot take the array (the sources are left as they were).
    pub fn create_associative_array(
        &mut self,
        sources: &[Handle],
        layout: &ArrayLayout,
    ) -> Option<Handle> {
        if sources.is_empty() || layout.placements.is_empty() {
            return None;
        }
        self.poison_undo_recording();
        let owner = owner_block(&self.document, sources);
        // The sources are copied, moved into the source block and the originals
        // erased, so the copies keep the originals' drawing order and properties.
        let copies = self.copy_entities(sources, &EntityTransform::Translate(-layout.base));
        if copies.len() != sources.len() {
            // Locked-layer objects are not copied; roll the copies back.
            self.rollback_new_entities(&copies);
            return None;
        }
        // Everything that can fail is built first. A failed build takes back what
        // it made, and the sources are touched only once the array is complete.
        let source_name = free_anonymous_block_name(&self.document);
        let Some(source_block) = add_anonymous_block(&mut self.document, &source_name) else {
            self.rollback_new_entities(&copies);
            return None;
        };
        let item_name = free_anonymous_block_name(&self.document);
        let Some(item_block) = add_anonymous_block(&mut self.document, &item_name) else {
            self.rollback_new_entities(&copies);
            self.remove_anonymous_block(&source_name);
            return None;
        };
        let mut item_handles = Vec::with_capacity(layout.placements.len());
        for placement in &layout.placements {
            match self.add_item_insert(&source_name, item_block, placement) {
                Some(handle) => item_handles.push(handle),
                None => {
                    self.rollback_array_build(item_block, &item_handles, &copies);
                    self.remove_anonymous_block(&item_name);
                    self.remove_anonymous_block(&source_name);
                    return None;
                }
            }
        }

        let anchor = layout.anchor;
        let mut array = Insert::new(item_name.clone(), vec3(anchor));
        array.common.owner_handle = owner;
        let insert = self.add_entity(EntityType::Insert(array));
        if insert.is_null() {
            self.rollback_array_build(item_block, &item_handles, &copies);
            self.remove_anonymous_block(&item_name);
            self.remove_anonymous_block(&source_name);
            return None;
        }

        // The copies become the source block and the originals leave.
        for copy in &copies {
            move_into_block(&mut self.document, *copy, source_block);
        }
        self.erase_entities(sources);

        let network = ensure_owner_network(&mut self.document, owner);
        build_array_objects(
            &mut self.document,
            network,
            insert,
            source_block,
            item_block,
            &item_handles,
            layout,
        );
        self.bump_geometry();
        Some(insert)
    }

    /// Take back a partly built array: its item INSERTs and the source copies.
    fn rollback_array_build(&mut self, item_block: Handle, items: &[Handle], copies: &[Handle]) {
        for &item in items {
            remove_from_block_list(&mut self.document, item_block, item);
        }
        self.rollback_new_entities(items);
        self.rollback_new_entities(copies);
    }

    /// Remove an anonymous block that `add_anonymous_block` made for a build that
    /// failed: its record and its own BLOCK, ENDBLK and member entities.
    fn remove_anonymous_block(&mut self, name: &str) {
        self.document.remove_block_definition(name);
    }

    /// One item INSERT of `source_name` in `item_block`.
    fn add_item_insert(
        &mut self,
        source_name: &str,
        item_block: Handle,
        placement: &ArrayPlacement,
    ) -> Option<Handle> {
        #[cfg(test)]
        if item_insert_failure::next_fails() {
            return None;
        }
        let (insertion, normal, rotation) = item_insert_frame(placement);
        let mut item = Insert::new(source_name.to_string(), vec3(insertion));
        item.normal = vec3(normal);
        item.rotation = rotation;
        item.common.owner_handle = item_block;
        self.document.add_entity(EntityType::Insert(item)).ok()
    }

    /// The associative array whose model-space INSERT is `insert`, or `None`
    /// for an ordinary INSERT.
    pub fn associative_array(&self, insert: Handle) -> Option<ArrayRecord> {
        read_associative_array(&self.document, insert)
    }

    /// Writes `layout` into the existing associative array at `insert`: the item
    /// INSERTs, the body placements and the action values are rebuilt from the
    /// same construction as creation. Returns false when `insert` is not an
    /// associative array.
    pub fn regenerate_associative_array(&mut self, insert: Handle, layout: &ArrayLayout) -> bool {
        let Some(record) = self.associative_array(insert) else {
            return false;
        };
        self.poison_undo_recording();
        let (Some(item_block), Some(source_block)) = (
            block_record_handle(&self.document, &record.item_block),
            block_record_handle(&self.document, &record.source_block),
        ) else {
            return false;
        };
        // The new item INSERTs are built before the old ones leave, so a failed
        // build changes nothing.
        let old_items = block_members(&self.document, item_block);
        // A replaced item keeps its replacement while the layout still has its location.
        let replaced: Vec<([i32; 3], String)> = record
            .placements
            .iter()
            .zip(&record.item_blocks)
            .filter(|(_, name)| **name != record.source_block)
            .map(|(placement, name)| (placement.location, name.clone()))
            .collect();
        let mut item_handles = Vec::with_capacity(layout.placements.len());
        let mut item_names: Vec<String> = Vec::with_capacity(layout.placements.len());
        for placement in &layout.placements {
            let name = replaced
                .iter()
                .find(|(location, _)| *location == placement.location)
                .map_or(record.source_block.clone(), |(_, name)| name.clone());
            match self.add_item_insert(&name, item_block, placement) {
                Some(handle) => {
                    item_handles.push(handle);
                    item_names.push(name);
                }
                None => {
                    self.rollback_array_build(item_block, &item_handles, &[]);
                    return false;
                }
            }
        }
        // Old item INSERTs leave the item block.
        for item in old_items {
            remove_from_block_list(&mut self.document, item_block, item);
            self.document.remove_entity(item);
        }
        // Sources follow a base point change: stored relative to the new base.
        let delta = record.base - layout.base;
        let moved = layout.base != record.base;
        if moved {
            for member in block_members(&self.document, source_block) {
                if let Some(entity) = self.document.get_entity_mut(member) {
                    crate::scene::view::dispatch::apply_transform(
                        entity,
                        &EntityTransform::Translate(delta),
                    );
                }
            }
        }
        let source_inserts = item_handles_of(&item_handles, &item_names, &record.source_block);
        set_block_inserts(&mut self.document, source_block, &source_inserts);
        // Replacement blocks the layout still draws move with the base point too; the
        // others leave with the items that drew them.
        for (_, name) in &replaced {
            let Some(block) = block_record_handle(&self.document, name) else {
                continue;
            };
            if item_names.contains(name) {
                if moved {
                    for member in block_members(&self.document, block) {
                        if let Some(entity) = self.document.get_entity_mut(member) {
                            crate::scene::view::dispatch::apply_transform(
                                entity,
                                &EntityTransform::Translate(delta),
                            );
                        }
                    }
                }
                set_block_inserts(
                    &mut self.document,
                    block,
                    &item_handles_of(&item_handles, &item_names, name),
                );
            } else {
                for member in block_members(&self.document, block) {
                    remove_from_block_list(&mut self.document, block, member);
                    self.document.remove_entity(member);
                }
                self.remove_anonymous_block(name);
            }
        }
        let anchor = layout.anchor;
        if let Some(EntityType::Insert(array)) = self.document.get_entity_mut(insert) {
            array.insert_point = vec3(anchor);
        }
        if let Some(body) = array_body_mut(&mut self.document, record.body) {
            body.items = layout
                .placements
                .iter()
                .zip(&item_handles)
                .map(|(placement, &handle)| array_item(placement, handle))
                .collect();
            body.transform = anchor_matrix(anchor);
            body.parameter_block = layout.params.kind().parameter_block().to_string();
        }
        self.sync_replacement_action(insert, None);
        if let Some(ObjectType::Associative(object)) = self.document.objects.get_mut(&record.action)
        {
            if let AssociativeData::Action(action) = &mut object.data {
                action.values = values_for(&layout.params, layout.base, layout.anchor);
            }
        }
        self.bump_geometry();
        true
    }
}

fn vec3(v: DVec3) -> Vector3 {
    Vector3::new(v.x, v.y, v.z)
}

fn dvec3(v: Vector3) -> DVec3 {
    DVec3::new(v.x, v.y, v.z)
}

/// The item's turn: `rotation` about `axis`.
fn turn_matrix(placement: &ArrayPlacement) -> glam::DMat3 {
    glam::DMat3::from_axis_angle(placement.axis, placement.rotation)
}

/// `[R | offset]` as AutoCAD stores an item that turns, row-major 4x4.
fn item_matrix(placement: &ArrayPlacement) -> [f64; 16] {
    let r = turn_matrix(placement);
    let o = placement.offset;
    [
        r.x_axis.x, r.y_axis.x, r.z_axis.x, o.x, //
        r.x_axis.y, r.y_axis.y, r.z_axis.y, o.y, //
        r.x_axis.z, r.y_axis.z, r.z_axis.z, o.z, //
        0.0, 0.0, 0.0, 1.0,
    ]
}

/// Where an item INSERT sits in AutoCAD's storage, as the fixtures store it: the
/// insertion point in the OCS of the item's normal, the normal (the item's turned
/// Z axis), and the rotation about that normal, measured from the OCS X axis.
fn item_insert_frame(placement: &ArrayPlacement) -> (DVec3, DVec3, f64) {
    let r = turn_matrix(placement);
    let normal = r.z_axis;
    let (ax, ay) = crate::scene::view::transform::ocs_axes((normal.x, normal.y, normal.z));
    let ax = DVec3::new(ax.0, ax.1, ax.2);
    let ay = DVec3::new(ay.0, ay.1, ay.2);
    let o = placement.offset;
    let insertion = DVec3::new(o.dot(ax), o.dot(ay), o.dot(normal));
    let turned_x = r.x_axis;
    let rotation = turned_x
        .dot(ay)
        .atan2(turned_x.dot(ax))
        .rem_euclid(std::f64::consts::TAU);
    (insertion, normal, rotation)
}

/// The axis and angle an item's stored matrix turns it by. A turn about Z is read
/// as the Z axis with its own angle, as the array first stored it.
fn turn_from_matrix(m: &[f64; 16]) -> (DVec3, f64) {
    let about_z =
        m[2].abs() < 1e-12 && m[6].abs() < 1e-12 && m[8].abs() < 1e-12 && m[9].abs() < 1e-12;
    if about_z {
        return (DVec3::Z, m[4].atan2(m[0]));
    }
    let r = glam::DMat3::from_cols(
        DVec3::new(m[0], m[4], m[8]),
        DVec3::new(m[1], m[5], m[9]),
        DVec3::new(m[2], m[6], m[10]),
    );
    glam::DQuat::from_mat3(&r).to_axis_angle()
}

/// The BaseNormal parameter AutoCAD stores for an array. An array about the UCS Z
/// stores +Z. An array about another axis stores the direction the axis was
/// typed in, the reverse of the axis its items turn about (measured for the axis
/// (0,0,0)-(0,1,0): the BaseNormal is (0,1,0) and the items turn about -Y).
pub(crate) fn base_normal_for(params: &ArrayParams) -> DVec3 {
    match params {
        ArrayParams::Polar { axis, .. } if (*axis - DVec3::Z).length() > 1e-9 => -*axis,
        _ => DVec3::Z,
    }
}

/// The axis an array turns about, read back from its BaseNormal: the inverse of
/// [`base_normal_for`]. Known limit: a typed axis that points up (turns about -Z)
/// stores the same BaseNormal as the default array, so it reads back as +Z. Only
/// the Y axis has been measured as a typed axis; the sign rule for the others is
/// not yet confirmed with AutoCAD.
pub(crate) fn axis_from_base_normal(base_normal: DVec3) -> DVec3 {
    if (base_normal - DVec3::Z).length() < 1e-9 {
        DVec3::Z
    } else {
        -base_normal.normalize_or_zero()
    }
}

/// `[I | anchor]`: AutoCAD's array transform, where the anchor sits.
fn anchor_matrix(anchor: DVec3) -> [f64; 16] {
    [
        1.0, 0.0, 0.0, anchor.x, //
        0.0, 1.0, 0.0, anchor.y, //
        0.0, 0.0, 1.0, anchor.z, //
        0.0, 0.0, 0.0, 1.0,
    ]
}

/// Writes the network, action, body and dependency objects for the array at
/// `insert` under `network`.
fn build_array_objects(
    document: &mut codec::CadDocument,
    network: Handle,
    insert: Handle,
    source_block: Handle,
    item_block: Handle,
    item_handles: &[Handle],
    layout: &ArrayLayout,
) {
    let action = document.allocate_handle();
    let body = document.allocate_handle();
    // AutoCAD's order: the path (when there is one), the item block, the source
    // block, then the INSERT. The INSERT comes last, as the target at the end.
    let mut targets = Vec::with_capacity(4);
    if let ArrayParams::Path { path, .. } = &layout.params {
        targets.push(*path);
    }
    targets.extend([item_block, source_block, insert]);
    let dependencies: Vec<Handle> = targets.iter().map(|_| document.allocate_handle()).collect();

    for (index, (&handle, &target)) in dependencies.iter().zip(targets.iter()).enumerate() {
        let mut object = AssociativeObject::new("ACDBASSOCDEPENDENCY", "AcDbAssocDependency");
        object.handle = handle;
        object.owner = action;
        // AutoCAD's flags: the item block is written, the source block and the path
        // are read, and the INSERT is both read and written.
        let (is_read, is_write) = if target == insert {
            (true, true)
        } else if target == item_block {
            (false, true)
        } else {
            (true, false)
        };
        object.data = AssociativeData::Dependency(AssocDependency {
            class_version: 2,
            status: 0,
            is_read_dependency: is_read,
            is_write_dependency: is_write,
            is_attached_to_object: true,
            is_delegating_to_owning_action: true,
            // AutoCAD gives the block and path dependencies order 0 and the INSERT's
            // own dependency the minimum; the body id follows the position.
            order: if target == insert { i32::MIN } else { 0 },
            dependent_on: target,
            dependency_body_id: index as i32 + 1,
            ..AssocDependency::default()
        });
        document
            .objects
            .insert(handle, ObjectType::Associative(object));
    }

    let body_object = AssociativeObject {
        handle: body,
        owner: action,
        reactors: Vec::new(),
        dxf_name: "ACDBASSOCARRAYACTIONBODY".to_string(),
        cpp_class_name: "AcDbAssocArrayActionBody".to_string(),
        data: AssociativeData::ArrayActionBody(AssocArrayActionBody {
            action_body: AssocActionBody { version: 2 },
            version: 1,
            parameter_block: layout.params.kind().parameter_block().to_string(),
            item_list_version: 0,
            item_class: "AcDbAssocArrayItem".to_string(),
            items: layout
                .placements
                .iter()
                .zip(item_handles)
                .map(|(placement, &handle)| array_item(placement, handle))
                .collect(),
            transform: anchor_matrix(layout.anchor),
            ..AssocArrayActionBody::default()
        }),
        source_version: None,
        xdictionary_handle: None,
    };
    document
        .objects
        .insert(body, ObjectType::Associative(body_object));

    let action_index = match document.objects.get(&network) {
        Some(ObjectType::Associative(AssociativeObject {
            data: AssociativeData::Network(network),
            ..
        })) => network.network_action_index + 1,
        _ => 1,
    };
    // The base normal, the origin and the base point: AutoCAD's action owns these
    // three vertex parameters, in that order.
    let mut owned: Vec<Handle> = (0..3).map(|_| document.allocate_handle()).collect();
    for (handle, (name, point)) in owned.iter().zip([
        ("BaseNormal", base_normal_for(&layout.params)),
        ("Origin", DVec3::ZERO),
        ("basePoint", DVec3::ZERO),
    ]) {
        let mut object =
            AssociativeObject::new("ACDBASSOCVERTEXACTIONPARAM", "AcDbAssocVertexActionParam");
        object.handle = *handle;
        object.owner = action;
        object.data = AssociativeData::VertexActionParam(AssocVertexActionParam {
            single_dependency: AssocSingleDependencyActionParam {
                action_param: AssocActionParam {
                    is_r2013: 1,
                    version: 0,
                    name: name.to_string(),
                },
                dependency_class_version: 0,
                dependency: Handle::NULL,
                class_version: 0,
            },
            point: vec3(point),
        });
        document
            .objects
            .insert(*handle, ObjectType::Associative(object));
    }
    // A path array also owns its RowProfile: the path curve, read from the path's
    // dependency. Only a line path is stored so far; another curve has no entry here.
    if let ArrayParams::Path { path, .. } = &layout.params {
        if let Some(EntityType::Line(line)) = document.get_entity(*path).cloned() {
            let profile = document.allocate_handle();
            let start = dvec3(line.start);
            let vector = dvec3(line.end) - start;
            let mut object =
                AssociativeObject::new("ACDBASSOCEDGEACTIONPARAM", "AcDbAssocEdgeActionParam");
            object.handle = profile;
            object.owner = action;
            object.data = AssociativeData::EdgeActionParam(AssocEdgeActionParam {
                single_dependency: AssocSingleDependencyActionParam {
                    action_param: AssocActionParam {
                        is_r2013: 1,
                        version: 0,
                        name: "RowProfile".to_string(),
                    },
                    dependency_class_version: 0,
                    dependency: dependencies[0],
                    class_version: 0,
                },
                parameter: Handle::NULL,
                has_action: true,
                // AutoCAD's line segment subcurve, code 23: start point, then the vector to the end.
                action_type: 23,
                subcurve_kind: AssocSubcurveKind::LineSegment3d,
                curve: vec![
                    AssocCurveValue::Point(line.start),
                    AssocCurveValue::Point(vec3(vector)),
                ],
            });
            document
                .objects
                .insert(profile, ObjectType::Associative(object));
            owned.push(profile);
        }
    }
    let action_object = AssociativeObject {
        handle: action,
        owner: network,
        reactors: Vec::new(),
        dxf_name: "ACDBASSOCACTION".to_string(),
        cpp_class_name: "AcDbAssocAction".to_string(),
        data: AssociativeData::Action(AssocAction {
            class_version: 2,
            geometry_status: 0,
            owning_network: network,
            action_body: body,
            action_index,
            max_dependency_index: dependencies.len() as i32,
            dependencies: dependencies
                .iter()
                .map(|&dependency| AssocActionDependency {
                    is_owned: true,
                    dependency,
                })
                .collect(),
            owned_parameters: owned,
            values: values_for(&layout.params, layout.base, layout.anchor),
            ..AssocAction::default()
        }),
        source_version: None,
        xdictionary_handle: None,
    };
    document
        .objects
        .insert(action, ObjectType::Associative(action_object));

    if let Some(ObjectType::Associative(AssociativeObject {
        data: AssociativeData::Network(network),
        ..
    })) = document.objects.get_mut(&network)
    {
        network.actions.push(AssocActionDependency {
            is_owned: true,
            dependency: action,
        });
        network.network_action_index = action_index;
    }

    // The INSERT is reactive to its own dependency, the last target.
    if let Some(entity) = document.get_entity_mut(insert) {
        entity
            .common_mut()
            .reactors
            .push(dependencies[targets.len() - 1]);
    }
    // Each anonymous block reacts to the dependency that reads or writes it, lists the
    // INSERTs that reference it, and the item block is scaled uniformly, as AutoCAD keeps them.
    for (&dependency, &target) in dependencies.iter().zip(targets.iter()) {
        if target == item_block || target == source_block {
            document.add_reactor(target, dependency);
        } else if target != insert {
            // The path curve reacts to its dependency, as AutoCAD links it.
            if let Some(entity) = document.get_entity_mut(target) {
                entity.common_mut().reactors.push(dependency);
            }
        }
    }
    set_block_inserts(document, source_block, item_handles);
    set_block_inserts(document, item_block, &[insert]);
    if let Some(record) = document
        .block_records
        .iter_mut()
        .find(|record| record.handle == item_block)
    {
        record.scale_uniformly = true;
    }
}

/// Writes the INSERTs that reference the anonymous block `block` (by its block
/// record handle) into that block record.
fn set_block_inserts(document: &mut codec::CadDocument, block: Handle, references: &[Handle]) {
    if let Some(record) = document
        .block_records
        .iter_mut()
        .find(|record| record.handle == block)
    {
        record.insert_handles = references.to_vec();
    }
}

/// The item INSERTs (`handles`, with the block each draws in `names`) that draw `name`.
fn item_handles_of(handles: &[Handle], names: &[String], name: &str) -> Vec<Handle> {
    handles
        .iter()
        .zip(names)
        .filter(|(_, drawn)| drawn.as_str() == name)
        .map(|(&handle, _)| handle)
        .collect()
}

/// One AutoCAD array item record: a point for a plain offset, a matrix for an
/// item that turns, with the item INSERT as its entity.
fn array_item(placement: &ArrayPlacement, handle: Handle) -> AssocArrayItem {
    let turns = placement.rotation != 0.0;
    AssocArrayItem {
        class_version: 0,
        location: placement.location,
        flags: if turns { 12 } else { 8 },
        uses_default_transform: !turns,
        x_direction: if turns {
            Vector3::ZERO
        } else {
            vec3(placement.offset)
        },
        transform: if turns {
            item_matrix(placement)
        } else {
            [0.0; 16]
        },
        relative_transform: None,
        first_handle: Some(handle),
        second_handle: None,
    }
}

/// The placement an item record describes.
fn placement_from_item(item: &AssocArrayItem) -> Option<ArrayPlacement> {
    if item.uses_default_transform {
        return Some(ArrayPlacement {
            location: item.location,
            rotation: 0.0,
            axis: DVec3::Z,
            offset: dvec3(item.x_direction),
        });
    }
    let m = item.transform;
    let (axis, rotation) = turn_from_matrix(&m);
    Some(ArrayPlacement {
        location: item.location,
        rotation,
        axis,
        offset: DVec3::new(m[3], m[7], m[11]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::{Circle, Line};
    use std::f64::consts::{FRAC_PI_2, TAU};

    use std::io::Cursor;

    /// A line from (0,0) to (10,0) and a circle of radius 3 at (5,5), the
    /// drawing AutoCAD's probe arrays were made from.
    fn line_and_circle(scene: &mut Scene) -> Vec<Handle> {
        let line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        let mut circle = Circle::new();
        circle.center = Vector3::new(5.0, 5.0, 0.0);
        circle.radius = 3.0;
        vec![
            scene.add_entity(EntityType::Line(line)),
            scene.add_entity(EntityType::Circle(circle)),
        ]
    }

    /// The rectangular layout of `columns` x `rows` items at `spacing`, with
    /// the base point at `base` and the anchor at the same point.
    fn rect_layout(base: DVec3, columns: u32, rows: u32, spacing: f64) -> ArrayLayout {
        let params = ArrayParams::Rectangular {
            columns,
            rows,
            levels: 1,
            column_spacing: spacing,
            row_spacing: spacing,
            row_elevation: 0.0,
            level_spacing: 1.0,
            angle: 0.0,
        };
        let placements =
            rectangular_placements(columns, spacing, 0.0, params.stacking(), DVec3::ZERO);
        ArrayLayout {
            params,
            base,
            anchor: base,
            placements,
        }
    }

    fn assert_close(a: DVec3, b: DVec3) {
        assert!((a - b).length() <= 1e-9, "{a:?} != {b:?}");
    }

    fn assert_same_layout(read: &ArrayRecord, layout: &ArrayLayout) {
        assert_eq!(read.params, layout.params);
        assert_close(read.base, layout.base);
        assert_close(read.anchor, layout.anchor);
        assert_eq!(read.placements.len(), layout.placements.len());
        for (a, b) in read.placements.iter().zip(&layout.placements) {
            assert_eq!(a.location, b.location);
            // A turn reads back in its matrix's half-open range, so compare turns.
            let turn = (a.rotation - b.rotation).rem_euclid(TAU);
            assert!(
                turn <= 1e-9 || TAU - turn <= 1e-9,
                "rotation {} != {}",
                a.rotation,
                b.rotation
            );
            assert_close(a.offset, b.offset);
        }
    }

    /// A source on a locked layer cannot be copied, so the array is refused. Then
    /// nothing is erased and no block or entity is left behind.
    #[test]
    fn an_array_refused_for_a_locked_source_changes_nothing() {
        let mut scene = Scene::new();
        let sources = line_and_circle(&mut scene);
        let mut layer = codec::tables::Layer::new("LOCKED");
        layer.handle = scene.document.allocate_handle();
        layer.flags.locked = true;
        let _ = scene.document.layers.add(layer);
        if let Some(entity) = scene.document.get_entity_mut(sources[1]) {
            entity.common_mut().layer = "LOCKED".to_string();
        }
        let entities_before = scene.document.entities().count();
        let blocks_before = scene.document.block_records.len();
        let layout = rect_layout(DVec3::new(5.0, 4.0, 0.0), 3, 3, 1.0);

        assert!(
            scene.create_associative_array(&sources, &layout).is_none(),
            "a locked source refuses the array"
        );
        assert_eq!(scene.document.entities().count(), entities_before);
        assert_eq!(scene.document.block_records.len(), blocks_before);
        for source in &sources {
            assert!(
                scene.document.get_entity(*source).is_some(),
                "the source stays"
            );
        }
    }

    #[test]
    fn rectangular_array_is_one_insert_that_reads_back_as_the_same_layout() {
        let mut scene = Scene::new();
        let sources = line_and_circle(&mut scene);
        let layout = rect_layout(DVec3::new(5.0, 4.0, 0.0), 3, 3, 1.0);
        let insert = scene
            .create_associative_array(&sources, &layout)
            .expect("the array is created");

        assert!(
            scene.document.get_entity(sources[0]).is_none(),
            "the sources leave the model space"
        );
        let Some(EntityType::Insert(array)) = scene.document.get_entity(insert) else {
            panic!("the array is one INSERT");
        };
        let item_block = array.block_name.clone();
        let read = scene
            .associative_array(insert)
            .expect("the array reads back");
        assert_eq!(read.insert, insert);
        assert!(!read.network.is_null() && !read.action.is_null() && !read.body.is_null());
        assert_eq!(read.item_block, item_block);
        assert_eq!(read.placements.len(), 9);
        assert_same_layout(&read, &layout);
        assert!(native_scope_network_handle(
            &scene.document,
            scene.document.header.model_space_block_handle
        )
        .is_some());
    }

    #[test]
    fn an_associative_array_survives_a_dxf_round_trip() {
        let mut scene = Scene::new();
        let sources = line_and_circle(&mut scene);
        let layout = rect_layout(DVec3::new(5.0, 4.0, 0.0), 2, 3, 20.0);
        let insert = scene
            .create_associative_array(&sources, &layout)
            .expect("the array is created");
        let bytes = codec::DxfWriter::new(&scene.document)
            .write_to_vec()
            .expect("the drawing writes to DXF");
        let doc = codec::DxfReader::from_reader(Cursor::new(bytes))
            .expect("open DXF")
            .read()
            .expect("read DXF");
        let mut reopened = Scene::new();
        reopened.document = doc;
        let read = reopened
            .associative_array(insert)
            .expect("the array reopens as associative");
        assert_same_layout(&read, &layout);
    }

    #[test]
    fn regenerating_changes_the_items_and_keeps_one_array() {
        let mut scene = Scene::new();
        let sources = line_and_circle(&mut scene);
        let first = rect_layout(DVec3::new(5.0, 4.0, 0.0), 3, 3, 1.0);
        let insert = scene
            .create_associative_array(&sources, &first)
            .expect("the array is created");
        let second = rect_layout(DVec3::new(5.0, 4.0, 0.0), 2, 4, 2.5);
        assert!(scene.regenerate_associative_array(insert, &second));
        let read = scene.associative_array(insert).expect("still associative");
        assert_same_layout(&read, &second);
        let items = scene
            .document
            .block_records
            .iter()
            .find(|br| br.name == read.item_block)
            .map(|br| br.entity_handles.len())
            .unwrap_or(0);
        assert_eq!(items, 8, "the old items leave the item block");
    }

    #[test]
    fn a_polar_array_turns_each_item_about_the_centre() {
        let mut scene = Scene::new();
        let sources = line_and_circle(&mut scene);
        let center = DVec3::ZERO;
        let base = DVec3::new(5.0, 4.0, 0.0);
        let params = ArrayParams::Polar {
            items: 4,
            fill_angle: TAU,
            rows: 1,
            row_spacing: 0.0,
            row_elevation: 0.0,
            levels: 1,
            level_spacing: 0.0,
            rotate_items: true,
            axis: DVec3::Z,
        };
        let placements = polar_placements(4, TAU, true, center, base, DVec3::Z, params.stacking());
        let layout = ArrayLayout {
            params,
            base,
            anchor: center,
            placements,
        };
        assert!((layout.placements[1].rotation - FRAC_PI_2).abs() <= 1e-9);
        assert_close(layout.placements[1].offset, DVec3::new(-4.0, 5.0, 0.0));
        let insert = scene
            .create_associative_array(&sources, &layout)
            .expect("the polar array is created");
        let read = scene.associative_array(insert).expect("reads back");
        assert_eq!(read.params.kind(), ArrayKind::Polar);
        assert_same_layout(&read, &layout);
    }

    #[test]
    fn a_path_array_keeps_its_path_and_its_item_placements() {
        let mut scene = Scene::new();
        let sources = line_and_circle(&mut scene);
        let mut path =
            Line::from_points(Vector3::new(0.0, 10.0, 0.0), Vector3::new(30.0, 10.0, 0.0));
        path.common.handle = Handle::NULL;
        let path_handle = scene.add_entity(EntityType::Line(path));
        let base = DVec3::new(0.0, 10.0, 0.0);
        let motions: Vec<(f64, DVec3)> = (1..5)
            .map(|k| (0.0, DVec3::new(3.0 * k as f64, 0.0, 0.0)))
            .collect();
        let params = ArrayParams::Path {
            items: 5,
            item_spacing: 3.0,
            rows: 1,
            row_spacing: 0.0,
            row_elevation: 0.0,
            levels: 1,
            level_spacing: 0.0,
            align_items: true,
            divide: false,
            maintain_z: true,
            tangent: 0.0,
            path: path_handle,
        };
        let placements = motion_placements(&motions, base, base, params.stacking());
        let layout = ArrayLayout {
            params,
            base,
            anchor: base,
            placements,
        };
        let insert = scene
            .create_associative_array(&sources, &layout)
            .expect("the path array is created");
        let read = scene.associative_array(insert).expect("reads back");
        assert_same_layout(&read, &layout);
        match read.params {
            ArrayParams::Path { path, .. } => assert_eq!(path, path_handle),
            _ => panic!("a path array reads back as a path array"),
        }
    }
}

/// The placements of a path array from each item's rigid motion after the origin,
/// `(rotation, translation)`: the origin's base point is `base`, and an item's base
/// point lands at `translation + R base`.
#[cfg(test)]
fn motion_placements(
    motions: &[(f64, DVec3)],
    anchor: DVec3,
    base: DVec3,
    stacking: Stacking,
) -> Vec<ArrayPlacement> {
    let poses: Vec<(f64, DVec3)> =
        std::iter::once((0.0, base))
            .chain(motions.iter().map(|(rotation, translation)| {
                (*rotation, *translation + rotate_z(base, *rotation))
            }))
            .collect();
    path_placements_at(&poses, anchor, stacking)
}

#[cfg(test)]
mod dwg_round_trip_tests {
    use super::*;
    use codec::entities::{Circle, Line};
    use std::io::Cursor;

    /// An associative array is kept through the DWG writer and reader as one
    /// editable array with the same layout.
    #[test]
    fn an_associative_array_survives_a_dwg_round_trip() {
        let mut scene = Scene::new();
        let line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        let mut circle = Circle::new();
        circle.center = Vector3::new(5.0, 5.0, 0.0);
        circle.radius = 3.0;
        let sources = vec![
            scene.add_entity(EntityType::Line(line)),
            scene.add_entity(EntityType::Circle(circle)),
        ];
        let base = DVec3::new(5.0, 4.0, 0.0);
        let params = ArrayParams::Rectangular {
            columns: 3,
            rows: 2,
            levels: 1,
            column_spacing: 20.0,
            row_spacing: 15.0,
            row_elevation: 0.0,
            level_spacing: 1.0,
            angle: 0.0,
        };
        let placements = rectangular_placements(3, 20.0, 0.0, params.stacking(), DVec3::ZERO);
        let layout = ArrayLayout {
            params,
            base,
            anchor: base,
            placements,
        };
        let insert = scene
            .create_associative_array(&sources, &layout)
            .expect("the array is created");
        let bytes =
            codec::DwgWriter::write_to_vec(&scene.document).expect("the drawing writes to DWG");
        let doc = codec::DwgReader::from_stream(Cursor::new(bytes))
            .read()
            .expect("read DWG");
        let mut reopened = Scene::new();
        reopened.document = doc;
        let read = reopened
            .associative_array(insert)
            .expect("the array reopens as associative from DWG");
        assert_eq!(read.params, layout.params);
        assert_eq!(read.placements.len(), 6);
        assert!((read.base - base).length() <= 1e-9);
    }
}

#[cfg(test)]
mod rows_and_levels_tests {
    //! The item positions of rows and levels, checked against AutoCAD 2027's
    //! DXF output for the same arrays: a polar array's second row sits 12 further
    //! out along the radius, a path array's second row 3 along the item's normal,
    //! and levels rise in Z.
    use super::*;
    use std::f64::consts::TAU;

    fn assert_close(a: DVec3, b: DVec3) {
        assert!((a - b).length() <= 1e-9, "{a:?} != {b:?}");
    }

    #[test]
    fn polar_rows_step_outward_along_the_radius_and_levels_rise() {
        let center = DVec3::ZERO;
        let base = DVec3::new(15.0, 4.0, 0.0);
        let stacking = Stacking {
            rows: 2,
            row_spacing: 12.0,
            row_elevation: 0.0,
            levels: 2,
            level_spacing: 1.0,
        };
        let placements = polar_placements(4, TAU, true, center, base, DVec3::Z, stacking);
        assert_eq!(placements.len(), 4 * 2 * 2);
        // Item 0: (row 0, level 0), (row 0, level 1), (row 1, level 0), (row 1, level 1).
        assert_close(placements[0].offset, base);
        assert_close(placements[1].offset, base + DVec3::Z);
        let outward = base.normalize() * 12.0;
        assert_close(placements[2].offset, base + outward);
        assert_eq!(placements[2].location, [0, 1, 0]);
        // Item 1 is turned by a right angle about the centre.
        assert!((placements[4].rotation - std::f64::consts::FRAC_PI_2).abs() <= 1e-9);
        assert_close(placements[4].offset, DVec3::new(-4.0, 15.0, 0.0));
    }

    #[test]
    fn path_rows_step_along_the_item_normal_and_levels_rise() {
        let base = DVec3::new(0.0, 10.0, 0.0);
        let stacking = Stacking {
            rows: 2,
            row_spacing: 3.0,
            row_elevation: 0.0,
            levels: 2,
            level_spacing: 1.0,
        };
        let motions = vec![(0.0, DVec3::new(3.0, 0.0, 0.0))];
        let placements = motion_placements(&motions, base, base, stacking);
        assert_eq!(placements.len(), 2 * 2 * 2);
        // The origin item's second row sits 3 above it, as AutoCAD writes it.
        assert_close(placements[2].offset, DVec3::new(0.0, 3.0, 0.0));
        assert_close(placements[1].offset, DVec3::Z);
        // The second item's base point is 3 along the path.
        assert_close(placements[4].offset, DVec3::new(3.0, 0.0, 0.0));
        assert_close(placements[6].offset, DVec3::new(3.0, 3.0, 0.0));
    }
}

/// The objects of the anonymous block `name`, in the block's order.
fn block_objects(document: &codec::CadDocument, name: &str) -> Vec<EntityType> {
    block_record_handle(document, name)
        .map(|block| {
            block_members(document, block)
                .into_iter()
                .filter_map(|member| document.get_entity(member).cloned())
                .collect()
        })
        .unwrap_or_default()
}

/// The copies of an associative array's sources that EXPLODE writes: for each
/// item, the source objects carried to the item's place, in the order AutoCAD
/// writes them (item by item, each item's objects in source order).
pub fn exploded_array_pieces(
    document: &codec::CadDocument,
    record: &ArrayRecord,
) -> Vec<EntityType> {
    let mut members_of: std::collections::HashMap<&str, Vec<EntityType>> = Default::default();
    let mut pieces = Vec::new();
    for (placement, name) in record.placements.iter().zip(&record.item_blocks) {
        // Stored relative to the base: rotate about the origin, then place the
        // item at anchor + offset. A replaced item explodes its replacement.
        let item_at = record.anchor + placement.offset;
        let members = members_of
            .entry(name.as_str())
            .or_insert_with(|| block_objects(document, name));
        for member in members.iter() {
            let mut piece = member.clone();
            let common = piece.common_mut();
            common.handle = Handle::NULL;
            common.owner_handle = Handle::NULL;
            common.reactors.clear();
            common.xdictionary_handle = None;
            if placement.rotation != 0.0 {
                crate::scene::view::dispatch::apply_transform(
                    &mut piece,
                    &EntityTransform::Rotate {
                        center: DVec3::ZERO,
                        axis: placement.axis,
                        angle_rad: placement.rotation,
                    },
                );
            }
            crate::scene::view::dispatch::apply_transform(
                &mut piece,
                &EntityTransform::Translate(item_at),
            );
            pieces.push(piece);
        }
    }
    pieces
}

impl Scene {
    /// Removes the storage of the associative array at `insert` that is not a
    /// drawn object: its item INSERTs, the source objects (already copied into
    /// the explode pieces), the two anonymous blocks, and the action with its
    /// body and dependencies. The network keeps its other actions. Returns false
    /// when `insert` is not an associative array.
    pub(crate) fn remove_associative_array_storage(&mut self, insert: Handle) -> bool {
        let Some(record) = self.associative_array(insert) else {
            return false;
        };
        self.poison_undo_recording();
        let document = &mut self.document;
        if let Some(action) = replacement_action_of(document, &record) {
            remove_replacement_action(document, &record, action);
        }
        if let Some(item_block) = block_record_handle(document, &record.item_block) {
            for item in block_members(document, item_block) {
                document.remove_entity(item);
            }
        }
        if let Some(source_block) = block_record_handle(document, &record.source_block) {
            for member in block_members(document, source_block) {
                document.remove_entity(member);
            }
        }
        // The replacement blocks of replaced items leave with the items.
        let mut replacements: Vec<&String> = record
            .item_blocks
            .iter()
            .filter(|name| **name != record.source_block)
            .collect();
        replacements.sort();
        replacements.dedup();
        for name in replacements {
            document.remove_block_definition(name);
        }
        document.remove_block_definition(&record.item_block);
        document.remove_block_definition(&record.source_block);
        // The action's own objects: its body and dependencies are owned by it.
        let owned: Vec<Handle> = document
            .objects
            .iter()
            .filter_map(|(handle, object)| match object {
                ObjectType::Associative(object) if object.owner == record.action => Some(*handle),
                _ => None,
            })
            .collect();
        for handle in owned {
            document.objects.remove(&handle);
        }
        document.objects.remove(&record.action);
        if let Some(ObjectType::Associative(AssociativeObject {
            data: AssociativeData::Network(network),
            ..
        })) = document.objects.get_mut(&record.network)
        {
            network
                .actions
                .retain(|link| link.dependency != record.action);
            network.network_action_index = network.actions.len() as i32;
        }
        self.bump_geometry();
        true
    }
}

impl Scene {
    /// ASsociative No: the associative array at `insert` is replaced by its
    /// items as separate objects (the copies EXPLODE makes, in the array's owner),
    /// and its array definition is removed. Returns the number of objects made,
    /// or `None` when `insert` is not an associative array (nothing changes).
    pub fn dissociate_associative_array(&mut self, insert: Handle) -> Option<usize> {
        let record = self.associative_array(insert)?;
        let owner = self
            .document
            .get_entity(insert)
            .map(|entity| entity.common().owner_handle)
            .filter(|owner| !owner.is_null())
            .unwrap_or(self.document.header.model_space_block_handle);
        let mut pieces = exploded_array_pieces(&self.document, &record);
        for piece in &mut pieces {
            piece.common_mut().owner_handle = owner;
        }
        // The objects are added first; a refused add takes them back and leaves the array.
        let mut added = Vec::with_capacity(pieces.len());
        for piece in pieces {
            let handle = self.add_entity(piece);
            if handle.is_null() {
                self.rollback_new_entities(&added);
                return None;
            }
            added.push(handle);
        }
        self.remove_associative_array_storage(insert);
        self.erase_entities(&[insert]);
        Some(added.len())
    }

    /// REPlace: `objects` replace what `targets` name. An item target draws a copy
    /// of the objects in its own replacement block; a source target makes the copy
    /// the array's source, which every item without its own replacement draws. Each
    /// copy is translated by `-base`, so the base point lands where the item's base
    /// point is. The objects leave the drawing. Returns false, changing nothing,
    /// when `insert` is not an associative array, a target is not one of its items
    /// or is named twice, or a copy cannot be made.
    pub fn replace_associative_array_items(
        &mut self,
        insert: Handle,
        objects: &[Handle],
        base: DVec3,
        targets: &[ArrayReplaceTarget],
    ) -> bool {
        let Some(record) = self.associative_array(insert) else {
            return false;
        };
        if objects.is_empty() || targets.is_empty() || objects.contains(&insert) {
            return false;
        }
        let mut slots: Vec<Option<usize>> = Vec::with_capacity(targets.len());
        for (index, target) in targets.iter().enumerate() {
            if targets[..index].contains(target) {
                return false;
            }
            match target {
                ArrayReplaceTarget::Item(location) => {
                    match record
                        .placements
                        .iter()
                        .position(|p| p.location == *location)
                    {
                        Some(slot) => slots.push(Some(slot)),
                        None => return false,
                    }
                }
                ArrayReplaceTarget::Source => slots.push(None),
            }
        }
        let Some(source_block) = block_record_handle(&self.document, &record.source_block) else {
            return false;
        };
        self.poison_undo_recording();
        // Every copy set and replacement block is made first; a failure takes them
        // all back, so the objects and the array are touched only once the array can take the change.
        let mut copy_sets: Vec<Vec<Handle>> = Vec::with_capacity(targets.len());
        for _ in targets {
            let copies = self.copy_entities(objects, &EntityTransform::Translate(-base));
            if copies.len() != objects.len() {
                self.abandon_replacement(&[], &copy_sets);
                self.rollback_new_entities(&copies);
                return false;
            }
            copy_sets.push(copies);
        }
        let mut blocks: Vec<Option<(String, Handle)>> = Vec::with_capacity(targets.len());
        for slot in &slots {
            if slot.is_none() {
                blocks.push(None);
                continue;
            }
            let name = free_anonymous_block_name(&self.document);
            match add_anonymous_block(&mut self.document, &name) {
                Some(block) => blocks.push(Some((name, block))),
                None => {
                    let made: Vec<(String, Handle)> = blocks.iter().flatten().cloned().collect();
                    self.abandon_replacement(&made, &copy_sets);
                    return false;
                }
            }
        }
        for ((slot, copies), block) in slots.iter().zip(copy_sets).zip(blocks) {
            match (slot, block) {
                (None, _) => {
                    // The source: the old objects leave, the copies take their place.
                    for member in block_members(&self.document, source_block) {
                        remove_from_block_list(&mut self.document, source_block, member);
                        self.document.remove_entity(member);
                    }
                    for copy in &copies {
                        move_into_block(&mut self.document, *copy, source_block);
                    }
                }
                (Some(slot), Some((name, block))) => {
                    let item = record.item_inserts[*slot];
                    // The replacement the item drew before leaves.
                    let previous = record.item_blocks[*slot].clone();
                    if previous != record.source_block {
                        self.remove_block_objects(&previous);
                        self.remove_anonymous_block(&previous);
                    }
                    if let Some(EntityType::Insert(item)) = self.document.get_entity_mut(item) {
                        item.block_name = name;
                    }
                    for copy in &copies {
                        move_into_block(&mut self.document, *copy, block);
                    }
                    set_block_inserts(&mut self.document, block, &[item]);
                }
                (Some(_), None) => {}
            }
        }
        self.erase_entities(objects);
        // Only an item REPlace moves the stored base point; a source REPlace keeps it.
        let item_replaced = slots.iter().any(Option::is_some);
        self.sync_replacement_action(insert, item_replaced.then_some(base));
        self.bump_geometry();
        true
    }

    /// Takes back the replacement blocks and copies of a REPlace that cannot finish.
    fn abandon_replacement(&mut self, blocks: &[(String, Handle)], copy_sets: &[Vec<Handle>]) {
        for (name, _) in blocks {
            self.remove_anonymous_block(name);
        }
        for copies in copy_sets {
            self.rollback_new_entities(copies);
        }
    }

    /// Erases the objects of the anonymous block `name`, its member list emptied.
    fn remove_block_objects(&mut self, name: &str) {
        if let Some(block) = block_record_handle(&self.document, name) {
            for member in block_members(&self.document, block) {
                remove_from_block_list(&mut self.document, block, member);
                self.document.remove_entity(member);
            }
        }
    }

    /// RESet: every replaced item of the array at `insert` draws the source again,
    /// and its replacement leaves. Returns the number of items reset, or `None` when
    /// `insert` is not an associative array.
    pub fn reset_associative_array_items(&mut self, insert: Handle) -> Option<usize> {
        let record = self.associative_array(insert)?;
        let replaced: Vec<usize> = (0..record.item_inserts.len())
            .filter(|&slot| record.item_blocks[slot] != record.source_block)
            .collect();
        if replaced.is_empty() {
            return Some(0);
        }
        self.poison_undo_recording();
        for &slot in &replaced {
            let previous = record.item_blocks[slot].clone();
            if let Some(EntityType::Insert(item)) =
                self.document.get_entity_mut(record.item_inserts[slot])
            {
                item.block_name = record.source_block.clone();
            }
            self.remove_block_objects(&previous);
            self.remove_anonymous_block(&previous);
        }
        if let Some(source) = block_record_handle(&self.document, &record.source_block) {
            set_block_inserts(&mut self.document, source, &record.item_inserts);
        }
        self.sync_replacement_action(insert, None);
        self.bump_geometry();
        Some(replaced.len())
    }

    /// The source block of the array at `insert` with the transforms that place
    /// it at the item at `location`, as the drawing shows that item: `(forward,
    /// inverse)` between source coordinates and the drawing. `None` when `insert` is
    /// not an array or has no item at `location`.
    pub fn array_source_placement(
        &self,
        insert: Handle,
        location: [i32; 3],
    ) -> Option<(String, Transform, Transform)> {
        let record = self.associative_array(insert)?;
        let slot = record
            .placements
            .iter()
            .position(|p| p.location == location)?;
        let EntityType::Insert(array) = self.document.get_entity(insert)? else {
            return None;
        };
        let EntityType::Insert(item) = self.document.get_entity(record.item_inserts[slot])? else {
            return None;
        };
        let (anchor_forward, anchor_inverse) = insert_placement(array);
        let (item_forward, item_inverse) = insert_placement(item);
        Some((
            record.source_block.clone(),
            anchor_forward.compose(&item_forward),
            item_inverse.compose(&anchor_inverse),
        ))
    }

    /// The items of the array at `insert`, each as its item INSERT and location.
    /// `None` when `insert` is not an associative array.
    pub fn array_item_picks(&self, insert: Handle) -> Option<ArrayItemPicks> {
        let record = self.associative_array(insert)?;
        Some(ArrayItemPicks {
            items: record
                .item_inserts
                .iter()
                .zip(&record.placements)
                .map(|(&item, placement)| (item, placement.location))
                .collect(),
        })
    }

    /// The wires a pick on the items of the array at `insert` is tested against.
    /// Each item INSERT is tessellated on its own, so its wires carry the item's
    /// handle, whatever the item draws (a line, a text run, a hatch outline, a
    /// solid's edges). The drawing's wires carry the array's handle and are not
    /// used. `None` when `insert` is not an associative array.
    pub fn array_item_pick_wires(&self, insert: Handle) -> Option<Vec<crate::scene::WireModel>> {
        let record = self.associative_array(insert)?;
        let dims = crate::entities::dimension::DimensionPassIndex::new(&self.document);
        let selected = Default::default();
        let mut wires = Vec::new();
        for &item in &record.item_inserts {
            let Some(entity) = self.document.get_entity(item) else {
                continue;
            };
            wires.extend(crate::scene::convert::tess::tessellate_entity(
                &self.document,
                &selected,
                None,
                [1.0, 1.0, 1.0, 1.0],
                1.0,
                self.model_linetype_factor(),
                None,
                entity,
                None,
                None,
                None,
                false,
                &dims,
            ));
        }
        Some(wires)
    }
}

/// One target of REPlace: an item of the array, by its location, or the source
/// that every item without its own replacement draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ArrayReplaceTarget {
    Item([i32; 3]),
    Source,
}

/// The items of an array as an entity pick sees them: each item INSERT with the
/// location it sits at. A pick on an item reports its INSERT (see
/// `Scene::array_item_pick_wires`); this maps that handle to the location.
#[derive(Debug, Clone)]
pub struct ArrayItemPicks {
    items: Vec<(Handle, [i32; 3])>,
}

impl ArrayItemPicks {
    /// The location of the item whose INSERT is `item`, or `None` when it is not one of the items.
    pub fn location_of(&self, item: Handle) -> Option<[i32; 3]> {
        self.items
            .iter()
            .find(|(handle, _)| *handle == item)
            .map(|(_, location)| *location)
    }
}

#[cfg(test)]
mod network_sharing_tests {
    use super::*;
    use codec::entities::{Circle, Line};

    /// The constraint graph is rebuilt from the owner's network on every
    /// parametric sync; an array's action shares that network and must survive.
    #[test]
    fn an_associative_array_survives_the_constraint_graph_rebuild() {
        let mut scene = Scene::new();
        let line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        let mut circle = Circle::new();
        circle.center = Vector3::new(5.0, 5.0, 0.0);
        circle.radius = 3.0;
        let sources = vec![
            scene.add_entity(EntityType::Line(line)),
            scene.add_entity(EntityType::Circle(circle)),
        ];
        let base = DVec3::new(5.0, 4.0, 0.0);
        let params = ArrayParams::Rectangular {
            columns: 2,
            rows: 2,
            levels: 1,
            column_spacing: 15.0,
            row_spacing: 12.0,
            row_elevation: 0.0,
            level_spacing: 1.0,
            angle: 0.0,
        };
        let placements = rectangular_placements(2, 15.0, 0.0, params.stacking(), DVec3::ZERO);
        let layout = ArrayLayout {
            params,
            base,
            anchor: base,
            placements,
        };
        let insert = scene
            .create_associative_array(&sources, &layout)
            .expect("the array is created");
        scene.sync_native_parametric_graph();
        let read = scene
            .associative_array(insert)
            .expect("the array is still associative after the constraint graph is rebuilt");
        assert_eq!(read.placements.len(), 4);
    }
}

#[cfg(test)]
mod dxf_header_codes_tests {
    use super::*;

    /// AutoCAD reads a header variable by its group code: $SHADEDGE and $TIMEZONE
    /// are code 70 and $LOFTNORMALS is code 280. A wrong code makes AutoCAD discard
    /// the drawing, so the DXF header is checked against AutoCAD's codes.
    #[test]
    fn dxf_header_uses_autocads_group_codes_for_the_variables_it_writes() {
        let scene = Scene::new();
        let bytes = codec::DxfWriter::new(&scene.document)
            .write_to_vec()
            .expect("the drawing writes to DXF");
        let text = String::from_utf8(bytes).expect("DXF text is UTF-8");
        let lines: Vec<&str> = text.lines().collect();
        for (name, code) in [
            ("$SHADEDGE", "70"),
            ("$LOFTNORMALS", "280"),
            ("$TIMEZONE", "70"),
        ] {
            let at = lines
                .iter()
                .position(|line| line.trim() == name)
                .unwrap_or_else(|| panic!("{name} is written"));
            assert_eq!(lines[at - 1].trim(), "9", "{name} starts a header variable");
            assert_eq!(lines[at + 1].trim(), code, "{name} group code");
        }
    }
}

#[cfg(test)]
mod replacement_tests {
    //! REPlace, RESet and the source of an array's items at the storage level: a
    //! replaced item draws its own replacement block, the array body records which
    //! items were replaced, and a regeneration, an explode and a DWG save keep them.
    use super::*;
    use codec::entities::{Circle, Line};
    use std::io::Cursor;

    /// A grid of the circle of radius 2 at the origin, based at the origin.
    fn array_of_circle(scene: &mut Scene) -> Handle {
        let mut circle = Circle::new();
        circle.center = Vector3::new(0.0, 0.0, 0.0);
        circle.radius = 2.0;
        let source = scene.add_entity(EntityType::Circle(circle));
        scene
            .create_associative_array(&[source], &grid_layout(4, 2, 10.0))
            .expect("the array is created")
    }

    fn grid_layout(columns: u32, rows: u32, spacing: f64) -> ArrayLayout {
        let params = ArrayParams::Rectangular {
            columns,
            rows,
            levels: 1,
            column_spacing: spacing,
            row_spacing: spacing,
            row_elevation: 0.0,
            level_spacing: 1.0,
            angle: 0.0,
        };
        let placements =
            rectangular_placements(columns, spacing, 0.0, params.stacking(), DVec3::ZERO);
        ArrayLayout {
            params,
            base: DVec3::ZERO,
            anchor: DVec3::ZERO,
            placements,
        }
    }

    /// The line from `from` to `to`, added to the drawing.
    fn line(scene: &mut Scene, from: DVec3, to: DVec3) -> Handle {
        scene.add_entity(EntityType::Line(Line::from_points(vec3(from), vec3(to))))
    }

    fn near(v: Vector3, x: f64, y: f64, z: f64) -> bool {
        (v.x - x).abs() < 1e-9 && (v.y - y).abs() < 1e-9 && (v.z - z).abs() < 1e-9
    }

    /// Replaces the item at column 1 with the line from (100,0) to (103,0), based there.
    fn replace_item_one(scene: &mut Scene, insert: Handle) -> Handle {
        let object = line(
            scene,
            DVec3::new(100.0, 0.0, 0.0),
            DVec3::new(103.0, 0.0, 0.0),
        );
        assert!(scene.replace_associative_array_items(
            insert,
            &[object],
            DVec3::new(100.0, 0.0, 0.0),
            &[ArrayReplaceTarget::Item([1, 0, 0])],
        ));
        object
    }

    /// The anonymous block the item at `location` draws.
    fn drawn_block(record: &ArrayRecord, location: [i32; 3]) -> String {
        let slot = record
            .placements
            .iter()
            .position(|p| p.location == location)
            .expect("the item is in the array");
        record.item_blocks[slot].clone()
    }

    #[test]
    fn a_replaced_item_draws_its_replacement_at_its_place_and_survives_dwg() {
        let mut scene = Scene::new();
        let insert = array_of_circle(&mut scene);
        let object = replace_item_one(&mut scene, insert);
        assert!(
            scene.document.get_entity(object).is_none(),
            "the object leaves the drawing"
        );

        let record = scene.associative_array(insert).expect("still associative");
        let replacement = drawn_block(&record, [1, 0, 0]);
        assert_ne!(
            replacement, record.source_block,
            "the item draws its replacement"
        );
        assert_eq!(
            record
                .item_blocks
                .iter()
                .filter(|name| **name != record.source_block)
                .count(),
            1,
            "only that item is replaced"
        );
        // The replacement is the line relative to the base point, placed at the item.
        let slot = record
            .placements
            .iter()
            .position(|p| p.location == [1, 0, 0])
            .unwrap();
        match scene.document.get_entity(record.item_inserts[slot]) {
            Some(EntityType::Insert(item)) => {
                assert!(
                    near(item.insert_point, 10.0, 0.0, 0.0),
                    "{:?}",
                    item.insert_point
                )
            }
            other => panic!("the item is an INSERT: {other:?}"),
        }
        let members = block_objects(&scene.document, &replacement);
        assert!(
            matches!(members.as_slice(), [EntityType::Line(line)] if near(line.start, 0.0, 0.0, 0.0) && near(line.end, 3.0, 0.0, 0.0)),
            "{members:?}"
        );

        let picks = scene
            .array_item_picks(insert)
            .expect("the items can be picked");
        assert_eq!(
            picks.location_of(record.item_inserts[slot]),
            Some([1, 0, 0])
        );
        assert_eq!(picks.location_of(Handle::NULL), None);

        let bytes = codec::DwgWriter::write_to_vec(&scene.document).expect("the drawing writes");
        let doc = codec::DwgReader::from_stream(Cursor::new(bytes))
            .read()
            .expect("the drawing reads back");
        let mut reopened = Scene::new();
        reopened.document = doc;
        let read = reopened
            .associative_array(insert)
            .expect("the array reopens");
        let read_block = drawn_block(&read, [1, 0, 0]);
        assert_ne!(
            read_block, read.source_block,
            "the replaced item reads back replaced"
        );
        assert!(
            replacement_action_of(&reopened.document, &read).is_some(),
            "the modify action survives the DWG save"
        );
        let members = block_objects(&reopened.document, &read_block);
        assert!(
            matches!(members.as_slice(), [EntityType::Line(_)]),
            "{members:?}"
        );
    }

    #[test]
    fn a_source_replacement_changes_every_item_that_draws_the_source() {
        let mut scene = Scene::new();
        let insert = array_of_circle(&mut scene);
        let object = line(
            &mut scene,
            DVec3::new(100.0, 0.0, 0.0),
            DVec3::new(103.0, 0.0, 0.0),
        );
        assert!(scene.replace_associative_array_items(
            insert,
            &[object],
            DVec3::new(100.0, 0.0, 0.0),
            &[ArrayReplaceTarget::Source],
        ));
        let record = scene.associative_array(insert).expect("still associative");
        assert!(
            record
                .item_blocks
                .iter()
                .all(|name| *name == record.source_block),
            "every item draws the new source"
        );
        let members = block_objects(&scene.document, &record.source_block);
        assert!(
            matches!(members.as_slice(), [EntityType::Line(_)]),
            "{members:?}"
        );
    }

    #[test]
    fn reset_restores_the_replaced_item_and_drops_its_replacement() {
        let mut scene = Scene::new();
        let insert = array_of_circle(&mut scene);
        replace_item_one(&mut scene, insert);
        let replacement = drawn_block(&scene.associative_array(insert).unwrap(), [1, 0, 0]);

        assert_eq!(scene.reset_associative_array_items(insert), Some(1));
        let record = scene.associative_array(insert).expect("still associative");
        assert!(record
            .item_blocks
            .iter()
            .all(|name| *name == record.source_block));
        assert!(block_record_handle(&scene.document, &replacement).is_none());
        assert_eq!(
            scene.reset_associative_array_items(insert),
            Some(0),
            "nothing left to reset"
        );
    }

    #[test]
    fn the_item_pick_wires_are_named_by_each_items_insert() {
        let mut scene = Scene::new();
        let insert = array_of_circle(&mut scene);
        let record = scene.associative_array(insert).expect("still associative");
        let wires = scene.array_item_pick_wires(insert).expect("an array");
        let names: std::collections::HashSet<String> =
            wires.iter().map(|wire| wire.name.clone()).collect();
        let items: std::collections::HashSet<String> = record
            .item_inserts
            .iter()
            .map(|item| item.value().to_string())
            .collect();
        assert_eq!(
            names, items,
            "every item has wires, and only items do: the drawing's wires carry the array's handle"
        );
        let picks = scene.array_item_picks(insert).expect("an array");
        assert_eq!(picks.location_of(record.item_inserts[0]), Some([0, 0, 0]));
    }

    #[test]
    fn a_replacement_is_a_modify_action_beside_the_array_action_as_autocad_writes_it() {
        let mut scene = Scene::new();
        let insert = array_of_circle(&mut scene);
        replace_item_one(&mut scene, insert);
        let record = scene.associative_array(insert).expect("still associative");
        let array_body = match scene.document.objects.get(&record.body) {
            Some(ObjectType::Associative(AssociativeObject {
                data: AssociativeData::ArrayActionBody(body),
                ..
            })) => body.clone(),
            _ => panic!("the array action keeps its array body"),
        };
        assert_eq!(
            array_body.items.len(),
            8,
            "the array action keeps every item"
        );
        let slot = record
            .placements
            .iter()
            .position(|p| p.location == [1, 0, 0])
            .expect("the replaced item is in the array");
        let item = &array_body.items[slot];
        assert_eq!(item.flags, 24, "a replaced item is flagged 16 on top of 8");
        let modify = item
            .second_handle
            .expect("the replaced item names its modify body");
        let (modify_items, locations) = match scene.document.objects.get(&modify) {
            Some(ObjectType::Associative(AssociativeObject {
                data: AssociativeData::ArrayModifyActionBody(modify),
                ..
            })) => (modify.body.items.clone(), modify.item_locations.clone()),
            _ => panic!("the replaced item names a modify body"),
        };
        assert_eq!(locations, vec![[1, 0, 0]]);
        assert_eq!(
            modify_items.len(),
            1,
            "the modify body lists only the replaced item"
        );
        assert_eq!(modify_items[0].first_handle, item.first_handle);

        let action = replacement_action_of(&scene.document, &record)
            .expect("the modify action is in the array's network");
        let action_data = match scene.document.objects.get(&action) {
            Some(ObjectType::Associative(AssociativeObject {
                data: AssociativeData::Action(data),
                ..
            })) => data.clone(),
            _ => panic!("the modify action is an action"),
        };
        assert_eq!(action_data.action_body, modify);
        assert_eq!(action_data.action_index, 2, "it follows the array action");
        assert_eq!(
            action_data.dependencies.len(),
            2,
            "the item block, and the replacement block"
        );
        assert_eq!(
            action_base_point(&scene.document, action),
            Some(DVec3::new(100.0, 0.0, 0.0)),
            "the base point of the replacement"
        );
        let item_block = block_record_handle(&scene.document, &record.item_block).unwrap();
        let array_write = written_dependency_of(&scene.document, record.action, item_block)
            .expect("the array writes its item block");
        let linked = match scene.document.objects.get(&array_write) {
            Some(ObjectType::Associative(AssociativeObject {
                data: AssociativeData::Dependency(dependency),
                ..
            })) => dependency.node,
            _ => panic!("the array's item-block write is a dependency"),
        };
        assert_eq!(
            linked, action_data.dependencies[0].dependency,
            "the array's write links to the modify action's item-block read"
        );
        let network = match scene.document.objects.get(&record.network) {
            Some(ObjectType::Associative(AssociativeObject {
                data: AssociativeData::Network(network),
                ..
            })) => network.clone(),
            _ => panic!("the array's network is a network"),
        };
        assert_eq!(network.network_action_index, 2);
        assert!(network.actions.iter().any(|link| link.dependency == action));

        assert_eq!(scene.reset_associative_array_items(insert), Some(1));
        let record = scene.associative_array(insert).expect("still associative");
        assert!(
            replacement_action_of(&scene.document, &record).is_none(),
            "RESet leaves no modify action"
        );
        let item = scene
            .document
            .objects
            .get(&record.body)
            .and_then(|object| match object {
                ObjectType::Associative(AssociativeObject {
                    data: AssociativeData::ArrayActionBody(body),
                    ..
                }) => Some(body.items[slot].clone()),
                _ => None,
            })
            .expect("the array body is still there");
        assert_eq!(item.flags, 8, "the reset item is an ordinary item");
        assert_eq!(item.second_handle, None);
    }

    #[test]
    fn regenerating_keeps_a_replaced_item_at_its_location() {
        let mut scene = Scene::new();
        let insert = array_of_circle(&mut scene);
        replace_item_one(&mut scene, insert);

        assert!(scene.regenerate_associative_array(insert, &grid_layout(3, 2, 10.0)));
        let record = scene.associative_array(insert).expect("still associative");
        let kept = drawn_block(&record, [1, 0, 0]);
        assert_ne!(kept, record.source_block, "the item keeps its replacement");
        let members = block_objects(&scene.document, &kept);
        assert!(
            matches!(members.as_slice(), [EntityType::Line(_)]),
            "{members:?}"
        );

        // A layout without that column drops the replacement with its item.
        assert!(scene.regenerate_associative_array(insert, &grid_layout(1, 2, 10.0)));
        assert!(block_record_handle(&scene.document, &kept).is_none());
        let record = scene.associative_array(insert).expect("still associative");
        assert!(record
            .item_blocks
            .iter()
            .all(|name| *name == record.source_block));
    }

    #[test]
    fn exploding_a_replaced_array_writes_the_replacement_at_its_place() {
        let mut scene = Scene::new();
        let insert = array_of_circle(&mut scene);
        replace_item_one(&mut scene, insert);
        let record = scene.associative_array(insert).expect("still associative");

        let pieces = exploded_array_pieces(&scene.document, &record);
        assert_eq!(pieces.len(), 8, "one object per item");
        let lines: Vec<&Line> = pieces
            .iter()
            .filter_map(|piece| match piece {
                EntityType::Line(line) => Some(line),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 1, "the replacement, and only it, is a line");
        assert!(near(lines[0].start, 10.0, 0.0, 0.0) && near(lines[0].end, 13.0, 0.0, 0.0));
    }

    /// The AutoCAD 2018 sample of a 4 by 2 circle array with its item at 10,0
    /// replaced by a line (base 100,0). Read in place from `TYREX_AUTOCAD_SAMPLES`
    /// (the ignored `plan/autocad/samples` folder); run with `--ignored`.
    #[test]
    #[ignore]
    fn autocad_sample_replaced_item_reads_as_the_line_at_its_place() {
        let dir = std::env::var("TYREX_AUTOCAD_SAMPLES")
            .expect("set TYREX_AUTOCAD_SAMPLES to the plan/autocad/samples folder");
        let bytes = std::fs::read(format!("{dir}/sample-ac1032-arrayrep.dwg"))
            .expect("the sample is in the folder");
        let doc = codec::DwgReader::from_stream(Cursor::new(bytes))
            .read()
            .expect("the sample reads");
        let mut scene = Scene::new();
        scene.document = doc;
        let insert = scene
            .document
            .entities()
            .filter(|e| matches!(e, EntityType::Insert(_)))
            .map(|e| e.common().handle)
            .find(|&handle| scene.associative_array(handle).is_some())
            .expect("the sample holds an associative array");
        let record = scene.associative_array(insert).expect("the array reads");
        assert_eq!(record.placements.len(), 8, "a 4 by 2 array");

        let replaced: Vec<usize> = (0..record.item_blocks.len())
            .filter(|&slot| record.item_blocks[slot] != record.source_block)
            .collect();
        assert_eq!(replaced.len(), 1, "only the item at 10,0 is replaced");
        let slot = replaced[0];
        assert_eq!(record.placements[slot].location, [1, 0, 0]);
        let item = match scene.document.get_entity(record.item_inserts[slot]) {
            Some(EntityType::Insert(item)) => item.clone(),
            _ => panic!("the item is an INSERT"),
        };
        assert!(
            near(item.insert_point, 10.0, 0.0, 0.0),
            "{:?}",
            item.insert_point
        );
        // The replacement block holds the line relative to the base point; the item
        // places it at 10,0, so it draws from 10,0 to 13,0.
        let members = block_objects(&scene.document, &record.item_blocks[slot]);
        match members.as_slice() {
            [EntityType::Line(line)] => {
                let at_item = |p: Vector3| {
                    Vector3::new(
                        p.x + item.insert_point.x,
                        p.y + item.insert_point.y,
                        p.z + item.insert_point.z,
                    )
                };
                let start = at_item(line.start);
                let end = at_item(line.end);
                assert!(near(start, 10.0, 0.0, 0.0), "{start:?}");
                assert!(near(end, 13.0, 0.0, 0.0), "{end:?}");
            }
            other => panic!("the replacement is one line: {other:?}"),
        }

        for other in (0..record.item_blocks.len()).filter(|&s| s != slot) {
            assert_eq!(
                record.item_blocks[other], record.source_block,
                "item {:?} draws the source",
                record.placements[other].location
            );
            let members = block_objects(&scene.document, &record.item_blocks[other]);
            assert!(
                matches!(members.as_slice(), [EntityType::Circle(_)]),
                "the other items are circles: {members:?}"
            );
        }
    }
}
