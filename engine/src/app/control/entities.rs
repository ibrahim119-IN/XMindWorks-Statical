//! Entity-level automation operations — create, erase, transform, XData and
//! block-definition operations on the drawing database. All operations are atomic (one undo step), validate
//! every input before touching the document, and address entities by the
//! hexadecimal handles that `query`/`records` return.

use super::*;
use crate::command::EntityTransform;

type Parsed<T> = Result<T, Value>;

/// `[x,y]` or `[x,y,z]` (missing z = 0) from `req[key]`.
fn point_field(req: &Value, key: &str) -> Parsed<codec::types::Vector3> {
    let values = req[key]
        .as_array()
        .filter(|v| (2..=3).contains(&v.len()))
        .ok_or_else(|| failure("invalid_point", format!("{key} must be [x,y] or [x,y,z]")))?;
    let coord = |i: usize| {
        values[i]
            .as_f64()
            .filter(|v| v.is_finite())
            .ok_or_else(|| failure("invalid_point", format!("{key} needs finite coordinates")))
    };
    // A missing z is 0; a present z that is not a finite number is refused.
    let z = match values.get(2) {
        None => 0.0,
        Some(_) => coord(2)?,
    };
    Ok(codec::types::Vector3::new(coord(0)?, coord(1)?, z))
}

/// An angle in degrees, returned in radians. Absent (or null) means 0; a present
/// value that is not a finite number is refused, not read as 0.
fn deg_field(req: &Value, key: &str) -> Parsed<f64> {
    match req.get(key) {
        None | Some(Value::Null) => Ok(0.0),
        Some(v) => v
            .as_f64()
            .filter(|n| n.is_finite())
            .map(f64::to_radians)
            .ok_or_else(|| failure("invalid_angle", format!("{key} must be a finite angle in degrees"))),
    }
}

/// A required angle in degrees, returned in radians. Absent or not a finite
/// number is refused.
fn required_angle_field(req: &Value, key: &str) -> Parsed<f64> {
    req[key]
        .as_f64()
        .filter(|v| v.is_finite())
        .map(f64::to_radians)
        .ok_or_else(|| failure("invalid_angle", format!("{key} must be a finite angle in degrees")))
}

pub(super) fn hex_handles(req: &Value, key: &str) -> Parsed<Vec<codec::Handle>> {
    let list = req[key]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| failure("handles_required", format!("Supply a non-empty {key}:[…] list")))?;
    list.iter()
        .map(|v| {
            u64::from_str_radix(
                v.as_str()
                    .unwrap_or("")
                    .trim_start_matches("0x")
                    .trim_start_matches("0X"),
                16,
            )
            .map(codec::Handle::new)
            .map_err(|_| {
                failure(
                    "invalid_handle",
                    format!("Expected a hexadecimal handle, got {v}"),
                )
            })
        })
        .collect()
}

/// Every handle must exist in the document; otherwise `entity_absent` naming
/// the missing ones so the caller can refresh instead of guessing.
pub(super) fn require_existing(document: &codec::CadDocument, handles: &[codec::Handle]) -> Parsed<()> {
    let missing: Vec<String> = handles
        .iter()
        .filter(|h| document.get_entity(**h).is_none())
        .map(|h| format!("{:X}", h.value()))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(failure(
            "entity_absent",
            format!("Handles not found: {}", missing.join(", ")),
        ))
    }
}

/// The most copies one array transform may make (handles times rows times
/// columns, less the original). Checked before any copy is made.
const MAX_ARRAY_COPIES: usize = 50_000;

/// A number field that may be absent. Absent is `None`; a present value that is
/// not a finite number is refused, not read as zero.
fn finite_number(value: &Value, key: &str) -> Parsed<Option<f64>> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_f64()
            .filter(|n| n.is_finite())
            .map(Some)
            .ok_or_else(|| failure("invalid_number", format!("{key} must be a finite number"))),
    }
}

/// The value of an XData real or distance code (1040 to 1042): a finite number.
fn xdata_real(value: &Value) -> Parsed<f64> {
    value
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| failure("invalid_xdata", "codes 1040-1042 need a finite number"))
}

/// An array's rows or columns: a whole number from 1 to 100, absent meaning 1.
/// Out-of-range values are refused, not clamped.
fn array_count(value: &Value, key: &str) -> Parsed<i32> {
    match value.get(key) {
        None => Ok(1),
        Some(v) => v
            .as_i64()
            .filter(|n| (1..=100).contains(n))
            .map(|n| n as i32)
            .ok_or_else(|| failure("invalid_array", format!("{key} must be a whole number from 1 to 100"))),
    }
}

fn apply_common_properties(spec: &Value, entity: &mut codec::EntityType) -> Parsed<()> {
    if let Some(layer) = spec["layer"].as_str() {
        if !layer.is_empty()
            && !matches!(
                entity,
                codec::EntityType::Block(_) | codec::EntityType::BlockEnd(_)
            )
        {
            entity.common_mut().layer = layer.to_owned();
        }
    }
    if let Some(raw) = spec["color"].as_i64() {
        // 0 is ByBlock and 256 is ByLayer. Other numbers are refused, not coerced.
        let index = i16::try_from(raw)
            .ok()
            .filter(|i| (0..=256).contains(i))
            .ok_or_else(|| failure("invalid_color", "Colour index must be 0 through 256"))?;
        entity.common_mut().color = codec::types::Color::from_index(index);
    }
    Ok(())
}

