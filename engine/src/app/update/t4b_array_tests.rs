//! T4-B arrays through the app: ARRAYRECT, ARRAYPOLAR and ARRAYPATH with the
//! selections made through the real selection path, the grip-edit prompt that
//! regenerates the array as one undo step, ARRAYEDIT, EXPLODE, LIST and the
//! ARRAYASSOCIATIVITY setting.

use crate::app::OpenCADStudio;
use crate::app::test_outcome::{refused, succeeds};
use crate::command::StepInput;
use crate::modules::draw::defaults;
use codec::entities::{Circle, Insert, Line};
use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::DVec3;

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app
}

/// The probe drawing: a line (0,0)-(10,0) and a circle of radius 3 at (5,5).
/// Its extent is 10 by 8, so AutoCAD's defaults are 15 and 12 apart.
fn add_probe_drawing(app: &mut OpenCADStudio) -> (Handle, Handle) {
    let i = app.active_tab;
    let mut line = Line::new();
    line.start = Vector3::new(0.0, 0.0, 0.0);
    line.end = Vector3::new(10.0, 0.0, 0.0);
    let mut circle = Circle::new();
    circle.center = Vector3::new(5.0, 5.0, 0.0);
    circle.radius = 3.0;
    let line = app.tabs[i].scene.add_entity(EntityType::Line(line));
    let circle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
    app.tabs[i].scene.fit_all();
    (line, circle)
}

/// Selects `handles` through the scene's selection, as a click or a window would.
fn select(app: &mut OpenCADStudio, handles: &[Handle]) {
    let i = app.active_tab;
    for handle in handles {
        app.tabs[i].scene.select_entity(*handle, false);
    }
}

/// Types `tokens` one at a time; an empty token is Enter.
fn feed(app: &mut OpenCADStudio, tokens: &[&str]) {
    for token in tokens {
        if token.is_empty() {
            succeeds(app, |a| a.feed_command(StepInput::Enter));
        } else {
            succeeds(app, |a| a.feed_active_cmd(token));
        }
    }
}

fn prompt(app: &OpenCADStudio) -> Option<String> {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|c| c.prompt())
}

/// The array INSERTs of the model space: the ones whose block is an anonymous
/// `*U` block. The items inside the array's item block are not counted.
fn array_inserts(app: &OpenCADStudio) -> Vec<Handle> {
    let doc = &app.tabs[app.active_tab].scene.document;
    let model_space = doc.header.model_space_block_handle;
    doc.entities()
        .filter_map(|entity| match entity {
            EntityType::Insert(Insert {
                block_name, common, ..
            }) if block_name.starts_with("*U") && common.owner_handle == model_space => {
                Some(common.handle)
            }
            _ => None,
        })
        .collect()
}

fn entity_count(app: &OpenCADStudio) -> usize {
    app.tabs[app.active_tab].scene.document.entities().count()
}

/// The centres of the circles in the drawing, sorted for comparison.
fn circle_centres(app: &OpenCADStudio) -> Vec<(i64, i64)> {
    let doc = &app.tabs[app.active_tab].scene.document;
    let mut centres: Vec<(i64, i64)> = doc
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Circle(circle) => Some((
                circle.center.x.round() as i64,
                circle.center.y.round() as i64,
            )),
            _ => None,
        })
        .collect();
    centres.sort();
    centres
}

/// Makes the probe array with ARRAYRECT: the defaults (4 columns, 3 rows).
fn make_probe_rect_array(app: &mut OpenCADStudio) -> (Handle, Handle, Handle) {
    let i = app.active_tab;
    let (line, circle) = add_probe_drawing(app);
    select(app, &[line, circle]);
    succeeds(app, |a| a.run_command_line("ARRAYRECT"));
    let insert = array_inserts(app)[0];
    let _ = i;
    (line, circle, insert)
}

#[test]
fn array_type_prompt_dispatches_to_polar() {
    let mut app = fresh_app();
    let (line, circle) = add_probe_drawing(&mut app);
    select(&mut app, &[line, circle]);
    succeeds(&mut app, |a| a.run_command_line("ARRAY"));
    assert_eq!(prompt(&app).as_deref(), Some("Enter array type [Rectangular/PAth/POlar] <Rectangular>:"));
    feed(&mut app, &["PO"]);
    assert_eq!(app.tabs[app.active_tab].active_cmd.as_ref().unwrap().name(), "ARRAYPOLAR");
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
    let insert = array_inserts(&app)[0];
    assert!(matches!(app.tabs[app.active_tab].scene.associative_array(insert).unwrap().params,
        crate::scene::array_assoc::ArrayParams::Polar { .. }));
    feed(&mut app, &["I", "E"]);
    assert!(prompt(&app).unwrap().contains("Enter an expression:"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("2*4".to_string())));
    // Expression 2*4 gives eight polar items.
    assert!(matches!(app.tabs[app.active_tab].scene.associative_array(insert).unwrap().params,
        crate::scene::array_assoc::ArrayParams::Polar { items: 8, .. }));
    feed(&mut app, &["F", "E"]);
    assert_eq!(prompt(&app).as_deref(), Some("Enter an expression:"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("90*2".to_string())));
    // 90*2 degrees = 180 degrees = pi radians.
    assert!(matches!(app.tabs[app.active_tab].scene.associative_array(insert).unwrap().params,
        crate::scene::array_assoc::ArrayParams::Polar { fill_angle, .. } if fill_angle == std::f64::consts::PI));
}

#[test]
fn array_selects_objects_before_asking_for_its_type() {
    let mut app = fresh_app();
    let (line, circle) = add_probe_drawing(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ARRAY"));
    assert!(prompt(&app).unwrap().contains("Select objects"));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![line, circle])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert_eq!(prompt(&app).as_deref(), Some("Enter array type [Rectangular/PAth/POlar] <Rectangular>:"));
}

#[test]
fn arrayrect_total_sets_spacing_between_first_and_last_columns_rows_and_levels() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (_, _, insert) = make_probe_rect_array(&mut app);
    feed(&mut app, &["C", "4", "T", "30", "R", "3", "T", "20", "", "L", "3", "T", "8"]);
    let record = app.tabs[i].scene.associative_array(insert).unwrap();
    // First-to-last spans: 30/(4-1)=10, 20/(3-1)=10, 8/(3-1)=4.
    assert!(matches!(record.params, crate::scene::array_assoc::ArrayParams::Rectangular {
        columns: 4, rows: 3, levels: 3, column_spacing: 10.0, row_spacing: 10.0, level_spacing: 4.0, ..
    }));
}

