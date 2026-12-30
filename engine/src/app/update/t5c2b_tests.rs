//! T5-C2b: LAYCUR, EXPLODE's refusals, AUDIT with its Fix answer, ETRANSMIT's
//! report of what it leaves out, and RECOVER's refusal. Each test drives the
//! app through its command entry points (`run_command_line`, the command feed,
//! `update`) and checks the drawing and the history lines it prints.

use codec::entities::{Circle, Insert, Line, XLine};
use crate::app::test_outcome::{refused, succeeds};
use codec::types::Vector3;
use codec::{EntityType, Handle};

use crate::app::OpenCADStudio;
use crate::command::StepInput;

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app
}

fn add_layer(app: &mut OpenCADStudio, name: &str) {
    let i = app.active_tab;
    let doc = &mut app.tabs[i].scene.document;
    let mut layer = codec::tables::Layer::new(name);
    layer.handle = doc.allocate_handle();
    let _ = doc.layers.add(layer);
}

fn add_line(app: &mut OpenCADStudio, layer: &str, from: (f64, f64), to: (f64, f64)) -> Handle {
    let i = app.active_tab;
    let mut line = Line::from_points(
        Vector3::new(from.0, from.1, 0.0),
        Vector3::new(to.0, to.1, 0.0),
    );
    line.common.layer = layer.to_string();
    app.tabs[i].scene.add_entity(EntityType::Line(line))
}

fn layer_of(app: &OpenCADStudio, handle: Handle) -> String {
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .get_entity(handle)
        .map(|e| e.common().layer.clone())
        .unwrap_or_default()
}

fn live(app: &OpenCADStudio, handle: Handle) -> bool {
    let i = app.active_tab;
    app.tabs[i].scene.document.get_entity(handle).is_some()
}

fn messages(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

fn prompt(app: &OpenCADStudio) -> Option<String> {
    let i = app.active_tab;
    app.tabs[i].active_cmd.as_ref().map(|c| c.prompt())
}

fn set_current_layer(app: &mut OpenCADStudio, name: &str) {
    let i = app.active_tab;
    app.tabs[i].scene.document.header.current_layer_name = name.to_string();
}

/// Completes a selection of `handles` as a pick or a window delivers it.
fn complete_selection(app: &mut OpenCADStudio, handles: &[Handle]) {
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(handles);
    succeeds(app, |a| a.feed_command(StepInput::SelectionComplete(handles.to_vec())));
}

#[test]
fn laycur_moves_the_selected_objects_to_the_current_layer_as_one_undo_step() {
    let mut app = fresh_app();
    add_layer(&mut app, "WALL");
    set_current_layer(&mut app, "WALL");
    let line = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[line]);
    succeeds(&mut app, |a| a.run_command_line("LAYCUR"));
    assert!(
        messages(&app).contains("One object changed to layer WALL (the current layer)."),
        "{}",
        messages(&app)
    );
    assert_eq!(layer_of(&app, line), "WALL");
    app.undo_steps(1);
    assert_eq!(layer_of(&app, line), "0", "LAYCUR is one undo step");
}

