//! Dynamic-block evaluation: parameter values in, the anonymous copy's
//! geometry out.
//!
//! AutoCAD keeps a dynamic reference as an anonymous copy of its definition.
//! The copy's member geometry is the definition evaluated for the reference's
//! parameter values. This module builds the parameter/action model of a
//! definition, evaluates it for a set of values, and stores the values the way
//! AutoCAD does: one XRecord per parameter node in the reference's
//! `ACAD_ENHANCEDBLOCKDATA` dictionary, named by the node id.
//!
//! Supported: linear, XY, polar, alignment, base point, flip, rotation, point
//! and lookup parameters (visibility lives in `visibility.rs`); move, stretch,
//! polar stretch, array, scale, rotate and flip actions, and lookup tables.
//! Unsupported parameters or actions refuse the edit with their kind named.
//!
//! Conventions, checked against the AutoCAD sample drawings (see the T6-D2
//! evidence note for the exact checks):
//! - A linear parameter's distance is `|end - base|` of its record; the default
//!   is the definition's own `|end - base|`. A distance change moves the end
//!   along the parameter's direction and keeps the base.
//! - A move or stretch displaces by the parameter's end displacement (or its
//!   base displacement, which is zero here), times the action's distance
//!   multiplier, turned by its angle offset.
//! - A scale factor is the ratio of the parameter's distance to its default.
//! - A rotation parameter's value is the angle of its grip point about its
//!   base point, relative to the definition's angle point. A rotate action
//!   turns its dependencies by that angle.
//! - A flip mirrors its dependencies about the flip parameter's current axis
//!   when its state is flipped. Moves run before flips, as AutoCAD orders them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::f64::consts::TAU;

use codec::entities::{Arc, EntityType};
use codec::objects::{
    BlockActionOffsets, BlockConnection, BlockParameterValueSet, Dictionary, DynamicBlockData,
    DynamicBlockObject, ObjectType, XRecord, XRecordEntry,
};
use codec::types::Vector2;
use codec::{CadDocument, Handle};
use kernel::geom2d::{normalize_angle, normalize_signed};

/// The reference's dictionary key for its representation record.
pub(crate) const REPRESENTATION_KEY: &str = "AcDbBlockRepresentation";
/// Key of the representation dictionary entry that holds the cached values.
const APP_DATA_CACHE_KEY: &str = "AppDataCache";
/// Key of the enhanced-block data dictionary, inside the app-data cache.
const ENHANCED_DATA_KEY: &str = "ACAD_ENHANCEDBLOCKDATA";

/// AutoCAD's record kinds: the first two 1071 values identify what a stored
/// XRecord holds. They are the values the sample drawings store for each kind.
const LINEAR_KIND: (i32, i32) = (18_597_260, 25_303_744);
const FLIP_STATE_KIND: (i32, i32) = (575_085, 763_560);
const FLIP_AXIS_KIND: (i32, i32) = (6_887_019, 9_372_877);
const ROTATION_KIND: (i32, i32) = (50_242_585, 68_333_042);
// Mechanical metric: dictionary A6F / node 23 -> POINT 9CC / XRecord A75;
// dictionary 47F / node 528 -> LOOKUP 122 / XRecord 484.
const POINT_KIND: (i32, i32) = (11_324_608, 15_407_465);
const LOOKUP_KIND: (i32, i32) = (18_605_567, 25_317_787);
// The same dictionary's node 905 -> visibility 12D / XRecord 48B.
const VISIBILITY_KIND: (i32, i32) = (135_625_452, 184_556_386);
// Annotation: Tag EB / polar node 336 (946), record 96A; Grid 26B /
// XY node 640 (98F), record 9A4. Civil: Road Section E9 / base node 47
// (118), record 2FE. Architectural: Window 3216 / alignment node 192
// (333C), record 337C; its constraint parameters remain unsupported.
const POLAR_KIND: (i32, i32) = (11_323_277, 15_401_870);
const XY_KIND: (i32, i32) = (2_550_941, 3_467_982);
const BASE_POINT_KIND: (i32, i32) = (82_437_801, 112_294_725);
const ALIGNMENT_KIND: (i32, i32) = (82_446_124, 112_284_408);
// Annotation Arrows 215: scale node 28 (669), record 6A1; stretch node
// 21 (664), record 69F; rotate node 29 (66A), record 6A2. Drawing Title
// 183: move node 77 (8AB), record 8E1. Tag EB: polar stretch node 409
// (94A), record 96B. Architectural Window 3216: alignment grip node 200
// (333D), record 337D; this is a grip kind, not a scale action kind.
const SCALE_ACTION_KIND: (i32, i32) = (2_551_693, 3_435_815);
const STRETCH_ACTION_KIND: (i32, i32) = (6_895_636, 9_291_323);
const ROTATE_ACTION_KIND: (i32, i32) = (4_195_796, 5_656_503);
const MOVE_ACTION_KIND: (i32, i32) = (1_553_528, 2_094_574);
const POLAR_STRETCH_ACTION_KIND: (i32, i32) = (82_519_608, 111_249_311);
const ALIGNMENT_GRIP_KIND: (i32, i32) = (6_886_097, 9_208_651);

const EPS: f64 = 1e-12;

fn v2(x: f64, y: f64) -> Vector2 {
    Vector2::new(x, y)
}

fn add(a: Vector2, b: Vector2) -> Vector2 {
    v2(a.x + b.x, a.y + b.y)
}

fn sub(a: Vector2, b: Vector2) -> Vector2 {
    v2(a.x - b.x, a.y - b.y)
}

fn scale(a: Vector2, s: f64) -> Vector2 {
    v2(a.x * s, a.y * s)
}

fn len(a: Vector2) -> f64 {
    a.x.hypot(a.y)
}

fn turn(a: Vector2, angle: f64) -> Vector2 {
    let (s, c) = angle.sin_cos();
    v2(c * a.x - s * a.y, s * a.x + c * a.y)
}

/// The value rules of a parameter: a list of allowed values, or a range with
/// an increment. AutoCAD rejects a typed value outside the rules and snaps a
/// dragged one to them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ValueSet {
    pub flags: i32,
    pub values: Vec<f64>,
    pub minimum: f64,
    pub maximum: f64,
    pub increment: f64,
}

impl ValueSet {
    pub(crate) fn from_codec(set: &BlockParameterValueSet) -> Self {
        Self {
            flags: set.flags,
            values: set.values.clone(),
            minimum: set.minimum,
            maximum: set.maximum,
            increment: set.increment,
        }
    }

    /// A lookup row may name the definition's own value even when the stored
    /// list leaves it out: AutoCAD's stud sample lists 140-286 for a definition
    /// height of 89, and its first lookup row is 89.
    pub(crate) fn with_definition_value(mut self, value: f64) -> Self {
        if !self.values.is_empty()
            && value.is_finite()
            && !self.values.iter().any(|v| (v - value).abs() <= 1e-9)
        {
            self.values.push(value);
            self.values.sort_by(f64::total_cmp);
        }
        self
    }

    fn bounds(&self) -> Option<(f64, f64)> {
        // Grid uses flags 5 (minimum 10, increment 10, no maximum).
        // The author owner writes 3 for min/max, 7 for min/max/increment,
        // and 8 for a list: bits 1, 2, 4 and 8 retain those independent rules.
        let minimum = if self.flags & 1 != 0 {
            self.minimum
        } else {
            -f64::MAX
        };
        let maximum = if self.flags & 2 != 0 {
            self.maximum
        } else {
            f64::MAX
        };
        (minimum.is_finite()
            && maximum.is_finite()
            && minimum <= maximum
            && !(self.flags & 8 != 0 && self.values.is_empty())
            && (self.flags & 4 == 0
                || self.minimum.is_finite() && self.increment.is_finite() && self.increment > EPS))
            .then_some((minimum, maximum))
    }

    /// The value a typed entry takes, or the reason it is not allowed.
    pub(crate) fn check(&self, name: &str, value: f64) -> Result<f64, String> {
        if !value.is_finite() {
            return Err(format!("{name} must be a finite number."));
        }
        if self.values.iter().any(|value| !value.is_finite()) {
            return Err(format!("\"{name}\" has a value set that dynamic-block evaluation does not support yet; the reference is unchanged."));
        }
        if !self.values.is_empty() {
            if self.values.iter().any(|v| (v - value).abs() <= 1e-9) {
                return Ok(value);
            }
            let list: Vec<String> = self.values.iter().map(|v| format!("{v}")).collect();
            return Err(format!("{name} must be one of: {}.", list.join(", ")));
        }
        let (minimum, maximum) = self.bounds().ok_or_else(|| format!("\"{name}\" has a value set that dynamic-block evaluation does not support yet; the reference is unchanged."))?;
        if value < minimum - 1e-9 || value > maximum + 1e-9 {
            return Err(format!(
                "{name} must be between {} and {}.",
                minimum, maximum
            ));
        }
        if self.flags & 4 != 0 {
            let snapped = self.snap(value);
            if !snapped.is_finite() || (snapped - value).abs() > 1e-9 {
                return Err(format!("{name} is outside the value set."));
            }
        }
        Ok(value)
    }

    fn angle_value(&self, value: f64) -> Option<f64> {
        if self.values.iter().any(|value| !value.is_finite()) {
            return None;
        }
        if !self.values.is_empty() {
            return self
                .values
                .iter()
                .copied()
                .find(|allowed| normalize_signed(value - allowed).abs() <= 1e-9);
        }
        [value, value - TAU, value + TAU]
            .into_iter()
            .find(|angle| self.check("", *angle).is_ok())
    }

    fn check_angle(&self, name: &str, value: f64) -> Result<f64, String> {
        if !value.is_finite() {
            return self.check(name, value);
        }
        self.angle_value(value)
            .ok_or_else(|| format!("{name} is outside the value set."))
    }

    fn snap_angle(&self, value: f64) -> f64 {
        if !value.is_finite() || self.values.iter().any(|value| !value.is_finite()) {
            return f64::NAN;
        }
        if !self.values.is_empty() {
            return self
                .values
                .iter()
                .copied()
                .min_by(|a, b| {
                    normalize_signed(a - value)
                        .abs()
                        .total_cmp(&normalize_signed(b - value).abs())
                })
                .unwrap_or(value);
        }
        if self.check("", value).is_ok() {
            return value;
        }
        [value, value - TAU, value + TAU]
            .into_iter()
            .map(|angle| self.snap(angle))
            .filter(|angle| angle.is_finite())
            .min_by(|a, b| {
                normalize_signed(a - value)
                    .abs()
                    .total_cmp(&normalize_signed(b - value).abs())
            })
            .unwrap_or(f64::NAN)
    }

    /// The nearest allowed value to a dragged one.
    pub(crate) fn snap(&self, value: f64) -> f64 {
        if !value.is_finite() {
            return value;
        }
        if self.values.iter().any(|value| !value.is_finite()) {
            return f64::NAN;
        }
        if !self.values.is_empty() {
            return self
                .values
                .iter()
                .copied()
                .min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()))
                .unwrap_or(value);
        }
        let Some((minimum, maximum)) = self.bounds() else {
            return f64::NAN;
        };
        let mut v = value.clamp(minimum, maximum);
        if self.flags & 4 != 0 && self.increment > EPS {
            let steps = ((v - self.minimum) / self.increment).round();
            let snapped = self.minimum + steps * self.increment;
            if !snapped.is_finite() {
                return f64::NAN;
            }
            v = snapped.clamp(minimum, maximum);
        }
        v
    }
}

#[derive(Clone, Debug)]
pub(crate) struct LinearParam {
    pub node: i32,
    pub handle: Handle,
    pub name: String,
    pub base: Vector2,
    pub end: Vector2,
    pub set: ValueSet,
}

impl LinearParam {
    /// The definition's distance, from its own base and end points.
    pub(crate) fn default_distance(&self) -> f64 {
        len(sub(self.end, self.base))
    }

