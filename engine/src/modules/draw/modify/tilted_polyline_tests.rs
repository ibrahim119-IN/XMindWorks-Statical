//! Edit commands on a bulged polyline whose plane is tilted (a normal with a Z
//! component below one, as drawn on a tilted UCS). The plan-view commands have
//! no single plan curve for such a polyline, so they refuse it with a message.
//! BREAK works in the polyline's own plane and keeps the tilted plane.

use codec::entities::{LwPolyline, LwVertex};
use codec::types::{Vector2, Vector3};
use codec::{EntityType, Handle};
use glam::DVec3;

use crate::command::{CadCommand, CmdResult};
use crate::entities::curve::ocs_plane;
use crate::modules::draw::modify::break_cmd::break_entity;
use crate::modules::draw::modify::offset::OffsetCommand;
use crate::modules::draw::modify::trim::{ExtendCommand, TrimCommand};

const TILTED: Vector3 = Vector3 {
    x: 0.0,
    y: 0.6,
    z: 0.8,
};

fn vertex(x: f64, y: f64, bulge: f64) -> LwVertex {
    LwVertex {
        location: Vector2 { x, y },
        bulge,
        start_width: 0.0,
        end_width: 0.0,
        vertex_id: 0,
    }
}

/// A polyline on the plane with normal `TILTED`: an arc from (0,0) to (10,0), then
/// a straight run to (10,4).
fn tilted_bulged_polyline(handle: u64) -> EntityType {
    let mut polyline = LwPolyline::new();
    polyline.common.handle = Handle::new(handle);
    polyline.normal = TILTED;
    polyline.elevation = 0.0;
    polyline.vertices = vec![
        vertex(0.0, 0.0, 1.0),
        vertex(10.0, 0.0, 0.0),
        vertex(10.0, 4.0, 0.0),
    ];
    EntityType::LwPolyline(polyline)
}

/// A straight world-XY line from (x1, y1) to (x2, y2), handle `handle`.
fn plan_line(x1: f64, y1: f64, x2: f64, y2: f64, handle: u64) -> EntityType {
    let mut line = codec::entities::Line::new();
    line.start = Vector3::new(x1, y1, 0.0);
    line.end = Vector3::new(x2, y2, 0.0);
    line.common.handle = Handle::new(handle);
    EntityType::Line(line)
}

/// The world point of an OCS point `(x, y)` on the tilted polyline's plane.
fn on_plane(x: f64, y: f64) -> DVec3 {
    let plane = ocs_plane(TILTED, 0.0);
    let p = [
        plane.origin[0] + plane.x_axis[0] * x + plane.y_axis[0] * y,
        plane.origin[1] + plane.x_axis[1] * x + plane.y_axis[1] * y,
        plane.origin[2] + plane.x_axis[2] * x + plane.y_axis[2] * y,
    ];
    DVec3::from_array(p)
}

fn refusal(result: &CmdResult) -> Option<&str> {
    match result {
        CmdResult::ReportError(message) => Some(message.as_str()),
        _ => None,
    }
}

#[test]
fn trim_refuses_a_bulged_polyline_on_a_tilted_plane_with_a_message() {
    let all = vec![tilted_bulged_polyline(1), plan_line(5.0, -5.0, 5.0, 5.0, 2)];
    let mut cmd = TrimCommand::new(all);
    let result = cmd.on_entity_pick(Handle::new(1), on_plane(5.0, 0.0));
    let message =
        refusal(&result).unwrap_or_else(|| panic!("expected a refusal, got another result"));
    assert!(
        message.contains("TRIM") && message.contains("tilted"),
        "the refusal names the command and the plane: {message}"
    );
}

#[test]
fn extend_refuses_a_bulged_polyline_on_a_tilted_plane_with_a_message() {
    let all = vec![
        tilted_bulged_polyline(1),
        plan_line(12.0, -5.0, 12.0, 5.0, 2),
    ];
    let mut cmd = ExtendCommand::new(all);
    let result = cmd.on_entity_pick(Handle::new(1), on_plane(10.0, 2.0));
    let message =
        refusal(&result).unwrap_or_else(|| panic!("expected a refusal, got another result"));
    assert!(
        message.contains("EXTEND") && message.contains("tilted"),
        "the refusal names the command and the plane: {message}"
    );
}

