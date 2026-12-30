//! The compact entity images captured before an AutoCAD edit.

use std::sync::Arc;

use codec::entities::{
    Insert, LwPolyline, LwVertex, MLine, MLineFlags, MLineJustification, MLineVertex, UnknownEntity,
};
use codec::types::{Vector2, Vector3};
use codec::xdata::{ExtendedData, ExtendedDataRecord, XDataValue};
use codec::{EntityType, Handle};
use serde_json::Value;

fn handle(value: &Value) -> Option<Handle> {
    u64::from_str_radix(value.as_str()?, 16)
        .ok()
        .map(Handle::new)
}

fn real(value: &Value) -> Option<f64> {
    value.as_f64().filter(|value| value.is_finite())
}

fn numbers<const N: usize>(value: &Value) -> Option<[f64; N]> {
    let values = value.as_array()?;
    if values.len() != N {
        return None;
    }
    values
        .iter()
        .map(real)
        .collect::<Option<Vec<_>>>()?
        .try_into()
        .ok()
}

fn point(value: &Value) -> Option<Vector3> {
    let [x, y, z] = numbers(value)?;
    Some(Vector3::new(x, y, z))
}

fn xdata(value: &Value) -> Option<XDataValue> {
    let pair = value.as_array()?;
    if pair.len() != 2 {
        return None;
    }
    let value = &pair[1];
    Some(match pair[0].as_i64()? {
        1000 => XDataValue::String(value.as_str()?.to_owned()),
        1002 => XDataValue::ControlString(value.as_str()?.to_owned()),
        1003 => XDataValue::LayerName(value.as_str()?.to_owned()),
        1004 => {
            let digits = value.as_str()?.as_bytes();
            if digits.len() % 2 != 0 {
                return None;
            }
            let bytes = digits
                .chunks_exact(2)
                .map(|pair| {
                    let high = (pair[0] as char).to_digit(16)?;
                    let low = (pair[1] as char).to_digit(16)?;
                    Some((high * 16 + low) as u8)
                })
                .collect::<Option<_>>()?;
            XDataValue::BinaryData(bytes)
        }
        1005 => XDataValue::Handle(handle(value)?),
        1010 => XDataValue::Point3D(point(value)?),
        1011 => XDataValue::Position3D(point(value)?),
        1012 => XDataValue::Displacement3D(point(value)?),
        1013 => XDataValue::Direction3D(point(value)?),
        1040 => XDataValue::Real(real(value)?),
        1041 => XDataValue::Distance(real(value)?),
        1042 => XDataValue::ScaleFactor(real(value)?),
        1070 => XDataValue::Integer16(i16::try_from(value.as_i64()?).ok()?),
        1071 => XDataValue::Integer32(i32::try_from(value.as_i64()?).ok()?),
        _ => return None,
    })
}

fn entity(value: &Value) -> Option<EntityType> {
    let geometry = value.get("geometry")?;
    let mut entity = match value["type"].as_str()? {
        "LWPOLYLINE" => {
            let mut polyline = LwPolyline::new();
            polyline.is_closed = geometry["closed"].as_bool()?;
            polyline.elevation = real(&geometry["elevation"])?;
            polyline.normal = point(&geometry["normal"])?;
            polyline.vertices = geometry["vertices"]
                .as_array()?
                .iter()
                .map(|value| {
                    let [x, y, bulge, start_width, end_width] = numbers(value)?;
                    let mut vertex = LwVertex::new(Vector2::new(x, y));
                    vertex.bulge = bulge;
                    vertex.start_width = start_width;
                    vertex.end_width = end_width;
                    Some(vertex)
                })
                .collect::<Option<_>>()?;
            EntityType::LwPolyline(polyline)
        }
        "MLINE" => {
            let mut mline = MLine::new();
            mline.style_name = geometry["style"].as_str()?.to_owned();
            mline.justification = match geometry["justification"].as_i64()? {
                0 => MLineJustification::Top,
                1 => MLineJustification::Zero,
                2 => MLineJustification::Bottom,
                _ => return None,
            };
            mline.scale_factor = real(&geometry["scale"])?;
            mline
                .flags
                .set(MLineFlags::CLOSED, geometry["closed"].as_bool()?);
            mline.normal = point(&geometry["normal"])?;
            mline.vertices = geometry["vertices"]
                .as_array()?
                .iter()
                .map(|value| Some(MLineVertex::new(point(value)?)))
                .collect::<Option<_>>()?;
            mline.start_point = mline
                .vertices
                .first()
                .map(|vertex| vertex.position)
                .unwrap_or(Vector3::ZERO);
            EntityType::MLine(mline)
        }
        "INSERT" => {
            let mut insert =
                Insert::new(geometry["block"].as_str()?, point(&geometry["position"])?);
            insert.rotation = real(&geometry["rotation"])?;
            let [x, y, z] = numbers(&geometry["scale"])?;
            insert.set_x_scale(x);
            insert.set_y_scale(y);
            insert.set_z_scale(z);
            if [insert.x_scale(), insert.y_scale(), insert.z_scale()] != [x, y, z] {
                return None;
            }
            insert.normal = point(&geometry["normal"])?;
            EntityType::Insert(insert)
        }
        name => {
            if !geometry.is_null() {
                return None;
            }
            EntityType::Unknown(UnknownEntity::new(name))
        }
    };
    let common = entity.common_mut();
    common.handle = handle(&value["handle"])?;
    common.owner_handle = handle(&value["owner"])?;
    common.layer = value["layer"].as_str()?.to_owned();
    common.extended_data = struct_xdata(&value["xdata"])?;
    Some(entity)
}