#[test]
fn arrayrect_is_made_at_once_with_autocads_defaults_and_then_takes_grip_options() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (line, circle) = add_probe_drawing(&mut app);
    select(&mut app, &[line, circle]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYRECT"));

    // No corner prompt: the array exists and the grip-edit prompt follows.
    let scene = &app.tabs[i].scene;
    assert!(
        scene.document.get_entity(line).is_none(),
        "the source leaves the model space"
    );
    assert!(scene.document.get_entity(circle).is_none());
    let inserts = array_inserts(&app);
    assert_eq!(inserts.len(), 1, "one array object");
    let record = scene
        .associative_array(inserts[0])
        .expect("the array reads back as associative");
    assert_eq!(record.placements.len(), 12, "four columns of three rows");
    assert!(prompt(&app).unwrap().contains("Select grip to edit array"));
    assert!(
        prompt(&app)
            .unwrap()
            .contains("[ASsociative/Base point/COUnt/Spacing/COLumns/Rows/Levels/eXit]"),
        "AutoCAD's grip options"
    );

    // COUnt asks rows then columns.
    feed(&mut app, &["COU", "2", "3"]);
    let record = app.tabs[i]
        .scene
        .associative_array(inserts[0])
        .expect("still associative");
    assert_eq!(record.placements.len(), 6, "three columns of two rows");
    assert!(prompt(&app).unwrap().contains("Select grip to edit array"));

    // Rows asks the count, the distance and the elevation; Enter keeps the last two.
    feed(&mut app, &["R", "4", "", ""]);
    let record = app.tabs[i]
        .scene
        .associative_array(inserts[0])
        .expect("still associative");
    assert_eq!(record.placements.len(), 12, "three columns of four rows");

    feed(&mut app, &["X"]);
    assert!(app.tabs[i].active_cmd.is_none(), "eXit ends the command");
}

#[test]
fn enter_takes_the_default_at_every_count_and_spacing_prompt() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (line, circle) = add_probe_drawing(&mut app);
    select(&mut app, &[line, circle]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYRECT"));
    let inserts = array_inserts(&app);
    // COUnt, then Enter for rows and for columns: the array keeps 4 by 3.
    feed(&mut app, &["COU", "", ""]);
    assert!(
        prompt(&app).unwrap().contains("Select grip to edit array"),
        "the prompt returns"
    );
    assert_eq!(
        app.tabs[i]
            .scene
            .associative_array(inserts[0])
            .unwrap()
            .placements
            .len(),
        12
    );
    // Spacing, then Enter for both distances: nothing changes.
    feed(&mut app, &["S", "", ""]);
    assert!(prompt(&app).unwrap().contains("Select grip to edit array"));
    let record = app.tabs[i].scene.associative_array(inserts[0]).unwrap();
    assert!((record.params.stacking().row_spacing - 12.0).abs() <= 1e-9);
}