/// One `entities` array entry → a real entity. Geometry validation happens
/// here so a bad definition aborts the whole batch before anything commits.
fn build_entity(spec: &Value) -> Parsed<codec::EntityType> {
    use codec::entities::*;
    use codec::types::Vector3;
    let kind = spec["type"].as_str().unwrap_or("").to_ascii_uppercase();
    let entity = match kind.as_str() {
        "LINE" => {
            let mut line = Line::from_points(point_field(spec, "start")?, point_field(spec, "end")?);
            if let Some(t) = spec["thickness"].as_f64() {
                line.thickness = t;
            }
            EntityType::Line(line)
        }
        "CIRCLE" => {
            let radius = spec["radius"]
                .as_f64()
                .filter(|r| r.is_finite() && *r >= 0.0)
                .ok_or_else(|| failure("invalid_radius", "circle needs a finite radius >= 0"))?;
            EntityType::Circle(Circle::from_center_radius(point_field(spec, "center")?, radius))
        }
        "ARC" => {
            let radius = spec["radius"]
                .as_f64()
                .filter(|r| r.is_finite() && *r > 0.0)
                .ok_or_else(|| failure("invalid_radius", "arc needs a finite radius > 0"))?;
            EntityType::Arc(Arc::from_center_radius_angles(
                point_field(spec, "center")?,
                radius,
                deg_field(spec, "start_angle_deg")?,
                deg_field(spec, "end_angle_deg")?,
            ))
        }
        "LWPOLYLINE" | "POLYLINE" => {
            let vertices = spec["vertices"]
                .as_array()
                .filter(|v| v.len() >= 2)
                .ok_or_else(|| failure("invalid_vertices", "polyline needs vertices:[[x,y],…]"))?;
            let mut pline = LwPolyline::new();
            for point in vertices {
                let x = point[0].as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
                    failure("invalid_vertices", "polyline vertices must be finite [x,y]")
                })?;
                let y = point[1].as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
                    failure("invalid_vertices", "polyline vertices must be finite [x,y]")
                })?;
                pline.add_point(codec::types::Vector2::new(x, y));
            }
            if spec["closed"].as_bool().unwrap_or(false) {
                pline.close();
            }
            if let Some(width) = spec["constant_width"].as_f64() {
                pline.constant_width = width;
            }
            EntityType::LwPolyline(pline)
        }
        "POINT" => EntityType::Point(Point::at(point_field(spec, "location")?)),
        "TEXT" => {
            let value = spec["value"].as_str().unwrap_or("");
            if value.is_empty() {
                return Err(failure("invalid_text", "text needs a non-empty value"));
            }
            let mut text = Text::with_value(value, point_field(spec, "position")?)
                .with_height(spec["height"].as_f64().unwrap_or(2.5).abs().max(1e-6))
                .with_rotation(deg_field(spec, "rotation_deg")?);
            if let Some(style) = spec["style"].as_str().filter(|s| !s.is_empty()) {
                text.style = style.to_owned();
            }
            EntityType::Text(text)
        }
        "MTEXT" => {
            let value = spec["value"].as_str().unwrap_or("");
            if value.is_empty() {
                return Err(failure("invalid_text", "mtext needs a non-empty value"));
            }
            let mut mtext = MText::with_value(value, point_field(spec, "position")?)
                .with_height(spec["height"].as_f64().unwrap_or(2.5).abs().max(1e-6));
            if let Some(width) = spec["width"].as_f64().filter(|w| *w > 0.0) {
                mtext.rectangle_width = width;
            }
            mtext.rotation = deg_field(spec, "rotation_deg")?;
            EntityType::MText(mtext)
        }
        "INSERT" => {
            let block = spec["block"].as_str().unwrap_or("");
            if block.is_empty() {
                return Err(failure("block_required", "insert needs a block name"));
            }
            let mut insert = Insert::new(block, point_field(spec, "position")?)
                .with_rotation(deg_field(spec, "rotation_deg")?);
            match &spec["scale"] {
                Value::Number(factor) => {
                    let factor = factor.as_f64().filter(|f| *f != 0.0).ok_or_else(|| {
                        failure("invalid_scale", "insert scale must be nonzero")
                    })?;
                    insert = insert.with_uniform_scale(factor);
                }
                Value::Array(factors) if factors.len() == 3 => {
                    let axis = |i: usize| {
                        factors[i].as_f64().filter(|f| *f != 0.0).ok_or_else(|| {
                            failure("invalid_scale", "insert scale components must be nonzero")
                        })
                    };
                    insert = insert.with_scale(axis(0)?, axis(1)?, axis(2)?);
                }
                _ => {}
            }
            EntityType::Insert(insert)
        }
        "SOLID" => {
            let corners = spec["corners"]
                .as_array()
                .filter(|v| (3..=4).contains(&v.len()))
                .ok_or_else(|| failure("invalid_corners", "solid needs 3 or 4 corners"))?;
            let corner = |i: usize| -> Parsed<Vector3> {
                let raw = &corners[i];
                // A missing coordinate is 0; a present one must be a finite number.
                let coord = |k: usize| -> Parsed<f64> {
                    match raw.get(k) {
                        None => Ok(0.0),
                        Some(v) => v.as_f64().filter(|n| n.is_finite()).ok_or_else(|| {
                            failure("invalid_corners", "solid corners need finite coordinates")
                        }),
                    }
                };
                Ok(Vector3::new(coord(0)?, coord(1)?, coord(2)?))
            };
            let fourth = corners
                .get(3)
                .map(|_| corner(3))
                .unwrap_or_else(|| Ok(Vector3::ZERO));
            EntityType::Solid(Solid::new(corner(0)?, corner(1)?, corner(2)?, fourth?))
        }
        "HATCH" => {
            let boundary = spec["boundary"]
                .as_array()
                .filter(|v| v.len() >= 3)
                .ok_or_else(|| failure("invalid_boundary", "hatch needs boundary:[[x,y],…] (>= 3 points)"))?;
            let mut vertices = Vec::with_capacity(boundary.len());
            for point in boundary {
                let x = point[0].as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
                    failure("invalid_boundary", "hatch boundary must be finite [x,y]")
                })?;
                let y = point[1].as_f64().filter(|v| v.is_finite()).ok_or_else(|| {
                    failure("invalid_boundary", "hatch boundary must be finite [x,y]")
                })?;
                vertices.push(codec::types::Vector2::new(x, y));
            }
            let mut hatch = Hatch::new();
            if spec["solid"].as_bool().unwrap_or(false) {
                hatch.is_solid = true;
            } else {
                hatch.is_solid = false;
                hatch.pattern = HatchPattern::new(
                    spec["pattern"].as_str().unwrap_or("ANSI31"),
                );
                hatch.pattern_scale = spec["pattern_scale"].as_f64().unwrap_or(1.0).abs().max(1e-6);
                hatch.pattern_angle = deg_field(spec, "pattern_angle_deg")?;
            }
            let mut path = BoundaryPath::external();
            path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(vertices, true)));
            hatch.paths.push(path);
            EntityType::Hatch(hatch)
        }
        other => {
            return Err(failure(
                "unknown_entity_type",
                format!(
                    "Unknown entity type '{other}'. Supported: Line, Circle, Arc, LwPolyline, Point, Text, MText, Insert, Solid, Hatch"
                ),
            ))
        }
    };
    let mut entity = entity;
    apply_common_properties(spec, &mut entity)?;
    Ok(entity)
}

impl OpenCADStudio {
    /// `entities_create` — build a batch of typed entities, auto-create the
    /// layers they name, and commit everything as one undoable step. All definitions are validated before the first
    /// entity is added, so the batch is all-or-nothing.
    pub(super) fn control_entities_create(&mut self, req: &Value) -> Result<Task<Message>, Value> {
        let list = req["entities"]
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| failure("entities_required", "Supply entities:[{type:…},…]"))?;
        let built: Vec<codec::EntityType> = list.iter().map(build_entity).collect::<Parsed<_>>()?;