    /// Unit direction of the parameter. A zero-length parameter has none, so its
    /// direction is zero and evaluation keeps finite endpoints (B1-016).
    fn direction(&self) -> Vector2 {
        let length = self.default_distance();
        if length <= EPS {
            return scale(sub(self.end, self.base), 0.0);
        }
        scale(sub(self.end, self.base), 1.0 / length)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct FlipParam {
    pub node: i32,
    /// The node whose record holds the flip state.
    pub state_node: i32,
    pub handle: Handle,
    pub label: String,
    pub base_label: String,
    pub flipped_label: String,
    pub base: Vector2,
    pub end: Vector2,
}

#[derive(Clone, Debug)]
pub(crate) struct RotationParam {
    pub node: i32,
    pub handle: Handle,
    pub name: String,
    pub base: Vector2,
    /// Where the definition's geometry puts the grip. The angle is measured
    /// from here: AutoCAD's own samples (Elevation) keep it off the base
    /// angle point.
    pub end: Vector2,
    pub angle_point: Vector2,
}

#[derive(Clone, Debug)]
pub(crate) struct PointParam {
    pub node: i32,
    pub handle: Handle,
    pub name: String,
    pub position: Vector2,
    pub show_properties: bool,
    pub grip: bool,
    pub kind: PointKind,
}

#[derive(Clone, Debug)]
pub(crate) enum PointKind {
    Point,
    XY {
        base: Vector2,
        x_label: String,
        y_label: String,
        x_set: ValueSet,
        y_set: ValueSet,
    },
    Polar {
        base: Vector2,
        distance_name: String,
        angle_name: String,
        distance_set: ValueSet,
        angle_set: ValueSet,
    },
    Alignment {
        end: Vector2,
        perpendicular: bool,
    },
    BasePoint,
}

impl PointParam {
    pub(crate) fn components(&self, current: Vector2) -> (f64, f64) {
        match &self.kind {
            PointKind::XY { base, .. } => (current.x - base.x, current.y - base.y),
            PointKind::Polar {
                base, angle_set, ..
            } => {
                let arm = sub(current, *base);
                let angle = normalize_angle(arm.y.atan2(arm.x));
                (len(arm), angle_set.angle_value(angle).unwrap_or(angle))
            }
            _ => (current.x, current.y),
        }
    }

    pub(crate) fn component_labels(&self) -> (String, String) {
        match &self.kind {
            PointKind::XY {
                x_label, y_label, ..
            } => (x_label.clone(), y_label.clone()),
            PointKind::Polar {
                distance_name,
                angle_name,
                ..
            } => (distance_name.clone(), angle_name.clone()),
            _ => (format!("{} X", self.name), format!("{} Y", self.name)),
        }
    }

    pub(crate) fn point_from_components(&self, x: f64, y: f64) -> Vector2 {
        match &self.kind {
            PointKind::XY { base, .. } => add(*base, v2(x, y)),
            PointKind::Polar { base, .. } => add(*base, turn(v2(x, 0.0), y)),
            _ => v2(x, y),
        }
    }

    pub(crate) fn checked_point(&self, current: Vector2, snap: bool) -> Result<Vector2, String> {
        if !current.x.is_finite() || !current.y.is_finite() {
            return Err(format!("{} must be a finite number.", self.name));
        }
        let (x, y) = self.components(current);
        if let PointKind::Polar { distance_name, .. } = &self.kind {
            // Use the distance owner's positive-distance rule: at zero length
            // there is no polar direction to store or use for a rotate set.
            if !x.is_finite() || x <= 0.0 {
                return Err(format!("{distance_name} must be a positive distance."));
            }
        }
        let sets = match &self.kind {
            PointKind::XY { x_set, y_set, .. } => Some((x_set, y_set)),
            PointKind::Polar {
                distance_set,
                angle_set,
                ..
            } => Some((distance_set, angle_set)),
            _ => None,
        };
        let Some((xs, ys)) = sets else {
            return Ok(current);
        };
        let (xn, yn) = self.component_labels();
        let polar = matches!(&self.kind, PointKind::Polar { .. });
        // An XY value set limits each distance from the base, on either side:
        // the size is checked and snapped, and the side is kept.
        let sized = |value: f64, checked: f64| {
            if polar {
                checked
            } else {
                // -0.0 is on the base, not on the - side.
                if value < 0.0 {
                    -checked.abs()
                } else {
                    checked.abs()
                }
            }
        };
        let (checked_x, checked_y) = if snap {
            (
                sized(x, xs.snap(if polar { x } else { x.abs() })),
                if polar {
                    ys.snap_angle(y)
                } else {
                    sized(y, ys.snap(y.abs()))
                },
            )
        } else {
            (
                sized(x, xs.check(&xn, if polar { x } else { x.abs() })?),
                if polar {
                    ys.check_angle(&yn, y)?
                } else {
                    sized(y, ys.check(&yn, y.abs())?)
                },
            )
        };
        if !snap || checked_x == x && checked_y == y {
            return Ok(current);
        }
        let value = self.point_from_components(checked_x, checked_y);
        if !value.x.is_finite() || !value.y.is_finite() {
            return Err(format!("{} must be a finite number.", self.name));
        }
        Ok(value)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct LookupParam {
    pub node: i32,
    pub handle: Handle,
    pub name: String,
    pub position: Vector2,
    pub show_properties: bool,
    pub grip: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum LookupBinding {
    Distance {
        node: i32,
        name: String,
        set: ValueSet,
    },
    Visibility {
        node: i32,
        states: Vec<String>,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct LookupTable {
    pub action: codec::objects::BlockLookupAction,
    pub inputs: Vec<(usize, LookupBinding)>,
    pub output: usize,
    pub rows: Vec<Vec<String>>,
}

impl LookupTable {
    pub(crate) fn node(&self) -> i32 {
        self.action.columns[self.output].node_id
    }

    pub(crate) fn names(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|row| row[self.output].clone())
            .collect()
    }

    pub(crate) fn choose(&self, name: &str, values: &mut ParamValues) -> Result<(), String> {
        let row = self
            .rows
            .iter()
            .find(|row| row[self.output] == name)
            .ok_or_else(|| format!("There is no lookup name \"{name}\"."))?;
        let mut next = values.clone();
        for (column, binding) in &self.inputs {
            match binding {
                LookupBinding::Distance { node, name, set } => {
                    let text = &row[*column];
                    let value = text
                        .parse::<f64>()
                        .map_err(|_| format!("\"{text}\" is not a number."))?;
                    if !value.is_finite() || value <= 0.0 {
                        return Err(format!("{name} must be a positive distance."));
                    }
                    next.distance.insert(*node, set.check(name, value)?);
                }
                LookupBinding::Visibility { node, states } => {
                    let state = &row[*column];
                    if !states.contains(state) {
                        return Err(format!("There is no visibility state \"{state}\"."));
                    }
                    next.visibility.insert(*node, state.clone());
                }
            }
        }
        for (column, property) in self
            .action
            .columns
            .iter()
            .enumerate()
            .filter(|(_, column)| column.lookup_property)
        {
            next.lookup.insert(property.node_id, row[column].clone());
        }
        *values = next;
        Ok(())
    }

    pub(crate) fn displayed(&self, values: &ParamValues) -> String {
        let output = &self.action.columns[self.output];
        if !output.writable {
            return values
                .lookup
                .get(&output.node_id)
                .cloned()
                .unwrap_or_else(|| output.unmatched_name.clone());
        }
        // A table without inputs matches nothing, rather than every row.
        if self.inputs.is_empty() {
            return output.unmatched_name.clone();
        }
        let tolerance = kernel::geom2d::Tolerance::default();
        self.rows
            .iter()
            .find(|row| {
                self.inputs.iter().all(|(column, input)| match input {
                    LookupBinding::Distance { node, .. } => values
                        .distance
                        .get(node)
                        .zip(row[*column].parse::<f64>().ok())
                        .is_some_and(|(current, expected)| {
                            current.is_finite()
                                && expected.is_finite()
                                && tolerance.are_equal(*current, expected)
                        }),
                    LookupBinding::Visibility { node, .. } => values
                        .visibility
                        .get(node)
                        .is_some_and(|current| current == &row[*column]),
                })
            })
            .map(|row| row[self.output].clone())
            .unwrap_or_else(|| output.unmatched_name.clone())
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LookupModel {
    pub parameters: Vec<LookupParam>,
    pub tables: Vec<LookupTable>,
}

impl LookupModel {
    /// Reads only the lookup graph. Unrelated unsupported actions remain the
    /// responsibility of DynamicModel::build.
    pub(crate) fn build(doc: &CadDocument, definition: Handle) -> Result<Self, String> {
        let objects: Vec<_> = doc
            .objects
            .values()
            .filter_map(|object| match object {
                ObjectType::DynamicBlock(object)
                    if doc.owner_chain_reaches(object.owner, definition) =>
                {
                    Some(object)
                }
                _ => None,
            })
            .collect();
        let mut model = Self::default();
        for object in &objects {
            if let DynamicBlockData::LookupParameter(parameter) = &object.data {
                let location = parameter.parameter.definition_point;
                if ![location.x, location.y, location.z]
                    .iter()
                    .all(|value| value.is_finite())
                {
                    return Err("The parameter points must be finite.".into());
                }
                model.parameters.push(LookupParam {
                    node: parameter.parameter.parameter.element.eval.node_id,
                    handle: object.handle,
                    name: parameter.lookup_name.clone(),
                    position: point(parameter.parameter.definition_point),
                    show_properties: parameter.parameter.parameter.show_properties,
                    grip: parameter.parameter.property_count != 0,
                });
            }
        }
        model.parameters.sort_by_key(|parameter| parameter.handle);
        for object in &objects {
            let DynamicBlockData::LookupAction(action) = &object.data else {
                continue;
            };
            let bad = || {
                format!(
                    "\"{}\" has a lookup table this version does not evaluate.",
                    action.action.element.name
                )
            };
            let columns = usize::try_from(action.column_count).map_err(|_| bad())?;
            let rows = usize::try_from(action.row_count).map_err(|_| bad())?;
            if rows == 0
                || columns == 0
                || columns != action.columns.len()
                || rows.checked_mul(columns) != Some(action.expressions.len())
            {
                return Err(bad());
            }
            let mut inputs = Vec::new();
            for (index, column) in action.columns.iter().enumerate() {
                if column.lookup_property {
                    if column.connection_name != "lookupString"
                        || column.value_type != 1
                        || column.property_type != 0
                        || !model
                            .parameters
                            .iter()
                            .any(|parameter| parameter.node == column.node_id)
                    {
                        return Err(bad());
                    }
                    continue;
                }
                let binding = match (
                    column.connection_name.as_str(),
                    column.value_type,
                    column.property_type,
                ) {
                    ("UpdatedDistance", 40, 2) => {
                        let parameter = objects
                            .iter()
                            .find_map(|object| match &object.data {
                                DynamicBlockData::LinearParameter(parameter)
                                    if parameter.parameter.parameter.element.eval.node_id
                                        == column.node_id =>
                                {
                                    Some(parameter)
                                }
                                _ => None,
                            })
                            .ok_or_else(bad)?;
                        let two = &parameter.parameter;
                        let definition_distance = (point(two.definition_end_point)
                            - point(two.definition_base_point))
                        .length();
                        LookupBinding::Distance {
                            node: column.node_id,
                            name: parameter.distance_name.clone(),
                            set: ValueSet::from_codec(&parameter.value_set)
                                .with_definition_value(definition_distance),
                        }
                    }
                    ("VisibilityState", 1, 0) => {
                        let parameter = doc
                            .block_visibility_params
                            .values()
                            .find(|parameter| {
                                parameter.eval_node_id == column.node_id
                                    && doc.owner_chain_reaches(parameter.owner, definition)
                            })
                            .ok_or_else(bad)?;
                        LookupBinding::Visibility {
                            node: column.node_id,
                            states: parameter
                                .states
                                .iter()
                                .map(|state| state.name.clone())
                                .collect(),
                        }
                    }
                    _ => return Err(bad()),
                };
                inputs.push((index, binding));
            }
            let table_rows: Vec<Vec<String>> = action
                .expressions
                .chunks_exact(columns)
                .map(|row| row.to_vec())
                .collect();
            for (output, _) in action
                .columns
                .iter()
                .enumerate()
                .filter(|(_, column)| column.lookup_property)
            {
                let table = LookupTable {
                    action: action.clone(),
                    inputs: inputs.clone(),
                    output,
                    rows: table_rows.clone(),
                };
                for (index, name) in table.names().iter().enumerate() {
                    if table.rows[..index]
                        .iter()
                        .any(|row| row[output].eq_ignore_ascii_case(name))
                    {
                        return Err(bad());
                    }
                    table
                        .choose(name, &mut ParamValues::default())
                        .map_err(|message| {
                            format!(
                                "Lookup action \"{}\", row \"{name}\": {message}",
                                action.action.element.name
                            )
                        })?;
                }
                model.tables.push(table);
            }
        }
        Ok(model)
    }

    pub(crate) fn table(&self, node: i32) -> Option<&LookupTable> {
        self.tables.iter().find(|table| table.node() == node)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShiftOf {
    End,
    Base,
}

/// The displacement an action takes from a linear parameter.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shift {
    pub source: i32,
    pub of: ShiftOf,
    pub multiplier: f64,
    pub angle: f64,
}

#[derive(Clone, Debug)]
pub(crate) enum DynAction {
    Move {
        node: i32,
        dependencies: Vec<Handle>,
        shift: Shift,
    },
    Stretch {
        node: i32,
        handles: Vec<(Handle, Vec<i32>)>,
        shift: Shift,
    },
    Scale {
        node: i32,
        base: Vector2,
        dependencies: Vec<Handle>,
        source: i32,
        dependent: bool,
        offset: Vector2,
    },
    Array {
        node: i32,
        dependencies: Vec<Handle>,
        source: i32,
        column_offset: f64,
        row_offset: f64,
    },
    PolarStretch {
        node: i32,
        source: i32,
        /// The parameter point the frame follows; the rotate set turns about
        /// the other one.
        of: ShiftOf,
        dependencies: Vec<Handle>,
        rotate: Vec<Handle>,
        bindings: Vec<(Handle, Vec<i32>)>,
        multiplier: f64,
        angle: f64,
    },
    Rotate {
        node: i32,
        dependent: bool,
        offset: Vector2,
        dependencies: Vec<Handle>,
        source: i32,
    },
    Flip {
        node: i32,
        dependencies: Vec<Handle>,
        flip: i32,
    },
}

impl DynAction {
    fn source(&self) -> i32 {
        match self {
            Self::Move { shift, .. } | Self::Stretch { shift, .. } => shift.source,
            Self::Scale { source, .. }
            | Self::Rotate { source, .. }
            | Self::Array { source, .. }
            | Self::PolarStretch { source, .. } => *source,
            Self::Flip { flip, .. } => *flip,
        }
    }

    fn carries(&self, handle: Handle) -> bool {
        match self {
            Self::Stretch { handles, .. } => handles.iter().any(|(member, _)| *member == handle),
            Self::Move { dependencies, .. }
            | Self::Scale { dependencies, .. }
            | Self::Rotate { dependencies, .. }
            | Self::Flip { dependencies, .. }
            | Self::Array { dependencies, .. }
            | Self::PolarStretch { dependencies, .. } => dependencies.contains(&handle),
        }
    }

    fn node(&self) -> i32 {
        match self {
            Self::Move { node, .. }
            | Self::Stretch { node, .. }
            | Self::Scale { node, .. }
            | Self::Array { node, .. }
            | Self::PolarStretch { node, .. }
            | Self::Rotate { node, .. }
            | Self::Flip { node, .. } => *node,
        }
    }

    fn is_flip(&self) -> bool {
        matches!(self, Self::Flip { .. })
    }
}

/// A definition's dynamic parameters and actions, ready to evaluate.
#[derive(Clone, Debug)]
pub(crate) struct DynamicModel {
    pub definition: Handle,
    pub name: String,
    /// Definition members in block order.
    pub members: Vec<Handle>,
    pub linear: Vec<LinearParam>,
    pub flips: Vec<FlipParam>,
    pub rotations: Vec<RotationParam>,
    pub points: Vec<PointParam>,
    pub lookup: LookupModel,
    /// Actions in graph-node order.
    pub actions: Vec<DynAction>,
    pub chained: HashSet<i32>,
}

/// Parameter values of one reference. Only the values a user sets are here;
/// the geometry they produce comes from [`evaluate`].
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ParamValues {
    /// Linear distance by parameter node; signed for an array driver.
    pub distance: BTreeMap<i32, f64>,
    /// Flip state by flip-parameter node; true when flipped.
    pub flipped: BTreeMap<i32, bool>,
    /// Rotation/alignment angle (radians) by parameter node.
    pub angle: BTreeMap<i32, f64>,
    pub point: BTreeMap<i32, Vector2>,
    pub lookup: BTreeMap<i32, String>,
    pub visibility: BTreeMap<i32, String>,
}

/// The evaluated geometry and parameter outputs of one state.
#[derive(Clone, Debug)]
pub(crate) struct Evaluated {
    /// Member geometry in block order, keyed by definition member handle.
    pub members: Vec<(Handle, EntityType)>,
    /// Linear, XY and polar frames by node, after the actions.
    pub linear: BTreeMap<i32, (Vector2, Vector2)>,
    /// Flip axis (base, end) by flip node, after the actions.
    pub flip_axes: BTreeMap<i32, (Vector2, Vector2)>,
    /// Rotation (base, grip point) by node, after the actions.
    pub rotation: BTreeMap<i32, (Vector2, Vector2)>,
    pub point: BTreeMap<i32, Vector2>,
    /// Visibility and lookup grip points by parameter handle, after the
    /// actions that carry them.
    pub markers: BTreeMap<Handle, Vector2>,
}

fn kind_name(data: &DynamicBlockData) -> Option<&'static str> {
    Some(match data {
        DynamicBlockData::UserParameter(_) => "User",
        DynamicBlockData::AlignedConstraintParameter(_)
        | DynamicBlockData::LinearConstraintParameter(_)
        | DynamicBlockData::HorizontalConstraintParameter(_)
        | DynamicBlockData::VerticalConstraintParameter(_)
        | DynamicBlockData::AngularConstraintParameter(_)
        | DynamicBlockData::DiametricConstraintParameter(_)
        | DynamicBlockData::RadialConstraintParameter(_)
        | DynamicBlockData::ParameterDependencyBody(_)
        | DynamicBlockData::AngularConstraintParameterEntity(_) => "constraint",
        _ => return None,
    })
}

/// The displacement named by a move or stretch's end/base connections.
fn displacement_source(
    connections: &[BlockConnection],
    offsets: &BlockActionOffsets,
    action: &str,
) -> Result<Shift, String> {
    let mut source = None;
    let mut of = None;
    for connection in connections {
        let kind = match connection.name.as_str() {
            "EndXDelta" | "EndYDelta" | "XDelta" | "YDelta" => ShiftOf::End,
            "BaseXDelta" | "BaseYDelta" => ShiftOf::Base,
            other => {
                return Err(format!(
                    "{action} is driven by \"{other}\", which this version does not evaluate."
                ))
            }
        };
        if source.is_some_and(|s| s != connection.code) || of.is_some_and(|o| o != kind) {
            return Err(format!(
                "{action} mixes displacement sources; not supported."
            ));
        }
        source = Some(connection.code);
        of = Some(kind);
    }
    match (source, of) {
        (Some(source), Some(of)) => Ok(Shift {
            source,
            of,
            multiplier: offsets.distance_multiplier,
            angle: offsets.angle_offset,
        }),
        _ => Err(format!("{action} has no parameter connection.")),
    }
}

impl DynamicModel {
    /// Builds the model of `definition`. A definition whose parameters or
    /// actions this version cannot evaluate is an error naming the kind.
    pub(crate) fn build(doc: &CadDocument, definition: Handle) -> Result<Self, String> {
        let record = doc
            .block_records
            .iter()
            .find(|b| b.handle == definition)
            .ok_or_else(|| "The dynamic definition of this block is missing.".to_string())?;
        let name = record.name.clone();
        let mut objects: Vec<&DynamicBlockObject> = doc
            .objects
            .values()
            .filter_map(|object| match object {
                ObjectType::DynamicBlock(value)
                    if doc.owner_chain_reaches(value.owner, definition) =>
                {
                    Some(value)
                }
                _ => None,
            })
            .collect();
        objects.sort_by_key(|object| object.handle);

        let unsupported = |kind: &str| {
            format!(
                "\"{name}\" has a {kind} that dynamic-block evaluation does not support yet; the reference is unchanged."
            )
        };
        for object in &objects {
            if object.dxf_name == "BLOCKPROPERTIESTABLE" {
                return Err(unsupported("Properties Table"));
            }
            if let Some(kind) = kind_name(&object.data) {
                return Err(unsupported(kind));
            }
            if matches!(&object.data, DynamicBlockData::Unknown) {
                return Err(unsupported(&object.dxf_name));
            }
        }
        if doc.objects.values().any(|object| matches!(object,
            ObjectType::Unknown { type_name, owner, .. }
                if type_name == "BLOCKPROPERTIESTABLE" && doc.owner_chain_reaches(*owner, definition))) {
            return Err(unsupported("Properties Table"));
        }
        let parameter_handles: HashMap<i32, Handle> = objects
            .iter()
            .filter_map(|object| {
                let parameter = match &object.data {
                    DynamicBlockData::PointParameter(p) => &p.parameter.parameter,
                    DynamicBlockData::BasePointParameter(p) => &p.parameter.parameter,
                    DynamicBlockData::XYParameter(p) => &p.parameter.parameter,
                    DynamicBlockData::PolarParameter(p) => &p.parameter.parameter,
                    DynamicBlockData::LinearParameter(p) => &p.parameter.parameter,
                    DynamicBlockData::RotationParameter(p) => &p.parameter.parameter,
                    DynamicBlockData::AlignmentParameter(p) => &p.parameter.parameter,
                    DynamicBlockData::FlipParameter(p) => &p.parameter.parameter,
                    DynamicBlockData::LookupParameter(p) => &p.parameter.parameter,
                    _ => return None,
                };
                Some((parameter.element.eval.node_id, object.handle))
            })
            // A stretch may carry the visibility grip with its frame.
            .chain(
                doc.block_visibility_param_for_def(definition)
                    .map(|parameter| (parameter.eval_node_id, parameter.handle)),
            )
            .collect();

        let mut model = Self {
            definition,
            name: name.clone(),
            members: record.entity_handles.clone(),
            linear: Vec::new(),
            flips: Vec::new(),
            rotations: Vec::new(),
            points: Vec::new(),
            lookup: LookupModel::build(doc, definition)?,
            actions: Vec::new(),
            chained: HashSet::new(),
        };
        for object in objects {
            match &object.data {
                DynamicBlockData::PointParameter(value) => model.points.push(PointParam {
                    node: value.parameter.parameter.element.eval.node_id,
                    handle: object.handle,
                    name: value.position_name.clone(),
                    position: point(value.parameter.definition_point),
                    show_properties: value.parameter.parameter.show_properties,
                    grip: value.parameter.property_count != 0,
                    kind: PointKind::Point,
                }),
                DynamicBlockData::XYParameter(value) => model.points.push(PointParam {
                    node: value.parameter.parameter.element.eval.node_id,
                    handle: object.handle,
                    name: value.parameter.parameter.element.name.clone(),
                    position: point(value.parameter.definition_end_point),
                    show_properties: value.parameter.parameter.show_properties,
                    grip: true,
                    kind: PointKind::XY {
                        base: point(value.parameter.definition_base_point),
                        x_label: value.x_label.clone(),
                        y_label: value.y_label.clone(),
                        x_set: ValueSet::from_codec(&value.x_value_set),
                        y_set: ValueSet::from_codec(&value.y_value_set),
                    },
                }),
                DynamicBlockData::PolarParameter(value) => model.points.push(PointParam {
                    node: value.parameter.parameter.element.eval.node_id,
                    handle: object.handle,
                    name: value.parameter.parameter.element.name.clone(),
                    position: point(value.parameter.definition_end_point),
                    show_properties: value.parameter.parameter.show_properties,
                    grip: true,
                    kind: PointKind::Polar {
                        base: point(value.parameter.definition_base_point),
                        distance_name: value.distance_name.clone(),
                        angle_name: value.angle_name.clone(),
                        distance_set: ValueSet::from_codec(&value.distance_value_set),
                        angle_set: ValueSet::from_codec(&value.angle_value_set),
                    },
                }),
                DynamicBlockData::AlignmentParameter(value) => model.points.push(PointParam {
                    node: value.parameter.parameter.element.eval.node_id,
                    handle: object.handle,
                    name: value.parameter.parameter.element.name.clone(),
                    position: point(value.parameter.definition_base_point),
                    show_properties: value.parameter.parameter.show_properties,
                    grip: true,
                    kind: PointKind::Alignment {
                        end: point(value.parameter.definition_end_point),
                        perpendicular: value.align_perpendicular,
                    },
                }),
                DynamicBlockData::BasePointParameter(value) => model.points.push(PointParam {
                    node: value.parameter.parameter.element.eval.node_id,
                    handle: object.handle,
                    name: value.parameter.parameter.element.name.clone(),
                    position: point(value.parameter.definition_point),
                    show_properties: value.parameter.parameter.show_properties,
                    grip: true,
                    kind: PointKind::BasePoint,
                }),
                DynamicBlockData::LinearParameter(value) => {
                    let two = &value.parameter;
                    let node = two.parameter.element.eval.node_id;
                    let base = point(two.definition_base_point);
                    let end = point(two.definition_end_point);
                    let linear = LinearParam {
                        node,
                        handle: object.handle,
                        name: value.distance_name.clone(),
                        base,
                        end,
                        set: ValueSet::from_codec(&value.value_set),
                    };
                    if linear.default_distance() <= EPS {
                        return Err(format!(
                            "\"{name}\" has a zero-length linear parameter; the reference is unchanged."
                        ));
                    }
                    model.linear.push(linear);
                }
                DynamicBlockData::FlipParameter(value) => {
                    let two = &value.parameter;
                    let state_node = two
                        .property_states
                        .first()
                        .copied()
                        .unwrap_or(two.parameter.element.eval.node_id);
                    model.flips.push(FlipParam {
                        node: two.parameter.element.eval.node_id,
                        state_node,
                        handle: object.handle,
                        label: value.flip_label.clone(),
                        base_label: value.base_state_label.clone(),
                        flipped_label: value.flipped_state_label.clone(),
                        base: point(two.definition_base_point),
                        end: point(two.definition_end_point),
                    });
                }
                DynamicBlockData::RotationParameter(value) => {
                    model.rotations.push(RotationParam {
                        node: value.parameter.parameter.element.eval.node_id,
                        handle: object.handle,
                        name: value.angle_name.clone(),
                        base: point(value.parameter.definition_base_point),
                        end: point(value.parameter.definition_end_point),
                        angle_point: point(value.definition_base_angle_point),
                    });
                }
                DynamicBlockData::MoveAction(value) => {
                    let shift = displacement_source(
                        &value.connections,
                        &value.offsets,
                        &value.action.element.name,
                    )?;
                    model.actions.push(DynAction::Move {
                        node: value.action.element.eval.node_id,
                        dependencies: value.action.dependencies.clone(),
                        shift,
                    });
                }
                DynamicBlockData::StretchAction(value) => {
                    let shift = displacement_source(
                        &value.connections,
                        &value.offsets,
                        &value.action.element.name,
                    )?;
                    let mut handles: Vec<_> = value
                        .handles
                        .iter()
                        .map(|h| (h.handle, h.indexes.clone()))
                        .collect();
                    for binding in &value.codes {
                        let handle = parameter_handles
                            .get(&binding.code)
                            .copied()
                            .ok_or_else(|| unsupported("Stretch action binding"))?;
                        handles.push((handle, binding.indexes.clone()));
                    }
                    model.actions.push(DynAction::Stretch {
                        node: value.action.element.eval.node_id,
                        handles,
                        shift,
                    });
                }
                DynamicBlockData::ScaleAction(value) => {
                    if value.flags != 0 {
                        return Err(unsupported("Scale action flags"));
                    }
                    let source = value
                        .connections
                        .iter()
                        .find(|c| matches!(c.name.as_str(), "Scale" | "XScale" | "YScale"))
                        .map(|c| c.code)
                        .ok_or_else(|| {
                            format!(
                                "{} is not driven by a scale parameter this version evaluates.",
                                value.action.action.element.name
                            )
                        })?;
                    if value.connections.len() != 3
                        || value
                            .connections
                            .iter()
                            .zip(["Scale", "XScale", "YScale"])
                            .any(|(connection, name)| {
                                connection.code != source || connection.name != name
                            })
                    {
                        return Err(unsupported("Scale action connection"));
                    }
                    if value.action.dependent
                        && (value.action.connections.len() != 2
                            || value
                                .action
                                .connections
                                .iter()
                                .zip(["UpdatedBaseX", "UpdatedBaseY"])
                                .any(|(connection, name)| {
                                    connection.code != source || connection.name != name
                                }))
                    {
                        return Err(unsupported("Scale action connection"));
                    }
                    model.actions.push(DynAction::Scale {
                        node: value.action.action.element.eval.node_id,
                        // Group 1011 is the base: absolute when the base type is
                        // independent (AutoCAD's ScaleBalla 621 holds its circle's
                        // centre there to the bit), an offset from the parameter
                        // base when dependent. Group 1012 is zero in every sample.
                        base: point(value.action.offset),
                        dependencies: value.action.action.dependencies.clone(),
                        source,
                        dependent: value.action.dependent,
                        offset: point(value.action.offset),
                    });
                }
                DynamicBlockData::ArrayAction(value) => {
                    let source = value.connections.first().map(|c| c.code).ok_or_else(|| {
                        "A move or stretch names a missing parameter.".to_string()
                    })?;
                    for (connection, name) in
                        value
                            .connections
                            .iter()
                            .zip(["Base", "End", "UpdatedBase", "UpdatedEnd"])
                    {
                        if connection.code != source || connection.name != name {
                            return Err(unsupported("Array action connection"));
                        }
                    }
                    model.actions.push(DynAction::Array {
                        node: value.action.element.eval.node_id,
                        dependencies: value.action.dependencies.clone(),
                        source,
                        column_offset: value.column_offset,
                        row_offset: value.row_offset,
                    });
                }
                DynamicBlockData::PolarStretchAction(value) => {
                    if !value.codes.is_empty() || !value.extra.is_empty() {
                        return Err(unsupported("Polar stretch action binding"));
                    }
                    let source = value.connections.first().map(|c| c.code).ok_or_else(|| {
                        "A move or stretch names a missing parameter.".to_string()
                    })?;
                    let of = match value.connections.first().map(|c| c.name.as_str()) {
                        Some("BaseXDelta") => ShiftOf::Base,
                        _ => ShiftOf::End,
                    };
                    let names = match of {
                        ShiftOf::Base => ["BaseXDelta", "BaseYDelta"],
                        ShiftOf::End => ["EndXDelta", "EndYDelta"],
                    };
                    if value.connections.len() != 6 {
                        return Err(unsupported("Polar stretch action connection"));
                    }
                    for (connection, name) in value.connections.iter().zip(
                        names
                            .into_iter()
                            .chain(["Base", "End", "UpdatedBase", "UpdatedEnd"]),
                    ) {
                        if connection.code != source || connection.name != name {
                            return Err(unsupported("Polar stretch action connection"));
                        }
                    }
                    model.actions.push(DynAction::PolarStretch {
                        node: value.action.element.eval.node_id,
                        source,
                        of,
                        dependencies: value.action.dependencies.clone(),
                        rotate: value.handles.clone(),
                        bindings: value
                            .bindings
                            .iter()
                            .map(|binding| (binding.handle, binding.indexes.clone()))
                            .collect(),
                        multiplier: value.distance_multiplier,
                        angle: value.angle_offset,
                    });
                }
                DynamicBlockData::RotateAction(value) => {
                    let source = value
                        .connections
                        .iter()
                        .find(|c| c.name == "AngleDelta")
                        .map(|c| c.code)
                        .ok_or_else(|| {
                            format!(
                                "{} is not driven by an angle this version evaluates.",
                                value.action.action.element.name
                            )
                        })?;
                    model.actions.push(DynAction::Rotate {
                        node: value.action.action.element.eval.node_id,
                        dependent: value.action.dependent,
                        // As for Scale: group 1011, an offset from the rotation
                        // parameter's base when dependent, absolute otherwise.
                        offset: point(value.action.offset),
                        dependencies: value.action.action.dependencies.clone(),
                        source,
                    });
                }
                DynamicBlockData::FlipAction(value) => {
                    let flip = value
                        .connections
                        .first()
                        .map(|c| c.code)
                        .ok_or_else(|| "A flip action has no flip parameter.".to_string())?;
                    model.actions.push(DynAction::Flip {
                        node: value.action.element.eval.node_id,
                        dependencies: value.action.dependencies.clone(),
                        flip,
                    });
                }
                _ => {}
            }
            let parameter = match &object.data {
                DynamicBlockData::PointParameter(p) => Some(&p.parameter.parameter),
                DynamicBlockData::BasePointParameter(p) => Some(&p.parameter.parameter),
                DynamicBlockData::XYParameter(p) => Some(&p.parameter.parameter),
                DynamicBlockData::PolarParameter(p) => Some(&p.parameter.parameter),
                DynamicBlockData::LinearParameter(p) => Some(&p.parameter.parameter),
                DynamicBlockData::RotationParameter(p) => Some(&p.parameter.parameter),
                DynamicBlockData::AlignmentParameter(p) => Some(&p.parameter.parameter),
                _ => None,
            };
            if let Some(parameter) = parameter.filter(|p| p.chain_actions) {
                model.chained.insert(parameter.element.eval.node_id);
            }
        }
        model.actions.sort_by_key(|action| action.node());

        // Every action must name a parameter this model evaluates.
        let linear: HashSet<i32> = model.linear.iter().map(|p| p.node).collect();
        let rotations: HashSet<i32> = model.rotations.iter().map(|p| p.node).collect();
        let flips: HashSet<i32> = model.flips.iter().map(|p| p.node).collect();
        let points: HashSet<i32> = model.points.iter().map(|p| p.node).collect();
        for action in &model.actions {
            let ok = match action {
                DynAction::Move { shift, .. } | DynAction::Stretch { shift, .. } => {
                    linear.contains(&shift.source) || points.contains(&shift.source)
                }
                DynAction::Scale { source, .. } | DynAction::Array { source, .. } => {
                    linear.contains(source)
                        || model.points.iter().any(|p| {
                            p.node == *source
                                && matches!(&p.kind, PointKind::XY { .. } | PointKind::Polar { .. })
                        })
                }
                DynAction::PolarStretch { source, .. } => model
                    .points
                    .iter()
                    .any(|p| p.node == *source && matches!(&p.kind, PointKind::Polar { .. })),
                DynAction::Rotate { source, .. } => rotations.contains(source),
                DynAction::Flip { flip, .. } => flips.contains(flip),
            };
            if !ok {
                return Err(format!(
                    "\"{name}\" has an action driven by a parameter this version does not evaluate; the reference is unchanged."
                ));
            }
        }
        Ok(model)
    }

    pub(crate) fn linear(&self, node: i32) -> Option<&LinearParam> {
        self.linear.iter().find(|p| p.node == node)
    }

    pub(crate) fn drives_array(&self, node: i32) -> bool {
        self.actions
            .iter()
            .any(|action| matches!(action, DynAction::Array { source, .. } if *source == node))
    }
}

fn point(v: codec::types::Vector3) -> Vector2 {
    v2(v.x, v.y)
}

impl ParamValues {
    /// The definition's own values: each linear distance is its definition
    /// length, each flip is unflipped, each rotation is unturned.
    pub(crate) fn defaults(model: &DynamicModel) -> Self {
        Self {
            distance: model
                .linear
                .iter()
                .map(|p| (p.node, p.default_distance()))
                .collect(),
            flipped: model.flips.iter().map(|p| (p.node, false)).collect(),
            angle: model.rotations.iter().map(|p| (p.node, 0.0)).collect(),
            point: model.points.iter().map(|p| (p.node, p.position)).collect(),
            lookup: BTreeMap::new(),
            visibility: BTreeMap::new(),
        }
    }

    /// The values a reference shows: the stored records where they exist,
    /// the defaults elsewhere.
    pub(crate) fn read(doc: &CadDocument, insert: Handle, model: &DynamicModel) -> Self {
        let mut values = Self::defaults(model);
        let records = stored_records(doc, insert);
        for parameter in &model.points {
            let kind = match &parameter.kind {
                PointKind::Point => POINT_KIND,
                PointKind::XY { .. } => XY_KIND,
                PointKind::Polar { .. } => POLAR_KIND,
                PointKind::Alignment { .. } => ALIGNMENT_KIND,
                PointKind::BasePoint => BASE_POINT_KIND,
            };
            if let Some(record) = records
                .get(&parameter.node.to_string())
                .filter(|record| record_kind(record) == Some(kind))
            {
                match &parameter.kind {
                    PointKind::XY { .. } | PointKind::Polar { .. } => {
                        if let Some((_, end)) = record_points_2(record) {
                            values.point.insert(parameter.node, end);
                        }
                    }
                    PointKind::Alignment { end, .. } => {
                        if let Some((base, current_end)) = record_points_2(record) {
                            let original = sub(*end, parameter.position);
                            let current = sub(current_end, base);
                            values.point.insert(parameter.node, base);
                            values.angle.insert(
                                parameter.node,
                                normalize_signed(
                                    current.y.atan2(current.x) - original.y.atan2(original.x),
                                ),
                            );
                        }
                    }
                    _ => {
                        if let Some(point) = record_point(record) {
                            values.point.insert(parameter.node, point);
                        }
                    }
                }
            }
        }
        for parameter in &model.lookup.parameters {
            if let Some(record) = records
                .get(&parameter.node.to_string())
                .filter(|record| record_kind(record) == Some(LOOKUP_KIND))
            {
                if let Some(text) = record_string(record) {
                    values.lookup.insert(parameter.node, text);
                }
            }
        }
        if let Some((_, parameter)) = doc.dynamic_visibility_for_insert(insert) {
            // The state the reference shows wins; the stored name only settles a
            // mask two states share, and a name the definition no longer has is
            // ignored.
            let shown = super::dynamic_reference::reference_visibility_state(doc, insert)
                .and_then(|index| parameter.states.get(index))
                .map(|state| state.name.clone());
            let state = shown.or_else(|| {
                records
                    .get(&parameter.eval_node_id.to_string())
                    .filter(|record| record_kind(record) == Some(VISIBILITY_KIND))
                    .and_then(|record| record_string(record))
                    .filter(|name| parameter.states.iter().any(|state| &state.name == name))
            });
            if let Some(state) = state {
                values.visibility.insert(parameter.eval_node_id, state);
            }
        }
        for param in &model.linear {
            if let Some(record) = records.get(&param.node.to_string()) {
                if let Some((base, end)) = record_points_2(record) {
                    let arm = sub(end, base);
                    let distance = if model.drives_array(param.node) {
                        let direction = param.direction();
                        arm.x * direction.x + arm.y * direction.y
                    } else {
                        len(arm)
                    };
                    values.distance.insert(param.node, distance);
                }
            }
        }
        for param in &model.flips {
            if let Some(record) = records.get(&param.state_node.to_string()) {
                if let Some(state) = record_int16_state(record) {
                    values.flipped.insert(param.node, state != 0);
                }
            }
        }
        for param in &model.rotations {
            if let Some(record) = records.get(&param.node.to_string()) {
                if let Some((base, grip)) = record_points_2(record) {
                    let default = sub(param.end, param.base);
                    let current = sub(grip, base);
                    let delta =
                        normalize_signed(current.y.atan2(current.x) - default.y.atan2(default.x));
                    values.angle.insert(param.node, delta);
                }
            }
        }
        values
    }
}

fn record_kind(record: &XRecord) -> Option<(i32, i32)> {
    let mut kinds = record.entries.iter().filter_map(|entry| match entry.value {
        codec::objects::XRecordValue::Int32(value) if entry.code == 1071 => Some(value),
        _ => None,
    });
    Some((kinds.next()?, kinds.next()?))
}

fn record_point(record: &XRecord) -> Option<Vector2> {
    record.entries.iter().find_map(|entry| match entry.value {
        codec::objects::XRecordValue::Point3D(x, y, _) if entry.code == 10 => Some(v2(x, y)),
        _ => None,
    })
}

fn record_string(record: &XRecord) -> Option<String> {
    record.entries.iter().find_map(|entry| match &entry.value {
        codec::objects::XRecordValue::String(value) if entry.code == 1 => Some(value.clone()),
        _ => None,
    })
}

/// The two points a stored record holds, in order.
fn record_points_2(record: &XRecord) -> Option<(Vector2, Vector2)> {
    let points: Vec<Vector2> = record
        .entries
        .iter()
        .filter_map(|entry| match entry.value {
            codec::objects::XRecordValue::Point3D(x, y, _) if entry.code == 10 => Some(v2(x, y)),
            _ => None,
        })
        .collect();
    Some((*points.first()?, *points.get(1)?))
}

/// The flip state a stored record holds: its second Int16 value after the
/// two type values (25, 104).
fn record_int16_state(record: &XRecord) -> Option<i16> {
    let ints: Vec<i16> = record
        .entries
        .iter()
        .filter_map(|entry| match entry.value {
            codec::objects::XRecordValue::Int16(v) if entry.code == 70 => Some(v),
            _ => None,
        })
        .collect();
    ints.get(2).copied()
}

/// Transforms used by the actions: independent XY scale, rotation, optional
/// reflection about the x axis and translation, applied as
/// `t + R(angle) * S * F(p)` with F the reflection when `reflect` is set.
#[derive(Clone, Copy, Debug)]
struct Xf {
    scale: f64,
    y_scale: f64,
    angle: f64,
    reflect: bool,
    t: Vector2,
}

impl Xf {
    fn affine(&self) -> codec::types::Transform {
        codec::types::Transform::from_scaling(codec::types::Vector3::new(
            self.scale,
            if self.reflect {
                -self.y_scale
            } else {
                self.y_scale
            },
            1.0,
        ))
        .then(&codec::types::Transform::from_rotation(
            codec::types::Vector3::UNIT_Z,
            self.angle,
        ))
        .then(&codec::types::Transform::from_translation(v3(self.t)))
    }

    fn translate(d: Vector2) -> Self {
        Self {
            scale: 1.0,
            y_scale: 1.0,
            angle: 0.0,
            reflect: false,
            t: d,
        }
    }

    fn rotate_about(base: Vector2, angle: f64) -> Self {
        Self {
            scale: 1.0,
            y_scale: 1.0,
            angle,
            reflect: false,
            t: sub(base, turn(base, angle)),
        }
    }

    fn scale_about(base: Vector2, factor: f64) -> Self {
        Self {
            scale: factor,
            y_scale: factor,
            angle: 0.0,
            reflect: false,
            t: sub(base, scale(base, factor)),
        }
    }

    fn xy_scale_about(base: Vector2, factors: Vector2) -> Self {
        Self {
            scale: factors.x,
            y_scale: factors.y,
            angle: 0.0,
            reflect: false,
            t: v2(base.x * (1.0 - factors.x), base.y * (1.0 - factors.y)),
        }
    }

    /// Mirror about the line through `a` and `b`.
    fn mirror(a: Vector2, b: Vector2) -> Result<Self, String> {
        let dir = sub(b, a);
        if len(dir) <= EPS {
            return Err("A flip axis has no length; the reference is unchanged.".to_string());
        }
        let phi = dir.y.atan2(dir.x);
        let angle = 2.0 * phi;
        let reflected_a = turn(v2(a.x, -a.y), angle);
        Ok(Self {
            scale: 1.0,
            y_scale: 1.0,
            angle,
            reflect: true,
            t: sub(a, reflected_a),
        })
    }

    /// Whether the transform leaves every point where it is.
    fn is_identity(&self) -> bool {
        let turned = normalize_angle(self.angle);
        !self.reflect
            && (self.scale - 1.0).abs() < EPS
            && (self.y_scale - 1.0).abs() < EPS
            && turned.min(TAU - turned) < EPS
            && len(self.t) < EPS
    }

    fn point(&self, p: Vector2) -> Vector2 {
        let q = if self.reflect { v2(p.x, -p.y) } else { p };
        let r = turn(v2(q.x * self.scale, q.y * self.y_scale), self.angle);
        add(r, self.t)
    }

    /// Angles map to `angle - a` under a reflection, to `angle + a` otherwise.
    fn angle_of(&self, a: f64) -> f64 {
        if self.reflect {
            self.angle - a
        } else {
            self.angle + a
        }
    }
}

/// Applies a transform to one entity. Only the kinds the actions move are
/// supported; any other kind is an error, never a silent skip.
fn transform_entity(entity: &mut EntityType, xf: &Xf) -> Result<(), String> {
    if ![xf.scale, xf.y_scale, xf.angle, xf.t.x, xf.t.y]
        .iter()
        .all(|value| value.is_finite())
    {
        return Err("The parameter points must be finite.".into());
    }
    check_finite_geometry(entity)?;
    if xf.scale != xf.y_scale {
        let supported = match entity {
            EntityType::Line(_) | EntityType::Point(_) => true,
            EntityType::Circle(_)
            | EntityType::Arc(_)
            | EntityType::Ellipse(_)
            | EntityType::Spline(_) => true,
            EntityType::LwPolyline(poly) => poly.vertices.iter().all(|vertex| vertex.bulge == 0.0),
            _ => false,
        };
        if !supported {
            return Err(format!(
                "{} members cannot be moved by a dynamic action yet; the reference is unchanged.",
                entity_kind(entity)
            ));
        }
    }
    if matches!(entity, EntityType::Ellipse(_) | EntityType::Spline(_))
        || xf.scale != xf.y_scale && matches!(entity, EntityType::Circle(_) | EntityType::Arc(_))
    {
        entity.apply_transform(&xf.affine());
        return check_finite_geometry(entity);
    }
    match entity {
        EntityType::Point(entity) => {
            entity.location = v3(xf.point(point_of(entity.location)));
            entity.x_axis_angle = normalize_angle(xf.angle_of(entity.x_axis_angle));
        }
        EntityType::Hatch(hatch) => {
            use codec::entities::Entity;
            hatch.apply_transform(&xf.affine());
        }
        EntityType::Line(line) => {
            let start = xf.point(point_of(line.start));
            let end = xf.point(point_of(line.end));
            line.start = v3(start);
            line.end = v3(end);
        }
        EntityType::LwPolyline(poly) => {
            for vertex in &mut poly.vertices {
                vertex.location = xf.point(vertex.location);
                if xf.reflect {
                    vertex.bulge = -vertex.bulge;
                }
            }
        }
        EntityType::Arc(arc) => {
            arc_transform(arc, xf);
        }
        EntityType::Circle(circle) => {
            let center = xf.point(point_of(circle.center));
            circle.center = v3(center);
            circle.radius *= xf.scale;
        }
        EntityType::Insert(reference) => {
            refuse_mirror(xf, "Block reference")?;
            reference.insert_point = v3(xf.point(point_of(reference.insert_point)));
            reference.rotation = normalize_angle(reference.rotation + xf.angle);
            let (sx, sy) = (
                reference.x_scale() * xf.scale,
                reference.y_scale() * xf.scale,
            );
            reference.set_x_scale(sx);
            reference.set_y_scale(sy);
        }
        EntityType::Text(text) => {
            refuse_mirror(xf, "Text")?;
            text.insertion_point = v3(xf.point(point_of(text.insertion_point)));
            if let Some(alignment) = text.alignment_point {
                text.alignment_point = Some(v3(xf.point(point_of(alignment))));
            }
            text.rotation = normalize_angle(text.rotation + xf.angle);
            text.height *= xf.scale;
        }
        EntityType::MText(text) => {
            refuse_mirror(xf, "Multiline text")?;
            text.insertion_point = v3(xf.point(point_of(text.insertion_point)));
            text.rotation = normalize_angle(text.rotation + xf.angle);
            text.height *= xf.scale;
            text.rectangle_width *= xf.scale;
        }
        EntityType::AttributeDefinition(attribute) => {
            refuse_mirror(xf, "Attribute definition")?;
            attribute.insertion_point = v3(xf.point(point_of(attribute.insertion_point)));
            attribute.alignment_point = v3(xf.point(point_of(attribute.alignment_point)));
            attribute.rotation = normalize_angle(attribute.rotation + xf.angle);
            attribute.height *= xf.scale;
        }
        other => {
            return Err(format!(
                "{} members cannot be moved by a dynamic action yet; the reference is unchanged.",
                entity_kind(other)
            ))
        }
    }
    Ok(())
}

/// Text and block references are turned and scaled, not mirrored: a mirror
/// needs settings this version does not evaluate, so it is refused.
fn refuse_mirror(xf: &Xf, kind: &str) -> Result<(), String> {
    if xf.reflect {
        return Err(format!(
            "A mirror of {kind} members is not supported yet; the reference is unchanged."
        ));
    }
    Ok(())
}

fn arc_transform(arc: &mut Arc, xf: &Xf) {
    let center = xf.point(point_of(arc.center));
    arc.center = v3(center);
    arc.radius *= xf.scale;
    let (start, end) = (arc.start_angle, arc.end_angle);
    if xf.reflect {
        arc.start_angle = normalize_angle(xf.angle_of(end));
        arc.end_angle = normalize_angle(xf.angle_of(start));
    } else {
        arc.start_angle = normalize_angle(xf.angle_of(start));
        arc.end_angle = normalize_angle(xf.angle_of(end));
    }
}

fn point_of(v: codec::types::Vector3) -> Vector2 {
    v2(v.x, v.y)
}

fn v3(p: Vector2) -> codec::types::Vector3 {
    codec::types::Vector3::new(p.x, p.y, 0.0)
}

fn entity_kind(entity: &EntityType) -> &'static str {
    match entity {
        EntityType::Point(_) => "Point",
        EntityType::Circle(_) => "Circle",
        EntityType::Arc(_) => "Arc",
        EntityType::LwPolyline(_) => "Polyline",
        EntityType::Ellipse(_) => "Ellipse",
        EntityType::Spline(_) => "Spline",
        EntityType::Insert(_) => "Block reference",
        EntityType::Text(_) => "Text",
        EntityType::MText(_) => "Multiline text",
        EntityType::AttributeDefinition(_) => "Attribute definition",
        EntityType::Hatch(_) => "Hatch",
        EntityType::Dimension(_) => "Dimension",
        _ => "This kind of",
    }
}

/// Stretches the listed vertices of one entity by `d`.
fn stretch_entity(entity: &mut EntityType, indexes: &[i32], d: Vector2) -> Result<(), String> {
    if len(d) < EPS {
        return Ok(());
    }
    match entity {
        EntityType::LwPolyline(poly) => {
            for &index in indexes {
                let vertex: &mut codec::entities::LwVertex = poly
                    .vertices
                    .get_mut(usize::try_from(index).map_err(|_| bad_index())?)
                    .ok_or_else(bad_index)?;
                vertex.location = add(vertex.location, d);
            }
            Ok(())
        }
        // A whole member (no indexes): a circle or an arc moves by its centre.
        EntityType::Circle(circle) if indexes.is_empty() => {
            circle.center = v3(add(point_of(circle.center), d));
            Ok(())
        }
        EntityType::Arc(arc) if indexes.is_empty() => {
            arc.center = v3(add(point_of(arc.center), d));
            Ok(())
        }
        // Text and a block reference move as a whole by their insertion point.
        EntityType::Text(_) | EntityType::MText(_) | EntityType::Insert(_)
            if indexes.is_empty() =>
        {
            transform_entity(entity, &Xf::translate(d))
        }
        EntityType::Line(line) => {
            for &index in indexes {
                match index {
                    0 => line.start = v3(add(point_of(line.start), d)),
                    1 => line.end = v3(add(point_of(line.end), d)),
                    _ => return Err(bad_index()),
                }
            }
            Ok(())
        }
        other => Err(format!(
            "Stretching {} members is not supported yet; the reference is unchanged.",
            entity_kind(other)
        )),
    }
}

fn bad_index() -> String {
    "A stretch names a vertex the member does not have; the reference is unchanged.".to_string()
}

fn check_finite_geometry(entity: &EntityType) -> Result<(), String> {
    let point = |point: codec::types::Vector3| {
        point.x.is_finite() && point.y.is_finite() && point.z.is_finite()
    };
    let finite = match entity {
        EntityType::Point(entity) => point(entity.location) && entity.x_axis_angle.is_finite(),
        EntityType::Line(line) => point(line.start) && point(line.end),
        EntityType::LwPolyline(polyline) => polyline
            .vertices
            .iter()
            .all(|vertex| vertex.location.x.is_finite() && vertex.location.y.is_finite()),
        EntityType::Circle(circle) => point(circle.center) && circle.radius.is_finite(),
        EntityType::Ellipse(ellipse) => {
            point(ellipse.center)
                && point(ellipse.major_axis)
                && point(ellipse.normal)
                && [
                    ellipse.minor_axis_ratio,
                    ellipse.start_parameter,
                    ellipse.end_parameter,
                ]
                .iter()
                .all(|value| value.is_finite())
        }
        EntityType::Spline(spline) => {
            spline.control_points.iter().copied().all(point)
                && spline.fit_points.iter().copied().all(point)
                && spline
                    .knots
                    .iter()
                    .chain(&spline.weights)
                    .all(|value| value.is_finite())
        }
        EntityType::Arc(arc) => {
            point(arc.center)
                && [arc.radius, arc.start_angle, arc.end_angle]
                    .iter()
                    .all(|value| value.is_finite())
        }
        EntityType::Insert(reference) => {
            point(reference.insert_point)
                && [reference.rotation, reference.x_scale(), reference.y_scale()]
                    .iter()
                    .all(|value| value.is_finite())
        }
        EntityType::Text(text) => {
            point(text.insertion_point)
                && text.alignment_point.map_or(true, point)
                && text.height.is_finite()
                && text.rotation.is_finite()
        }
        EntityType::MText(text) => {
            point(text.insertion_point)
                && [text.height, text.rotation, text.rectangle_width]
                    .iter()
                    .all(|value| value.is_finite())
        }
        EntityType::AttributeDefinition(attribute) => {
            point(attribute.insertion_point)
                && point(attribute.alignment_point)
                && attribute.height.is_finite()
                && attribute.rotation.is_finite()
        }
        EntityType::Hatch(hatch) => {
            use codec::entities::BoundaryEdge;
            let v2_finite = |p: Vector2| p.x.is_finite() && p.y.is_finite();
            let normal_length = hatch.normal.x.hypot(hatch.normal.y).hypot(hatch.normal.z);
            point(hatch.normal)
                && normal_length.is_finite()
                && normal_length > EPS
                && [hatch.elevation, hatch.pattern_angle, hatch.pattern_scale]
                    .iter()
                    .all(|value| value.is_finite())
                && hatch.seed_points.iter().copied().all(v2_finite)
                && hatch.pattern.lines.iter().all(|line| {
                    line.angle.is_finite()
                        && v2_finite(line.base_point)
                        && v2_finite(line.offset)
                        && line.dash_lengths.iter().all(|value| value.is_finite())
                })
                && hatch
                    .paths
                    .iter()
                    .chain(&hatch.mpolygon_invalid_loops)
                    .all(|path| {
                        path.edges.iter().all(|edge| match edge {
                            BoundaryEdge::Line(line) => {
                                v2_finite(line.start) && v2_finite(line.end)
                            }
                            BoundaryEdge::CircularArc(arc) => {
                                v2_finite(arc.center)
                                    && [arc.radius, arc.start_angle, arc.end_angle]
                                        .iter()
                                        .all(|value| value.is_finite())
                            }
                            BoundaryEdge::EllipticArc(arc) => {
                                v2_finite(arc.center)
                                    && v2_finite(arc.major_axis_endpoint)
                                    && [arc.minor_axis_ratio, arc.start_angle, arc.end_angle]
                                        .iter()
                                        .all(|value| value.is_finite())
                            }
                            BoundaryEdge::Polyline(polyline) => {
                                polyline.vertices.iter().copied().all(point)
                            }
                            BoundaryEdge::Spline(spline) => {
                                spline.knots.iter().all(|value| value.is_finite())
                                    && spline.control_points.iter().copied().all(point)
                                    && spline.fit_points.iter().copied().all(v2_finite)
                                    && v2_finite(spline.start_tangent)
                                    && v2_finite(spline.end_tangent)
                            }
                        })
                    })
        }
        _ => true,
    };
    if finite {
        Ok(())
    } else {
        Err("The parameter points must be finite.".into())
    }
}

/// The evaluated geometry of `model` for `values`.
/// Moves the outputs of the point parameters among `dependencies` by `xf`,
/// once each.
fn transform_point_outputs(
    dependencies: &[Handle],
    xf: &Xf,
    point_by_handle: &HashMap<Handle, i32>,
    point_outputs: &mut BTreeMap<i32, Vector2>,
) -> Result<(), String> {
    let mut seen = HashSet::new();
    for handle in dependencies {
        if !seen.insert(*handle) {
            continue;
        }
        if let Some(node) = point_by_handle.get(handle) {
            if let Some(value) = point_outputs.get_mut(node) {
                let transformed = xf.point(*value);
                if !transformed.x.is_finite() || !transformed.y.is_finite() {
                    return Err("The parameter points must be finite.".into());
                }
                *value = transformed;
            }
        }
    }
    Ok(())
}

/// The point a rotate action turns about: the rotation parameter's current base
/// plus the offset when dependent, the offset itself when independent.
fn rotate_base(
    rotation: &BTreeMap<i32, (Vector2, Vector2)>,
    source: i32,
    dependent: bool,
    offset: Vector2,
) -> Result<Vector2, String> {
    if !dependent {
        return Ok(offset);
    }
    let (base, _) = rotation
        .get(&source)
        .copied()
        .ok_or_else(|| "A rotate action names a missing parameter.".to_string())?;
    Ok(add(base, offset))
}

fn parameter_frame(
    model: &DynamicModel,
    values: &ParamValues,
    node: i32,
    frames: &BTreeMap<i32, (Vector2, Vector2)>,
) -> Result<(Vector2, Vector2, Vector2, Vector2), String> {
    let (base, original, current) = if let Some(parameter) = model.linear(node) {
        let distance = values
            .distance
            .get(&node)
            .copied()
            .unwrap_or_else(|| parameter.default_distance());
        (
            parameter.base,
            parameter.end,
            add(parameter.base, scale(parameter.direction(), distance)),
        )
    } else if let Some(parameter) = model.points.iter().find(|parameter| parameter.node == node) {
        let base = match &parameter.kind {
            PointKind::XY { base, .. } | PointKind::Polar { base, .. } => *base,
            _ => parameter.position,
        };
        (
            base,
            parameter.position,
            values
                .point
                .get(&node)
                .copied()
                .unwrap_or(parameter.position),
        )
    } else {
        return Err("A move or stretch names a missing parameter.".into());
    };
    let (current_base, current_end) = if model.chained.contains(&node) {
        frames.get(&node).copied().unwrap_or((base, current))
    } else {
        (base, current)
    };
    Ok((base, original, current_base, current_end))
}

fn evaluated_shift(
    model: &DynamicModel,
    values: &ParamValues,
    shift: &Shift,
    frames: &BTreeMap<i32, (Vector2, Vector2)>,
    points: &BTreeMap<i32, Vector2>,
) -> Result<Vector2, String> {
    if !model.chained.contains(&shift.source) {
        return shift_vector(model, values, shift);
    }
    let (base, end, moved_base, moved_end) = parameter_frame(model, values, shift.source, frames)?;
    let moved_end = points.get(&shift.source).copied().unwrap_or(moved_end);
    let delta = match shift.of {
        ShiftOf::End => sub(moved_end, end),
        ShiftOf::Base => sub(moved_base, base),
    };
    let delta = turn(scale(delta, shift.multiplier), shift.angle);
    if !delta.x.is_finite() || !delta.y.is_finite() {
        return Err("The parameter points must be finite.".into());
    }
    Ok(delta)
}

fn scale_transform(
    model: &DynamicModel,
    values: &ParamValues,
    source: i32,
    base: Vector2,
    dependent: bool,
    offset: Vector2,
    frames: &BTreeMap<i32, (Vector2, Vector2)>,
) -> Result<Xf, String> {
    let (original_base, original_end, current_base, current_end) =
        parameter_frame(model, values, source, frames)?;
    let original = sub(original_end, original_base);
    let current = sub(current_end, current_base);
    let ratio = |a: f64, b: f64| -> Result<f64, String> {
        let factor = if b.abs() > EPS {
            a / b
        } else if a.abs() <= EPS {
            1.0
        } else {
            return Err("The reference's transform is degenerate.".into());
        };
        if !factor.is_finite() {
            return Err("The parameter points must be finite.".into());
        }
        Ok(factor)
    };
    let factors = if model.points.iter().any(|parameter| {
        parameter.node == source && matches!(&parameter.kind, PointKind::XY { .. })
    }) {
        v2(ratio(current.x, original.x)?, ratio(current.y, original.y)?)
    } else {
        let factor = ratio(len(current), len(original))?;
        v2(factor, factor)
    };
    let base = if dependent {
        add(current_base, offset)
    } else {
        base
    };
    if !base.x.is_finite() || !base.y.is_finite() {
        return Err("The parameter points must be finite.".into());
    }
    Ok(if factors.x == factors.y {
        if factors.x < 0.0 {
            Xf {
                scale: -factors.x,
                y_scale: -factors.x,
                angle: TAU / 2.0,
                reflect: false,
                t: sub(base, scale(base, factors.x)),
            }
        } else {
            Xf::scale_about(base, factors.x)
        }
    } else {
        Xf::xy_scale_about(base, factors)
    })
}

fn base_displacement(model: &DynamicModel, values: &ParamValues) -> Vector2 {
    model
        .points
        .iter()
        .filter(|parameter| matches!(&parameter.kind, PointKind::BasePoint))
        .fold(v2(0.0, 0.0), |delta, parameter| {
            add(
                delta,
                sub(
                    values
                        .point
                        .get(&parameter.node)
                        .copied()
                        .unwrap_or(parameter.position),
                    parameter.position,
                ),
            )
        })
}

pub(crate) fn reference_adjustment(
    model: &DynamicModel,
    values: &ParamValues,
    factors: Vector2,
) -> Result<(Vector2, f64), String> {
    let scaled = |point: Vector2| v2(point.x * factors.x, point.y * factors.y);
    let mut shift = scaled(base_displacement(model, values));
    let mut angle = 0.0;
    for parameter in &model.points {
        if matches!(&parameter.kind, PointKind::Alignment { .. }) {
            let turn_angle = values.angle.get(&parameter.node).copied().unwrap_or(0.0);
            let target = values
                .point
                .get(&parameter.node)
                .copied()
                .unwrap_or(parameter.position);
            // R*S*(p-b) + S*target - R*S*anchor + R*S*b carries the
            // anchor to target while a changed base keeps WCS geometry.
            shift = add(
                turn(shift, turn_angle),
                sub(scaled(target), turn(scaled(parameter.position), turn_angle)),
            );
            angle += turn_angle;
        }
    }
    if ![shift.x, shift.y, angle]
        .iter()
        .all(|value| value.is_finite())
    {
        return Err("The parameter points must be finite.".into());
    }
    Ok((shift, normalize_signed(angle)))
}

pub(crate) fn evaluate(
    doc: &CadDocument,
    model: &DynamicModel,
    values: &ParamValues,
) -> Result<Evaluated, String> {
    let mut geometry: HashMap<Handle, Vec<EntityType>> = HashMap::new();
    let mut point_outputs = BTreeMap::new();
    let mut point_by_handle = HashMap::new();
    for parameter in &model.points {
        let value = values
            .point
            .get(&parameter.node)
            .copied()
            .unwrap_or(parameter.position);
        parameter.checked_point(value, false)?;
        if ![value.x, value.y, parameter.position.x, parameter.position.y]
            .iter()
            .all(|value| value.is_finite())
        {
            return Err(format!("{} must be a finite number.", parameter.name));
        }
        point_outputs.insert(parameter.node, value);
        point_by_handle.insert(parameter.handle, parameter.node);
    }
    if let Some(parameter) = doc.block_visibility_param_for_def(model.definition) {
        if let Some(state) = values.visibility.get(&parameter.eval_node_id) {
            if !parameter
                .states
                .iter()
                .any(|candidate| &candidate.name == state)
            {
                return Err(format!("There is no visibility state \"{state}\"."));
            }
        }
    }
    for handle in &model.members {
        let entity = doc
            .get_entity(*handle)
            .cloned()
            .ok_or_else(|| format!("Definition member {:X} is missing.", handle.value()))?;
        geometry.insert(*handle, vec![entity]);
    }

    // Parameter outputs start at their values; moves then carry them.
    let mut linear: BTreeMap<i32, (Vector2, Vector2)> = BTreeMap::new();
    let mut linear_by_handle: HashMap<Handle, i32> = HashMap::new();
    for param in &model.linear {
        let distance = values
            .distance
            .get(&param.node)
            .copied()
            .unwrap_or_else(|| param.default_distance());
        let end = add(param.base, scale(param.direction(), distance));
        if (!model.points.is_empty() || !model.lookup.parameters.is_empty())
            && ![param.base.x, param.base.y, end.x, end.y]
                .iter()
                .all(|value| value.is_finite())
        {
            return Err(format!("{} must be a finite number.", param.name));
        }
        linear.insert(param.node, (param.base, end));
        linear_by_handle.insert(param.handle, param.node);
    }
    for parameter in &model.points {
        if let PointKind::XY { base, .. } | PointKind::Polar { base, .. } = &parameter.kind {
            linear.insert(parameter.node, (*base, point_outputs[&parameter.node]));
            linear_by_handle.insert(parameter.handle, parameter.node);
        }
    }
    let mut rotation: BTreeMap<i32, (Vector2, Vector2)> = BTreeMap::new();
    let mut rotation_by_handle: HashMap<Handle, i32> = HashMap::new();
    for param in &model.rotations {
        let delta = values.angle.get(&param.node).copied().unwrap_or(0.0);
        let arm = sub(param.end, param.base);
        let grip = add(param.base, turn(arm, delta));
        rotation.insert(param.node, (param.base, grip));
        rotation_by_handle.insert(param.handle, param.node);
    }
    let mut flip_axes: BTreeMap<i32, (Vector2, Vector2)> = BTreeMap::new();
    let mut flip_by_handle: HashMap<Handle, i32> = HashMap::new();
    for param in &model.flips {
        flip_axes.insert(param.node, (param.base, param.end));
        flip_by_handle.insert(param.handle, param.node);
    }
    let members: HashSet<Handle> = model.members.iter().copied().collect();
    let dynamic_objects: HashSet<Handle> = dynamic_handles(doc, model.definition);

    // Moves and stretches, scales and rotations run in node order; flips run
    // after them, so a flip mirrors the moved geometry about the moved axis.
    let mut order: Vec<&DynAction> = model.actions.iter().collect();
    order.sort_by_key(|action| (action.is_flip(), action.node()));
    if !model.chained.is_empty() {
        let handles: HashMap<i32, Handle> = model
            .linear
            .iter()
            .map(|parameter| (parameter.node, parameter.handle))
            .chain(
                model
                    .points
                    .iter()
                    .map(|parameter| (parameter.node, parameter.handle)),
            )
            .chain(
                model
                    .rotations
                    .iter()
                    .map(|parameter| (parameter.node, parameter.handle)),
            )
            .collect();
        let mut pending = order;
        order = Vec::with_capacity(pending.len());
        while !pending.is_empty() {
            // A chained parameter's actions wait for every other action
            // that carries the parameter; an action never waits for itself
            // or for another action the same parameter drives.
            let ready = pending
                .iter()
                .enumerate()
                .position(|(index, action)| {
                    if !model.chained.contains(&action.source()) {
                        return true;
                    }
                    let Some(handle) = handles.get(&action.source()) else {
                        return true;
                    };
                    !pending
                        .iter()
                        .enumerate()
                        .any(|(other, before)| {
                            other != index
                                && before.source() != action.source()
                                && before.carries(*handle)
                        })
                })
                .ok_or_else(|| {
                    let nodes: Vec<String> =
                        pending.iter().map(|action| action.node().to_string()).collect();
                    format!(
                        "\"{}\" has chained actions that carry each other's parameters (nodes {}); the reference is unchanged.",
                        model.name,
                        nodes.join(", ")
                    )
                })?;
            order.push(pending.remove(ready));
        }
    }

    let mut markers: BTreeMap<Handle, Vector2> = model
        .lookup
        .parameters
        .iter()
        .map(|parameter| (parameter.handle, parameter.position))
        .collect();
    if let Some(parameter) = doc.block_visibility_param_for_def(model.definition) {
        markers.insert(parameter.handle, point(parameter.def_point));
    }
    let apply = |dependencies: &[Handle],
                 xf: &Xf,
                 geometry: &mut HashMap<Handle, Vec<EntityType>>,
                 linear: &mut BTreeMap<i32, (Vector2, Vector2)>,
                 rotation: &mut BTreeMap<i32, (Vector2, Vector2)>,
                 flip_axes: &mut BTreeMap<i32, (Vector2, Vector2)>,
                 markers: &mut BTreeMap<Handle, Vector2>|
     -> Result<(), String> {
        // A zero change moves nothing, so it touches nothing: members the
        // change would not reach are not refused for their kind.
        if xf.is_identity() {
            return Ok(());
        }
        let mut seen = HashSet::new();
        for handle in dependencies {
            if !seen.insert(*handle) {
                continue;
            }
            if members.contains(handle) {
                let entities = geometry
                    .get_mut(handle)
                    .ok_or_else(|| format!("Member {:X} is missing.", handle.value()))?;
                for entity in entities {
                    transform_entity(entity, xf)?;
                    check_finite_geometry(entity)?;
                }
            } else if let Some(node) = linear_by_handle.get(handle) {
                if let Some((base, end)) = linear.get_mut(node) {
                    *base = xf.point(*base);
                    *end = xf.point(*end);
                }
            } else if let Some(node) = flip_by_handle.get(handle) {
                if let Some((base, end)) = flip_axes.get_mut(node) {
                    *base = xf.point(*base);
                    *end = xf.point(*end);
                }
            } else if let Some(node) = rotation_by_handle.get(handle) {
                if let Some((base, grip)) = rotation.get_mut(node) {
                    *base = xf.point(*base);
                    *grip = xf.point(*grip);
                }
            } else if let Some(marker) = markers.get_mut(handle) {
                *marker = xf.point(*marker);
            } else if point_by_handle.contains_key(handle) {
                // Point outputs are transformed alongside the geometry below.
            } else if dynamic_objects.contains(handle) {
                // Grips and other derived records carry no geometry of their own.
            } else {
                return Err(format!(
                    "Dependency {:X} is not part of this dynamic block; the reference is unchanged.",
                    handle.value()
                ));
            }
        }
        Ok(())
    };

    for action in order {
        let displacement = match action {
            DynAction::Move { shift, .. } | DynAction::Stretch { shift, .. } => {
                evaluated_shift(model, values, shift, &linear, &point_outputs)?
            }
            _ => v2(0.0, 0.0),
        };
        let scaling = match action {
            DynAction::Scale {
                base,
                source,
                dependent,
                offset,
                ..
            } => scale_transform(model, values, *source, *base, *dependent, *offset, &linear)?,
            _ => Xf::translate(v2(0.0, 0.0)),
        };
        let rotating = match action {
            DynAction::Rotate { source, .. } if model.chained.contains(source) => {
                let parameter = model
                    .rotations
                    .iter()
                    .find(|parameter| parameter.node == *source)
                    .ok_or_else(|| "A rotate action names a missing parameter.".to_string())?;
                let (base, grip) = rotation
                    .get(source)
                    .copied()
                    .ok_or_else(|| "A rotate action names a missing parameter.".to_string())?;
                let current = sub(grip, base);
                let original = sub(parameter.end, parameter.base);
                normalize_signed(current.y.atan2(current.x) - original.y.atan2(original.x))
            }
            DynAction::Rotate { source, .. } => values.angle.get(source).copied().unwrap_or(0.0),
            _ => 0.0,
        };
        let point_transform = if model.points.is_empty() {
            None
        } else {
            match action {
                DynAction::Move { dependencies, .. } => {
                    Some((dependencies, Xf::translate(displacement)))
                }
                DynAction::Rotate {
                    dependencies,
                    dependent,
                    offset,
                    source,
                    ..
                } => Some((
                    dependencies,
                    Xf::rotate_about(rotate_base(&rotation, *source, *dependent, *offset)?, rotating),
                )),
                DynAction::Flip {
                    dependencies, flip, ..
                } if values.flipped.get(flip).copied().unwrap_or(false) => {
                    let (base, end) = flip_axes
                        .get(flip)
                        .copied()
                        .ok_or_else(|| "A flip names a missing parameter.".to_string())?;
                    Some((dependencies, Xf::mirror(base, end)?))
                }
                DynAction::Scale { dependencies, .. } => Some((dependencies, scaling)),
                _ => None,
            }
        };
        if let Some((dependencies, transform)) = point_transform {
            transform_point_outputs(dependencies, &transform, &point_by_handle, &mut point_outputs)?;
        }
        match action {
            DynAction::Move { dependencies, .. } => {
                let d = displacement;
                apply(
                    dependencies,
                    &Xf::translate(d),
                    &mut geometry,
                    &mut linear,
                    &mut rotation,
                    &mut flip_axes,
                    &mut markers,
                )?;
            }
            DynAction::Stretch { handles, .. } => {
                let d = displacement;
                for (handle, indexes) in handles {
                    if let Some(node) = linear_by_handle.get(handle) {
                        if let Some((base, end)) = linear.get_mut(node) {
                            for index in indexes {
                                match index {
                                    0 => *base = add(*base, d),
                                    1 => *end = add(*end, d),
                                    _ => return Err(bad_index()),
                                }
                            }
                            if let Some(output) = point_outputs.get_mut(node) {
                                *output = *end;
                            }
                        }
                        continue;
                    }
                    if let Some(node) = point_by_handle.get(handle) {
                        if indexes.iter().any(|index| *index != 0) {
                            return Err(bad_index());
                        }
                        if let Some(output) = point_outputs.get_mut(node) {
                            *output = add(*output, d);
                        }
                        continue;
                    }
                    let axis = match (flip_by_handle.get(handle), rotation_by_handle.get(handle)) {
                        (Some(node), _) => flip_axes.get_mut(node),
                        (None, Some(node)) => rotation.get_mut(node),
                        (None, None) => None,
                    };
                    if let Some((base, end)) = axis {
                        for index in indexes {
                            match index {
                                0 => *base = add(*base, d),
                                1 => *end = add(*end, d),
                                _ => return Err(bad_index()),
                            }
                        }
                        continue;
                    }
                    if let Some(marker) = markers.get_mut(handle) {
                        if indexes.iter().any(|index| *index != 0) {
                            return Err(bad_index());
                        }
                        *marker = add(*marker, d);
                        continue;
                    }
                    let entities = geometry.get_mut(handle).ok_or_else(|| {
                        format!(
                            "Stretch names {:X}, which is not a member of this block.",
                            handle.value()
                        )
                    })?;
                    for entity in entities {
                        stretch_entity(entity, indexes, d)?;
                        check_finite_geometry(entity)?;
                    }
                }
            }
            DynAction::Scale { dependencies, .. } => {
                apply(
                    dependencies,
                    &scaling,
                    &mut geometry,
                    &mut linear,
                    &mut rotation,
                    &mut flip_axes,
                    &mut markers,
                )?;
            }
            DynAction::Array {
                node,
                source,
                dependencies,
                column_offset,
                row_offset,
            } => {
                let (_, _, base, end) = parameter_frame(model, values, *source, &linear)?;
                let arm = sub(end, base);
                let xy = model
                    .points
                    .iter()
                    .any(|p| p.node == *source && matches!(&p.kind, PointKind::XY { .. }));
                let count = |distance: f64, offset: f64| -> Result<usize, String> {
                    if !distance.is_finite() || !offset.is_finite() {
                        return Err("The parameter points must be finite.".into());
                    }
                    if offset <= EPS {
                        return Err(format!(
                            "The array action (node {node}) has a zero row or column offset; the reference is unchanged."
                        ));
                    }
                    // A distance within the kernel tolerance of a whole number
                    // of offsets reaches that copy (0.3 over 0.1 is 3, not 2).
                    let tolerance =
                        kernel::geom2d::length_tolerance(distance.abs().max(offset));
                    let copies = ((distance.abs() + tolerance) / offset).floor();
                    if !copies.is_finite() || copies > MAX_ARRAY_COPIES as f64 {
                        return Err(array_limit_message(*node, copies, distance));
                    }
                    Ok(copies as usize)
                };
                let columns = count(if xy { arm.x } else { len(arm) }, *column_offset)?;
                let rows = if xy { count(arm.y, *row_offset)? } else { 1 };
                let mut selected = HashSet::new();
                let mut seed_count = 0usize;
                for handle in dependencies {
                    if !selected.insert(*handle) {
                        continue;
                    }
                    if let Some(entities) = geometry.get(handle) {
                        seed_count = seed_count
                            .checked_add(entities.len())
                            .ok_or_else(|| "The parameter points must be finite.".to_string())?;
                    } else if !dynamic_objects.contains(handle) {
                        return Err(format!("Dependency {:X} is not part of this dynamic block; the reference is unchanged.", handle.value()));
                    }
                }
                let copies = columns
                    .checked_mul(rows)
                    .and_then(|cells| cells.checked_mul(seed_count))
                    .ok_or_else(|| "The parameter points must be finite.".to_string())?;
                if copies > MAX_ARRAY_COPIES {
                    return Err(array_limit_message(*node, copies as f64, len(arm)));
                }
                let direction = if len(arm) > EPS {
                    scale(arm, 1.0 / len(arm))
                } else {
                    v2(0.0, 0.0)
                };
                for handle in dependencies {
                    if !selected.remove(handle) {
                        continue;
                    }
                    let Some(entities) = geometry.get_mut(handle) else {
                        continue;
                    };
                    let seeds = std::mem::take(entities);
                    for row in 0..rows {
                        for column in 0..columns {
                            let delta = if xy {
                                v2(
                                    column as f64 * column_offset * arm.x.signum(),
                                    row as f64 * row_offset * arm.y.signum(),
                                )
                            } else {
                                scale(direction, column as f64 * column_offset)
                            };
                            if !delta.x.is_finite() || !delta.y.is_finite() {
                                return Err("The parameter points must be finite.".into());
                            }
                            for seed in &seeds {
                                let mut entity = seed.clone();
                                if len(delta) > EPS {
                                    transform_entity(&mut entity, &Xf::translate(delta))?;
                                }
                                check_finite_geometry(&entity)?;
                                entities.push(entity);
                            }
                        }
                    }
                }
            }
            DynAction::PolarStretch {
                node,
                source,
                of,
                dependencies,
                rotate,
                bindings,
                multiplier,
                angle,
            } => {
                let (original_base, original_end, base, end) =
                    parameter_frame(model, values, *source, &linear)?;
                // The action follows only its own point: a base-tied frame
                // ignores the end's own edit (it keeps what carried the
                // parameter) and turns its set about that end.
                let old_arm = sub(original_end, original_base);
                let (new_arm, moved, pivot) = match of {
                    ShiftOf::End => (sub(end, base), sub(end, original_end), base),
                    ShiftOf::Base => {
                        let (_, _, _, edited) =
                            parameter_frame(model, values, *source, &BTreeMap::new())?;
                        let end = sub(end, sub(edited, original_end));
                        (sub(end, base), sub(base, original_base), end)
                    }
                };
                if len(old_arm) <= EPS || len(new_arm) <= EPS {
                    return Err(format!(
                        "The polar stretch action (node {node}) has a zero-length polar arm, so it has no angle; the reference is unchanged."
                    ));
                }
                let angle_change =
                    normalize_signed(new_arm.y.atan2(new_arm.x) - old_arm.y.atan2(old_arm.x));
                let delta = turn(scale(moved, *multiplier), *angle);
                if ![angle_change, delta.x, delta.y]
                    .iter()
                    .all(|value| value.is_finite())
                {
                    return Err("The parameter points must be finite.".into());
                }
                let turning = Xf::rotate_about(pivot, angle_change);
                transform_point_outputs(rotate, &turning, &point_by_handle, &mut point_outputs)?;
                apply(
                    rotate,
                    &turning,
                    &mut geometry,
                    &mut linear,
                    &mut rotation,
                    &mut flip_axes,
                    &mut markers,
                )?;
                for (handle, indexes) in bindings {
                    let entities = geometry.get_mut(handle).ok_or_else(|| {
                        format!(
                            "The polar stretch action (node {node}) names {:X}, which is not a member of this block; the reference is unchanged.",
                            handle.value()
                        )
                    })?;
                    for entity in entities {
                        stretch_entity(entity, indexes, delta)?;
                        check_finite_geometry(entity)?;
                    }
                }
                let whole: Vec<Handle> = dependencies
                    .iter()
                    .copied()
                    .filter(|handle| {
                        !rotate.contains(handle)
                            && !bindings.iter().any(|(bound, _)| bound == handle)
                    })
                    .collect();
                transform_point_outputs(
                    &whole,
                    &Xf::translate(delta),
                    &point_by_handle,
                    &mut point_outputs,
                )?;
                apply(
                    &whole,
                    &Xf::translate(delta),
                    &mut geometry,
                    &mut linear,
                    &mut rotation,
                    &mut flip_axes,
                    &mut markers,
                )?;
            }
            DynAction::Rotate {
                dependencies,
                dependent,
                offset,
                source,
                ..
            } => {
                let angle = rotating;
                let base = rotate_base(&rotation, *source, *dependent, *offset)?;
                apply(
                    dependencies,
                    &Xf::rotate_about(base, angle),
                    &mut geometry,
                    &mut linear,
                    &mut rotation,
                    &mut flip_axes,
                    &mut markers,
                )?;
            }
            DynAction::Flip {
                dependencies, flip, ..
            } => {
                if values.flipped.get(flip).copied().unwrap_or(false) {
                    let (a, b) = *flip_axes
                        .get(flip)
                        .ok_or_else(|| "A flip names a missing parameter.".to_string())?;
                    let xf = Xf::mirror(a, b)?;
                    apply(
                        dependencies,
                        &xf,
                        &mut geometry,
                        &mut linear,
                        &mut rotation,
                        &mut flip_axes,
                        &mut markers,
                    )?;
                }
            }
        }
    }

    let base_delta = base_displacement(model, values);
    if !base_delta.x.is_finite() || !base_delta.y.is_finite() {
        return Err("The parameter points must be finite.".into());
    }
    reference_adjustment(model, values, v2(1.0, 1.0))?;
    if len(base_delta) > EPS {
        let transform = Xf::translate(scale(base_delta, -1.0));
        for entities in geometry.values_mut() {
            for entity in entities {
                transform_entity(entity, &transform)?;
                check_finite_geometry(entity)?;
            }
        }
        for frames in [&mut linear, &mut rotation, &mut flip_axes] {
            for (base, end) in frames.values_mut() {
                *base = sub(*base, base_delta);
                *end = sub(*end, base_delta);
            }
        }
        for marker in markers.values_mut() {
            *marker = sub(*marker, base_delta);
        }
    }
    if markers.values().any(|marker| !marker.x.is_finite() || !marker.y.is_finite()) {
        return Err("The parameter points must be finite.".into());
    }
    for parameter in &model.points {
        if let Some(value) = point_outputs.get_mut(&parameter.node) {
            if matches!(&parameter.kind, PointKind::Alignment { .. }) {
                *value = parameter.position;
            }
            *value = sub(*value, base_delta);
            if !value.x.is_finite() || !value.y.is_finite() {
                return Err("The parameter points must be finite.".into());
            }
        }
    }
    for frames in [&linear, &rotation, &flip_axes] {
        if frames.values().any(|(base, end)| {
            ![base.x, base.y, end.x, end.y]
                .iter()
                .all(|value| value.is_finite())
        }) {
            return Err("The parameter points must be finite.".into());
        }
    }
    let members = model
        .members
        .iter()
        .map(|handle| {
            let entity = geometry
                .remove(handle)
                .ok_or_else(|| format!("Member {:X} is missing.", handle.value()))?;
            Ok(entity
                .into_iter()
                .map(|entity| (*handle, entity))
                .collect::<Vec<_>>())
        })
        .collect::<Result<Vec<_>, String>>()?
        .into_iter()
        .flatten()
        .collect();
    Ok(Evaluated {
        members,
        linear,
        flip_axes,
        rotation,
        point: point_outputs,
        markers,
    })
}

/// The ordinary array control owner uses the same member-copy limit.
const MAX_ARRAY_COPIES: usize = 50_000;

/// The refusal of an array over the copy limit, naming the action and the
/// distance that asks for it.
fn array_limit_message(node: i32, copies: f64, distance: f64) -> String {
    format!(
        "The array action (node {node}) would make {copies} copies for a distance of {distance}; the limit is {MAX_ARRAY_COPIES}. Use a shorter distance or a larger offset; the reference is unchanged."
    )
}

/// The handles of the dynamic records under a definition that carry no
/// geometry of their own: grips and other derived objects, and the visibility
/// parameter (whose states the visibility module applies). An action may list
/// them as dependencies; they are skipped, not refused.
fn dynamic_handles(doc: &CadDocument, definition: Handle) -> HashSet<Handle> {
    let mut handles: HashSet<Handle> = doc
        .objects
        .iter()
        .filter_map(|(handle, object)| match object {
            ObjectType::DynamicBlock(value) if doc.owner_chain_reaches(value.owner, definition) => {
                Some(*handle)
            }
            _ => None,
        })
        .collect();
    handles.extend(
        doc.block_visibility_params
            .values()
            .filter(|param| doc.owner_chain_reaches(param.owner, definition))
            .map(|param| param.handle),
    );
    handles
}

/// The displacement of a move or stretch for the current values.
fn shift_vector(
    model: &DynamicModel,
    values: &ParamValues,
    shift: &Shift,
) -> Result<Vector2, String> {
    if let Some(parameter) = model
        .points
        .iter()
        .find(|parameter| parameter.node == shift.source)
    {
        let current = values
            .point
            .get(&parameter.node)
            .copied()
            .unwrap_or(parameter.position);
        let delta = if shift.of == ShiftOf::Base {
            v2(0.0, 0.0)
        } else {
            sub(current, parameter.position)
        };
        let vector = turn(scale(delta, shift.multiplier), shift.angle);
        if !vector.x.is_finite() || !vector.y.is_finite() {
            return Err(format!("{} must be a finite number.", parameter.name));
        }
        return Ok(vector);
    }
    let param = model
        .linear(shift.source)
        .ok_or_else(|| "A move or stretch names a missing parameter.".to_string())?;
    let vector = match shift.of {
        ShiftOf::End => {
            let distance = values
                .distance
                .get(&shift.source)
                .copied()
                .unwrap_or_else(|| param.default_distance());
            scale(param.direction(), distance - param.default_distance())
        }
        ShiftOf::Base => v2(0.0, 0.0),
    };
    let vector = turn(scale(vector, shift.multiplier), shift.angle);
    if !vector.x.is_finite() || !vector.y.is_finite() {
        return Err("The parameter points must be finite.".into());
    }
    Ok(vector)
}

/// Stored parameter values of a reference: the records named by node id, in
/// the reference's ACAD_ENHANCEDBLOCKDATA dictionary.
pub(crate) fn stored_records(doc: &CadDocument, insert: Handle) -> HashMap<String, &XRecord> {
    let mut records = HashMap::new();
    let Some(data) = enhanced_data_dictionary(doc, insert) else {
        return records;
    };
    let Some(ObjectType::Dictionary(dict)) = doc.objects.get(&data) else {
        return records;
    };
    for (key, handle) in &dict.entries {
        if let Some(ObjectType::XRecord(record)) = doc.objects.get(handle) {
            records.insert(key.clone(), record);
        }
    }
    records
}

fn dict_entry(doc: &CadDocument, dict: Handle, key: &str) -> Option<Handle> {
    match doc.objects.get(&dict) {
        Some(ObjectType::Dictionary(d)) => {
            d.entries.iter().find(|(k, _)| k == key).map(|(_, h)| *h)
        }
        _ => None,
    }
}

/// The ACAD_ENHANCEDBLOCKDATA dictionary of a reference, when it has one.
pub(crate) fn enhanced_data_dictionary(doc: &CadDocument, insert: Handle) -> Option<Handle> {
    let EntityType::Insert(ins) = doc.get_entity(insert)? else {
        return None;
    };
    let xdict = ins.common.xdictionary_handle?;
    let repdict = dict_entry(doc, xdict, REPRESENTATION_KEY)?;
    let cache = dict_entry(doc, repdict, APP_DATA_CACHE_KEY)?;
    dict_entry(doc, cache, ENHANCED_DATA_KEY)
}

fn kind_entries(kind: (i32, i32)) -> Vec<XRecordEntry> {
    vec![
        XRecordEntry::int32(1071, kind.0),
        XRecordEntry::int32(1071, kind.1),
        XRecordEntry::int16(70, 25),
        XRecordEntry::int16(70, 104),
    ]
}

fn point_entry(p: Vector2) -> XRecordEntry {
    XRecordEntry::point3d(10, p.x, p.y, 0.0)
}

fn unit_normal_entry() -> XRecordEntry {
    XRecordEntry::point3d(10, 0.0, 0.0, -1.0)
}

/// Writes the evaluated state of a reference into its ACAD_ENHANCEDBLOCKDATA
/// dictionary, replacing what the reference held. Creates the dictionaries
/// that do not exist yet. The reference must already be anonymous.
pub(crate) fn write_stored_values(
    doc: &mut CadDocument,
    insert: Handle,
    model: &DynamicModel,
    values: &ParamValues,
    eval: &Evaluated,
) -> Result<(), String> {
    let previous: HashMap<String, XRecord> = stored_records(doc, insert)
        .into_iter()
        .map(|(key, record)| (key, record.clone()))
        .collect();
    let xdict = match doc.get_entity(insert) {
        Some(EntityType::Insert(ins)) => ins
            .common
            .xdictionary_handle
            .ok_or_else(|| "The reference has no extension dictionary.".to_string())?,
        _ => return Err("The selected object is not a block reference.".to_string()),
    };
    let repdict = dict_entry(doc, xdict, REPRESENTATION_KEY)
        .ok_or_else(|| "The reference has no representation record.".to_string())?;
    let cache = ensure_child_dict(doc, repdict, APP_DATA_CACHE_KEY)?;
    let data = ensure_child_dict(doc, cache, ENHANCED_DATA_KEY)?;

    // Replace the records this reference held, so no stale node survives.
    let old: Vec<Handle> = match doc.objects.get(&data) {
        Some(ObjectType::Dictionary(d)) => d.entries.iter().map(|(_, h)| *h).collect(),
        _ => Vec::new(),
    };
    for handle in old {
        doc.objects.remove(&handle);
    }

    let mut records: Vec<(String, XRecord)> = Vec::new();
    // A point record holds the parameter's own value, the input the next edit
    // reads back. Where another action carried the point (its evaluated grip
    // position) is recomputed from the definition on every evaluation, so
    // storing it would apply that action twice.
    for parameter in &model.points {
        let current = values
            .point
            .get(&parameter.node)
            .copied()
            .unwrap_or(parameter.position);
        let mut entries = match &parameter.kind {
            PointKind::Point => kind_entries(POINT_KIND),
            PointKind::XY { base, .. } | PointKind::Polar { base, .. } => {
                let kind = if matches!(&parameter.kind, PointKind::XY { .. }) {
                    XY_KIND
                } else {
                    POLAR_KIND
                };
                let mut entries = kind_entries(kind);
                entries.push(point_entry(*base));
                entries.push(point_entry(current));
                entries.push(unit_normal_entry());
                if matches!(&parameter.kind, PointKind::Polar { .. }) {
                    // Tag 96A keeps the polar parameter's angle-reference arm.
                    let offset = match doc.objects.get(&parameter.handle) {
                        Some(ObjectType::DynamicBlock(object)) => match &object.data {
                            DynamicBlockData::PolarParameter(value) => value.offset,
                            _ => 0.0,
                        },
                        _ => 0.0,
                    };
                    entries.push(point_entry(add(*base, v2(offset, 0.0))));
                }
                entries
            }
            PointKind::Alignment { end, .. } => {
                let mut entries = kind_entries(ALIGNMENT_KIND);
                entries.push(point_entry(current));
                entries.push(point_entry(add(
                    current,
                    turn(
                        sub(*end, parameter.position),
                        values.angle.get(&parameter.node).copied().unwrap_or(0.0),
                    ),
                )));
                entries.push(unit_normal_entry());
                entries
            }
            PointKind::BasePoint => {
                let mut entries = kind_entries(BASE_POINT_KIND);
                entries[3] = XRecordEntry::int16(70, 70);
                entries
            }
        };
        if matches!(&parameter.kind, PointKind::Point | PointKind::BasePoint) {
            entries.push(point_entry(current));
        }
        records.push((parameter.node.to_string(), record_with(entries)));
    }
    for parameter in &model.lookup.parameters {
        let current = model
            .lookup
            .table(parameter.node)
            .map(|table| table.displayed(values))
            .or_else(|| values.lookup.get(&parameter.node).cloned())
            .unwrap_or_default();
        let mut entries = kind_entries(LOOKUP_KIND);
        entries.push(point_entry(
            eval.markers
                .get(&parameter.handle)
                .copied()
                .unwrap_or(parameter.position),
        ));
        entries.push(XRecordEntry::string(1, current));
        records.push((parameter.node.to_string(), record_with(entries)));
    }
    if let Some(parameter) = doc.block_visibility_param_for_def(model.definition) {
        if let Some(state) = values.visibility.get(&parameter.eval_node_id) {
            let mut entries = kind_entries(VISIBILITY_KIND);
            entries.push(point_entry(
                eval.markers
                    .get(&parameter.handle)
                    .copied()
                    .unwrap_or_else(|| point(parameter.def_point)),
            ));
            entries.push(XRecordEntry::string(1, state));
            records.push((parameter.eval_node_id.to_string(), record_with(entries)));
        }
    }
    for param in &model.linear {
        let (mut base, mut end) = eval
            .linear
            .get(&param.node)
            .copied()
            .ok_or_else(|| format!("Linear parameter {} was not evaluated.", param.node))?;
        if model.chained.contains(&param.node) || model.drives_array(param.node) {
            base = param.base;
            end = add(
                base,
                scale(
                    param.direction(),
                    values
                        .distance
                        .get(&param.node)
                        .copied()
                        .unwrap_or_else(|| param.default_distance()),
                ),
            );
        }
        let mut entries = kind_entries(LINEAR_KIND);
        entries.push(point_entry(base));
        entries.push(point_entry(end));
        entries.push(unit_normal_entry());
        records.push((param.node.to_string(), record_with(entries)));
    }
    for param in &model.flips {
        let flipped = values.flipped.get(&param.node).copied().unwrap_or(false);
        let mut state_entries = kind_entries(FLIP_STATE_KIND);
        state_entries.push(XRecordEntry::int16(70, i16::from(flipped)));
        state_entries.push(XRecordEntry::int16(70, 0));
        records.push((param.state_node.to_string(), record_with(state_entries)));
        let (base, end) = eval
            .flip_axes
            .get(&param.node)
            .copied()
            .ok_or_else(|| format!("Flip parameter {} was not evaluated.", param.node))?;
        let mut axis_entries = kind_entries(FLIP_AXIS_KIND);
        axis_entries.push(point_entry(base));
        axis_entries.push(point_entry(end));
        axis_entries.push(unit_normal_entry());
        axis_entries.push(XRecordEntry::int16(70, 0));
        records.push((param.node.to_string(), record_with(axis_entries)));
    }
    for param in &model.rotations {
        let (mut base, mut grip) = eval
            .rotation
            .get(&param.node)
            .copied()
            .ok_or_else(|| format!("Rotation parameter {} was not evaluated.", param.node))?;
        if model.chained.contains(&param.node) {
            base = param.base;
            grip = add(
                base,
                turn(
                    sub(param.end, base),
                    values.angle.get(&param.node).copied().unwrap_or(0.0),
                ),
            );
        }
        let mut entries = kind_entries(ROTATION_KIND);
        entries.push(point_entry(base));
        entries.push(point_entry(grip));
        entries.push(unit_normal_entry());
        entries.push(point_entry(param.angle_point));
        records.push((param.node.to_string(), record_with(entries)));
    }
    for action in &model.actions {
        let entries = match action {
            DynAction::Move { shift, .. } | DynAction::Stretch { shift, .. } => {
                let kind = if matches!(action, DynAction::Move { .. }) {
                    MOVE_ACTION_KIND
                } else {
                    STRETCH_ACTION_KIND
                };
                let mut entries = kind_entries(kind);
                entries.push(XRecordEntry::double(40, shift.angle));
                entries
            }
            DynAction::PolarStretch { angle, .. } => {
                let mut entries = kind_entries(POLAR_STRETCH_ACTION_KIND);
                entries.push(XRecordEntry::double(40, *angle));
                entries
            }
            DynAction::Scale {
                base,
                dependent,
                offset,
                source,
                ..
            } => {
                let (_, _, current_base, _) =
                    parameter_frame(model, values, *source, &eval.linear)?;
                let base = if *dependent {
                    add(current_base, *offset)
                } else {
                    *base
                };
                let mut entries = kind_entries(SCALE_ACTION_KIND);
                entries.push(point_entry(base));
                entries
            }
            DynAction::Rotate {
                dependent,
                offset,
                source,
                ..
            } => {
                let mut entries = kind_entries(ROTATE_ACTION_KIND);
                entries.push(point_entry(rotate_base(&eval.rotation, *source, *dependent, *offset)?));
                entries
            }
            // No array/flip action cache kind is established by these samples.
            DynAction::Array { .. } | DynAction::Flip { .. } => continue,
        };
        records.push((action.node().to_string(), record_with(entries)));
    }
    for object in doc.objects.values() {
        let ObjectType::DynamicBlock(object) = object else {
            continue;
        };
        if !doc.owner_chain_reaches(object.owner, model.definition) {
            continue;
        }
        if let DynamicBlockData::AlignmentGrip(grip) = &object.data {
            let mut entries = kind_entries(ALIGNMENT_GRIP_KIND);
            entries.push(XRecordEntry::int16(70, 0));
            records.push((
                grip.grip.element.eval.node_id.to_string(),
                record_with(entries),
            ));
        }
    }

    let mut dict_entries = Vec::with_capacity(records.len());
    let mut hard = Vec::with_capacity(records.len());
    for (key, mut record) in records {
        if let Some(old) = previous
            .get(&key)
            .filter(|old| old.entries.len() >= 4 && record_kind(old) == record_kind(&record))
        {
            record
                .entries
                .splice(..4, old.entries.iter().take(4).cloned());
        }
        let handle = doc.allocate_handle();
        record.name = key.clone();
        record.handle = handle;
        record.owner = data;
        doc.objects.insert(handle, ObjectType::XRecord(record));
        dict_entries.push((key.clone(), handle));
        hard.push(key);
    }
    if let Some(ObjectType::Dictionary(dict)) = doc.objects.get_mut(&data) {
        dict.entries = dict_entries;
        dict.hard_owner_entries = hard;
    }
    Ok(())
}

fn record_with(entries: Vec<XRecordEntry>) -> XRecord {
    let mut record = XRecord::new();
    record.entries = entries;
    record
}

/// The child dictionary `key` of `parent`, created when absent.
fn ensure_child_dict(doc: &mut CadDocument, parent: Handle, key: &str) -> Result<Handle, String> {
    if let Some(existing) = dict_entry(doc, parent, key) {
        return match doc.objects.get(&existing) {
            Some(ObjectType::Dictionary(_)) => Ok(existing),
            _ => Err(format!("The reference's \"{key}\" record cannot be read.")),
        };
    }
    let handle = doc.allocate_handle();
    let mut dict = Dictionary::new();
    dict.handle = handle;
    dict.owner = parent;
    doc.objects.insert(handle, ObjectType::Dictionary(dict));
    match doc.objects.get_mut(&parent) {
        Some(ObjectType::Dictionary(d)) => {
            d.entries.push((key.to_string(), handle));
            d.hard_owner_entries.push(key.to_string());
        }
        _ => return Err("The reference's dictionary cannot be written.".to_string()),
    }
    Ok(handle)
}

/// Writes the evaluated member geometry into the anonymous copy `anon_name`.
/// Members are matched by identity tag, as the visibility states are, so a
/// copy whose members differ from the definition is refused. Each copy keeps
/// its own handle, owner and visibility flag; only the geometry changes.
pub(crate) fn write_geometry(
    doc: &mut CadDocument,
    anon_name: &str,
    definition: Handle,
    eval: &Evaluated,
) -> Result<(), String> {
    let pairs = member_pairs(doc, definition, anon_name)?;
    let owner = doc
        .block_records
        .get(anon_name)
        .ok_or_else(|| format!("Anonymous block \"{anon_name}\" is missing."))?
        .handle;
    let mut used: HashMap<Handle, usize> = HashMap::new();
    let mut order = Vec::with_capacity(eval.members.len());
    for (definition_handle, geometry) in &eval.members {
        let copies = pairs.get(definition_handle).ok_or_else(|| {
            format!(
                "Member {:X} has no copy in \"{anon_name}\".",
                definition_handle.value()
            )
        })?;
        let index = used.entry(*definition_handle).or_default();
        let mut replacement = geometry.clone();
        let anon_handle = if let Some(anon_handle) = copies.get(*index).copied() {
            let anon_common = doc
                .get_entity(anon_handle)
                .map(|entity| entity.common().clone())
                .ok_or_else(|| format!("Copy member {:X} is missing.", anon_handle.value()))?;
            *replacement.common_mut() = anon_common;
            if let Some(slot) = doc.get_entity_mut(anon_handle) {
                *slot = replacement;
            }
            anon_handle
        } else {
            let handle = doc.allocate_handle();
            let common = replacement.common_mut();
            common.handle = handle;
            common.owner_handle = owner;
            common.xdictionary_handle = None;
            common.reactors.clear();
            doc.add_entity(replacement)
                .map_err(|error| error.to_string())?;
            handle
        };
        *index += 1;
        order.push(anon_handle);
    }
    for (source, copies) in pairs {
        for handle in copies
            .into_iter()
            .skip(used.get(&source).copied().unwrap_or(0))
        {
            doc.remove_entity(handle);
        }
    }
    if let Some(record) = doc.block_records.get_mut(anon_name) {
        record.entity_handles = order;
    }
    Ok(())
}

pub(crate) fn array_member_handles(doc: &CadDocument, definition: Handle) -> HashSet<Handle> {
    doc.objects
        .values()
        .filter_map(|object| match object {
            ObjectType::DynamicBlock(object)
                if doc.owner_chain_reaches(object.owner, definition) =>
            {
                match &object.data {
                    DynamicBlockData::ArrayAction(action) => {
                        Some(action.action.dependencies.iter().copied())
                    }
                    _ => None,
                }
            }
            _ => None,
        })
        .flatten()
        .collect()
}

/// Definition member handle -> copy member handle, by identity tag.
fn member_pairs(
    doc: &CadDocument,
    definition: Handle,
    anon_name: &str,
) -> Result<HashMap<Handle, Vec<Handle>>, String> {
    use codec::objects::block_element_tag;
    let def = doc
        .block_records
        .iter()
        .find(|b| b.handle == definition)
        .ok_or_else(|| "The dynamic definition of this block is missing.".to_string())?;
    let anon = doc
        .block_records
        .get(anon_name)
        .ok_or_else(|| format!("Anonymous block \"{anon_name}\" is missing."))?;
    let tag_of = |handle: Handle| -> Result<i32, String> {
        doc.get_entity(handle)
            .and_then(|entity| block_element_tag(&entity.common().extended_data))
            .ok_or_else(|| {
                format!(
                    "Member {:X} has no {} identity tag.",
                    handle.value(),
                    codec::objects::BLOCK_ELEMENT_TAG_APP
                )
            })
    };
    let array = array_member_handles(doc, definition);
    let repeated_tags: HashSet<i32> = array
        .iter()
        .filter_map(|handle| tag_of(*handle).ok())
        .collect();
    let mut by_tag: HashMap<i32, Vec<Handle>> = HashMap::new();
    for handle in &anon.entity_handles {
        let tag = tag_of(*handle)?;
        let copies = by_tag.entry(tag).or_default();
        if !copies.is_empty() && !repeated_tags.contains(&tag) {
            return Err(format!(
                "\"{anon_name}\" has two members with identity tag {tag}."
            ));
        }
        copies.push(*handle);
    }
    let mut pairs = HashMap::new();
    let mut seen = HashSet::new();
    for handle in &def.entity_handles {
        let tag = tag_of(*handle)?;
        if !seen.insert(tag) {
            return Err(format!(
                "Definition \"{}\" has two members with identity tag {tag}.",
                def.name
            ));
        }
        let copy = match by_tag.remove(&tag) {
            Some(copies) => copies,
            None if array.contains(handle) => Vec::new(),
            None => {
                return Err(format!(
                    "\"{anon_name}\" has no member for identity tag {tag}."
                ))
            }
        };
        pairs.insert(*handle, copy);
    }
    if !by_tag.is_empty() {
        return Err(format!(
            "\"{anon_name}\" holds {} members; its definition has {}.",
            anon.entity_handles.len(),
            pairs.len()
        ));
    }
    Ok(pairs)
}

/// Checks that the anonymous copy `anon_name` matches the definition member by
/// member, before anything is written to it.
pub(crate) fn check_copy_members(
    doc: &CadDocument,
    definition: Handle,
    anon_name: &str,
) -> Result<(), String> {
    member_pairs(doc, definition, anon_name).map(|_| ())
}

#[cfg(test)]
mod review_w4b_tests {
    use super::*;

    /// B1-016: a zero-length linear parameter has no direction; its direction is zero and
    /// its end stays at the base, so no non-finite endpoint is produced.
    #[test]
    fn zero_length_linear_parameter_has_a_zero_direction_and_finite_endpoints() {
        let point = Vector2::new(4.0, -2.0);
        let param = LinearParam {
            node: 0,
            handle: Handle::NULL,
            name: "Distance1".to_string(),
            base: point,
            end: point,
            set: ValueSet {
                flags: 0,
                values: Vec::new(),
                minimum: 0.0,
                maximum: 0.0,
                increment: 0.0,
            },
        };
        let direction = param.direction();
        assert!(direction.x.is_finite() && direction.y.is_finite());
        let end = add(param.base, scale(direction, param.default_distance()));
        assert!(end.x.is_finite() && end.y.is_finite());
        assert_eq!((end.x, end.y), (point.x, point.y));
    }
}