#[test]
fn each_grip_edit_is_one_undo_step_and_undo_takes_the_array_back() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (line, _circle, insert) = make_probe_rect_array(&mut app);
    assert_eq!(
        app.tabs[i]
            .scene
            .associative_array(insert)
            .unwrap()
            .placements
            .len(),
        12
    );
    feed(&mut app, &["C", "3", ""]);
    assert_eq!(
        app.tabs[i]
            .scene
            .associative_array(insert)
            .unwrap()
            .placements
            .len(),
        9
    );

    app.automation_op(r#"{"op":"undo"}"#);
    assert_eq!(
        app.tabs[i]
            .scene
            .associative_array(insert)
            .unwrap()
            .placements
            .len(),
        12,
        "one undo takes back the last grip edit"
    );
    app.automation_op(r#"{"op":"undo"}"#);
    assert!(
        app.tabs[i].scene.document.get_entity(line).is_some(),
        "the next undo takes the array back to the sources"
    );
    assert!(array_inserts(&app).is_empty());
}

#[test]
fn associative_no_keeps_separate_copies_made_at_once() {
    defaults::set_array_associative(false);
    let mut app = fresh_app();
    let (line, circle) = add_probe_drawing(&mut app);
    select(&mut app, &[line, circle]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYRECT"));
    defaults::set_array_associative(true);
    assert!(array_inserts(&app).is_empty(), "no array object");
    assert_eq!(
        entity_count(&app),
        2 + 2 * 11,
        "the two sources and eleven copies of each"
    );
    assert!(
        app.tabs[app.active_tab].active_cmd.is_none(),
        "no grip prompt for copies"
    );
}

#[test]
fn arraypolar_takes_the_centre_and_makes_six_items_at_once() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (line, circle) = add_probe_drawing(&mut app);
    select(&mut app, &[line, circle]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPOLAR"));
    assert!(prompt(&app)
        .unwrap()
        .contains("Specify center point of array"));
    feed(&mut app, &["0,0"]);

    let inserts = array_inserts(&app);
    assert_eq!(inserts.len(), 1);
    let record = app.tabs[i]
        .scene
        .associative_array(inserts[0])
        .expect("associative");
    assert_eq!(
        record.placements.len(),
        6,
        "AutoCAD's default: six items over 360 degrees"
    );
    assert!((record.anchor - DVec3::ZERO).length() <= 1e-9);
    assert!(prompt(&app).unwrap().contains("Select grip to edit array"));

    feed(&mut app, &["I", "4"]);
    let record = app.tabs[i]
        .scene
        .associative_array(inserts[0])
        .expect("still associative");
    assert_eq!(record.placements.len(), 4, "ITEMS regenerates the ring");
}

#[test]
fn arraypath_is_made_at_once_along_the_picked_path() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let mut source = Line::new();
    source.start = Vector3::new(0.0, 0.0, 0.0);
    source.end = Vector3::new(4.0, 0.0, 0.0);
    let source = app.tabs[i].scene.add_entity(EntityType::Line(source));
    let mut path = Line::new();
    path.start = Vector3::new(0.0, 20.0, 0.0);
    path.end = Vector3::new(30.0, 20.0, 0.0);
    let path = app.tabs[i].scene.add_entity(EntityType::Line(path));
    app.tabs[i].scene.fit_all();
    select(&mut app, &[source]);

    succeeds(&mut app, |a| a.run_command_line("ARRAYPATH"));
    assert!(prompt(&app).unwrap().contains("Select path curve"));
    succeeds(&mut app, |a| {
        a.feed_command(StepInput::EntityPick(path, DVec3::new(15.0, 20.0, 0.0)))
    });

    let inserts = array_inserts(&app);
    assert_eq!(inserts.len(), 1);
    let record = app.tabs[i]
        .scene
        .associative_array(inserts[0])
        .expect("associative");
    assert_eq!(record.placements.len(), 6, "six items at 1.5 x the width");
    assert!(
        (record.base - DVec3::new(0.0, 20.0, 0.0)).length() <= 1e-9,
        "the base is the path start"
    );
    assert!(
        record.anchor.length() <= 1e-9,
        "the INSERT sits at the origin, as AutoCAD keeps a path array"
    );
    assert!(
        app.tabs[i].scene.document.get_entity(path).is_some(),
        "the path stays where it is"
    );
    assert!(prompt(&app).unwrap().contains("Select grip to edit array"));
}

#[test]
fn an_arraypath_that_does_not_fit_is_refused_and_nothing_is_made() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let mut source = Line::new();
    source.start = Vector3::new(0.0, 0.0, 0.0);
    source.end = Vector3::new(1.0, 0.0, 0.0);
    let source = app.tabs[i].scene.add_entity(EntityType::Line(source));
    // Six items 1.5 apart need 7.5 along the path; this one is 5 long.
    let mut path = Line::new();
    path.start = Vector3::new(0.0, 20.0, 0.0);
    path.end = Vector3::new(5.0, 20.0, 0.0);
    let path = app.tabs[i].scene.add_entity(EntityType::Line(path));
    app.tabs[i].scene.fit_all();
    select(&mut app, &[source]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPATH"));
    refused(&mut app, "ARRAYPATH: the items do not fit along the path", |a| {
        a.feed_command(StepInput::EntityPick(path, DVec3::new(2.5, 20.0, 0.0)))
    });
    assert!(array_inserts(&app).is_empty(), "nothing is made");
    assert!(app.tabs[i].scene.document.get_entity(source).is_some());
}

#[test]
fn arrayedit_picks_the_array_and_offers_autocads_options() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (line, circle) = add_probe_drawing(&mut app);
    select(&mut app, &[line, circle]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPOLAR"));
    feed(&mut app, &["0,0", "X"]);
    let insert = array_inserts(&app)[0];

    succeeds(&mut app, |a| a.run_command_line("ARRAYEDIT"));
    assert!(prompt(&app).unwrap().contains("Select array"));
    succeeds(&mut app, |a| {
        a.feed_command(StepInput::EntityPick(insert, DVec3::new(18.0, 5.0, 0.0)))
    });
    assert!(
        prompt(&app).unwrap().contains(
            "[Source/REPlace/Base point/Items/Angle between/Fill angle/Rows/Levels/ROTate items/RESet/eXit]"
        ),
        "AutoCAD's ARRAYEDIT option list for a polar array"
    );
    feed(&mut app, &["I", "4"]);
    let record = app.tabs[i]
        .scene
        .associative_array(insert)
        .expect("still associative");
    assert_eq!(record.placements.len(), 4);
    feed(&mut app, &["X"]);
    assert!(app.tabs[i].active_cmd.is_none());
}

#[test]
fn arrayedit_refuses_an_object_that_is_not_an_array_and_the_pick_stays() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (line, _circle) = add_probe_drawing(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ARRAYEDIT"));
    refused(&mut app, "ARRAYEDIT: the object selected is not an associative array.", |a| {
        a.feed_command(StepInput::EntityPick(line, DVec3::new(5.0, 0.0, 0.0)))
    });
    assert!(
        prompt(&app).unwrap().contains("Select array"),
        "the pick stays"
    );
    assert!(
        app.tabs[i].scene.document.get_entity(line).is_some(),
        "the line is unchanged"
    );
}

#[test]
fn arrayedit_on_a_path_array_sets_rows_and_levels_as_autocad_does() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let mut source = Line::new();
    source.start = Vector3::new(0.0, 0.0, 0.0);
    source.end = Vector3::new(4.0, 0.0, 0.0);
    let source = app.tabs[i].scene.add_entity(EntityType::Line(source));
    let mut path = Line::new();
    path.start = Vector3::new(0.0, 20.0, 0.0);
    path.end = Vector3::new(30.0, 20.0, 0.0);
    let path = app.tabs[i].scene.add_entity(EntityType::Line(path));
    app.tabs[i].scene.fit_all();
    select(&mut app, &[source]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPATH"));
    succeeds(&mut app, |a| {
        a.feed_command(StepInput::EntityPick(path, DVec3::new(15.0, 20.0, 0.0)))
    });
    feed(&mut app, &["X"]);
    let insert = array_inserts(&app)[0];

    succeeds(&mut app, |a| a.run_command_line("ARRAYEDIT"));
    succeeds(&mut app, |a| {
        a.feed_command(StepInput::EntityPick(insert, DVec3::new(0.0, 10.0, 0.0)))
    });
    feed(&mut app, &["R", "2", "3", "0"]);
    let record = app.tabs[i]
        .scene
        .associative_array(insert)
        .expect("still associative");
    assert_eq!(record.placements.len(), 12, "six items in two rows");
    feed(&mut app, &["L", "2", "1"]);
    let record = app.tabs[i]
        .scene
        .associative_array(insert)
        .expect("still associative");
    assert_eq!(record.placements.len(), 24, "two levels too");
    assert!(
        prompt(&app).unwrap().contains("Enter an option"),
        "ARRAYEDIT keeps its prompt"
    );
}

#[test]
fn explode_of_an_associative_array_gives_the_items_as_objects_as_autocad_does() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (_line, _circle, insert) = make_probe_rect_array(&mut app);
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entity(insert, true);
    succeeds(&mut app, |a| a.run_command_line("EXPLODE"));

    assert!(array_inserts(&app).is_empty(), "the array object is gone");
    assert_eq!(
        entity_count(&app),
        24,
        "twelve items of a line and a circle each"
    );
    assert!(
        app.tabs[i]
            .scene
            .document
            .block_records
            .get("*U1")
            .is_none()
            && app.tabs[i]
                .scene
                .document
                .block_records
                .get("*U2")
                .is_none(),
        "the array's anonymous blocks leave the drawing"
    );
    // The circles sit at 15 apart by column and 12 apart by row, from (5,5).
    let mut expected = Vec::new();
    for c in 0..4 {
        for r in 0..3 {
            expected.push((5 + 15 * c, 5 + 12 * r));
        }
    }
    expected.sort();
    assert_eq!(circle_centres(&app), expected);

    // One undo brings the array back.
    app.automation_op(r#"{"op":"undo"}"#);
    assert_eq!(
        array_inserts(&app).len(),
        1,
        "the array is back after one undo"
    );
}

#[test]
fn explode_of_an_associative_array_leaves_no_block_marker_of_its_anonymous_blocks() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (_line, _circle, insert) = make_probe_rect_array(&mut app);
    let markers: Vec<_> = ["*U1", "*U2"]
        .iter()
        .flat_map(|name| {
            let record = app.tabs[i]
                .scene
                .document
                .block_records
                .get(name)
                .expect("the array's anonymous block");
            [record.block_entity_handle, record.block_end_handle]
        })
        .collect();
    for marker in &markers {
        assert!(app.tabs[i].scene.document.get_entity(*marker).is_some());
    }
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entity(insert, true);
    succeeds(&mut app, |a| a.run_command_line("EXPLODE"));

    assert!(array_inserts(&app).is_empty(), "the array object is gone");
    for marker in &markers {
        assert!(
            app.tabs[i].scene.document.get_entity(*marker).is_none(),
            "a BLOCK or ENDBLK marker of the array's anonymous block is left behind"
        );
    }
}

