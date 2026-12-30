//! W20-C: SETVAR names, ranges and refusal wording, through the real command
//! line (`Message::CommandInput` then `Message::CommandSubmit`).

use crate::app::{Message, OpenCADStudio};
use crate::app::test_outcome::{succeeds, reply_ok};
use codec::types::LineWeight;
use codec::Handle;
use glam::DVec3;

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    reply_ok(&app.automation_op(r#"{"op":"new"}"#));
    app
}

fn history(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

/// The last line the command line printed, without its info marker.
fn last_line(app: &OpenCADStudio) -> String {
    history(app)
        .lines()
        .last()
        .unwrap_or_default()
        .trim_start_matches("ⓘ ")
        .to_string()
}

/// Types one line at the command line, as the user does.
fn submit_line(app: &mut OpenCADStudio, line: &str) {
    let _ = app.update(Message::CommandInput(line.to_string()));
    let _ = app.update(Message::CommandSubmit);
}

/// What `SETVAR name` asks: the prompt shows the current value. The query is
/// cleared again, so the next line typed is an ordinary command.
fn prompt_for(app: &mut OpenCADStudio, name: &str) -> String {
    submit_line(app, &format!("SETVAR {name}"));
    let line = last_line(app);
    app.pending_setvar = None;
    line
}

/// Every name the CD1-005 / PA2-017 / PA2-018 / PA2-026 register entries list is
/// accepted by SETVAR with a value in its range, and is read back.
#[test]
fn every_listed_setvar_name_is_accepted_and_reads_back() {
    let cases: &[(&str, &str)] = &[
        ("LWDEFAULT", "30"),
        ("PLINEWID", "2"),
        ("OFFSETDIST", "-2"),
        ("SURFTAB1", "6"),
        ("LIMMIN", "1,2"),
        ("SNAPBASE", "3,4"),
        ("FILEDIA", "0"),
        ("CMDDIA", "0"),
        ("MEASUREMENT", "0"),
        ("XLOADCTL", "1"),
        ("XLOADPATH", "C:\\Xrefs"),
        ("XREFNOTIFY", "1"),
        ("LAYEREVAL", "1"),
        ("LAYERNOTIFY", "0"),
        ("BLOCKEDITLOCK", "1"),
        ("MTJUST", "1"),
        ("MTEXTFIXED", "0"),
        ("TEXTEVAL", "0"),
        ("MAXACTVP", "16"),
        ("TEXTQLTY", "50"),
        ("SORTENTS", "96"),
        ("AUTOSNAP", "7"),
        ("UCSFOLLOW", "0"),
        ("CELWEIGHT", "30"),
    ];
    let mut unknown = Vec::new();
    for (name, value) in cases {
        let mut app = fresh_app();
        submit_line(&mut app, &format!("SETVAR {name} {value}"));
        let text = history(&app);
        // Accepted: the reply names the variable, or (when the value is unchanged)
        // asks for it again with its value. Refused or unknown: not accepted.
        let accepted = !text.contains("unknown variable")
            && !text.contains("Requires")
            && !text.contains("Cannot set")
            && !text.contains("SETVAR:")
            && last_line(&app).contains(name);
        if !accepted {
            unknown.push(format!("{name}: {}", last_line(&app)));
        }
    }
    assert!(unknown.is_empty(), "names not accepted or not read back: {unknown:#?}");
}

/// A value AutoCAD refuses gets AutoCAD's wording, and the variable keeps the
/// value it had.
#[test]
fn refused_values_print_autocad_wording_and_change_nothing() {
    let refusals: &[(&str, &str, &str)] = &[
        ("MAXACTVP", "257", "Requires an integer between 2 and 256."),
        ("SORTENTS", "128", "Requires an integer between 0 and 127."),
        ("TEXTQLTY", "101", "Requires an integer between 0 and 100."),
        ("MEASUREMENT", "2", "Requires 0 or 1 only."),
        ("UCSFOLLOW", "2", "Requires 0 or 1 only."),
        ("FILEDIA", "2", "Requires 0 or 1 only."),
        ("SURFTAB1", "1", "Requires an integer between 2 and 32766."),
        ("AUTOSNAP", "64", "Requires an integer between 0 and 63."),
        ("CELWEIGHT", "31", "Cannot set CELWEIGHT to that value."),
        ("LWDEFAULT", "31", "Cannot set LWDEFAULT to that value."),
        ("PLINEWID", "-1", "Cannot set PLINEWID to that value."),
    ];
    for (name, value, message) in refusals {
        let mut app = fresh_app();
        let before = prompt_for(&mut app, name);
        submit_line(&mut app, &format!("SETVAR {name} {value}"));
        assert!(history(&app).contains(message), "{name} {value}: {}", history(&app));
        assert_eq!(prompt_for(&mut app, name), before, "{name} {value} changed the variable");
    }
}

/// The ranges AutoCAD accepts at their ends.
#[test]
fn values_at_the_edges_of_the_ranges_are_accepted() {
    let edges: &[(&str, &str)] = &[
        ("MAXACTVP", "2"),
        ("MAXACTVP", "256"),
        ("SORTENTS", "127"),
        ("TEXTQLTY", "100"),
        ("AUTOSNAP", "63"),
        ("SURFTAB1", "32766"),
        ("CELWEIGHT", "-3"),
        ("CELWEIGHT", "211"),
        ("LWDEFAULT", "0"),
    ];
    for (name, value) in edges {
        let mut app = fresh_app();
        submit_line(&mut app, &format!("SETVAR {name} {value}"));
        let text = history(&app);
        assert!(!text.contains("Requires") && !text.contains("Cannot set"), "{name} {value}: {text}");
    }
}

#[test]
fn measurement_is_kept_in_the_header_and_read_back() {
    let mut app = fresh_app();
    let i = app.active_tab;
    submit_line(&mut app, "SETVAR MEASUREMENT 0");
    assert_eq!(app.tabs[i].scene.document.header.measurement, 0);
    assert_eq!(prompt_for(&mut app, "MEASUREMENT"), "Enter new value for MEASUREMENT <0>:");
    submit_line(&mut app, "SETVAR MEASUREMENT 1");
    assert_eq!(app.tabs[i].scene.document.header.measurement, 1);
    assert_eq!(prompt_for(&mut app, "MEASUREMENT"), "Enter new value for MEASUREMENT <1>:");
}

#[test]
fn plinewid_and_offsetdist_set_the_defaults_their_commands_read() {
    let mut app = fresh_app();
    submit_line(&mut app, "SETVAR PLINEWID 2.5");
    assert_eq!(crate::modules::draw::defaults::get_pline_width(), 2.5);
    submit_line(&mut app, "SETVAR OFFSETDIST -2");
    assert_eq!(crate::modules::draw::defaults::get_offset_dist(), -2.0);
    assert_eq!(prompt_for(&mut app, "PLINEWID"), "Enter new value for PLINEWID <2.5>:");
    assert_eq!(prompt_for(&mut app, "OFFSETDIST"), "Enter new value for OFFSETDIST <-2>:");
}

fn u9_feed(app: &mut OpenCADStudio, input: crate::command::StepInput) {
    let task = app.feed_command(input);
    app.drive_headless_task(task).unwrap();
}

fn u9_line(app: &mut OpenCADStudio, a: [f64; 2], b: [f64; 2]) -> Handle {
    use codec::{entities::Line, types::Vector3, EntityType};
    app.tabs[app.active_tab].scene.add_entity(EntityType::Line(Line::from_points(
        Vector3::new(a[0], a[1], 0.0),
        Vector3::new(b[0], b[1], 0.0),
    )))
}

fn u9_entities(app: &OpenCADStudio) -> serde_json::Value {
    let mut entities: Vec<_> = app.tabs[app.active_tab].scene.document.entities().collect();
    entities.sort_by_key(|entity| entity.common().handle.value());
    serde_json::to_value(entities).unwrap()
}

fn u9_shift_corner(command: &str) {
    use crate::command::StepInput;
    use codec::EntityType;
    let mut app = fresh_app();
    app.dyn_input = false;
    submit_line(&mut app, "SETVAR FILLETRAD 2");
    submit_line(&mut app, "SETVAR CHAMFERA 2");
    submit_line(&mut app, "SETVAR CHAMFERB 3");
    crate::modules::draw::defaults::set_fillet_trim(true);
    crate::modules::draw::defaults::set_chamfer_by_angle(false);
    // These two axis-aligned lines extend to their intersection (0,0).
    // Zero size adds no arc or chamfer line, leaving the two lines.
    let first = u9_line(&mut app, [10.0, 0.0], [20.0, 0.0]);
    let second = u9_line(&mut app, [0.0, 10.0], [0.0, 20.0]);
    let next_first = u9_line(&mut app, [60.0, 50.0], [70.0, 50.0]);
    let next_second = u9_line(&mut app, [50.0, 60.0], [50.0, 70.0]);
    submit_line(&mut app, command);
    submit_line(&mut app, "M");
    u9_feed(&mut app, StepInput::EntityPick(first, DVec3::new(15.0, 0.0, 0.0)));
    app.shift_down = true;
    u9_feed(&mut app, StepInput::EntityPick(second, DVec3::new(0.0, 15.0, 0.0)));
    app.shift_down = false;
    let document = &app.tabs[app.active_tab].scene.document;
    // Four input lines remain after the zero-size corner; no arc or chamfer is added.
    assert_eq!(document.entities().count(), 4);
    let mut sharp = 0;
    for entity in document.entities() {
        let EntityType::Line(line) = entity else { panic!("a sharp corner has only lines"); };
        if line.start == codec::types::Vector3::new(0.0, 0.0, 0.0)
            || line.end == codec::types::Vector3::new(0.0, 0.0, 0.0) { sharp += 1; }
    }
    assert_eq!(sharp, 2);
    assert_eq!(document.header.fillet_radius, 2.0);
    assert_eq!(document.header.chamfer_distance_a, 2.0);
    assert_eq!(document.header.chamfer_distance_b, 3.0);
    u9_feed(&mut app, StepInput::EntityPick(next_first, DVec3::new(65.0, 50.0, 0.0)));
    u9_feed(&mut app, StepInput::EntityPick(next_second, DVec3::new(50.0, 65.0, 0.0)));
    let document = &app.tabs[app.active_tab].scene.document;
    if command == "FILLET" {
        assert!(document.entities().any(|entity| matches!(entity, EntityType::Arc(arc) if arc.radius == 2.0)));
    } else {
        // The new corner is (50,50): distances 2 and 3 end at (52,50) and (50,53).
        assert!(document.entities().any(|entity| match entity {
            EntityType::Line(line) => {
                let a = DVec3::new(line.start.x, line.start.y, line.start.z);
                let b = DVec3::new(line.end.x, line.end.y, line.end.z);
                let first = DVec3::new(52.0, 50.0, 0.0);
                let second = DVec3::new(50.0, 53.0, 0.0);
                (a.abs_diff_eq(first, 1e-9) && b.abs_diff_eq(second, 1e-9))
                    || (b.abs_diff_eq(first, 1e-9) && a.abs_diff_eq(second, 1e-9))
            }
            _ => false,
        }));
    }
}

#[test]
fn fillet_shift_second_pick_makes_a_sharp_corner_and_keeps_filletrad() {
    u9_shift_corner("FILLET");
}

#[test]
fn chamfer_shift_second_pick_makes_a_sharp_corner_and_keeps_distances() {
    u9_shift_corner("CHAMFER");
}

#[test]
fn join_first_prompt_window_joins_three_touching_lines_and_counts_unjoinable() {
    use codec::EntityType;
    let mut app = fresh_app();
    app.dyn_input = false;
    let i = app.active_tab;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    u9_line(&mut app, [0.0, 0.0], [10.0, 0.0]);
    u9_line(&mut app, [10.0, 0.0], [10.0, 10.0]);
    u9_line(&mut app, [10.0, 10.0], [20.0, 10.0]);
    let isolated = u9_line(&mut app, [0.0, 5.0], [5.0, 5.0]);
    let before = u9_entities(&app);
    submit_line(&mut app, "JOIN");
    assert!(app.tabs[i].active_cmd.as_ref().unwrap().prompt()
        .contains("Select source object or multiple objects to join at once:"));
    for token in ["W", "-1,-1", "21,11", ""] {
        submit_line(&mut app, token);
    }
    let document = &app.tabs[i].scene.document;
    // Four selected lines minus three joined lines plus one polyline leaves two objects.
    assert_eq!(document.entities().count(), 2);
    assert!(document.get_entity(isolated).is_some());
    let polyline = document.entities().find_map(|entity| match entity {
        EntityType::LwPolyline(polyline) => Some(polyline),
        _ => None,
    }).expect("the three touching lines become one polyline");
    // Three open, touching segments have 3 + 1 = 4 vertices.
    assert_eq!(polyline.vertices.len(), 4);
    assert!(history(&app).contains("3 objects converted to 1 polyline"), "{}", history(&app));
    assert!(history(&app).contains("1 cannot be joined"), "{}", history(&app));
    submit_line(&mut app, "UNDO 1");
    assert_eq!(u9_entities(&app), before);
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn join_large_mixed_selection_skips_isolated_and_unsupported_objects_without_pairwise_joins() {
    use crate::modules::draw::modify::join::JOIN_ENTITIES_CALLS;
    use codec::{entities::{Circle, Line, Text}, types::Vector3, EntityType};
    let mut app = fresh_app();
    let i = app.active_tab;
    let mut entities = Vec::with_capacity(20000);
    for index in 0..20000 {
        // Adjacent line starts are 3 units apart, and each line is only 1 unit long.
        let x = index as f64;
        let entity = match index % 3 {
            0 => EntityType::Line(Line::from_points(
                Vector3::new(x, 0.0, 0.0), Vector3::new(x + 1.0, 0.0, 0.0),
            )),
            1 => {
                let mut circle = Circle::new();
                circle.center = Vector3::new(x, 0.0, 0.0);
                circle.radius = 1.0;
                EntityType::Circle(circle)
            }
            _ => EntityType::Text(Text::with_value("JOIN", Vector3::new(x, 0.0, 0.0))),
        };
        entities.push(entity);
    }
    let handles = app.tabs[i].scene.add_entities(entities);
    app.tabs[i].scene.select_entities(&handles);
    JOIN_ENTITIES_CALLS.with(|calls| calls.set(0));
    let started = std::time::Instant::now();
    submit_line(&mut app, "JOIN");
    let elapsed = started.elapsed();
    // Every supported component is a singleton, so no constructor call is needed.
    assert_eq!(JOIN_ENTITIES_CALLS.with(std::cell::Cell::get), 0);
    assert!(elapsed < std::time::Duration::from_secs(1), "JOIN took {elapsed:?}");
    assert_eq!(app.tabs[i].scene.document.entities().count(), 20000);
    assert!(history(&app).contains("20000 objects cannot be joined"));
}

#[test]
fn join_error_keeps_model_selection_revision_and_history() {
    for window in [false, true] {
        let mut app = fresh_app();
        app.dyn_input = false;
        let a = u9_line(&mut app, [0.0, 0.0], [1.0, 0.0]);
        let b = u9_line(&mut app, [10.0, 0.0], [11.0, 0.0]);
        let i = app.active_tab;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        if window {
            submit_line(&mut app, "JOIN");
            for token in ["W", "-1,-1", "12,1"] { submit_line(&mut app, token); }
        } else {
            app.tabs[i].scene.select_entities(&[a, b]);
        }
        let before = u9_entities(&app);
        let selection = app.tabs[i].scene.selected_handles_in_order();
        let revision = app.tabs[i].edit_revision;
        let undo = app.tabs[i].history.undo_stack.len();
        submit_line(&mut app, if window { "" } else { "JOIN" });
        assert!(history(&app).contains("2 objects cannot be joined"));
        assert_eq!(u9_entities(&app), before);
        assert_eq!(app.tabs[i].scene.selected_handles_in_order(), selection);
        assert_eq!(app.tabs[i].edit_revision, revision);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    }
}

#[test]
fn pedit_join_keeps_disconnected_extras_and_refuses_a_disconnected_target() {
    use crate::command::StepInput;
    use codec::{entities::{LwPolyline, LwVertex}, types::Vector2, EntityType};
    for touching in [true, false] {
        let mut app = fresh_app();
        app.dyn_input = false;
        let i = app.active_tab;
        let mut polyline = LwPolyline::new();
        polyline.add_vertex(LwVertex::new(Vector2::new(0.0, 0.0)));
        polyline.add_vertex(LwVertex::new(Vector2::new(10.0, 0.0)));
        let target = app.tabs[i].scene.add_entity(EntityType::LwPolyline(polyline));
        let near = u9_line(&mut app, [10.0, 0.0], [10.0, 10.0]);
        let far = u9_line(&mut app, [100.0, 0.0], [110.0, 0.0]);
        let far_next = u9_line(&mut app, [110.0, 0.0], [110.0, 10.0]);
        app.tabs[i].scene.select_entities(&[target]);
        let before = u9_entities(&app);
        let undo = app.tabs[i].history.undo_stack.len();
        let revision = app.tabs[i].edit_revision;
        submit_line(&mut app, "PEDIT");
        submit_line(&mut app, "J");
        let extras = if touching { vec![near, far, far_next] } else { vec![far, far_next] };
        u9_feed(&mut app, StepInput::SelectionComplete(extras));
        submit_line(&mut app, "");
        assert!(app.tabs[i].scene.document.get_entity(far).is_some());
        assert!(app.tabs[i].scene.document.get_entity(far_next).is_some());
        if touching {
            assert!(app.tabs[i].scene.document.get_entity(near).is_none());
            assert!(history(&app).contains("2 cannot be joined"));
            // The two-vertex target plus one touching line has 2 + 1 = 3 vertices.
            assert!(app.tabs[i].scene.document.entities().any(|entity|
                matches!(entity, EntityType::LwPolyline(polyline) if polyline.vertices.len() == 3)));
        } else {
            assert!(history(&app).contains("cannot be joined"));
            assert_eq!(u9_entities(&app), before);
            assert_eq!(app.tabs[i].edit_revision, revision);
            assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
        }
    }
}

#[test]
fn join_window_and_source_picks_agree_for_cocircular_arcs() {
    use crate::command::StepInput;
    use codec::{entities::Arc, EntityType};
    for window in [true, false] {
        let mut app = fresh_app();
        app.dyn_input = false;
        let i = app.active_tab;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        let mut first = Arc::new();
        first.radius = 10.0;
        first.end_angle = std::f64::consts::FRAC_PI_2;
        let mut second = first.clone();
        second.start_angle = first.end_angle;
        second.end_angle = std::f64::consts::PI;
        let a = app.tabs[i].scene.add_entity(EntityType::Arc(first));
        let b = app.tabs[i].scene.add_entity(EntityType::Arc(second));
        submit_line(&mut app, "JOIN");
        if window {
            for token in ["W", "-11,-1", "11,11"] { submit_line(&mut app, token); }
        } else {
            u9_feed(&mut app, StepInput::EntityPick(a, DVec3::new(10.0, 0.0, 0.0)));
            u9_feed(&mut app, StepInput::SelectionComplete(vec![b]));
        }
        submit_line(&mut app, "");
        assert_eq!(app.tabs[i].scene.document.entities().count(), 1);
        let entity = app.tabs[i].scene.document.entities().next().unwrap();
        let EntityType::Arc(arc) = entity else { panic!("co-circular arcs join as an arc"); };
        // Two touching quarter circles span 0 + pi/2 + pi/2 = pi.
        assert_eq!(arc.start_angle, 0.0);
        assert_eq!(arc.end_angle, std::f64::consts::PI);
        assert_eq!(arc.radius, 10.0);
    }
}

fn u9_sysvar(app: &mut OpenCADStudio, id: &str, payload: serde_json::Value) -> serde_json::Value {
    let state = app.automation_op(r#"{"protocol":1,"op":"state"}"#);
    let mut request = serde_json::json!({
        "protocol": 1, "op": "sysvar", "request_id": id,
        "document_id": state["document_id"],
    });
    for (name, value) in payload.as_object().unwrap() {
        request[name] = value.clone();
    }
    app.automation_op(&request.to_string())
}

#[test]
fn offset_remembers_distance_and_ignores_pickfirst_and_through_is_minus_one() {
    use crate::command::StepInput;
    use serde_json::json;
    let mut app = fresh_app();
    app.dyn_input = false;
    let handle = u9_line(&mut app, [0.0, 0.0], [10.0, 0.0]);
    app.tabs[app.active_tab].scene.select_entities(&[handle]);
    submit_line(&mut app, "OFFSET");
    assert!(app.tabs[app.active_tab].scene.selected.is_empty());
    assert!(app.tabs[app.active_tab].active_cmd.as_ref().unwrap().prompt()
        .contains("Specify offset distance"));
    submit_line(&mut app, "7.5");
    u9_feed(&mut app, StepInput::EntityPick(handle, DVec3::new(5.0, 0.0, 0.0)));
    u9_feed(&mut app, StepInput::Point(DVec3::new(5.0, 10.0, 0.0)));
    u9_feed(&mut app, StepInput::Escape);
    submit_line(&mut app, "OFFSET");
    assert!(app.tabs[app.active_tab].active_cmd.as_ref().unwrap().prompt().contains("<7.5000>"));
    u9_feed(&mut app, StepInput::Escape);
    assert_eq!(prompt_for(&mut app, "OFFSETDIST"), "Enter new value for OFFSETDIST <7.5>:");
    let reply = u9_sysvar(&mut app, "offset-distance", json!({"get": ["OFFSETDIST"]}));
    reply_ok(&reply);
    assert_eq!(reply["result"]["values"]["offsetdist"], 7.5);
    submit_line(&mut app, "OFFSET");
    submit_line(&mut app, "T");
    u9_feed(&mut app, StepInput::Escape);
    let reply = u9_sysvar(&mut app, "offset-through", json!({"get": ["OFFSETDIST"]}));
    reply_ok(&reply);
    assert_eq!(reply["result"]["values"]["offsetdist"], -1.0);
    submit_line(&mut app, "OFFSET");
    assert!(app.tabs[app.active_tab].active_cmd.as_ref().unwrap().prompt().contains("<Through>"));
    submit_line(&mut app, "");
    assert!(app.tabs[app.active_tab].active_cmd.as_ref().unwrap().prompt().contains("Select object"));
    u9_feed(&mut app, StepInput::Escape);
    let undo = app.tabs[app.active_tab].history.undo_stack.len();
    let reply = u9_sysvar(&mut app, "offset-set", json!({"set": {"OFFSETDIST": 7.5}}));
    reply_ok(&reply);
    assert_eq!(app.tabs[app.active_tab].history.undo_stack.len(), undo);
    assert_eq!(prompt_for(&mut app, "OFFSETDIST"), "Enter new value for OFFSETDIST <7.5>:");
    let reply = u9_sysvar(&mut app, "offset-atomic-refusal",
        json!({"set": {"OFFSETDIST": -1.0, "PERIMETER": 7.5}}));
    assert_eq!(reply["ok"], false);
    assert_eq!(crate::modules::draw::defaults::get_offset_dist(), 7.5);
    assert_eq!(app.tabs[app.active_tab].history.undo_stack.len(), undo);
}

#[test]
fn area_without_a_perimeter_resets_the_previous_value_to_zero() {
    use crate::command::StepInput;
    use codec::{entities::{BoundaryEdge, BoundaryPath, Hatch, LineEdge}, types::Vector2, EntityType};
    let mut app = fresh_app();
    app.dyn_input = false;
    crate::modules::draw::defaults::set_perimeter(14.0);
    let corners = [(0.0, 0.0), (3.0, 0.0), (3.0, 4.0), (0.0, 4.0), (0.0, 0.0)];
    let mut path = BoundaryPath::new();
    for pair in corners.windows(2) {
        path.edges.push(BoundaryEdge::Line(LineEdge {
            start: Vector2::new(pair[0].0, pair[0].1),
            end: Vector2::new(pair[1].0, pair[1].1),
        }));
    }
    let mut hatch = Hatch::default();
    hatch.paths.push(path);
    let handle = app.tabs[app.active_tab].scene.add_entity(EntityType::Hatch(hatch));
    submit_line(&mut app, "AREA");
    submit_line(&mut app, "O");
    u9_feed(&mut app, StepInput::SelectionComplete(vec![handle]));
    submit_line(&mut app, "");
    // The 3 by 4 boundary has area 12; this owner's hatch measurement has no perimeter.
    assert_eq!(crate::modules::draw::defaults::get_area(), 12.0);
    assert_eq!(crate::modules::draw::defaults::get_perimeter(), 0.0);
}

#[test]
fn area_and_measuregeom_add_subtract_publish_the_same_running_perimeter() {
    for measuregeom in [false, true] {
        let mut app = fresh_app();
        app.dyn_input = false;
        crate::modules::draw::defaults::set_area(0.0);
        crate::modules::draw::defaults::set_perimeter(0.0);
        submit_line(&mut app, if measuregeom { "MEASUREGEOM" } else { "AREA" });
        if measuregeom { submit_line(&mut app, "AR"); }
        for (mode, area, perimeter) in [("A", 12.0, 14.0), ("A", 24.0, 28.0), ("S", 12.0, 14.0)] {
            submit_line(&mut app, mode);
            for token in ["0,0", "3,0", "3,4", "0,4", ""] { submit_line(&mut app, token); }
            // Each 3 by 4 rectangle contributes area 12 and perimeter 2*(3+4)=14.
            // Add twice, subtract once: 12,24,12 and 14,28,14 respectively.
            assert_eq!(crate::modules::draw::defaults::get_area(), area);
            assert_eq!(crate::modules::draw::defaults::get_perimeter(), perimeter);
        }
    }
}

#[test]
fn dist_area_and_measuregeom_set_read_only_measurement_variables() {
    use crate::command::StepInput;
    use serde_json::json;
    for measuregeom in [false, true] {
        crate::modules::draw::defaults::set_distance(0.0);
        crate::modules::draw::defaults::set_area(0.0);
        crate::modules::draw::defaults::set_perimeter(0.0);
        let mut app = fresh_app();
        app.dyn_input = false;
        submit_line(&mut app, if measuregeom { "MEASUREGEOM" } else { "DIST" });
        if measuregeom { submit_line(&mut app, "D"); }
        // Distance = sqrt(3*3 + 4*4) = sqrt(25) = 5.
        submit_line(&mut app, "0,0");
        submit_line(&mut app, "3,4");
        if measuregeom { u9_feed(&mut app, StepInput::Escape); }
        submit_line(&mut app, "DISTANCE");
        assert_eq!(last_line(&app), "DISTANCE = 5");
        submit_line(&mut app, if measuregeom { "MEASUREGEOM" } else { "AREA" });
        if measuregeom { submit_line(&mut app, "AR"); }
        // A 3 by 4 rectangle has area 3*4 = 12 and perimeter 2*(3+4) = 14.
        for token in ["0,0", "3,0", "3,4", "0,4", ""] {
            submit_line(&mut app, token);
        }
        if measuregeom { u9_feed(&mut app, StepInput::Escape); }
        for (name, expected) in [("DISTANCE", 5.0), ("AREA", 12.0), ("PERIMETER", 14.0)] {
            submit_line(&mut app, &format!("SETVAR {name}"));
            assert_eq!(last_line(&app), format!("{name} = {expected}"));
            submit_line(&mut app, &format!("SETVAR {name} 7.5"));
            assert!(last_line(&app).contains("read-only"), "{}", last_line(&app));
            let reply = u9_sysvar(&mut app, &format!("read-{name}"), json!({"get": [name]}));
            reply_ok(&reply);
            assert_eq!(reply["result"]["values"][name.to_ascii_lowercase()], expected);
            let reply = u9_sysvar(&mut app, &format!("write-{name}"), json!({"set": {(name): 7.5}}));
            assert_eq!(reply["ok"], false, "{reply}");
            assert!(reply["error"].as_str().unwrap_or_default().contains("read-only"), "{reply}");
        }
    }
}

#[test]
fn limmin_sets_the_model_space_lower_limit_from_a_point() {
    let mut app = fresh_app();
    let i = app.active_tab;
    submit_line(&mut app, "SETVAR LIMMIN 1,2");
    let min = app.tabs[i].scene.document.header.model_space_limits_min;
    assert_eq!((min.x, min.y), (1.0, 2.0));
    submit_line(&mut app, "SETVAR LIMMIN 3");
    assert!(history(&app).contains("SETVAR: LIMMIN needs a point, as x,y."), "{}", history(&app));
    let min = app.tabs[i].scene.document.header.model_space_limits_min;
    assert_eq!((min.x, min.y), (1.0, 2.0), "a refused point keeps the limit");
    assert_eq!(prompt_for(&mut app, "LIMMIN"), "Enter new value for LIMMIN <1.0000,2.0000>:");
}

/// SNAPBASE takes an absolute point and keeps it as the snap grid's start.
#[test]
fn snapbase_is_kept_as_the_snap_grid_start() {
    let mut app = fresh_app();
    submit_line(&mut app, "SETVAR SNAPBASE 3,4");
    assert_eq!(app.snapper.snap_base, Some(DVec3::new(3.0, 4.0, 0.0)));
    assert!(history(&app).contains("SNAPBASE = 3.0000,4.0000"), "{}", history(&app));
    assert_eq!(prompt_for(&mut app, "SNAPBASE"), "Enter new value for SNAPBASE <3.0000,4.0000>:");
}

/// Variables TYREX stores but does not act on are kept with the drawing, read
/// back, and the reply says that TYREX does not apply them.
#[test]
fn stored_variables_are_kept_with_the_drawing_and_say_so() {
    let mut app = fresh_app();
    let i = app.active_tab;
    submit_line(&mut app, "SETVAR XLOADCTL 1");
    assert_eq!(app.tabs[i].scene.document.drawing_variable("XLOADCTL"), Some("1"));
    assert!(history(&app).contains("XLOADCTL = 1  (stored; TYREX does not apply it yet)"), "{}", history(&app));
    // The command line upper-cases typed text, as it does for every SETVAR value.
    submit_line(&mut app, "SETVAR XLOADPATH C:\\Xrefs");
    let stored = app.tabs[i].scene.document.drawing_variable("XLOADPATH").unwrap_or_default().to_string();
    assert!(stored.eq_ignore_ascii_case("C:\\Xrefs"), "{stored}");
    assert_eq!(prompt_for(&mut app, "XLOADCTL"), "Enter new value for XLOADCTL <1>:");
}

/// SETVAR CELWEIGHT 30, then a new line has lineweight 0.30.
#[test]
fn celweight_sets_the_lineweight_of_new_objects() {
    let mut app = fresh_app();
    submit_line(&mut app, "SETVAR CELWEIGHT 30");
    let handle = drawn_line(&mut app);
    let i = app.active_tab;
    let line = app.tabs[i].scene.document.get_entity(handle).expect("the new line");
    assert_eq!(line.common().line_weight, LineWeight::Value(30));
}

/// SNAPBASE is the origin the drawing grid is drawn from and grid snap rounds to,
/// so the displayed grid starts at the base once it is set.
#[test]
fn snap_base_is_the_origin_of_the_drawing_grid() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (ucs_origin, _) = app.tabs[i].ucs_grid_basis();
    let (origin, _) = app.drafting_grid_basis(i);
    assert!(
        origin.abs_diff_eq(ucs_origin, 1e-9),
        "no base: the UCS origin {origin:?}"
    );
    submit_line(&mut app, "SETVAR SNAPBASE 2.5,1.5");
    let (origin, _) = app.drafting_grid_basis(i);
    assert!(
        origin.abs_diff_eq(DVec3::new(2.5, 1.5, 0.0), 1e-9),
        "the base is the grid origin {origin:?}"
    );
}

/// SETVAR SNAPBASE 5,5 is saved with the view, in its *Active VPORT: after a DXF and
/// a DWG save and open, SNAPBASE reads 5,5 and the grid starts at 5,5.
#[test]
fn snap_base_is_saved_with_the_view_and_reads_back_after_a_round_trip() {
    let mut app = fresh_app();
    let i = app.active_tab;
    submit_line(&mut app, "SETVAR SNAPBASE 5,5");
    for ext in ["dxf", "dwg"] {
        // A save first syncs the view's grid and snap into the document, as the app does.
        app.sync_vport_display(i);
        app.tabs[i].scene.sync_camera_to_document();
        let path =
            std::env::temp_dir().join(format!("ocs_w20c_snapbase_{}.{ext}", std::process::id()));
        let drawing = app.tabs[i].scene.document.clone();
        crate::io::save_as_version(&drawing, &path, codec::DxfVersion::AC1032).expect("save");
        let bytes = std::fs::read(&path).expect("read the saved drawing");
        let (opened, _) = crate::io::load_bytes_finalized(&path, bytes).expect("open");
        let caches = crate::scene::build_derived_caches_with_progress(&opened, &|_| {}, None);
        let mut reopened = OpenCADStudio::new_for_test();
        let _ = reopened.update(Message::OpenExternal(path.clone()));
        let open_id = reopened.opening.as_ref().expect("the open started").id;
        let _ = reopened.update(Message::FileOpened(
            open_id,
            Ok(("snapbase.dxf".to_string(), path.clone(), opened, caches)),
        ));
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            reopened.snapper.snap_base,
            Some(DVec3::new(5.0, 5.0, 0.0)),
            "{ext}: the snap base comes back"
        );
        let (origin, _) = reopened.drafting_grid_basis(reopened.active_tab);
        assert!(
            origin.abs_diff_eq(DVec3::new(5.0, 5.0, 0.0), 1e-9),
            "{ext}: the grid starts at the base {origin:?}"
        );
        assert_eq!(
            prompt_for(&mut reopened, "SNAPBASE"),
            "Enter new value for SNAPBASE <5.0000,5.0000>:",
            "{ext}"
        );
    }
}

/// Draws one LINE through the command object and returns its handle.
fn drawn_line(app: &mut OpenCADStudio) -> Handle {
    let i = app.active_tab;
    let before: Vec<Handle> = app.tabs[i].scene.document.entities().map(|e| e.common().handle).collect();
    succeeds(app, |a| a.run_command_line("LINE"));
    succeeds(app, |a| a.feed_command(crate::command::StepInput::Point(DVec3::new(0.0, 0.0, 0.0))));
    succeeds(app, |a| a.feed_command(crate::command::StepInput::Point(DVec3::new(10.0, 0.0, 0.0))));
    succeeds(app, |a| a.feed_command(crate::command::StepInput::Escape));
    app.tabs[i]
        .scene
        .document
        .entities()
        .map(|e| e.common().handle)
        .find(|h| !before.contains(h))
        .expect("LINE drew one line")
}