        let i = self.active_tab;
        // A layer name AutoCAD would reject, or an INSERT of a block the
        // drawing does not define, refuses the batch before anything is added.
        for entity in &built {
            let layer = entity.common().layer.as_str();
            if !layer.is_empty() {
                crate::scene::validated_symbol_name(layer, "a layer name")
                    .map_err(|error| failure("invalid_name", error))?;
            }
            if let codec::EntityType::Insert(insert) = entity {
                if self.tabs[i].scene.document.block_records.get(&insert.block_name).is_none() {
                    return Err(failure(
                        "block_missing",
                        format!("Block '{}' does not exist", insert.block_name),
                    ));
                }
            }
        }
        let delta_safe = built.iter().all(|entity| self.delta_add_safe(i, entity));
        let pending = self.begin_undo(i, "ENTITIESCREATE", built.len(), delta_safe);
        // Auto-create missing layers (Catalog §1.4: "create layer if missing")
        // after undo capture starts, so undo removes them together with the
        // entities.
        let mut layers_created = Vec::new();
        let added = {
            let document = &mut self.tabs[i].scene.document;
            built.iter().try_for_each(|entity| {
                let layer = entity.common().layer.clone();
                if layer.is_empty() || document.layers.contains(&layer) {
                    return Ok(());
                }
                let mut layer_record = codec::tables::Layer::new(layer.clone());
                layer_record.handle = document.allocate_handle();
                document
                    .layers
                    .add(layer_record)
                    .map_err(|e| failure("layer_failed", e))?;
                layers_created.push(layer);
                Ok(())
            })
        };
        if let Err(error) = added {
            // The layers already added go back with the open capture.
            if let Some(pending) = pending {
                self.rollback_undo_delta(i, pending);
            }
            return Err(error);
        }
        let handles: Vec<String> = {
            let scene = &mut self.tabs[i].scene;
            built
                .into_iter()
                .map(|entity| format!("{:X}", scene.add_entity(entity).value()))
                .collect()
        };
        self.tabs[i].dirty = true;
        if !layers_created.is_empty() {
            self.refresh_layer_panel();
        }
        self.refresh_properties();
        if let Some(pending) = pending {
            self.commit_undo_delta(i, pending);
        }
        let created = handles.len();
        self.set_control_result(json!({
            "handles": handles,
            "created": created,
            "layers_created": layers_created,
        }));
        Ok(Task::none())
    }

    /// `entities_delete` — erase by handles. Every handle is
    /// checked up front; nothing is erased when one is missing.
    pub(super) fn control_entities_delete(&mut self, req: &Value) -> Result<Task<Message>, Value> {
        let handles = hex_handles(req, "handles")?;
        let i = self.active_tab;
        require_existing(&self.tabs[i].scene.document, &handles)?;
        if let Some((code, message)) =
            crate::app::automation::definition_handle_refusal(&self.tabs[i].scene.document, &handles)
        {
            return Err(failure(code, message));
        }
        let delta_safe = self.delta_erase_safe(i, &handles);
        let pending = self.begin_undo(i, "ENTITIESDELETE", handles.len(), delta_safe);
        self.tabs[i].scene.erase_entities(&handles);
        self.tabs[i].dirty = true;
        self.refresh_properties();
        if let Some(pending) = pending {
            self.commit_undo_delta(i, pending);
        }
        let erased = handles.len();
        self.set_control_result(json!({ "erased": erased }));
        Ok(Task::none())
    }

    /// `entities_transform` — move/copy/rotate/scale/mirror/array by handles
    /// Angles are degrees. `copy`, mirror with
    /// `"copy":true` and `array` return the newly created handles.
    pub(super) fn control_entities_transform(
        &mut self,
        req: &Value,
    ) -> Result<Task<Message>, Value> {
        let handles = hex_handles(req, "handles")?;
        let action = req["action"]
            .as_str()
            .unwrap_or("move")
            .trim()
            .to_ascii_lowercase();
        let i = self.active_tab;
        require_existing(&self.tabs[i].scene.document, &handles)?;
        if let Some((code, message)) =
            crate::app::automation::definition_handle_refusal(&self.tabs[i].scene.document, &handles)
        {
            return Err(failure(code, message));
        }
        if !matches!(
            action.as_str(),
            "move" | "copy" | "rotate" | "scale" | "mirror" | "array"
        ) {
            return Err(failure(
                "invalid_action",
                format!(
                    "Unknown transform action '{action}'. Use move, copy, rotate, scale, mirror or array"
                ),
            ));
        }

        // Every field the action needs is required and checked: a missing or
        // malformed center, vector, angle or factor refuses the request rather
        // than moving, rotating or scaling about the origin.
        let transform = |req: &Value| -> Parsed<EntityTransform> {
            let dvec = |v: codec::types::Vector3| glam::DVec3::new(v.x, v.y, v.z);
            Ok(match action.as_str() {
                "move" | "copy" => {
                    EntityTransform::Translate(dvec(point_field(req, "vector")?))
                }
                "rotate" => EntityTransform::Rotate {
                    center: dvec(point_field(req, "center")?),
                    axis: glam::DVec3::Z,
                    angle_rad: required_angle_field(req, "angle_deg")?,
                },
                "scale" => {
                    let factor = req["factor"]
                        .as_f64()
                        .filter(|f| f.is_finite() && *f != 0.0)
                        .ok_or_else(|| {
                            failure("invalid_factor", "scale needs a nonzero finite factor")
                        })?;
                    EntityTransform::Scale {
                        center: dvec(point_field(req, "center")?),
                        factor,
                    }
                }
                "mirror" => {
                    let axis = req["axis"]
                        .as_array()
                        .filter(|v| v.len() == 2)
                        .ok_or_else(|| {
                            failure("invalid_axis", "mirror needs axis:[[x1,y1],[x2,y2]]")
                        })?;
                    let end = |k: usize| {
                        axis[k]
                            .as_array()
                            .filter(|v| v.len() >= 2)
                            .ok_or_else(|| {
                                failure("invalid_axis", "mirror needs axis:[[x1,y1],[x2,y2]]")
                            })
                    };
                    let (a, b) = (end(0)?, end(1)?);
                    let coord = |v: &[Value], k: usize| {
                        v[k].as_f64()
                            .filter(|f| f.is_finite())
                            .ok_or_else(|| failure("invalid_axis", "mirror axis points must be finite"))
                    };
                    let p1 = glam::DVec3::new(coord(&a, 0)?, coord(&a, 1)?, 0.0);
                    let p2 = glam::DVec3::new(coord(&b, 0)?, coord(&b, 1)?, 0.0);
                    if p1 == p2 {
                        return Err(failure(
                            "invalid_axis",
                            "mirror axis points must differ",
                        ));
                    }
                    EntityTransform::Mirror {
                        p1,
                        p2,
                        working_normal: glam::DVec3::Z,
                    }
                }
                other => {
                    return Err(failure(
                        "invalid_action",
                        format!(
                            "Unknown transform action '{other}'. Use move, copy, rotate, scale, mirror or array"
                        ),
                    ))
                }
            })
        };

        enum TransformPlan {
            Apply(EntityTransform),
            Copy(EntityTransform),
            Array {
                rows: i32,
                columns: i32,
                row_spacing: f64,
                column_spacing: f64,
            },
        }

        // Resolve every fallible request field before opening history or
        // allowing the first entity write.
        let plan = match action.as_str() {
            "move" | "rotate" | "scale" => TransformPlan::Apply(transform(req)?),
            "mirror" => {
                let transform = transform(req)?;
                if req["copy"].as_bool().unwrap_or(false) {
                    TransformPlan::Copy(transform)
                } else {
                    TransformPlan::Apply(transform)
                }
            }
            "copy" => TransformPlan::Copy(transform(req)?),
            "array" => TransformPlan::Array {
                rows: array_count(req, "rows")?,
                columns: array_count(req, "columns")?,
                row_spacing: finite_number(req, "row_spacing")?.unwrap_or(0.0),
                column_spacing: finite_number(req, "column_spacing")?.unwrap_or(0.0),
            },
            other => {
                return Err(failure(
                    "invalid_action",
                    format!(
                        "Unknown transform action '{other}'. Use move, copy, rotate, scale, mirror or array"
                    ),
                ));
            }
        };

        if let TransformPlan::Apply(EntityTransform::Scale { factor, .. }) = &plan {
            let scene = &self.tabs[i].scene;
            let expanded = scene.handles_expanded_for_viewport_boundaries(&handles);
            if *factor != 1.0
                && expanded.iter().any(|handle| {
                    scene.document.get_entity(*handle).is_some_and(|entity| {
                        crate::structural::carries_record(entity.common(), &scene.document)
                    })
                })
            {
                return Err(failure(
                    "invalid_factor",
                    "SCALE does not change structural sections; use Properties to change a size.",
                ));
            }
        }

        // An array's copy count is checked before any undo step is opened or
        // any entity is copied.
        if let TransformPlan::Array { rows, columns, .. } = &plan {
            let copies = handles.len() * (*rows as usize * *columns as usize - 1);
            if copies > MAX_ARRAY_COPIES {
                return Err(failure(
                    "invalid_request",
                    format!(
                        "This array would make {copies} copies; the limit is {MAX_ARRAY_COPIES}. Use fewer handles, rows or columns"
                    ),
                ));
            }
        }
        self.push_undo_snapshot(i, "ENTITIESTRANSFORM");
        let scene = &mut self.tabs[i].scene;
        let (affected, created) = match plan {
            TransformPlan::Apply(transform) => {
                scene.transform_entities(&handles, &transform);
                (handles.len(), Vec::new())
            }
            TransformPlan::Copy(transform) => {
                let created = scene
                    .copy_entities(&handles, &transform)
                    .into_iter()
                    .map(|h| format!("{:X}", h.value()))
                    .collect();
                (handles.len(), created)
            }
            TransformPlan::Array {
                rows,
                columns,
                row_spacing,
                column_spacing,
            } => {
                let mut created = Vec::new();
                for row in 0..rows {
                    for column in 0..columns {
                        if row == 0 && column == 0 {
                            continue;
                        }
                        let t = EntityTransform::Translate(glam::DVec3::new(
                            column as f64 * column_spacing,
                            row as f64 * row_spacing,
                            0.0,
                        ));
                        created.extend(
                            scene
                                .copy_entities(&handles, &t)
                                .into_iter()
                                .map(|h| format!("{:X}", h.value())),
                        );
                    }
                }
                (handles.len(), created)
            }
        };
        self.post_ref_op(i);
        self.set_control_result(json!({
            "affected": affected,
            "created": created,
        }));
        Ok(Task::none())
    }

    /// `xdata_set` — replace one application's extended-data record on every
    /// listed handle. The APPID table entry is
    /// registered implicitly; an empty (or absent) `data` list removes the
    /// application's record.
    pub(super) fn control_xdata_set(&mut self, req: &Value) -> Result<Task<Message>, Value> {
        let handles = hex_handles(req, "handles")?;
        let app = string(req, "app")?.to_owned();
        if app.is_empty() {
            return Err(failure("app_required", "Supply an application name"));
        }
        if app.eq_ignore_ascii_case(codec::entities::PATH_ID_XDATA_APPLICATION) {
            return Err(failure("identity_read_only", "Path identity is maintained by path edits"));
        }
        let values = parse_xdata_values(req)?;
        let i = self.active_tab;
        require_existing(&self.tabs[i].scene.document, &handles)?;
        self.push_undo_snapshot(i, "XDATASET");
        {
            let document = &mut self.tabs[i].scene.document;
            for handle in &handles {
                crate::scene::view::dispatch::set_entity_xdata(
                    document,
                    *handle,
                    &app,
                    values.clone(),
                );
            }
        }
        let updated = handles.len();
        self.set_control_result(json!({ "updated": updated, "app": app }));
        Ok(Task::none())
    }

    /// `xdata_get` — read extended data back, optionally for one application.
    /// A read: dispatched through the query path, no request_id needed.
    pub(super) fn xdata_read(&self, req: &Value) -> Value {
        let handles = match hex_handles(req, "handles") {
            Ok(handles) => handles,
            Err(error) => return error,
        };
        let app = req["app"].as_str().unwrap_or("");
        let i = self.active_tab;
        if let Err(error) = require_existing(&self.tabs[i].scene.document, &handles) {
            return error;
        }
        let document = &self.tabs[i].scene.document;
        let items: Vec<Value> = handles
            .iter()
            .filter_map(|handle| {
                let entity = document.get_entity(*handle)?;
                let extended = &entity.common().extended_data;
                let records: serde_json::Map<String, Value> = extended
                    .records()
                    .iter()
                    .filter(|record| app.is_empty() || record.application_name == app)
                    .map(|record| {
                        (
                            record.application_name.clone(),
                            json!(record.values.iter().map(xdata_value_json).collect::<Vec<_>>()),
                        )
                    })
                    .collect();
                Some(json!({
                    "handle": format!("{:X}", handle.value()),
                    "xdata": records,
                }))
            })
            .collect();
        json!({ "ok": true, "items": items })
    }

    /// `block_define` — turn the listed entities into a new block definition
    /// (block-definition semantics, as the BLOCK command: the sources become
    /// the definition's content and an Insert is placed at `insert_at`,
    /// defaulting to `base`, so the drawing looks unchanged).
    pub(super) fn control_block_define(&mut self, req: &Value) -> Result<Task<Message>, Value> {
        let name = string(req, "name")?.to_owned();
        if name.is_empty() {
            return Err(failure("name_required", "Supply a block name"));
        }
        let handles = hex_handles(req, "handles")?;
        let base = point_field(req, "base")?;
        let insert_at = if req.get("insert_at").is_some() {
            point_field(req, "insert_at")?
        } else {
            base
        };
        let i = self.active_tab;
        require_existing(&self.tabs[i].scene.document, &handles)?;
        let block_name = name.trim();
        if block_name.is_empty() {
            return Err(failure("block_failed", "Block name cannot be empty."));
        }
        if block_name.starts_with('*') {
            return Err(failure(
                "block_failed",
                "Block name cannot start with '*'.",
            ));
        }
        crate::scene::validated_symbol_name(block_name, "a block name")
            .map_err(|error| failure("invalid_name", error))?;
        let replace = req["replace"].as_bool().unwrap_or(false);
        let document = &self.tabs[i].scene.document;
        let existing = document.block_records.get(block_name);
        if existing.is_some() && !replace {
            return Err(failure(
                "block_failed",
                format!("Block \"{block_name}\" already exists."),
            ));
        }
        if replace {
            if let Some(record) = existing {
                // Only the old definition's own children are replaced; the INSERTs
                // that reference the name keep it and show the new definition.
                let mut erased_handles = std::collections::HashSet::new();
                erased_handles.insert(record.block_entity_handle);
                erased_handles.insert(record.block_end_handle);
                for entity in document.entities() {
                    if entity.common().owner_handle == record.handle {
                        erased_handles.insert(entity.common().handle);
                    }
                }
                if let Some(handle) = handles
                    .iter()
                    .find(|handle| erased_handles.contains(*handle))
                {
                    return Err(failure(
                        "block_failed",
                        format!(
                            "Source handle {:X} will be erased by replacing block '{block_name}'.",
                            handle.value()
                        ),
                    ));
                }
            }
        }

        // World → block space translates `base` onto the block origin; the
        // inverse places the Insert so entities keep their world position.
        let world_to_block = codec::types::Transform::from_translation(
            codec::types::Vector3::new(-base.x, -base.y, -base.z),
        );
        let block_to_world =
            codec::types::Transform::from_translation(insert_at);
        self.push_undo_snapshot(i, "BLOCKDEFINE");
        // CF-01.3 (barcode re-import): `replace:true` drops the previous
        // definition — its children, markers and inserts — inside the same
        // undo step, so the new definition can take the name.
        // Replacing redefines the record in place (BLOCK's redefinition): the old
        // children go, and every INSERT of the name keeps it and shows the new
        // contents. The new INSERT is placed as a plain define places it.
        let insert = self.tabs[i]
            .scene
            .create_block_with_options(crate::scene::CreateBlockOptions {
                name: name.clone(),
                handles: handles.clone(),
                base_point: glam::DVec3::ZERO,
                world_to_block,
                block_to_world,
                mode: crate::ui::window::block_definition::BlockObjectMode::Convert,
                annotative: false,
                match_orientation: false,
                scale_uniformly: false,
                allow_exploding: true,
                unit: 0,
                description: String::new(),
                hyperlink_url: String::new(),
                hyperlink_desc: String::new(),
                redefine: replace,
            })
            .map_err(|e| failure("block_failed", e))?;
        self.post_ref_op(i);
        self.set_control_result(json!({
            "block": name,
            "insert": format!("{:X}", insert.value()),
        }));
        Ok(Task::none())
    }

    /// `block_delete` — remove a block definition together with its child
    /// entities, the Block/BlockEnd markers and every Insert referencing it.
    pub(super) fn control_block_delete(&mut self, req: &Value) -> Result<Task<Message>, Value> {
        let name = string(req, "name")?.to_owned();
        if name.starts_with('*') {
            return Err(failure(
                "block_protected",
                "Layout block records cannot be deleted",
            ));
        }
        let i = self.active_tab;
        if self.tabs[i].scene.document.block_records.get(&name).is_none() {
            return Err(failure(
                "block_missing",
                format!("Block '{name}' does not exist"),
            ));
        }
        self.push_undo_snapshot(i, "BLOCKDELETE");
        let erased = erase_block_definition(&mut self.tabs[i].scene, &name);
        self.post_ref_op(i);
        self.set_control_result(json!({ "block": name, "erased": erased }));
        Ok(Task::none())
    }

    /// `view_focus` — fit the listed entities into the view and highlight
    /// them (Catalog §1.3). GUI sessions only; headless servers answer
    /// `gui_required`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn control_view_focus(&mut self, req: &Value) -> Result<Task<Message>, Value> {
        if self.main_window.is_none() {
            return Err(failure(
                "gui_required",
                "view_focus needs the editor window",
            ));
        }
        let handles = hex_handles(req, "handles")?;
        let i = self.active_tab;
        require_existing(&self.tabs[i].scene.document, &handles)?;
        if req["highlight"].as_bool().unwrap_or(true) {
            let scene = &mut self.tabs[i].scene;
            scene.deselect_all();
            for handle in &handles {
                scene.select_entity(*handle, false);
            }
        }
        let zoomed = self.tabs[i].scene.zoom_to_entities(&handles);
        let selected = self.tabs[i].scene.selected_entities().len();
        self.set_control_result(json!({ "zoomed": zoomed, "selected": selected }));
        Ok(Task::none())
    }
}