#[test]
fn list_of_an_associative_array_names_it_an_array_with_its_counts_and_spacings() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (_line, _circle, insert) = make_probe_rect_array(&mut app);
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entity(insert, true);
    succeeds(&mut app, |a| a.run_command_line("LIST"));
    let log = app.command_line.history_plain_text();
    assert!(log.contains("ARRAY"), "{log}");
    assert!(
        !log.contains("BLOCK REFERENCE"),
        "an array is not a block reference: {log}"
    );
    assert!(
        log.contains("Array type:") && log.contains("Rectangular"),
        "{log}"
    );
    assert!(log.contains("Number of columns:"), "{log}");
    assert!(
        log.contains("Column spacing:") && log.contains("15.0000"),
        "{log}"
    );
    assert!(
        log.contains("Number of rows:") && log.contains("Row spacing:"),
        "{log}"
    );
    assert!(log.contains("12.0000"), "{log}");
}

/// LIST of a path array names its Z direction: Z No made in ARRAYPATH is shown as
/// "Path", the default as "Maintained" (KN1-046).
#[test]
fn list_of_a_path_array_names_its_z_direction() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let mut source = Line::new();
    source.start = Vector3::new(0.0, 0.0, 0.0);
    source.end = Vector3::new(4.0, 0.0, 0.0);
    let source = app.tabs[i].scene.add_entity(EntityType::Line(source));
    let mut path = Line::new();
    path.start = Vector3::new(0.0, 20.0, 0.0);
    path.end = Vector3::new(30.0, 20.0, 0.0);
    let path = app.tabs[i].scene.add_entity(EntityType::Line(path));
    app.tabs[i].scene.fit_all();
    select(&mut app, &[source]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPATH"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("Z".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("N".to_string())));
    succeeds(&mut app, |a| {
        a.feed_command(StepInput::EntityPick(path, DVec3::new(15.0, 20.0, 0.0)))
    });
    let insert = array_inserts(&app)[0];
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entity(insert, true);
    succeeds(&mut app, |a| a.run_command_line("LIST"));
    let log = app.command_line.history_plain_text();
    let row = log
        .lines()
        .find(|line| line.contains("Z direction:"))
        .unwrap_or_default();
    assert!(row.contains("Path"), "{log}");
}

#[test]
fn setvar_arrayassociativity_zero_makes_separate_copies() {
    let mut app = fresh_app();
    let (line, circle) = add_probe_drawing(&mut app);
    succeeds(&mut app, |a| a.run_command_line("SETVAR ARRAYASSOCIATIVITY 0"));
    assert!(
        !defaults::get_array_associative(),
        "SETVAR turns associativity off"
    );
    select(&mut app, &[line, circle]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYRECT"));
    defaults::set_array_associative(true);
    assert!(
        array_inserts(&app).is_empty(),
        "no array object with ARRAYASSOCIATIVITY 0"
    );
    assert_eq!(entity_count(&app), 2 + 2 * 11, "copies of both sources");
    assert!(
        app.tabs[app.active_tab].active_cmd.is_none(),
        "the command ends at the copies"
    );
}

/// Sends the command line's text as the GUI does: the text, then a submit.
fn submit(app: &mut OpenCADStudio, text: &str) {
    app.command_line.input = text.to_string();
    let _ = app.update(crate::app::Message::CommandSubmit);
}

#[test]
fn an_empty_command_line_submit_takes_the_default_at_the_count_prompt() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (line, circle) = add_probe_drawing(&mut app);
    select(&mut app, &[line, circle]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYRECT"));
    let insert = array_inserts(&app)[0];
    submit(&mut app, "COU");
    assert!(
        prompt(&app).unwrap().contains("Enter number of rows"),
        "{:?}",
        prompt(&app)
    );
    submit(&mut app, "");
    assert!(
        prompt(&app).unwrap().contains("Enter number of columns"),
        "Enter takes the rows default and moves on: {:?}",
        prompt(&app)
    );
    submit(&mut app, "");
    assert!(
        prompt(&app).unwrap().contains("Select grip to edit array"),
        "{:?}",
        prompt(&app)
    );
    assert_eq!(
        app.tabs[i]
            .scene
            .associative_array(insert)
            .unwrap()
            .placements
            .len(),
        12
    );
}

/// The item at `location` of the array, in world coordinates.
fn item_world(app: &OpenCADStudio, insert: Handle, location: [i32; 3]) -> DVec3 {
    let record = app.tabs[app.active_tab]
        .scene
        .associative_array(insert)
        .expect("associative");
    let placement = record
        .placements
        .iter()
        .find(|placement| placement.location == location)
        .expect("the item is placed");
    record.anchor + placement.offset
}

/// Drags grip `grip_id` of the array at `insert` to `point`, through the
/// control route that releases the grip as a mouse drag does.
fn drag_grip(
    app: &mut OpenCADStudio,
    insert: Handle,
    grip_id: usize,
    point: DVec3,
) -> serde_json::Value {
    let i = app.active_tab;
    let request = serde_json::json!({
        "protocol": 1, "request_id": "t4b-grip", "op": "grip_drag",
        "document_id": app.tabs[i].id, "handle": format!("{:X}", insert.value()),
        "grip_id": grip_id, "point": [point.x, point.y, point.z]
    });
    app.automation_op(&request.to_string())
}

/// The world position of grip `grip_id` the array at `insert` shows.
fn grip_world(app: &OpenCADStudio, insert: Handle, grip_id: usize) -> DVec3 {
    let record = app.tabs[app.active_tab]
        .scene
        .associative_array(insert)
        .expect("associative");
    crate::modules::draw::modify::array_edit::array_grip_defs(&record, None)
        .into_iter()
        .find(|grip| grip.id == grip_id)
        .map(|grip| grip.world)
        .unwrap_or_else(|| panic!("grip {grip_id} is drawn"))
}

fn placed_items(app: &OpenCADStudio, insert: Handle) -> usize {
    app.tabs[app.active_tab]
        .scene
        .associative_array(insert)
        .expect("associative")
        .placements
        .len()
}

#[test]
fn rectangular_array_grips_sit_where_autocad_draws_them() {
    let mut app = fresh_app();
    let (_line, _circle, insert) = make_probe_rect_array(&mut app);
    let record = app.tabs[app.active_tab]
        .scene
        .associative_array(insert)
        .expect("associative");
    let ids: Vec<usize> = crate::modules::draw::modify::array_edit::array_grip_defs(&record, None)
        .iter()
        .map(|grip| grip.id)
        .collect();
    assert_eq!(
        ids,
        vec![0, 1, 2, 3, 4],
        "base, columns, rows, column and row spacing"
    );

    let step = item_world(&app, insert, [1, 0, 0]) - item_world(&app, insert, [0, 0, 0]);
    assert!(
        (grip_world(&app, insert, 0) - record.base).length() <= 1e-9,
        "base grip at the base point"
    );
    assert!(
        (grip_world(&app, insert, 1) - (record.base + step * 4.0)).length() <= 1e-9,
        "columns grip one step past the fourth column"
    );
    assert!(
        (grip_world(&app, insert, 3) - (record.base + step)).length() <= 1e-9,
        "column spacing grip on the second column"
    );
}

#[test]
fn dragging_the_columns_grip_regenerates_once_and_one_undo_takes_it_back() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (_line, _circle, insert) = make_probe_rect_array(&mut app);
    let step = item_world(&app, insert, [1, 0, 0]) - item_world(&app, insert, [0, 0, 0]);
    let base = grip_world(&app, insert, 0);

    let moved = drag_grip(&mut app, insert, 1, base + step * 6.0);
    assert_eq!(moved["ok"], true, "{moved}");
    assert_eq!(placed_items(&app, insert), 18, "six columns of three rows");
    assert!(matches!(
        app.tabs[i].scene.associative_array(insert).unwrap().params,
        crate::scene::array_assoc::ArrayParams::Rectangular { columns: 6, .. }
    ));

    app.automation_op(r#"{"op":"undo"}"#);
    assert_eq!(
        placed_items(&app, insert),
        12,
        "one undo takes the drag back"
    );
}

#[test]
fn dragging_the_base_grip_moves_the_whole_array_and_keeps_its_items() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (_line, _circle, insert) = make_probe_rect_array(&mut app);
    let before = app.tabs[i].scene.associative_array(insert).unwrap();
    let base = grip_world(&app, insert, 0);
    let first_item = item_world(&app, insert, [0, 0, 0]);

    let moved = drag_grip(&mut app, insert, 0, base + DVec3::new(100.0, 0.0, 0.0));
    assert_eq!(moved["ok"], true, "{moved}");

    let after = app.tabs[i].scene.associative_array(insert).unwrap();
    assert_eq!(
        after.placements.len(),
        before.placements.len(),
        "the same items"
    );
    assert!(
        (item_world(&app, insert, [0, 0, 0]) - (first_item + DVec3::new(100.0, 0.0, 0.0))).length()
            <= 1e-9,
        "the origin item moved by the drag"
    );
}