/// The `TYREX_STRUCT` XDATA values an image carries, as the entity's extended data:
/// empty when the array is. `None` when it is not an array of known values.
pub(crate) fn struct_xdata(values: &Value) -> Option<ExtendedData> {
    let mut extended = ExtendedData::new();
    let mut record = ExtendedDataRecord::new(ecad::structural::APP_NAME);
    record.values = values
        .as_array()?
        .iter()
        .map(xdata)
        .collect::<Option<_>>()?;
    if !record.values.is_empty() {
        extended.add_record(record);
    }
    Some(extended)
}

pub(crate) fn parse(value: &Value) -> Result<(Handle, Arc<EntityType>), String> {
    let entity = entity(value).ok_or_else(|| {
        format!(
            "bad before-image for {}",
            value["handle"].as_str().unwrap_or("null")
        )
    })?;
    Ok((entity.common().handle, Arc::new(entity)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    fn xyz(point: Vector3) -> Value {
        json!([point.x, point.y, point.z])
    }

    pub(crate) fn image(entity: &EntityType) -> Value {
        let geometry = match entity {
            EntityType::LwPolyline(polyline) => json!({
                "closed":polyline.is_closed,"elevation":polyline.elevation,"normal":xyz(polyline.normal),
                "vertices":polyline.vertices.iter().map(|vertex| [vertex.location.x, vertex.location.y,
                    vertex.bulge, vertex.start_width, vertex.end_width]).collect::<Vec<_>>()
            }),
            EntityType::MLine(mline) => json!({
                "style":mline.style_name,"justification":mline.justification as i16,
                "scale":mline.scale_factor,"closed":mline.is_closed(),"normal":xyz(mline.normal),
                "vertices":mline.vertices.iter().map(|vertex| xyz(vertex.position)).collect::<Vec<_>>()
            }),
            EntityType::Insert(insert) => json!({
                "block":insert.block_name,"position":xyz(insert.insert_point),"rotation":insert.rotation,
                "scale":[insert.x_scale(),insert.y_scale(),insert.z_scale()],"normal":xyz(insert.normal)
            }),
            _ => Value::Null,
        };
        let common = entity.common();
        let values: Vec<_> = common
            .extended_data
            .get_record(ecad::structural::APP_NAME)
            .into_iter()
            .flat_map(|record| &record.values)
            .map(|value| match value {
                XDataValue::String(value) => json!([1000, value]),
                XDataValue::ControlString(value) => json!([1002, value]),
                XDataValue::LayerName(value) => json!([1003, value]),
                XDataValue::BinaryData(value) => json!([
                    1004,
                    value
                        .iter()
                        .map(|byte| format!("{byte:02X}"))
                        .collect::<String>()
                ]),
                XDataValue::Handle(value) => json!([1005, format!("{:X}", value.value())]),
                XDataValue::Point3D(value) => json!([1010, xyz(*value)]),
                XDataValue::Position3D(value) => json!([1011, xyz(*value)]),
                XDataValue::Displacement3D(value) => json!([1012, xyz(*value)]),
                XDataValue::Direction3D(value) => json!([1013, xyz(*value)]),
                XDataValue::Real(value) => json!([1040, value]),
                XDataValue::Distance(value) => json!([1041, value]),
                XDataValue::ScaleFactor(value) => json!([1042, value]),
                XDataValue::Integer16(value) => json!([1070, value]),
                XDataValue::Integer32(value) => json!([1071, value]),
            })
            .collect();
        let name = match entity {
            EntityType::Unknown(entity) => entity.dxf_name.as_str(),
            _ => entity.as_entity().entity_type(),
        };
        json!({"handle":format!("{:X}",common.handle.value()),"type":name,
            "owner":format!("{:X}",common.owner_handle.value()),"layer":common.layer,
            "xdata":values,"geometry":geometry})
    }

    fn round_trip(name: &str, geometry: Value) -> Arc<EntityType> {
        let value = json!({"handle":"1A2","type":name,"owner":"1F","layer":"S-COL",
            "xdata":[[1000,"text"],[1040,1.5],[1070,3],[1005,"2B"],
                [1002,"{"],[1003,"S-COL"],[1004,"00FF"],[1010,[1.0,2.0,3.0]],
                [1011,[1.0,2.0,3.0]],[1012,[1.0,2.0,3.0]],[1013,[0.0,0.0,1.0]],
                [1041,1.5],[1042,2.0],[1071,3],[1002,"}"]],"geometry":geometry});
        let (handle, entity) = parse(&value).expect("before-image");
        assert_eq!(handle, Handle::new(0x1A2));
        assert_eq!(image(&entity), value);
        entity
    }

    #[test]
    fn changed_before_lwpolyline_round_trips() {
        round_trip(
            "LWPOLYLINE",
            json!({"closed":true,"elevation":1.5,"normal":[0.0,0.0,1.0],
            "vertices":[[0.0,0.0,0.0,0.0,0.0],[2.0,0.0,1.5,1.0,2.0],[2.0,3.0,0.0,0.0,0.0]]}),
        );
    }

    #[test]
    fn changed_before_mline_round_trips() {
        for justification in [0, 1, 2] {
            round_trip(
                "MLINE",
                json!({"style":"TYREX BEAM","justification":justification,
                "scale":2.0,"closed":true,"normal":[0.0,0.0,1.0],
                "vertices":[[0.0,0.0,0.0],[2.0,0.0,0.0],[2.0,3.0,0.0]]}),
            );
        }
    }

    #[test]
    fn changed_before_insert_round_trips() {
        round_trip(
            "INSERT",
            json!({"block":"column","position":[1.0,2.0,3.0],
            "rotation":std::f64::consts::FRAC_PI_2,"scale":[2.0,1.0,1.0],"normal":[0.0,0.0,1.0]}),
        );
    }

    #[test]
    fn changed_before_piece_placeholder_round_trips() {
        let entity = round_trip("HATCH", Value::Null);
        assert!(matches!(&*entity, EntityType::Unknown(_)));
        let mut entity = (*entity).clone();
        let record = ecad::structural::StructRecord::Piece {
            part: ecad::structural::PieceKind::ColumnHatch,
            parent: Handle::new(0x2B),
        };
        record
            .write_xdata(&mut entity.common_mut().extended_data)
            .unwrap();
        let (_, decoded) = parse(&image(&entity)).unwrap();
        assert_eq!(
            ecad::structural::StructRecord::from_xdata(&decoded.common().extended_data).unwrap(),
            Some(record)
        );
    }

    #[test]
    fn changed_before_slab_with_a_level_and_a_picked_mark_place_round_trips() {
        use ecad::structural::{FrameEdge, MarkSpot, SlabLevel, SlabType, StructKind, StructRecord};
        let edge = FrameEdge {
            corners: 3,
            index: 1,
            reversed: true,
            clockwise: false,
        };
        for spot in [MarkSpot::Centre, MarkSpot::At { u: 0.25, v: -0.125, edge }] {
            let record = StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::Solid,
                thickness_cm: 20.0,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: None,
                level: Some(SlabLevel { cm: -30.0, spot }),
            });
            let mut outline = codec::entities::LwPolyline::new();
            outline.vertices = [[0.0, 0.0], [6.0, 0.0], [6.0, 4.0]]
                .into_iter()
                .map(|point| codec::entities::LwVertex::from_coords(point[0], point[1]))
                .collect();
            outline.is_closed = true;
            let mut entity = EntityType::LwPolyline(outline);
            record
                .write_xdata(&mut entity.common_mut().extended_data)
                .unwrap();
            let sent = image(&entity);
            // The slab's values: type, thickness, band, rib values and the level (with the place when picked).
            let values = sent["xdata"].as_array().unwrap();
            assert!(values.contains(&json!([1040, -30.0])), "{values:?}");
            let (_, decoded) = parse(&sent).unwrap();
            assert_eq!(
                StructRecord::from_xdata(&decoded.common().extended_data).unwrap(),
                Some(record)
            );
            assert_eq!(image(&decoded), sent);
        }
    }

    #[test]
    fn changed_before_bad_image_names_its_handle() {
        let mut value = json!({"handle":"1A2","type":"INSERT","owner":"1F","layer":"S-COL",
            "xdata":[],"geometry":{"block":"column","position":[0,0,0],"rotation":0,
                "scale":[1,1,1],"normal":[0,0,1]}});
        let (_, entity) = parse(&value).expect("an empty XData image has no record");
        assert!(entity
            .common()
            .extended_data
            .get_record(ecad::structural::APP_NAME)
            .is_none());
        for field in ["position", "rotation", "scale", "normal"] {
            let old = value["geometry"][field].take();
            assert!(parse(&value).unwrap_err().contains("1A2"));
            value["geometry"][field] = old;
        }
        value["xdata"] = json!([[1070, i64::from(i16::MAX) + 1]]);
        assert!(parse(&value).unwrap_err().contains("1A2"));
        value["xdata"] = json!([]);
        value["geometry"]["scale"] = json!([0, 1, 1]);
        assert!(parse(&value).unwrap_err().contains("1A2"));
    }
}