/// Remove one block definition from the scene. The member entities and every
/// Insert referencing the name go through the scene erase (selection, undo and
/// caches see them). The table record and its BLOCK/ENDBLK markers go through
/// `remove_block_definition`, the one codec path that takes markers out, so a
/// definition never leaves a marker behind. Silent no-op for an unknown name
/// (callers validate first); `*`-prefixed layout records are rejected by the
/// callers. Returns the number of entities erased, markers included.
pub(crate) fn erase_block_definition(scene: &mut crate::scene::Scene, name: &str) -> usize {
    let Some(record) = scene.document.block_records.get(name) else {
        return 0;
    };
    let owner = record.handle;
    let markers = [record.block_entity_handle, record.block_end_handle];
    let victims: Vec<codec::Handle> = scene
        .document
        .entities()
        .filter(|entity| {
            entity.common().owner_handle == owner
                || matches!(
                    entity,
                    codec::EntityType::Insert(insert)
                        if insert.block_name.eq_ignore_ascii_case(name)
                )
        })
        .map(|entity| entity.common().handle)
        .collect();
    scene.erase_entities(&victims);
    scene.document.remove_block_definition(name);
    victims.len() + markers.len()
}

/// `data:[{code,value},…]` → typed XData values; an absent or empty list
/// means "remove this application's record". A present value that is not a
/// list is refused, so a malformed body never clears the record.
fn parse_xdata_values(req: &Value) -> Parsed<Option<Vec<codec::xdata::XDataValue>>> {
    use codec::xdata::XDataValue;
    let list = match req.get("data") {
        None => return Ok(None),
        Some(data) => data.as_array().ok_or_else(|| {
            failure(
                "invalid_xdata",
                "data must be a JSON array of {code,value} entries (an empty array removes the record)",
            )
        })?,
    };
    if list.is_empty() {
        return Ok(None);
    }
    let mut values = Vec::with_capacity(list.len());
    for item in list {
        let code = item["code"]
            .as_i64()
            .ok_or_else(|| failure("invalid_xdata", "data entries need an integer code"))?;
        let value = &item["value"];
        let parsed = match code {
            1000 => XDataValue::String(
                value.as_str().ok_or_else(|| {
                    failure("invalid_xdata", "code 1000 needs a string value")
                })?
                    .to_string(),
            ),
            1003 => XDataValue::LayerName(
                value.as_str().ok_or_else(|| {
                    failure("invalid_xdata", "code 1003 needs a layer name")
                })?
                    .to_string(),
            ),
            1004 => {
                let hex = value.as_str().ok_or_else(|| {
                    failure("invalid_xdata", "code 1004 needs a hex byte string")
                })?;
                // Pairs of ASCII hex digits only: byte-wise, so a multi-byte
                // character can never be sliced, and a sign or odd length is
                // refused rather than parsed.
                let digits = hex.as_bytes();
                if digits.len() % 2 != 0 {
                    return Err(failure(
                        "invalid_xdata",
                        "code 1004 needs an even number of hex digits",
                    ));
                }
                digits
                    .chunks_exact(2)
                    .map(|pair| {
                        match ((pair[0] as char).to_digit(16), (pair[1] as char).to_digit(16)) {
                            (Some(high), Some(low)) => Ok((high * 16 + low) as u8),
                            _ => Err(failure(
                                "invalid_xdata",
                                "code 1004 needs a valid hex byte string",
                            )),
                        }
                    })
                    .collect::<Result<Vec<u8>, Value>>()
                    .map(XDataValue::BinaryData)?
            }
            1005 => {
                let raw = value.as_str().ok_or_else(|| {
                    failure("invalid_xdata", "code 1005 needs a hex handle")
                })?;
                let raw = raw.trim_start_matches("0x").trim_start_matches("0X");
                let handle = u64::from_str_radix(raw, 16)
                    .map_err(|_| failure("invalid_xdata", "code 1005 needs a valid hex handle"))?;
                XDataValue::Handle(codec::Handle::new(handle))
            }
            1010..=1013 => {
                let point = value.as_array().filter(|v| !v.is_empty()).ok_or_else(|| {
                    failure("invalid_xdata", "codes 1010-1013 need [x,y,z]")
                })?;
                // A missing coordinate is 0; a present one must be a finite number.
                let coord = |k: usize| -> Parsed<f64> {
                    match point.get(k) {
                        None => Ok(0.0),
                        Some(v) => v.as_f64().filter(|n| n.is_finite()).ok_or_else(|| {
                            failure("invalid_xdata", "codes 1010-1013 need finite numbers")
                        }),
                    }
                };
                let point = codec::types::Vector3::new(coord(0)?, coord(1)?, coord(2)?);
                match code {
                    1010 => XDataValue::Point3D(point),
                    1011 => XDataValue::Position3D(point),
                    1012 => XDataValue::Displacement3D(point),
                    _ => XDataValue::Direction3D(point),
                }
            }
            1040 => XDataValue::Real(xdata_real(value)?),
            1041 => XDataValue::Distance(xdata_real(value)?),
            1042 => XDataValue::ScaleFactor(xdata_real(value)?),
            1070 => XDataValue::Integer16(
                value
                    .as_i64()
                    .and_then(|v| i16::try_from(v).ok())
                    .ok_or_else(|| failure("invalid_xdata", "code 1070 needs a 16-bit integer"))?,
            ),
            1071 => XDataValue::Integer32(
                value
                    .as_i64()
                    .and_then(|v| i32::try_from(v).ok())
                    .ok_or_else(|| failure("invalid_xdata", "code 1071 needs a 32-bit integer"))?,
            ),
            other => {
                return Err(failure(
                    "invalid_xdata",
                    format!(
                        "Unsupported xdata code {other}. Use 1000, 1003, 1004, 1005, 1010-1013, 1040, 1041, 1042, 1070 or 1071"
                    ),
                ))
            }
        };
        values.push(parsed);
    }
    Ok(Some(values))
}