#[test]
fn a_grip_drag_past_the_item_limit_is_refused_and_leaves_no_undo_step() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (_line, _circle, insert) = make_probe_rect_array(&mut app);
    let step = item_world(&app, insert, [1, 0, 0]) - item_world(&app, insert, [0, 0, 0]);
    let base = grip_world(&app, insert, 0);

    drag_grip(&mut app, insert, 1, base + step * 200_000.0);

    assert_eq!(placed_items(&app, insert), 12, "the array is as it was");
    assert!(app.tabs[i].active_grip.is_none(), "the gesture ends");
    app.automation_op(r#"{"op":"undo"}"#);
    assert!(
        array_inserts(&app).is_empty(),
        "the only undo step left is the array's creation"
    );
}

#[test]
fn polar_items_grip_counts_to_the_item_it_is_dragged_to() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (line, circle) = add_probe_drawing(&mut app);
    select(&mut app, &[line, circle]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPOLAR"));
    feed(&mut app, &["0,0"]);
    let insert = array_inserts(&app)[0];
    let defs_ids: Vec<usize> = {
        let record = app.tabs[i].scene.associative_array(insert).unwrap();
        crate::modules::draw::modify::array_edit::array_grip_defs(&record, None)
            .iter()
            .map(|grip| grip.id)
            .collect()
    };
    assert_eq!(
        defs_ids,
        vec![0, 1],
        "a full turn shows the base and items grips only"
    );

    // The items grip sits on the sixth item; dragged onto the fourth it makes four.
    let fourth = item_world(&app, insert, [3, 0, 0]);
    let moved = drag_grip(&mut app, insert, 1, fourth);
    assert_eq!(moved["ok"], true, "{moved}");
    assert_eq!(
        placed_items(&app, insert),
        4,
        "dragged onto item four, the array has four items"
    );
}

#[test]
fn array_grip_menu_offers_stretch_and_the_option_the_grip_stands_for() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (_line, _circle, insert) = make_probe_rect_array(&mut app);
    let record = app.tabs[i]
        .scene
        .associative_array(insert)
        .expect("associative");
    let items = crate::modules::draw::modify::array_edit::array_grip_menu(&record, 1);
    let labels: Vec<&str> = items.iter().map(|item| item.label).collect();
    assert_eq!(
        labels,
        vec!["Stretch", "Columns"],
        "the columns grip's menu"
    );

    // Picking Columns at the grip prompt starts the columns prompt; nothing is
    // written until a value is given.
    app.grip_popup = Some(crate::app::GripPopup {
        handle: insert,
        grip_id: 1,
        anchor: iced::Point::ORIGIN,
        items,
        selected: 1,
        pinned: true,
    });
    let _ = app.on_grip_menu_pick(1);
    assert!(
        prompt(&app)
            .unwrap_or_default()
            .to_ascii_lowercase()
            .contains("column"),
        "the columns prompt is asked: {:?}",
        prompt(&app)
    );
    assert_eq!(
        placed_items(&app, insert),
        12,
        "the array waits for a value"
    );
}