#[test]
fn laycur_asks_for_objects_then_applies_on_enter_and_counts_them() {
    let mut app = fresh_app();
    add_layer(&mut app, "WALL");
    set_current_layer(&mut app, "WALL");
    let a = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    let b = add_line(&mut app, "0", (0.0, 5.0), (10.0, 5.0));
    succeeds(&mut app, |a| a.run_command_line("LAYCUR"));
    assert_eq!(
        prompt(&app).as_deref(),
        Some("LAYCUR  Select objects to be changed to the current layer:")
    );
    complete_selection(&mut app, &[a, b]);
    assert_eq!(
        prompt(&app).as_deref(),
        Some("LAYCUR  Select objects to be changed to the current layer:")
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(
        messages(&app).contains("2 objects changed to layer \"WALL\" (the current layer)."),
        "{}",
        messages(&app)
    );
    assert_eq!(layer_of(&app, a), "WALL");
    assert_eq!(layer_of(&app, b), "WALL");
}

/// A pick on a leader selects the leader alone. Leader and MTEXT note selected together
/// explode together, as AutoCAD does for the pair (m2-leader-pick-explode: SOLID,
/// LWPOLYLINE, TEXT): neither is left behind, and neither is reported as unable to explode.
#[test]
fn explode_of_a_leader_with_its_note_explodes_both() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let note = app.tabs[i].scene.add_entity(EntityType::MText(codec::entities::MText {
        value: "NOTE".to_string(),
        insertion_point: Vector3::new(90.0, 80.0, 0.0),
        height: 2.5,
        ..Default::default()
    }));
    let mut leader = codec::entities::Leader::new();
    leader.normal = Vector3::new(0.0, 0.0, 1.0);
    leader.arrow_enabled = true;
    leader.arrow_size = 3.0;
    leader.vertices = vec![
        Vector3::new(50.0, 70.0, 0.0),
        Vector3::new(70.0, 80.0, 0.0),
        Vector3::new(90.0, 80.0, 0.0),
    ];
    leader.annotation_handle = note;
    let leader = app.tabs[i].scene.add_entity(EntityType::Leader(leader));
    app.tabs[i].scene.select_entity(leader, true);
    assert_eq!(
        app.tabs[i].scene.selected_handles_in_order(),
        vec![leader],
        "a pick on the leader takes the leader alone",
    );
    app.tabs[i].scene.select_entity(note, false);

    succeeds(&mut app, |a| a.run_command_line("EXPLODE"));
    let text = messages(&app);
    assert!(!text.contains("The object is not able to be exploded."), "{text}");
    assert!(text.contains("2 object(s) exploded."), "{text}");
    assert!(!live(&app, leader) && !live(&app, note));
    let doc = &app.tabs[i].scene.document;
    let count = |f: fn(&EntityType) -> bool| doc.entities().filter(|e| f(e)).count();
    assert_eq!(count(|e| matches!(e, EntityType::Solid(_))), 1, "the arrowhead");
    assert_eq!(count(|e| matches!(e, EntityType::LwPolyline(_))), 1, "the leader line");
    assert_eq!(count(|e| matches!(e, EntityType::Text(_))), 1, "the note as TEXT");
}

#[test]
fn explode_says_what_it_cannot_explode_in_autocads_words() {
    let mut app = fresh_app();
    let xline = {
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(EntityType::XLine(XLine::new(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
        )))
    };
    let mut circle = Circle::default();
    circle.radius = 5.0;
    let circle = {
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(EntityType::Circle(circle))
    };
    let line = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[xline, circle, line]);
    succeeds(&mut app, |a| a.run_command_line("EXPLODE"));
    let text = messages(&app);
    assert!(text.contains("Cannot explode XLINE"), "{text}");
    // Each refusal names the object's type and the reason (M2-020).
    assert_eq!(
        text.matches("EXPLODE does not break this object into primitives.").count(),
        2,
        "one line for the circle and one for the line: {text}"
    );
    assert!(text.contains("Cannot explode Circle:"), "{text}");
    assert!(text.contains("Cannot explode Line:"), "{text}");
    assert!(live(&app, xline) && live(&app, circle) && live(&app, line));
}

#[test]
fn audit_reports_a_clean_drawing_and_asks_whether_to_fix() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("AUDIT"));
    assert_eq!(
        prompt(&app).as_deref(),
        Some("Fix any errors detected? [Yes/No] <N>:")
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    let text = messages(&app);
    assert!(text.contains("Checks run: undefined layers"), "{text}");
    assert!(text.contains("Total errors found 0 fixed 0"), "{text}");
    assert!(text.contains("Erased 0 objects"), "{text}");
    assert!(prompt(&app).is_none(), "AUDIT did not end after its answer");
}

#[test]
fn audit_yes_fixes_what_it_reports_and_no_only_reports() {
    let mut app = fresh_app();
    // add_entity makes a missing layer, so the undefined name is set on the object after.
    let ghost = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    {
        let i = app.active_tab;
        if let Some(entity) = app.tabs[i].scene.document.get_entity_mut(ghost) {
            entity.common_mut().layer = "GHOST".to_string();
        }
    }

    succeeds(&mut app, |a| a.run_command_line("AUDIT"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("N".to_string())));
    assert!(
        messages(&app).contains("Total errors found 1 fixed 0"),
        "{}",
        messages(&app)
    );
    assert_eq!(layer_of(&app, ghost), "GHOST", "No changed the drawing");

    succeeds(&mut app, |a| a.run_command_line("AUDIT"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("Y".to_string())));
    assert!(
        messages(&app).contains("Total errors found 1 fixed 1"),
        "{}",
        messages(&app)
    );
    assert_eq!(
        layer_of(&app, ghost),
        "0",
        "Yes did not repair the layer reference"
    );
    app.undo_steps(1);
    assert_eq!(
        layer_of(&app, ghost),
        "GHOST",
        "the AUDIT fix is one undo step"
    );
}