/// JSON shape for one stored XData value.
fn xdata_value_json(value: &codec::xdata::XDataValue) -> Value {
    use codec::xdata::XDataValue;
    match value {
        XDataValue::String(text)
        | XDataValue::ControlString(text)
        | XDataValue::LayerName(text) => json!(text),
        XDataValue::BinaryData(bytes) => json!({
            "binary": bytes.iter().map(|b| format!("{b:02X}")).collect::<String>()
        }),
        XDataValue::Handle(handle) => json!(format!("{:X}", handle.value())),
        XDataValue::Point3D(point)
        | XDataValue::Position3D(point)
        | XDataValue::Displacement3D(point)
        | XDataValue::Direction3D(point) => json!([point.x, point.y, point.z]),
        XDataValue::Real(number)
        | XDataValue::Distance(number)
        | XDataValue::ScaleFactor(number) => json!(number),
        XDataValue::Integer16(number) => json!(number),
        XDataValue::Integer32(number) => json!(number),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::Line;
    use codec::types::{Transform, Vector3};

    struct ControlState {
        document: codec::CadDocument,
        next_handle: u64,
        dirty: bool,
        edit_revision: u64,
        undo_len: usize,
        redo_len: usize,
        pending_history: bool,
        geometry_epoch: u64,
        block_epoch: u64,
        selection_generation: u64,
        selection: Vec<codec::Handle>,
        hover: Option<codec::Handle>,
    }

    impl ControlState {
        fn capture(app: &OpenCADStudio, tab: usize) -> Self {
            let document = app.tabs[tab].scene.document.clone();
            let mut allocation_probe = document.clone();
            let next_handle = allocation_probe.allocate_handle().value();
            let scene = &app.tabs[tab].scene;
            Self {
                document,
                next_handle,
                dirty: app.tabs[tab].dirty,
                edit_revision: app.tabs[tab].edit_revision,
                undo_len: app.tabs[tab].history.undo_stack.len(),
                redo_len: app.tabs[tab].history.redo_stack.len(),
                pending_history: app.tabs[tab].history.pending.is_some(),
                geometry_epoch: scene.geometry_epoch,
                block_epoch: scene.block_epoch,
                selection_generation: scene.selection_generation,
                selection: scene.selected_handles_in_order(),
                hover: scene.hover_highlight,
            }
        }

        fn assert_unchanged(&self, app: &OpenCADStudio, tab: usize) {
            let scene = &app.tabs[tab].scene;
            assert_eq!(
                scene.document, self.document,
                "document and handle state changed"
            );
            let mut allocation_probe = scene.document.clone();
            assert_eq!(
                allocation_probe.allocate_handle().value(),
                self.next_handle,
                "next entity handle changed"
            );
            assert_eq!(app.tabs[tab].dirty, self.dirty, "dirty state changed");
            assert_eq!(
                app.tabs[tab].edit_revision, self.edit_revision,
                "edit revision changed"
            );
            assert_eq!(
                app.tabs[tab].history.undo_stack.len(), self.undo_len,
                "undo stack changed"
            );
            assert_eq!(
                app.tabs[tab].history.redo_stack.len(), self.redo_len,
                "redo stack changed"
            );
            assert_eq!(
                app.tabs[tab].history.pending.is_some(),
                self.pending_history,
                "pending history changed"
            );
            assert_eq!(
                scene.geometry_epoch, self.geometry_epoch,
                "geometry epoch changed"
            );
            assert_eq!(scene.block_epoch, self.block_epoch, "block epoch changed");
            assert_eq!(
                scene.selection_generation, self.selection_generation,
                "selection generation changed"
            );
            assert_eq!(
                scene.selected_handles_in_order(), self.selection,
                "selection changed"
            );
            assert_eq!(scene.hover_highlight, self.hover, "hover changed");
        }
    }

    fn close_test_history_recording(app: &mut OpenCADStudio, tab: usize) {
        if app.tabs[tab].history.pending.take().is_some() {
            app.tabs[tab].scene.document.end_entity_change_recording();
        }
    }

    fn add_line(app: &mut OpenCADStudio, tab: usize) -> codec::Handle {
        app.tabs[tab].scene.add_entity(codec::EntityType::Line(
            Line::from_points(
                Vector3::new(0.0, 0.0, 0.0),
                Vector3::new(10.0, 0.0, 0.0),
            ),
        ))
    }

    /// An entity colour outside 0 through 256 is refused and creates nothing;
    /// 256 (ByLayer) is accepted.
    #[test]
    fn entity_colour_outside_zero_to_256_creates_nothing() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let document_id = app.automation_op(r#"{"protocol":1,"op":"state"}"#)["document_id"].clone();
        let lines = |app: &mut OpenCADStudio| {
            app.automation_op(r#"{"op":"query","type":"Line","detail":"summary"}"#)["entities"]
                .as_array()
                .map_or(0, Vec::len)
        };
        for (n, bad) in [300, -3].into_iter().enumerate() {
            let reply = app.automation_op(
                &json!({
                    "protocol": 1,
                    "op": "entities_create",
                    "request_id": format!("colour-{n}"),
                    "document_id": document_id,
                    "entities": [{"type": "Line", "start": [0, 0], "end": [5, 0], "color": bad}]
                })
                .to_string(),
            );
            assert_eq!(reply["ok"], false, "{reply}");
            assert_eq!(reply["code"], "invalid_color", "{reply}");
        }
        assert_eq!(lines(&mut app), 0, "a refused colour creates no line");

        let accepted = app.automation_op(
            &json!({
                "protocol": 1,
                "op": "entities_create",
                "request_id": "colour-256",
                "document_id": document_id,
                "entities": [{"type": "Line", "start": [0, 0], "end": [5, 0], "color": 256}]
            })
            .to_string(),
        );
        assert_eq!(accepted["ok"], true, "{accepted}");
        assert_eq!(lines(&mut app), 1);
    }

    /// An array's rows and columns are refused outside 1 through 100 rather than
    /// clamped, and an array whose copies pass the cap is refused before any
    /// copy is made.
    #[test]
    fn array_rows_and_copy_count_are_refused_not_clamped() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let doc = app.tabs[app.active_tab].id;
        let lines: Vec<Value> = (0..10)
            .map(|n| json!({"type": "Line", "start": [n, 0], "end": [n, 1]}))
            .collect();
        let created = app.automation_op(
            &json!({
                "protocol": 1,
                "op": "entities_create",
                "request_id": "arr-make",
                "document_id": doc,
                "entities": lines
            })
            .to_string(),
        );
        assert_eq!(created["ok"], true, "{created}");
        let handles = created["result"]["handles"].clone();
        let count = |app: &mut OpenCADStudio| {
            app.automation_op(r#"{"op":"query","type":"Line","detail":"summary"}"#)["entities"]
                .as_array()
                .map_or(0, Vec::len)
        };
        let before = count(&mut app);

        let rows_500 = app.automation_op(
            &json!({
                "protocol": 1,
                "op": "entities_transform",
                "request_id": "arr-500",
                "document_id": doc,
                "handles": handles,
                "action": "array",
                "rows": 500,
                "row_spacing": 1
            })
            .to_string(),
        );
        assert_eq!(rows_500["code"], "invalid_array", "{rows_500}");

        let over_cap = app.automation_op(
            &json!({
                "protocol": 1,
                "op": "entities_transform",
                "request_id": "arr-cap",
                "document_id": doc,
                "handles": handles,
                "action": "array",
                "rows": 100,
                "columns": 100,
                "row_spacing": 1,
                "column_spacing": 1
            })
            .to_string(),
        );
        assert_eq!(over_cap["code"], "invalid_request", "{over_cap}");
        assert_eq!(count(&mut app), before, "a refused array copies nothing");
    }

    /// A present coordinate, corner or angle that is not a finite number is
    /// refused with its own code, not read as zero, and creates nothing.
    #[test]
    fn present_non_numeric_geometry_is_refused_not_read_as_zero() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let doc = app.tabs[app.active_tab].id;
        let create = |app: &mut OpenCADStudio, id: &str, entity: Value| -> Value {
            app.automation_op(
                &json!({
                    "protocol": 1,
                    "op": "entities_create",
                    "request_id": id,
                    "document_id": doc,
                    "entities": [entity]
                })
                .to_string(),
            )
        };
        let z = create(&mut app, "bad-z", json!({"type": "Line", "start": [0, 0, "z"], "end": [5, 0]}));
        assert_eq!(z["code"], "invalid_point", "{z}");
        let corner = create(
            &mut app,
            "bad-corner",
            json!({"type": "Solid", "corners": [[0, 0], [5, 0], ["x", 5]]}),
        );
        assert_eq!(corner["code"], "invalid_corners", "{corner}");
        let angle = create(
            &mut app,
            "bad-angle",
            json!({"type": "Text", "value": "A", "position": [0, 0], "height": 2.5, "rotation_deg": "90"}),
        );
        assert_eq!(angle["code"], "invalid_angle", "{angle}");
        let lines = app.automation_op(r#"{"op":"query","type":"Line","detail":"summary"}"#)["entities"]
            .as_array()
            .map_or(0, Vec::len);
        assert_eq!(lines, 0, "refused geometry creates no line");
    }

    #[test]
    fn replacing_a_block_from_its_own_member_is_atomic_on_failure() {
        let mut app = OpenCADStudio::new_for_test();
        let tab = app.active_tab;
        app.tabs[tab].is_start = false;
        let source = add_line(&mut app, tab);
        let identity = Transform::from_translation(Vector3::ZERO);
        let insert = app.tabs[tab]
            .scene
            .create_block_from_entities(&[source], "REPLACE_ME", &identity, &identity)
            .expect("initial block creation");
        let owner = app.tabs[tab]
            .scene
            .document
            .block_records
            .get("REPLACE_ME")
            .expect("block record")
            .handle;
        let member = app.tabs[tab]
            .scene
            .document
            .entities()
            .find(|entity| {
                entity.common().owner_handle == owner
                    && !matches!(
                        entity,
                        codec::EntityType::Block(_) | codec::EntityType::BlockEnd(_)
                    )
            })
            .expect("block member")
            .common()
            .handle;
        app.tabs[tab].scene.select_entity(insert, false);
        app.tabs[tab].scene.set_hover_highlight(Some(insert));
        app.tabs[tab].dirty = false;
        let before = ControlState::capture(&app, tab);

        let result = app.control_block_define(
            &json!({
                "name": "REPLACE_ME",
                "handles": [format!("{:X}", member.value())],
                "base": [0.0, 0.0, 0.0],
                "replace": true
            }),
        );
        let error = result
            .err()
            .expect("replacement should reject erased source handles");
        let pending_after = app.tabs[tab].history.pending.is_some();
        close_test_history_recording(&mut app, tab);

        assert_eq!(error["code"], "block_failed");
        before.assert_unchanged(&app, tab);
        assert_eq!(pending_after, before.pending_history, "pending history changed");
    }

    #[test]
    fn invalid_transform_does_not_open_history_or_change_control_state() {
        let mut app = OpenCADStudio::new_for_test();
        let tab = app.active_tab;
        app.tabs[tab].is_start = false;
        let handle = add_line(&mut app, tab);
        app.tabs[tab].dirty = false;
        let before = ControlState::capture(&app, tab);

        let result = app.control_entities_transform(
            &json!({
                "handles": [format!("{:X}", handle.value())],
                "action": "scale",
                "center": [0.0, 0.0, 0.0],
                "factor": 0.0
            }),
        );
        let error = result.err().expect("zero scale should be rejected");
        let pending_after = app.tabs[tab].history.pending.is_some();
        close_test_history_recording(&mut app, tab);

        assert_eq!(error["code"], "invalid_factor");
        assert_eq!(pending_after, before.pending_history, "pending history changed");
        before.assert_unchanged(&app, tab);
    }

    /// A `data` value that is present but not a list is refused. It must not
    /// read as "remove the record": only an empty list (or an absent key)
    /// removes an application's XData.
    #[test]
    fn xdata_set_refuses_non_list_data_and_keeps_the_record() {
        let mut app = OpenCADStudio::new_for_test();
        let tab = app.active_tab;
        app.tabs[tab].is_start = false;
        let handle = add_line(&mut app, tab);
        let hex = format!("{:X}", handle.value());
        let stored = app.control_xdata_set(&json!({
            "handles": [hex],
            "app": "SPEC",
            "data": [{"code": 1000, "value": "PAGE-01"}]
        }));
        assert!(stored.is_ok(), "the list form writes the record");
        close_test_history_recording(&mut app, tab);
        app.tabs[tab].dirty = false;
        let before = ControlState::capture(&app, tab);

        let result = app.control_xdata_set(&json!({
            "handles": [hex],
            "app": "SPEC",
            "data": "oops"
        }));
        let error = result.err().expect("a non-list data value must be refused");
        let pending_after = app.tabs[tab].history.pending.is_some();
        close_test_history_recording(&mut app, tab);

        assert_eq!(error["code"], "invalid_xdata");
        assert_eq!(pending_after, before.pending_history, "pending history changed");
        before.assert_unchanged(&app, tab);
        let records = app.tabs[tab]
            .scene
            .document
            .get_entity(handle)
            .expect("line")
            .common()
            .extended_data
            .records()
            .len();
        assert_eq!(records, 1, "the SPEC record survives the refusal");

        // The documented clear still removes it.
        let cleared = app.control_xdata_set(&json!({
            "handles": [hex],
            "app": "SPEC",
            "data": []
        }));
        assert!(cleared.is_ok(), "an empty list removes the record");
        close_test_history_recording(&mut app, tab);
        let records = app.tabs[tab]
            .scene
            .document
            .get_entity(handle)
            .expect("line")
            .common()
            .extended_data
            .records()
            .len();
        assert_eq!(records, 0);
    }

    /// A block definition's member and its BLOCK marker are not erased or
    /// moved on their own: delete and transform refuse both, and nothing
    /// changes. A free entity still erases (normal case).
    #[test]
    fn block_definition_parts_are_refused_by_delete_and_transform() {
        let mut app = OpenCADStudio::new_for_test();
        let tab = app.active_tab;
        app.tabs[tab].is_start = false;
        let source = add_line(&mut app, tab);
        let identity = Transform::from_translation(Vector3::ZERO);
        app.tabs[tab]
            .scene
            .create_block_from_entities(&[source], "PARTS", &identity, &identity)
            .expect("block creation");
        let record = app.tabs[tab]
            .scene
            .document
            .block_records
            .get("PARTS")
            .expect("block record");
        let owner = record.handle;
        let marker = record.block_entity_handle;
        let member = app.tabs[tab]
            .scene
            .document
            .entities()
            .find(|entity| entity.common().owner_handle == owner)
            .expect("block member")
            .common()
            .handle;
        app.tabs[tab].dirty = false;

        for (handle, code) in [(member, "block_member"), (marker, "block_marker")] {
            let hex = format!("{:X}", handle.value());
            let before = ControlState::capture(&app, tab);
            let erased = app.control_entities_delete(&json!({ "handles": [hex] }));
            let error = erased.err().expect("erasing a definition part must be refused");
            close_test_history_recording(&mut app, tab);
            assert_eq!(error["code"], code, "delete");
            before.assert_unchanged(&app, tab);

            let before = ControlState::capture(&app, tab);
            let moved = app.control_entities_transform(&json!({
                "handles": [format!("{:X}", handle.value())],
                "action": "move",
                "vector": [1.0, 0.0, 0.0]
            }));
            let error = moved.err().expect("moving a definition part must be refused");
            close_test_history_recording(&mut app, tab);
            assert_eq!(error["code"], code, "transform");
            before.assert_unchanged(&app, tab);
        }

        let free = add_line(&mut app, tab);
        let erased = app.control_entities_delete(&json!({
            "handles": [format!("{:X}", free.value())]
        }));
        assert!(erased.is_ok(), "a free entity still erases");
        close_test_history_recording(&mut app, tab);
        assert!(app.tabs[tab].scene.document.get_entity(free).is_none());
    }

    /// PF1-006: a delete of 1,000 handles is one erase, which reads the object link
    /// index and makes no pass over the object table, and removes every handle.
    #[test]
    fn a_delete_of_a_thousand_handles_makes_no_object_table_pass() {
        use crate::scene::OBJECT_TABLE_WALKS;

        let mut app = OpenCADStudio::new_for_test();
        let tab = app.active_tab;
        let handles: Vec<codec::Handle> = (0..1_000).map(|_| add_line(&mut app, tab)).collect();
        let hex: Vec<String> = handles
            .iter()
            .map(|handle| format!("{:X}", handle.value()))
            .collect();

        // The setup's whole-table walks leave one pending build; one read settles it
        // before the delete is measured.
        let _ = app.tabs[tab].scene.document.objects.links();
        OBJECT_TABLE_WALKS.with(|walks| walks.set(0));
        let builds = app.tabs[tab].scene.document.objects.full_builds();
        let erased = app.control_entities_delete(&json!({ "handles": hex }));
        let walks = OBJECT_TABLE_WALKS.with(|walks| walks.get());
        let rebuilt = app.tabs[tab].scene.document.objects.full_builds();
        close_test_history_recording(&mut app, tab);

        assert!(erased.is_ok(), "the delete of 1,000 free lines succeeds");
        assert_eq!(walks, 0, "one delete makes no pass over the object table");
        assert_eq!(rebuilt, builds, "one delete rebuilds no object link");
        assert!(handles
            .iter()
            .all(|handle| app.tabs[tab].scene.document.get_entity(*handle).is_none()));
    }

    /// C5-011: the BLOCK marker of model space is a structural entity too. Delete
    /// refuses it with a named code, and the drawing keeps the marker and its record.
    #[test]
    fn the_model_space_block_marker_is_refused_by_delete() {
        let mut app = OpenCADStudio::new_for_test();
        let tab = app.active_tab;
        app.tabs[tab].is_start = false;
        let (owner, marker) = {
            let record = app.tabs[tab]
                .scene
                .document
                .block_records
                .get("*Model_Space")
                .expect("model space record");
            (record.handle, record.block_entity_handle)
        };
        assert!(!marker.is_null(), "model space has a BLOCK marker");
        // A drawing read from a file stores its model-space BLOCK marker as an
        // entity at the record's reserved handle (io/mod.rs); a new drawing only
        // reserves the handle. The test stores the marker the way the reader does.
        let mut block = codec::entities::Block::new("*Model_Space", codec::types::Vector3::ZERO);
        block.common.handle = marker;
        block.common.owner_handle = owner;
        let stored = app.tabs[tab]
            .scene
            .document
            .add_entity(codec::EntityType::Block(block));
        assert!(matches!(stored, Ok(handle) if handle == marker), "the marker is stored at its handle");
        assert!(app.tabs[tab].scene.document.get_entity(marker).is_some());
        let before = ControlState::capture(&app, tab);

        let erased = app.control_entities_delete(&json!({
            "handles": [format!("{:X}", marker.value())]
        }));
        let error = erased.err().expect("the model space marker must be refused");
        close_test_history_recording(&mut app, tab);
        assert_eq!(error["code"], "block_marker");
        before.assert_unchanged(&app, tab);
        assert!(app.tabs[tab].scene.document.get_entity(marker).is_some());
    }

    /// A symbol name AutoCAD rejects (a layer with `|`, a block with `<`) and
    /// an INSERT of a block the drawing does not define refuse the request
    /// with nothing added. A valid layer name is accepted (normal case).
    #[test]
    fn symbol_names_and_insert_references_are_checked_before_anything_is_added() {
        let mut app = OpenCADStudio::new_for_test();
        let tab = app.active_tab;
        app.tabs[tab].is_start = false;
        let handle = add_line(&mut app, tab);
        app.tabs[tab].dirty = false;

        let before = ControlState::capture(&app, tab);
        let layered = app.control_entities_create(&json!({
            "entities": [{"type": "Line", "start": [0, 0], "end": [1, 0], "layer": "A|B"}]
        }));
        let error = layered.err().expect("a layer name with | is refused");
        close_test_history_recording(&mut app, tab);
        assert_eq!(error["code"], "invalid_name", "{error}");
        before.assert_unchanged(&app, tab);

        let before = ControlState::capture(&app, tab);
        let ghost = app.control_entities_create(&json!({
            "entities": [{"type": "Insert", "block": "NOPE", "position": [0, 0]}]
        }));
        let error = ghost.err().expect("an INSERT of an undefined block is refused");
        close_test_history_recording(&mut app, tab);
        assert_eq!(error["code"], "block_missing", "{error}");
        before.assert_unchanged(&app, tab);

        let before = ControlState::capture(&app, tab);
        let defined = app.control_block_define(&json!({
            "name": "A<B",
            "base": [0, 0, 0],
            "handles": [format!("{:X}", handle.value())]
        }));
        let error = defined.err().expect("a block name with < is refused");
        close_test_history_recording(&mut app, tab);
        assert_eq!(error["code"], "invalid_name", "{error}");
        before.assert_unchanged(&app, tab);

        let created = app.control_entities_create(&json!({
            "entities": [{"type": "Line", "start": [0, 0], "end": [1, 0], "layer": "Walls"}]
        }));
        assert!(created.is_ok(), "a valid layer name is accepted");
        close_test_history_recording(&mut app, tab);
        assert!(app.tabs[tab].scene.document.layers.contains("Walls"));
    }

    /// Code 1004 is hex byte pairs. Input that is not that (a non-ASCII
    /// character, a sign, an odd length) is refused and never panics; valid
    /// hex still stores the bytes.
    #[test]
    fn xdata_hex_bytes_refuse_bad_input_without_panicking() {
        let mut app = OpenCADStudio::new_for_test();
        let tab = app.active_tab;
        app.tabs[tab].is_start = false;
        let handle = add_line(&mut app, tab);
        let hex = format!("{:X}", handle.value());
        for bad in ["a\u{e9}", "a\u{e9}b", "abc", "+f", "zz"] {
            let before = ControlState::capture(&app, tab);
            let result = app.control_xdata_set(&json!({
                "handles": [hex],
                "app": "SPEC",
                "data": [{"code": 1004, "value": bad}]
            }));
            let error = result.err().unwrap_or_else(|| panic!("{bad:?} must be refused"));
            let pending_after = app.tabs[tab].history.pending.is_some();
            close_test_history_recording(&mut app, tab);
            assert_eq!(error["code"], "invalid_xdata", "{bad:?}");
            assert_eq!(pending_after, before.pending_history, "pending history changed");
            before.assert_unchanged(&app, tab);
        }

        let _ = app.control_xdata_set(&json!({
            "handles": [hex],
            "app": "SPEC",
            "data": [{"code": 1004, "value": "0aFF"}]
        }))
        .ok()
        .expect("valid hex bytes are written");
        close_test_history_recording(&mut app, tab);
        let stored = app.tabs[tab]
            .scene
            .document
            .get_entity(handle)
            .expect("line")
            .common()
            .extended_data
            .records()[0]
            .values[0]
            .clone();
        assert!(
            matches!(&stored, codec::xdata::XDataValue::BinaryData(bytes) if bytes == &vec![0x0A, 0xFF]),
            "{stored:?}"
        );
    }

    /// A transform that leaves out what its action needs (a rotate without a
    /// center, a rotate without an angle, a move without a vector, a scale
    /// without a center) is refused and changes nothing. The complete rotate
    /// still applies about the given center.
    #[test]
    fn transform_refuses_missing_center_angle_or_vector() {
        let mut app = OpenCADStudio::new_for_test();
        let tab = app.active_tab;
        app.tabs[tab].is_start = false;
        let handle = add_line(&mut app, tab);
        app.tabs[tab].dirty = false;
        let hex = format!("{:X}", handle.value());
        let cases = [
            (json!({"handles": [hex], "action": "rotate", "angle_deg": 90}), "invalid_point"),
            (json!({"handles": [hex], "action": "rotate", "center": [0, 0]}), "invalid_angle"),
            (json!({"handles": [hex], "action": "move"}), "invalid_point"),
            (json!({"handles": [hex], "action": "copy"}), "invalid_point"),
            (json!({"handles": [hex], "action": "scale", "factor": 2}), "invalid_point"),
        ];
        for (request, code) in cases {
            let before = ControlState::capture(&app, tab);
            let result = app.control_entities_transform(&request);
            let error = result
                .err()
                .unwrap_or_else(|| panic!("{request} must be refused"));
            close_test_history_recording(&mut app, tab);
            assert_eq!(error["code"], code, "{request}");
            before.assert_unchanged(&app, tab);
        }

        let turned = app.control_entities_transform(&json!({
            "handles": [hex],
            "action": "rotate",
            "center": [0, 0],
            "angle_deg": 90
        }));
        assert!(turned.is_ok(), "the complete rotate is applied");
        close_test_history_recording(&mut app, tab);
        let codec::EntityType::Line(line) = app.tabs[tab]
            .scene
            .document
            .get_entity(handle)
            .expect("line")
            .clone()
        else {
            panic!("the handle still names a line");
        };
        assert!(line.end.x.abs() < 1e-9 && (line.end.y - 10.0).abs() < 1e-9, "{:?}", line.end);
    }
}