#[test]
fn the_array_tab_shows_at_the_grip_prompt_and_its_fields_change_the_live_array() {
    use crate::modules::draw::modify::array_edit::{ArrayField, ArrayTabAction};
    let mut app = fresh_app();
    let i = app.active_tab;
    let (_line, _circle, insert) = make_probe_rect_array(&mut app);
    app.sync_array_tab();
    assert!(
        app.ribbon.array_tab_shown(),
        "the array waits at its grip prompt"
    );
    assert!(
        app.ribbon.array_tab_selected(),
        "the tab is selected as it appears"
    );
    assert!(
        app.ribbon
            .array_tab_values()
            .is_some_and(|tab| tab.creating && tab.columns == 4),
        "the tab shows the array's four columns"
    );

    // A typed count submitted in the Columns field makes six columns, as one step.
    let _ = app.update(crate::app::Message::RibbonArrayDraft(
        ArrayField::Columns,
        "6".into(),
    ));
    let _ = app.update(crate::app::Message::RibbonArraySubmit(ArrayField::Columns));
    assert_eq!(placed_items(&app, insert), 18, "six columns of three rows");
    app.sync_array_tab();
    assert!(
        app.ribbon
            .array_tab_values()
            .is_some_and(|tab| tab.columns == 6),
        "the tab follows the array"
    );

    // Between and Total stay consistent: a total of 75 over six columns is 15 apart.
    let _ = app.update(crate::app::Message::RibbonArrayDraft(
        ArrayField::ColumnTotal,
        "75".into(),
    ));
    let _ = app.update(crate::app::Message::RibbonArraySubmit(
        ArrayField::ColumnTotal,
    ));
    let record = app.tabs[i]
        .scene
        .associative_array(insert)
        .expect("associative");
    assert!(
        matches!(record.params, crate::scene::array_assoc::ArrayParams::Rectangular { column_spacing, .. } if (column_spacing - 15.0).abs() < 1e-9),
        "a total of 75 over six columns sets the spacing to 15"
    );

    // Close Array ends the command, keeps the array, and prints no cancel.
    let _ = app.update(crate::app::Message::RibbonArrayControl(
        ArrayTabAction::Close,
    ));
    app.sync_array_tab();
    assert!(app.tabs[i].active_cmd.is_none(), "the command ends");
    assert!(
        !app.ribbon.array_tab_shown(),
        "the tab goes with the command"
    );
    assert!(array_inserts(&app).len() == 1, "the array is kept");
    assert!(
        !app.command_line
            .history
            .iter()
            .any(|entry| entry.text.to_ascii_lowercase().contains("cancel")),
        "Close Array prints no cancel"
    );
}

#[test]
fn the_anonymous_blocks_reference_their_items_and_the_array_as_autocad_writes_them() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (_line, _circle, insert) = make_probe_rect_array(&mut app);
    let record = app.tabs[i]
        .scene
        .associative_array(insert)
        .expect("associative");
    let document = &app.tabs[i].scene.document;
    let sources = document
        .block_records
        .get(&record.source_block)
        .expect("the source block");
    assert_eq!(
        sources.insert_handles.len(),
        record.placements.len(),
        "the source block is referenced by each item INSERT"
    );
    let items = document
        .block_records
        .get(&record.item_block)
        .expect("the item block");
    assert_eq!(
        items.insert_handles,
        vec![insert],
        "the item block is referenced by the array"
    );
    assert!(
        items.scale_uniformly,
        "AutoCAD writes the item block scaled uniformly"
    );

    app.automation_op(r#"{"op":"undo"}"#);
    assert!(
        array_inserts(&app).is_empty(),
        "the array's creation is one undo step"
    );
}

/// Types `text` into an Array tab field and submits it, as the tab does.
fn tab_field(
    app: &mut OpenCADStudio,
    field: crate::modules::draw::modify::array_edit::ArrayField,
    text: &str,
) {
    let _ = app.update(crate::app::Message::RibbonArrayDraft(
        field,
        text.to_string(),
    ));
    let _ = app.update(crate::app::Message::RibbonArraySubmit(field));
}

fn last_messages(app: &OpenCADStudio, count: usize) -> String {
    app.command_line
        .history
        .iter()
        .rev()
        .take(count)
        .map(|entry| entry.text.clone())
        .collect::<Vec<_>>()
        .join(" | ")
}