#[test]
fn audit_yes_erases_block_references_to_undefined_blocks() {
    let mut app = fresh_app();
    let dangling = {
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(EntityType::Insert(Insert::new(
            "NO_SUCH_BLOCK",
            Vector3::new(0.0, 0.0, 0.0),
        )))
    };
    succeeds(&mut app, |a| a.run_command_line("AUDIT"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("YES".to_string())));
    let text = messages(&app);
    assert!(text.contains("Total errors found 1 fixed 1"), "{text}");
    assert!(text.contains("Erased 1 objects"), "{text}");
    assert!(
        !live(&app, dangling),
        "the dangling reference is still in the drawing"
    );
}

#[test]
fn etransmit_says_what_the_package_leaves_out() {
    let mut app = fresh_app();
    let dir = std::env::temp_dir().join(format!("t5c2b-etransmit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp folder");
    let drawing = dir.join("plan.dxf");
    std::fs::write(&drawing, b"0\nEOF\n").expect("temp drawing");
    let i = app.active_tab;
    app.tabs[i].current_path = Some(drawing);
    succeeds(&mut app, |a| a.run_command_line("ETRANSMIT"));
    let text = messages(&app);
    assert!(
        text.contains(
            "ETRANSMIT: not included: fonts, linetype (LIN) files, plot style tables (CTB/STB)."
        ),
        "{text}"
    );
    assert!(text.contains("ETRANSMIT: packaged 1 file(s)"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A bare RECOVER asks for the drawing; a name that cannot be read is refused by
/// name, and nothing is opened (Q1-009).
#[test]
fn recover_asks_for_the_drawing_and_refuses_a_missing_file_by_name() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("RECOVER"));
    assert_eq!(
        prompt(&app).as_deref(),
        Some("RECOVER  Enter the name of the drawing to recover:")
    );
    refused(&mut app, "RECOVER: cannot open", |a| {
        a.feed_command(StepInput::Text("Z:\\no-such-drawing-w4q.dwg".to_string()))
    });
    assert!(messages(&app).contains("RECOVER: cannot open"), "{}", messages(&app));
    assert!(prompt(&app).is_none());
}

/// Three LINEs; the middle one has a group code that is not a number, so it cannot be read.
const DXF_WITH_ONE_BAD_LINE: &str = "  0
SECTION
  2
ENTITIES
  0
LINE
  5
10
  8
0
  10
0.0
  20
0.0
  11
10.0
  21
0.0
  0
LINE
  5
11
  8
0
  1x
0.0
  20
0.0
  11
10.0
  21
0.0
  0
LINE
  5
12
  8
0
  10
5.0
  20
5.0
  11
15.0
  21
5.0
  0
ENDSEC
  0
EOF
";

/// RECOVER <name> opens the readable records as an unsaved tab and reports the one it
/// dropped (Q1-009).
#[test]
fn recover_opens_the_readable_records_and_reports_the_dropped_one() {
    let dir = std::env::temp_dir().join(format!("ocs_recover_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    let path = dir.join("damaged.dxf");
    std::fs::write(&path, DXF_WITH_ONE_BAD_LINE).expect("the damaged drawing is written");
    let size = std::fs::metadata(&path).expect("the file exists").len();

    let mut app = fresh_app();
    let _ = app.update(crate::app::Message::RecoverPathPicked(Some((
        path.clone(),
        size,
    ))));
    let (open_id, progress) = {
        let opening = app.opening.as_ref().expect("RECOVER starts an open");
        (opening.id, opening.state.clone())
    };
    let opened = iced::futures::executor::block_on(crate::io::recover_file_with_phase(
        path.clone(),
        progress,
        [1.0, 1.0, 1.0, 1.0],
    ));
    let _ = app.update(crate::app::Message::FileOpened(open_id, opened));

    let text = messages(&app);
    assert!(
        text.contains("Dropped 1 record(s) that could not be read"),
        "{text}"
    );
    let i = app.active_tab;
    let lines = app.tabs[i]
        .scene
        .document
        .entities()
        .filter(|entity| matches!(entity, codec::EntityType::Line(_)))
        .count();
    assert_eq!(lines, 2, "the two readable LINEs are open");
    assert!(app.tabs[i].dirty, "the recovered drawing is an unsaved tab");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_layer_filter_invert_flag_is_kept_per_tab() {
    let mut app = fresh_app();
    let _ = app.update(crate::app::Message::LayerManagerFilterInvertToggled(true));
    let i = app.active_tab;
    assert!(app.tabs[i].layers.filter_invert, "Invert did not take");
    let _ = app.update(crate::app::Message::LayerManagerFilterInvertToggled(false));
    assert!(!app.tabs[i].layers.filter_invert);
}