#[test]
fn offset_refuses_a_bulged_polyline_on_a_tilted_plane_with_a_message() {
    let mut cmd = OffsetCommand::new();
    cmd.inject_picked_entity(tilted_bulged_polyline(1));
    cmd.on_text_input("2");
    let picked = cmd.on_entity_pick(Handle::new(1), on_plane(5.0, 0.0));
    let result = match refusal(&picked) {
        Some(_) => picked,
        None => cmd.on_point(on_plane(5.0, 5.0)),
    };
    let message =
        refusal(&result).unwrap_or_else(|| panic!("expected a refusal, got another result"));
    assert!(
        message.contains("OFFSET") && message.contains("tilted"),
        "the refusal names the command and the plane: {message}"
    );
}

#[test]
fn break_keeps_the_fragments_of_a_bulged_polyline_on_its_tilted_plane() {
    let polyline = tilted_bulged_polyline(1);
    // Break the straight run (10,0)-(10,4) at y = 1 and y = 3.
    let pieces = break_entity(&polyline, on_plane(10.0, 1.0), on_plane(10.0, 3.0))
        .expect("the polyline breaks");
    assert_eq!(pieces.len(), 2, "one fragment before the break, one after");
    let [EntityType::LwPolyline(first), EntityType::LwPolyline(second)] = pieces.as_slice() else {
        panic!("both fragments are polylines");
    };
    for fragment in [first, second] {
        assert_eq!(
            fragment.normal, TILTED,
            "a fragment stays on the tilted plane"
        );
        assert_eq!(fragment.elevation, 0.0);
    }
    let last_first = first
        .vertices
        .last()
        .expect("the first fragment has vertices");
    assert!(
        (last_first.location.x - 10.0).abs() < 1e-9 && (last_first.location.y - 1.0).abs() < 1e-9,
        "the first fragment ends at the break, got ({}, {})",
        last_first.location.x,
        last_first.location.y
    );
    let first_second = second
        .vertices
        .first()
        .expect("the second fragment has vertices");
    assert!(
        (first_second.location.x - 10.0).abs() < 1e-9
            && (first_second.location.y - 3.0).abs() < 1e-9,
        "the second fragment starts at the break, got ({}, {})",
        first_second.location.x,
        first_second.location.y
    );
    assert_eq!(
        first.vertices[0].bulge, 1.0,
        "the bulged arc keeps its bulge in the first fragment"
    );
}

#[test]
fn join_refuses_a_bulged_polyline_on_a_tilted_plane() {
    use crate::modules::draw::modify::join::join_entities;
    let polyline = tilted_bulged_polyline(1);
    let end = on_plane(10.0, 4.0);
    let far = on_plane(10.0, 8.0);
    let mut line = codec::entities::Line::new();
    line.start = Vector3::new(end.x, end.y, end.z);
    line.end = Vector3::new(far.x, far.y, far.z);
    line.common.handle = Handle::new(2);
    let line = EntityType::Line(line);
    let joined = join_entities(&[(Handle::new(1), &polyline), (Handle::new(2), &line)]);
    assert!(
        joined.is_none(),
        "a polyline on a tilted plane has no plan chain to join, so JOIN refuses it"
    );
}

#[test]
fn lengthen_extends_the_end_of_a_bulged_polyline_on_its_tilted_plane() {
    use crate::modules::draw::modify::lengthen::{lengthen_entity, LenMode};
    let polyline = tilted_bulged_polyline(1);
    // Pick the last run near its end (10,4) and add 2 along it.
    let pick = on_plane(10.0, 3.9);
    let pick = glam::Vec3::new(pick.x as f32, pick.y as f32, pick.z as f32);
    let lengthened = lengthen_entity(&polyline, pick, &LenMode::Delta(2.0))
        .expect("the end of the polyline lengthens");
    let EntityType::LwPolyline(result) = lengthened else {
        panic!("the result is a polyline");
    };
    assert_eq!(
        result.normal, TILTED,
        "the polyline stays on its tilted plane"
    );
    assert_eq!(result.elevation, 0.0);
    assert_eq!(result.vertices[0].bulge, 1.0, "the bulged arc is kept");
    let last = result.vertices.last().expect("vertices");
    assert!(
        (last.location.x - 10.0).abs() < 1e-4 && (last.location.y - 6.0).abs() < 1e-4,
        "the end moves 2 along the run, got ({}, {})",
        last.location.x,
        last.location.y
    );
}