#[test]
fn array_tab_totals_refuse_one_item_and_polar_fill_and_path_total_stay_consistent() {
    use crate::modules::draw::modify::array_edit::{ArrayField, ArrayTabAction, ArrayToggle};
    let mut app = fresh_app();
    let i = app.active_tab;
    let (_line, _circle, insert) = make_probe_rect_array(&mut app);

    // A total over one column has no spacing to set: refused, and the array keeps its columns.
    tab_field(&mut app, ArrayField::Columns, "1");
    tab_field(&mut app, ArrayField::ColumnTotal, "50");
    assert!(
        last_messages(&app, 2).contains("A total needs at least two items."),
        "a total over one column is refused: {}",
        last_messages(&app, 2)
    );
    assert!(matches!(
        app.tabs[i].scene.associative_array(insert).unwrap().params,
        crate::scene::array_assoc::ArrayParams::Rectangular { columns: 1, .. }
    ));
    let _ = app.update(crate::app::Message::RibbonArrayControl(
        ArrayTabAction::Close,
    ));
    assert!(array_inserts(&app).len() == 1, "Close keeps the array");

    // Polar: the Fill angle sets the items' total turn; Between follows the item count.
    let mut app = fresh_app();
    let i = app.active_tab;
    let (line, circle) = add_probe_drawing(&mut app);
    select(&mut app, &[line, circle]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPOLAR"));
    feed(&mut app, &["0,0"]);
    let insert = array_inserts(&app)[0];
    tab_field(&mut app, ArrayField::Fill, "180");
    let record = app.tabs[i].scene.associative_array(insert).unwrap();
    assert!(
        matches!(record.params, crate::scene::array_assoc::ArrayParams::Polar { fill_angle, .. } if (fill_angle - std::f64::consts::PI).abs() < 1e-9),
        "Fill 180 sets a half turn"
    );
    tab_field(&mut app, ArrayField::ItemBetween, "45");
    let record = app.tabs[i].scene.associative_array(insert).unwrap();
    assert!(
        matches!(record.params, crate::scene::array_assoc::ArrayParams::Polar { fill_angle, .. } if (fill_angle - (45f64.to_radians() * 5.0)).abs() < 1e-9),
        "Between 45 over six items fills 225 degrees"
    );
    let _ = app.update(crate::app::Message::RibbonArrayControl(
        ArrayTabAction::Toggle(ArrayToggle::RotateItems),
    ));
    let record = app.tabs[i].scene.associative_array(insert).unwrap();
    assert!(
        matches!(
            record.params,
            crate::scene::array_assoc::ArrayParams::Polar {
                rotate_items: false,
                ..
            }
        ),
        "Rotate Items toggles off"
    );
    let _ = app.update(crate::app::Message::RibbonArrayControl(
        ArrayTabAction::Toggle(ArrayToggle::Associative),
    ));
    assert!(
        last_messages(&app, 3).contains("separate objects"),
        "Associative No makes the items separate objects (PA1-012)"
    );
}

#[test]
fn array_tab_path_total_sets_the_spacing_over_the_items() {
    use crate::modules::draw::modify::array_edit::ArrayField;
    let mut app = fresh_app();
    let i = app.active_tab;
    let mut source = Line::new();
    source.start = Vector3::new(0.0, 0.0, 0.0);
    source.end = Vector3::new(4.0, 0.0, 0.0);
    let source = app.tabs[i].scene.add_entity(EntityType::Line(source));
    let mut path = Line::new();
    path.start = Vector3::new(0.0, 20.0, 0.0);
    path.end = Vector3::new(60.0, 20.0, 0.0);
    let path = app.tabs[i].scene.add_entity(EntityType::Line(path));
    app.tabs[i].scene.fit_all();
    select(&mut app, &[source]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPATH"));
    succeeds(&mut app, |a| {
        a.feed_command(StepInput::EntityPick(path, DVec3::new(30.0, 20.0, 0.0)))
    });
    let insert = array_inserts(&app)[0];
    // Six items spread over 50 units: the first and last items are 50 apart.
    tab_field(&mut app, ArrayField::ItemTotal, "50");
    let record = app.tabs[i].scene.associative_array(insert).unwrap();
    assert!(
        matches!(record.params, crate::scene::array_assoc::ArrayParams::Path { item_spacing, .. } if (item_spacing - 10.0).abs() < 1e-9),
        "a total of 50 over six items spaces them 10 apart"
    );
}

/// The AutoCAD case checked for ARRAYPATH: the circle of radius 1 at (2, 5)
/// beside a 30-long path from (0, 0) to (30, 0).
fn circle_and_long_path(app: &mut OpenCADStudio) -> (Handle, Handle) {
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.center = Vector3::new(2.0, 5.0, 0.0);
    circle.radius = 1.0;
    let source = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
    let mut path = Line::new();
    path.start = Vector3::new(0.0, 0.0, 0.0);
    path.end = Vector3::new(30.0, 0.0, 0.0);
    let path = app.tabs[i].scene.add_entity(EntityType::Line(path));
    app.tabs[i].scene.fit_all();
    (source, path)
}

/// The centres of the circles drawn for an associative array's items, sorted.
fn drawn_circle_centres(app: &OpenCADStudio, insert: Handle) -> Vec<(i64, i64)> {
    let i = app.active_tab;
    let record = app.tabs[i].scene.associative_array(insert).expect("associative");
    let mut centres: Vec<(i64, i64)> = crate::scene::array_assoc::exploded_array_pieces(
        &app.tabs[i].scene.document,
        &record,
    )
    .iter()
    .filter_map(|piece| match piece {
        EntityType::Circle(circle) => Some((
            circle.center.x.round() as i64,
            circle.center.y.round() as i64,
        )),
        _ => None,
    })
    .collect();
    centres.sort();
    centres
}

/// ARRAYPATH with Method Divide and four items, Associative No: the source stays
/// where it is and the items follow the path with the same offset from its start,
/// so the four centres are 10 apart. The keywords are typed before the path pick.
#[test]
fn arraypath_divide_with_associative_no_keeps_the_source_and_offsets_the_items() {
    let mut app = fresh_app();
    let (source, path) = circle_and_long_path(&mut app);
    defaults::set_array_associative(false);
    select(&mut app, &[source]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPATH"));
    feed(&mut app, &["M", "D", "I", "4"]);
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(path, DVec3::new(2.0, 0.0, 0.0))));
    defaults::set_array_associative(true);
    assert_eq!(
        circle_centres(&app),
        vec![(2, 5), (12, 5), (22, 5), (32, 5)],
        "the source and three copies offset along the path"
    );
}

/// The same ARRAYPATH as an associative array: the drawn items sit at the same
/// four centres, and the record keeps the Divide method and the four items.
#[test]
fn arraypath_divide_with_associative_yes_draws_the_items_where_the_copies_are() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (source, path) = circle_and_long_path(&mut app);
    select(&mut app, &[source]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPATH"));
    feed(&mut app, &["M", "D", "I", "4"]);
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(path, DVec3::new(2.0, 0.0, 0.0))));
    let insert = array_inserts(&app)[0];
    let record = app.tabs[i].scene.associative_array(insert).expect("associative");
    assert!(
        matches!(
            record.params,
            crate::scene::array_assoc::ArrayParams::Path { items: 4, divide: true, .. }
        ),
        "four divided items are recorded"
    );
    assert_eq!(
        drawn_circle_centres(&app, insert),
        vec![(2, 5), (12, 5), (22, 5), (32, 5)],
        "the items are drawn where the copies are"
    );
}

/// ARRAYEDIT on a divided path array: changing the count re-divides the path, so
/// six items sit 6 apart and the last one is at the path end.
#[test]
fn arrayedit_items_on_a_divided_path_array_redivide_the_path() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (source, path) = circle_and_long_path(&mut app);
    select(&mut app, &[source]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPATH"));
    feed(&mut app, &["M", "D", "I", "4"]);
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(path, DVec3::new(2.0, 0.0, 0.0))));
    let insert = array_inserts(&app)[0];
    succeeds(&mut app, |a| a.run_command_line("ARRAYEDIT"));
    succeeds(&mut app, |a| {
        a.feed_command(StepInput::EntityPick(insert, DVec3::new(0.0, 10.0, 0.0)))
    });
    feed(&mut app, &["I", "6"]);
    let record = app.tabs[i].scene.associative_array(insert).expect("still associative");
    assert!(
        matches!(
            record.params,
            crate::scene::array_assoc::ArrayParams::Path { items: 6, divide: true, item_spacing, .. }
                if (item_spacing - 6.0).abs() < 1e-9
        ),
        "six items over the 30-long path are 6 apart"
    );
    assert_eq!(
        drawn_circle_centres(&app, insert),
        vec![(2, 5), (8, 5), (14, 5), (20, 5), (26, 5), (32, 5)],
        "the last item sits at the path end"
    );
}

/// The turn of each item of a path array in item order, for row 0 and level 0.
fn path_item_turns(app: &OpenCADStudio, insert: Handle) -> Vec<f64> {
    let i = app.active_tab;
    let record = app.tabs[i]
        .scene
        .associative_array(insert)
        .expect("associative");
    let mut turns: Vec<(i32, f64)> = record
        .placements
        .iter()
        .filter(|placement| placement.location[1] == 0 && placement.location[2] == 0)
        .map(|placement| (placement.location[0], placement.rotation))
        .collect();
    turns.sort_by_key(|(item, _)| *item);
    turns.into_iter().map(|(_, turn)| turn).collect()
}

/// The item turns are the same as `expected` turn for turn, modulo a full turn.
fn assert_turns(actual: &[f64], expected: &[f64]) {
    let tau = std::f64::consts::TAU;
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for (turn, wanted) in actual.iter().zip(expected) {
        let difference = (turn - wanted).rem_euclid(tau);
        assert!(
            difference < 1e-9 || difference > tau - 1e-9,
            "turns {actual:?} expected {expected:?}"
        );
    }
}

/// The quarter arc of radius 10 about the origin, from 0 to 90 degrees, which runs
/// counter-clockwise from (10, 0) to (0, 10).
fn quarter_arc(app: &mut OpenCADStudio) -> Handle {
    let i = app.active_tab;
    let mut arc = codec::entities::Arc::new();
    arc.center = Vector3::new(0.0, 0.0, 0.0);
    arc.radius = 10.0;
    arc.start_angle = 0.0;
    arc.end_angle = std::f64::consts::FRAC_PI_2;
    app.tabs[i].scene.add_entity(EntityType::Arc(arc))
}

/// The grip Tangent direction Normal, on a path array made by ARRAYPATH along the
/// +X line. The creation keeps the items unturned, since the tangent is the start
/// heading; Normal turns each item a quarter turn to 270 degrees, the turn the
/// AutoCAD fixture's path array stores for Tangent direction 1.5708 (items at 270
/// degrees on a +X path).
#[test]
fn arrayedit_tangent_normal_turns_every_item_a_quarter_turn_from_the_path() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (source, path) = circle_and_long_path(&mut app);
    select(&mut app, &[source]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPATH"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(path, DVec3::new(2.0, 0.0, 0.0))));
    let insert = array_inserts(&app)[0];
    assert_turns(&path_item_turns(&app, insert), &[0.0; 6]);

    succeeds(&mut app, |a| a.run_command_line("ARRAYEDIT"));
    succeeds(&mut app, |a| {
        a.feed_command(StepInput::EntityPick(insert, DVec3::new(0.0, 10.0, 0.0)))
    });
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    assert!(
        prompt(&app)
            .is_some_and(|text| text
                .contains("Specify first point of tangent direction vector or [Normal]:")),
        "{:?}",
        prompt(&app)
    );
    succeeds(&mut app, |a| a.feed_active_cmd("N"));

    assert_turns(
        &path_item_turns(&app, insert),
        &[-std::f64::consts::FRAC_PI_2; 6],
    );
    let record = app.tabs[i]
        .scene
        .associative_array(insert)
        .expect("still associative");
    match record.params {
        crate::scene::array_assoc::ArrayParams::Path {
            tangent, items: 6, ..
        } => assert!(
            (tangent - std::f64::consts::FRAC_PI_2).abs() < 1e-9,
            "tangent {tangent}"
        ),
        other => panic!("a path array expected: {other:?}"),
    }
}

/// Two points of the tangent direction orient the items to the vector relative to
/// the path start. On the quarter arc the path heading turns from 90 to 180 degrees,
/// so with the tangent along +X each item keeps its path heading. Items every 5 along
/// the arc are then placed by an Items edit, which keeps the tangent.
#[test]
fn arrayedit_tangent_two_points_orients_items_along_a_curved_path_through_items() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.center = Vector3::new(2.0, 5.0, 0.0);
    circle.radius = 1.0;
    let source = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
    let arc = quarter_arc(&mut app);
    app.tabs[i].scene.fit_all();
    select(&mut app, &[source]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPATH"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(arc, DVec3::new(10.0, 0.0, 0.0))));
    let insert = array_inserts(&app)[0];

    succeeds(&mut app, |a| a.run_command_line("ARRAYEDIT"));
    succeeds(&mut app, |a| {
        a.feed_command(StepInput::EntityPick(insert, DVec3::new(0.0, 0.0, 0.0)))
    });
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 0.0, 0.0))));
    assert!(
        prompt(&app)
            .is_some_and(|text| text.contains("Specify second point of tangent direction vector:")),
        "{:?}",
        prompt(&app)
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(1.0, 0.0, 0.0))));
    // The tangent along +X is angle 0, so each item turns by its heading.
    succeeds(&mut app, |a| a.feed_active_cmd("I"));
    succeeds(&mut app, |a| a.feed_active_cmd("5"));
    succeeds(&mut app, |a| a.feed_active_cmd("4"));

    // Items at arc lengths 0, 5, 10 and 15 on radius 10 have path headings of 90,
    // 118.6, 147.3 and 175.9 degrees, and the tangent is 0.
    let expected: Vec<f64> = [0.0, 5.0, 10.0, 15.0]
        .iter()
        .map(|distance| std::f64::consts::FRAC_PI_2 + distance / 10.0)
        .collect();
    assert_turns(&path_item_turns(&app, insert), &expected);
}

/// ARRAYEDIT Items on a path array asks the spacing first, reports the most items
/// the spacing fits, then asks the count, which Fill entire path answers with that
/// maximum. Spacing 10 on a 50-unit path fits six items.
#[test]
fn arrayedit_items_asks_spacing_then_reports_the_maximum_then_fills_the_path() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.center = Vector3::new(2.0, 5.0, 0.0);
    circle.radius = 1.0;
    let source = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
    let mut path = Line::new();
    path.start = Vector3::new(0.0, 0.0, 0.0);
    path.end = Vector3::new(50.0, 0.0, 0.0);
    let path = app.tabs[i].scene.add_entity(EntityType::Line(path));
    app.tabs[i].scene.fit_all();
    select(&mut app, &[source]);
    succeeds(&mut app, |a| a.run_command_line("ARRAYPATH"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(path, DVec3::new(2.0, 0.0, 0.0))));
    let insert = array_inserts(&app)[0];

    succeeds(&mut app, |a| a.run_command_line("ARRAYEDIT"));
    succeeds(&mut app, |a| {
        a.feed_command(StepInput::EntityPick(insert, DVec3::new(0.0, 10.0, 0.0)))
    });
    succeeds(&mut app, |a| a.feed_active_cmd("I"));
    assert!(
        prompt(&app).is_some_and(|text| text
            .contains("Specify the distance between items along path or [Expression] <3.0000>:")),
        "{:?}",
        prompt(&app)
    );
    succeeds(&mut app, |a| a.feed_active_cmd("E"));
    assert_eq!(prompt(&app).as_deref(), Some("Enter an expression:"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("5*2".to_string())));
    assert!(
        last_messages(&app, 3).contains("Maximum items = 6"),
        "{}",
        last_messages(&app, 3)
    );
    assert!(
        prompt(&app)
            .is_some_and(|text| text
                .contains("Specify number of items or [Fill entire path/Expression] <6>:")),
        "{:?}",
        prompt(&app)
    );
    succeeds(&mut app, |a| a.feed_active_cmd("E"));
    assert_eq!(prompt(&app).as_deref(), Some("Enter an expression:"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("2*2".to_string())));
    // 5*2 sets spacing 10; 2*2 sets four items without changing that spacing.
    assert!(matches!(app.tabs[i].scene.associative_array(insert).unwrap().params,
        crate::scene::array_assoc::ArrayParams::Path { items: 4, item_spacing: 10.0, .. }));
    feed(&mut app, &["I", "", "F"]);

    let record = app.tabs[i]
        .scene
        .associative_array(insert)
        .expect("still associative");
    assert!(
        matches!(
            record.params,
            crate::scene::array_assoc::ArrayParams::Path { items: 6, item_spacing, .. }
                if (item_spacing - 10.0).abs() < 1e-9
        ),
        "{:?}",
        record.params
    );
    assert_eq!(path_item_turns(&app, insert).len(), 6);
}
