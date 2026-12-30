//! H5 item 1: pattern line data is f64 from the .pat text to the saved DXF. The
//! decimals of a pattern line family reach the group codes exactly: 53 the angle
//! (degrees), 43/44 the base point, 45/46 the offset, 49 the dash lengths. A HATCH
//! typed token by token writes them; the DXF text is read back as group pairs.

use crate::app::OpenCADStudio;
use crate::app::test_outcome::{refused, reply_ok, succeeds};
use crate::command::StepInput;
use crate::scene::model::hatch_patterns::test_guard::SearchPathGuard;
use codec::entities::Circle;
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

fn add_circle(app: &mut OpenCADStudio, centre: (f64, f64), radius: f64) -> Handle {
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.center = Vector3::new(centre.0, centre.1, 0.0);
    circle.radius = radius;
    let handle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
    app.tabs[i].scene.fit_all();
    handle
}

fn pick(app: &mut OpenCADStudio, x: f64, y: f64) {
    succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(x, y, 0.0))));
}

fn enter(app: &mut OpenCADStudio) {
    succeeds(app, |a| a.feed_command(StepInput::Enter));
}

/// The drawing as DXF text, written by the codec's DXF writer.
fn saved_dxf_text(app: &OpenCADStudio) -> String {
    let doc = &app.tabs[app.active_tab].scene.document;
    let bytes = codec::DxfWriter::new(doc)
        .write_to_vec()
        .expect("the drawing writes to DXF");
    String::from_utf8(bytes).expect("DXF text is UTF-8")
}

/// The DXF text as (group code, value) pairs in file order.
fn group_pairs(text: &str) -> Vec<(i32, String)> {
    let lines: Vec<&str> = text.lines().collect();
    lines
        .chunks(2)
        .filter(|pair| pair.len() == 2)
        .filter_map(|pair| Some((pair[0].trim().parse::<i32>().ok()?, pair[1].trim().to_string())))
        .collect()
}

/// The pattern-definition groups of the first HATCH that names `pattern`, from its
/// line count (78) to the seed points: the codes 53, 43, 44, 45, 46, 79 and 49 in order.
/// The HATCH is searched for by its entity code (0), so a linetype of the same name
/// in the TABLES section is not taken.
fn pattern_definition_groups(text: &str, pattern: &str) -> Vec<(i32, String)> {
    let pairs = group_pairs(text);
    let hatch_at = pairs
        .iter()
        .position(|(code, value)| *code == 0 && value == "HATCH")
        .expect("the drawing holds a HATCH entity");
    let name_at = pairs[hatch_at..]
        .iter()
        .position(|(code, value)| *code == 2 && value == pattern)
        .map(|offset| hatch_at + offset)
        .expect("the hatch names its pattern in the DXF");
    let start = pairs[name_at..]
        .iter()
        .position(|(code, _)| *code == 78)
        .map(|offset| name_at + offset)
        .expect("the hatch writes its pattern line count");
    pairs[start..]
        .iter()
        .skip(1)
        .take_while(|(code, _)| *code != 98 && *code != 0)
        .filter(|(code, _)| matches!(*code, 53 | 43 | 44 | 45 | 46 | 79 | 49))
        .cloned()
        .collect()
}

/// HATCH typed one token at a time, with the pattern, scale and angle answered and the
/// boundary's internal point picked.
fn hatch_with_pattern(pattern: &str, scale: &str, angle: &str) -> OpenCADStudio {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd(pattern));
    succeeds(&mut app, |a| a.feed_active_cmd(scale));
    succeeds(&mut app, |a| a.feed_active_cmd(angle));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    app
}

fn value(text: &str) -> f64 {
    text.parse::<f64>().expect("a DXF real value")
}

/// The hatches of the active drawing, as the DXF entities.
fn hatches(app: &OpenCADStudio) -> Vec<codec::entities::Hatch> {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(hatch.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn iso_pattern_line_decimals_reach_the_dxf_codes_exactly() {
    // The catalog file's ISO02W100 line is `0, 0,0, 0,5, 12,-3`: angle 0, base 0,0,
    // offset 0,5, dashes 12 and -3. Those decimals are written unchanged.
    let app = hatch_with_pattern("ISO02W100", "1", "0");
    let groups = pattern_definition_groups(&saved_dxf_text(&app), "ISO02W100");
    let codes: Vec<i32> = groups.iter().map(|(code, _)| *code).collect();
    assert_eq!(codes, vec![53, 43, 44, 45, 46, 79, 49, 49]);
    let values: Vec<f64> = groups.iter().map(|(_, text)| value(text)).collect();
    assert_eq!(values, vec![0.0, 0.0, 0.0, 0.0, 5.0, 2.0, 12.0, -3.0]);
}

#[test]
fn rotated_pattern_line_offset_is_the_world_offset_of_the_pat_decimals() {
    // ANSI31 is `45, 0,0, 0,3.175`. The DXF offset is the world vector of that step:
    // 45 = -3.175 sin 45 and 46 = 3.175 cos 45, exact to double precision.
    let app = hatch_with_pattern("ANSI31", "1", "0");
    let groups = pattern_definition_groups(&saved_dxf_text(&app), "ANSI31");
    let codes: Vec<i32> = groups.iter().map(|(code, _)| *code).collect();
    assert_eq!(codes, vec![53, 43, 44, 45, 46, 79]);
    let angle = value(&groups[0].1);
    assert_eq!(angle, 45.0);
    let (sin, cos) = 45.0_f64.to_radians().sin_cos();
    let offset_x = value(&groups[3].1);
    let offset_y = value(&groups[4].1);
    assert!((offset_x - (-3.175 * sin)).abs() < 1.0e-12, "offset x {offset_x}");
    assert!((offset_y - (3.175 * cos)).abs() < 1.0e-12, "offset y {offset_y}");
}

// ── Custom .pat patterns ──────────────────────────────────────────────────

/// A scratch folder holding MYGRID.pat: two families, the second with dashes.
fn grid_folder(tag: &str) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("h5-grid-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("scratch folder");
    std::fs::write(
        folder.join("MYGRID.pat"),
        "*MYGRID,H5 grid (two families)\n0, 0.25,0.5, 0,7.125\n90, 0,0, 0,7.125, 2.5,-1.25\n",
    )
    .expect("write MYGRID.pat");
    folder
}

/// The lines of a hatch's pattern as DXF stores them, for comparing two hatches.
fn stored_lines(hatch: &codec::entities::Hatch) -> Vec<(f64, f64, f64, f64, f64, Vec<f64>)> {
    hatch
        .pattern
        .lines
        .iter()
        .map(|line| {
            (
                line.angle,
                line.base_point.x,
                line.base_point.y,
                line.offset.x,
                line.offset.y,
                line.dash_lengths.clone(),
            )
        })
        .collect()
}

/// HATCH with the custom pattern MYGRID typed, its scale and angle answered, and the
/// boundary's internal point picked.
fn hatch_with_custom_grid(app: &mut OpenCADStudio) {
    succeeds(app, |a| a.run_command_line("HATCH"));
    succeeds(app, |a| a.feed_active_cmd("P"));
    succeeds(app, |a| a.feed_active_cmd("MYGRID"));
    succeeds(app, |a| a.feed_active_cmd("1"));
    succeeds(app, |a| a.feed_active_cmd("0"));
    pick(app, 0.0, 0.0);
    enter(app);
}

/// The command-line texts reported since `before` entries were in the history.
fn reported_since(app: &OpenCADStudio, before: usize) -> Vec<String> {
    app.command_line.history[before..]
        .iter()
        .map(|entry| entry.text.clone())
        .collect()
}

#[test]
fn typed_custom_pattern_is_stored_as_custom_with_its_decimal_lines() {
    let _guard = SearchPathGuard::acquire();
    let folder = grid_folder("typed");
    let mut app = fresh_app();
    crate::scene::model::hatch_patterns::set_search_path(&folder.display().to_string());
    add_circle(&mut app, (0.0, 0.0), 50.0);
    hatch_with_custom_grid(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "one custom hatch is committed; history {:?}", reported_since(&app, 0));
    let hatch = &committed[0];
    assert_eq!(hatch.pattern.name, "MYGRID");
    assert_eq!(
        hatch.pattern_type,
        codec::entities::HatchPatternType::Custom,
        "a custom pattern is pattern type 2, as AutoCAD writes it"
    );
    assert_eq!(
        stored_lines(hatch),
        vec![
            (0.0, 0.0, 0.0, 0.0, 7.125, vec![]),
            // AutoCAD stores the same rounding: cos 90 degrees is not exactly zero.
            (90.0_f64.to_radians(), 0.0, 0.0, -7.125, 7.125 * 90.0_f64.to_radians().cos(), vec![2.5, -1.25]),
        ],
        "the file's decimals are the stored lines"
    );
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn custom_hatch_reopens_without_its_file_and_draws_the_same() {
    let _guard = SearchPathGuard::acquire();
    let folder = grid_folder("reopen");
    let mut app = fresh_app();
    crate::scene::model::hatch_patterns::set_search_path(&folder.display().to_string());
    add_circle(&mut app, (0.0, 0.0), 50.0);
    hatch_with_custom_grid(&mut app);
    let i = app.active_tab;
    let drawn = app.tabs[i]
        .scene
        .hatches
        .values()
        .next()
        .expect("the custom hatch is drawn")
        .pattern_raster();
    assert!(!drawn.segments.is_empty(), "the custom pattern draws lines");
    let bytes = codec::DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .expect("write DXF");

    // The file is gone before the drawing is opened again.
    let _ = std::fs::remove_dir_all(&folder);
    let doc = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    let reread: Vec<codec::entities::Hatch> = doc
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(hatch.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(reread.len(), 1, "one hatch after the reopen");
    assert_eq!(reread[0].pattern_type, codec::entities::HatchPatternType::Custom);
    assert_eq!(stored_lines(&reread[0]), stored_lines(&hatches(&app)[0]));

    let mut scene = crate::scene::Scene::new();
    scene.add_entity(EntityType::Hatch(reread[0].clone()));
    scene.populate_hatches_from_document();
    let reopened = scene
        .hatches
        .values()
        .next()
        .expect("the reopened hatch is drawn")
        .pattern_raster();
    assert_eq!(reopened.segments, drawn.segments, "the same lines without the file");
}

#[test]
fn a_name_with_no_file_is_unknown_and_nothing_is_hatched() {
    let _guard = SearchPathGuard::acquire();
    let folder = grid_folder("unknown");
    let mut app = fresh_app();
    crate::scene::model::hatch_patterns::set_search_path(&folder.display().to_string());
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    let before = app.command_line.history.len();
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    refused(&mut app, "Unknown hatch pattern \"NOSUCHGRID\".", |a| a.feed_active_cmd("NOSUCHGRID"));
    let reported = reported_since(&app, before).join("\n");
    assert!(reported.contains("Unknown hatch pattern \"NOSUCHGRID\""), "reported: {reported}");
    assert!(hatches(&app).is_empty(), "no hatch is made");
    let _ = std::fs::remove_dir_all(&folder);
}

/// The ribbon's Custom type starts the custom pattern the way typing `P MYGRID` does, and the
/// Hatch Creation panel shows the Custom type with that pattern.
#[test]
fn ribbon_custom_type_starts_the_custom_pattern_as_typing_it_does() {
    use crate::app::Message;
    use crate::modules::draw::draw::hatch::panel::{HatchControl, HatchType};

    let _guard = SearchPathGuard::acquire();
    let folder = grid_folder("ribbon");

    // Choosing Custom from the Type list, then picking the boundary.
    let mut by_control = fresh_app();
    add_circle(&mut by_control, (0.0, 0.0), 50.0);
    crate::scene::model::hatch_patterns::set_search_path(&folder.display().to_string());
    succeeds(&mut by_control, |a| a.run_command_line("HATCH"));
    let _ = by_control.update(Message::HatchPanelControl(HatchControl::Type(HatchType::Custom)));
    let panel = by_control
        .ribbon
        .hatch_panel()
        .cloned()
        .expect("the Hatch Creation tab is showing");
    assert_eq!(panel.kind, HatchType::Custom, "the Type list shows Custom");
    assert_eq!(panel.pattern, "MYGRID", "the first custom pattern is the one started");
    pick(&mut by_control, 0.0, 0.0);
    enter(&mut by_control);

    // Typing the same answers.
    let mut by_typing = fresh_app();
    crate::scene::model::hatch_patterns::set_search_path(&folder.display().to_string());
    add_circle(&mut by_typing, (0.0, 0.0), 50.0);
    succeeds(&mut by_typing, |a| a.run_command_line("HATCH"));
    succeeds(&mut by_typing, |a| a.feed_active_cmd("P"));
    succeeds(&mut by_typing, |a| a.feed_active_cmd("MYGRID"));
    // Enter twice keeps the scale and the angle, as the Type control's keys do.
    for _ in 0..2 {
        let _ = by_typing.update(Message::CommandInput(String::new()));
        let _ = by_typing.update(Message::CommandSubmit);
    }
    pick(&mut by_typing, 0.0, 0.0);
    enter(&mut by_typing);

    let control = hatches(&by_control);
    let typed = hatches(&by_typing);
    assert_eq!(control.len(), 1, "one hatch by the control");
    assert_eq!(stored_lines(&control[0]), stored_lines(&typed[0]), "the same lines");
    assert_eq!(control[0].pattern_type, codec::entities::HatchPatternType::Custom);
    let _ = std::fs::remove_dir_all(&folder);
}

/// The Properties grid lists the custom patterns after the built-in ones, and the path the
/// Options page sets is the one the settings keep.
#[test]
fn the_properties_grid_lists_custom_patterns_and_the_path_is_kept_in_settings() {
    use crate::app::Message;

    let _guard = SearchPathGuard::acquire();
    let folder = grid_folder("settings");
    let mut app = fresh_app();
    let _ = app.update(Message::HatchPatternPathChanged(folder.display().to_string()));
    assert_eq!(
        app.current_settings().hatch_pattern_path,
        folder.display().to_string(),
        "the path the Options page sets is kept in the settings"
    );
    let names: Vec<String> = crate::ui::properties::filtered_hatch_patterns("MYGRID")
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    assert_eq!(names, vec!["MYGRID".to_string()]);
    let all: Vec<String> = crate::ui::properties::filtered_hatch_patterns("")
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    assert_eq!(all.last().map(String::as_str), Some("MYGRID"), "the Custom group comes last");
    let _ = std::fs::remove_dir_all(&folder);
}

// ── EXPLODE of a hatch ────────────────────────────────────────────────────

/// The LINE objects of the active drawing: (start, end, layer, colour).
fn lines_of(app: &OpenCADStudio) -> Vec<([f64; 2], [f64; 2], String, codec::types::Color)> {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Line(line) => Some((
                [line.start.x, line.start.y],
                [line.end.x, line.end.y],
                line.common.layer.clone(),
                line.common.color.clone(),
            )),
            _ => None,
        })
        .collect()
}

/// HATCH with the pattern typed, its scale and angle answered, and the boundary picked. The
/// new hatch is the selection, as HATCH leaves it.
fn hatch_with_pattern_typed(app: &mut OpenCADStudio, pattern: &str, scale: &str) {
    succeeds(app, |a| a.run_command_line("HATCH"));
    succeeds(app, |a| a.feed_active_cmd("P"));
    succeeds(app, |a| a.feed_active_cmd(pattern));
    succeeds(app, |a| a.feed_active_cmd(scale));
    succeeds(app, |a| a.feed_active_cmd("0"));
    pick(app, 0.0, 0.0);
    enter(app);
}

/// Whether two points agree to 1e-4, which is the precision AutoCAD's LIST prints.
fn near_listed(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 1.0e-4 && (a[1] - b[1]).abs() < 1.0e-4
}

#[test]
fn exploding_an_ansi31_hatch_writes_the_pattern_lines_as_autocad_does() {
    // AutoCAD (probe h5-explode-pattern): 31 LINEs on the hatch's layer, the circle unchanged,
    // the hatch gone. Its first LINE is (22.9089, -44.4430) to (44.4430, -22.9089).
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    hatch_with_pattern_typed(&mut app, "ANSI31", "1");
    explode_selected_hatches(&mut app);
    assert!(hatches(&app).is_empty(), "the hatch is gone");
    let lines = lines_of(&app);
    assert_eq!(lines.len(), 31, "AutoCAD writes 31 pattern lines for ANSI31 in a circle of 50");
    for (start, end, layer, _) in &lines {
        assert_eq!(layer, "0", "the lines sit on the hatch's layer");
        // Every line is clipped to the circle: both ends are on it, and the lines run at 45°.
        assert!((start[0].hypot(start[1]) - 50.0).abs() < 1.0e-9, "start on the circle");
        assert!((end[0].hypot(end[1]) - 50.0).abs() < 1.0e-9, "end on the circle");
        let (dx, dy) = (end[0] - start[0], end[1] - start[1]);
        assert!((dx.abs() - dy.abs()).abs() < 1.0e-9, "a 45 degree line");
    }
    assert!(
        lines.iter().any(|(s, e, _, _)| {
            near_listed(*s, [22.9089, -44.4430]) && near_listed(*e, [44.4430, -22.9089])
        }),
        "AutoCAD's first line is one of them"
    );
}

#[test]
fn exploding_an_iso_dashed_hatch_writes_each_dash_as_autocad_does() {
    // AutoCAD (probe h5-explode-iso): ACAD_ISO02W100 at scale 1 gives 120 LINEs, dashes of 12
    // and gaps of 3 on lines 5 apart. The dash at y -45 runs from x 15.0000 to 21.7945 (the
    // circle's edge), the whole dash from 0 to 12; the dash at y -35 runs from 30 to 35.7071.
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    hatch_with_pattern_typed(&mut app, "ISO02W100", "1");
    explode_selected_hatches(&mut app);
    let lines = lines_of(&app);
    assert_eq!(lines.len(), 120, "one LINE per dash, as AutoCAD writes them");
    let listed = |x0: f64, y0: f64, x1: f64, y1: f64| {
        lines
            .iter()
            .any(|(s, e, _, _)| near_listed(*s, [x0, y0]) && near_listed(*e, [x1, y1]))
    };
    assert!(listed(15.0, -45.0, 21.7945, -45.0), "the edge dash at y -45");
    assert!(listed(0.0, -45.0, 12.0, -45.0), "a whole dash at y -45");
    assert!(listed(30.0, -35.0, 35.7071, -35.0), "the edge dash at y -35");
}

#[test]
fn a_solid_or_gradient_hatch_is_refused_with_autocads_message_and_stays() {
    let cases: [(&str, Vec<&str>); 2] = [
        ("solid", vec!["S"]),
        ("gradient", vec!["G", "GR_LINEAR", "0,0", "10,10", "Yes"]),
    ];
    for (label, tokens) in cases {
        let mut app = fresh_app();
        add_circle(&mut app, (0.0, 0.0), 50.0);
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        succeeds(&mut app, |a| a.feed_active_cmd("P"));
        for token in tokens {
            succeeds(&mut app, |a| a.feed_active_cmd(token));
        }
        pick(&mut app, 0.0, 0.0);
        enter(&mut app);
        assert_eq!(hatches(&app).len(), 1, "{label}: the hatch is made");
        let undo_before = app.tabs[app.active_tab].history.undo_stack.len();
        let before = reported_since(&app, 0).len();
        select_all_hatches(&mut app);
        refused(&mut app, "Cannot explode HATCH", |a| a.run_command_line("EXPLODE"));
        assert_eq!(hatches(&app).len(), 1, "{label}: the hatch stays");
        assert!(lines_of(&app).is_empty(), "{label}: no lines are written");
        assert_eq!(app.tabs[app.active_tab].history.undo_stack.len(), undo_before, "{label}: no undo step");
        let reported = reported_since(&app, before).join("\n");
        assert!(reported.contains("Cannot explode HATCH"), "{label}: reported {reported}");
    }
}

#[test]
fn exploded_lines_keep_the_hatch_colour_and_one_undo_takes_the_explode_back() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("ANSI31"));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    succeeds(&mut app, |a| a.feed_active_cmd("0"));
    // COlor asks the colour, then the background, which Enter keeps as none.
    succeeds(&mut app, |a| a.feed_active_cmd("CO"));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    enter(&mut app);
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let hatch_layer = hatches(&app)[0].common.layer.clone();
    explode_selected_hatches(&mut app);
    let lines = lines_of(&app);
    assert_eq!(lines.len(), 31);
    assert!(
        lines.iter().all(|(_, _, layer, colour)| {
            layer == &hatch_layer && *colour == codec::types::Color::Index(1)
        }),
        "the lines take the hatch's layer and its explicit red"
    );

    let _ = app.update(crate::app::Message::Undo);
    assert!(lines_of(&app).is_empty(), "one undo removes the lines");
    assert_eq!(hatches(&app).len(), 1, "and brings the hatch back");
}

#[test]
fn a_pattern_made_only_of_dots_is_refused_and_the_hatch_stays() {
    let _guard = SearchPathGuard::acquire();
    // A custom pattern whose line is only dots: zero-length dashes with no spacing, so no period
    // to walk. EXPLODE says so and changes nothing.
    let folder = std::env::temp_dir().join(format!("h5-dots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("scratch folder");
    std::fs::write(folder.join("ONLYDOTS.pat"), "*ONLYDOTS,dots only\n0, 0,0, 0,5, 0\n")
        .expect("write");
    let mut app = fresh_app();
    crate::scene::model::hatch_patterns::set_search_path(&folder.display().to_string());
    add_circle(&mut app, (0.0, 0.0), 50.0);
    hatch_with_pattern_typed(&mut app, "ONLYDOTS", "1");
    assert_eq!(hatches(&app).len(), 1, "the dotted hatch is made");
    let before = reported_since(&app, 0).len();
    select_all_hatches(&mut app);
    refused(&mut app, "EXPLODE of a pattern made only of dots is not supported yet.", |a| {
        a.run_command_line("EXPLODE")
    });
    assert_eq!(hatches(&app).len(), 1, "the hatch stays");
    assert!(lines_of(&app).is_empty());
    let reported = reported_since(&app, before).join("\n");
    assert!(reported.contains("made only of dots"), "reported: {reported}");
    let _ = std::fs::remove_dir_all(&folder);
}

/// Selects every hatch of the drawing.
fn select_all_hatches(app: &mut OpenCADStudio) {
    let i = app.active_tab;
    let handles: Vec<Handle> = app.tabs[i]
        .scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(hatch.common.handle),
            _ => None,
        })
        .collect();
    app.tabs[i].scene.select_entities(&handles);
}

/// Selects every hatch of the drawing and runs EXPLODE on the selection.
fn explode_selected_hatches(app: &mut OpenCADStudio) {
    select_all_hatches(app);
    succeeds(app, |a| a.run_command_line("EXPLODE"));
}

// ── AutoCAD's ACAD_ISO names (round 2, item 1) ───────────────────────────

/// The DXF text with the HATCH entity's pattern name changed from `from` to `to`, as a drawing
/// AutoCAD made names it. Only the hatch's own name is changed, not the linetype of the same name.
fn hatch_named_in_dxf(text: &str, from: &str, to: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut in_hatch = false;
    for index in 0..lines.len() {
        let code = lines[index].trim().to_string();
        let value = lines
            .get(index + 1)
            .map(|line| line.trim().to_string())
            .unwrap_or_default();
        if code == "0" && value == "HATCH" {
            in_hatch = true;
            continue;
        }
        if in_hatch && code == "2" && value == from {
            lines[index + 1] = to.to_string();
            return lines.join("\n") + "\n";
        }
    }
    panic!("the DXF holds a HATCH named {from}");
}

/// The hatch's pattern name as LIST prints it, after selecting the hatch.
fn listed_pattern_name(app: &mut OpenCADStudio) -> String {
    let i = app.active_tab;
    let handles: Vec<Handle> = app.tabs[i]
        .scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(hatch.common.handle),
            _ => None,
        })
        .collect();
    app.tabs[i].scene.select_entities(&handles);
    let before = app.command_line.history.len();
    succeeds(app, |a| a.run_command_line("LIST"));
    let log = reported_since(app, before).join("\n");
    log.lines()
        .find_map(|line| line.split("Hatch pattern ").nth(1).map(|rest| rest.trim().to_string()))
        .unwrap_or_else(|| panic!("LIST names the pattern: {log}"))
}

#[test]
fn an_autocad_named_iso_hatch_opens_draws_lists_and_saves_under_its_name() {
    // The same hatch as TYREX makes it, for the drawing and for the reference lines.
    let mut made = fresh_app();
    add_circle(&mut made, (0.0, 0.0), 50.0);
    hatch_with_pattern_typed(&mut made, "ISO03W100", "1");
    let made_text = saved_dxf_text(&made);
    let reference = made.tabs[made.active_tab]
        .scene
        .hatches
        .values()
        .next()
        .expect("the reference hatch is drawn")
        .pattern_raster();
    assert!(!reference.segments.is_empty(), "the reference draws lines");

    // The drawing as AutoCAD names it, opened through the application.
    let text = hatch_named_in_dxf(&made_text, "ISO03W100", "ACAD_ISO03W100");
    let folder = std::env::temp_dir().join(format!("h5-acad-iso-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("scratch folder");
    let file = folder.join("autocad-iso.dxf");
    std::fs::write(&file, text).expect("write the DXF");
    let mut app = fresh_app();
    reply_ok(&app.automation_op(
        &serde_json::json!({"op": "open", "path": file.display().to_string()}).to_string(),
    ));

    let stored = hatches(&app);
    assert_eq!(stored.len(), 1, "the hatch opens");
    assert_eq!(stored[0].pattern.name, "ACAD_ISO03W100", "the drawing keeps the name");
    let drawn = app.tabs[app.active_tab]
        .scene
        .hatches
        .values()
        .next()
        .expect("the hatch draws")
        .pattern_raster();
    assert_eq!(drawn.segments, reference.segments, "it draws the ISO03W100 lines");
    assert_eq!(listed_pattern_name(&mut app), "ACAD_ISO03W100", "LIST names the pattern");

    // Saved again, the name is still the AutoCAD one.
    let saved = saved_dxf_text(&app);
    let groups = pattern_definition_groups(&saved, "ACAD_ISO03W100");
    assert!(!groups.is_empty(), "the saved hatch keeps its name and lines");
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_typed_acad_iso_name_is_stored_as_typed_with_the_same_lines() {
    let mut typed = fresh_app();
    add_circle(&mut typed, (0.0, 0.0), 50.0);
    hatch_with_pattern_typed(&mut typed, "ACAD_ISO02W100", "1");
    let mut tyrex = fresh_app();
    add_circle(&mut tyrex, (0.0, 0.0), 50.0);
    hatch_with_pattern_typed(&mut tyrex, "ISO02W100", "1");

    let named = hatches(&typed);
    assert_eq!(named.len(), 1, "the hatch is made");
    assert_eq!(named[0].pattern.name, "ACAD_ISO02W100", "stored as typed");
    assert_eq!(
        named[0].pattern_type,
        codec::entities::HatchPatternType::Predefined,
        "a built-in pattern, not a custom one"
    );
    assert_eq!(stored_lines(&named[0]), stored_lines(&hatches(&tyrex)[0]), "the same lines");
    assert_eq!(listed_pattern_name(&mut typed), "ACAD_ISO02W100");
}

#[test]
fn an_acad_iso_hatch_with_no_stored_lines_draws_its_catalog_pattern() {
    let mut made = fresh_app();
    add_circle(&mut made, (0.0, 0.0), 50.0);
    hatch_with_pattern_typed(&mut made, "ISO03W100", "1");
    let mut hatch = hatches(&made)[0].clone();
    hatch.pattern.lines.clear();
    hatch.pattern.name = "ACAD_ISO03W100".to_string();

    let mut scene = crate::scene::Scene::new();
    scene.add_entity(EntityType::Hatch(hatch));
    scene.populate_hatches_from_document();
    let model = scene.hatches.values().next().expect("the hatch is drawn");
    let families = match &model.pattern {
        crate::scene::model::hatch_model::HatchPattern::Pattern(families) => families.len(),
        _ => 0,
    };
    let catalog = crate::scene::model::hatch_patterns::find("ISO03W100")
        .expect("ISO03W100 is built in");
    let expected = match &catalog.gpu {
        crate::scene::model::hatch_model::HatchPattern::Pattern(families) => families.len(),
        _ => 0,
    };
    assert!(expected > 0 && families == expected, "the catalog's lines are drawn");
    assert!(!model.pattern_raster().segments.is_empty(), "and they clip to the boundary");
}

// ── Dotted patterns (round 2, item 2) ─────────────────────────────────────

/// Where AutoCAD writes the dots of DOTS at scale 1 in a circle of radius 5 (probe
/// h5-explode-dots2): 33 zero-length LINEs, listed by LIST at four decimals.
const AUTOCAD_DOTS_IN_CIRCLE_5: [(f64, f64); 33] = [
    (-0.7937, -4.7625),
    (0.7938, -4.7625),
    (-3.1750, -3.1750),
    (-1.5875, -3.1750),
    (0.0000, -3.1750),
    (1.5875, -3.1750),
    (3.1750, -3.1750),
    (-3.9688, -1.5875),
    (-2.3813, -1.5875),
    (-0.7937, -1.5875),
    (0.7938, -1.5875),
    (2.3813, -1.5875),
    (3.9688, -1.5875),
    (-4.7625, 0.0000),
    (-3.1750, 0.0000),
    (-1.5875, 0.0000),
    (0.0000, 0.0000),
    (1.5875, 0.0000),
    (3.1750, 0.0000),
    (4.7625, 0.0000),
    (-3.9688, 1.5875),
    (-2.3813, 1.5875),
    (-0.7937, 1.5875),
    (0.7938, 1.5875),
    (2.3813, 1.5875),
    (3.9688, 1.5875),
    (-3.1750, 3.1750),
    (-1.5875, 3.1750),
    (0.0000, 3.1750),
    (1.5875, 3.1750),
    (3.1750, 3.1750),
    (-0.7937, 4.7625),
    (0.7938, 4.7625),
];

#[test]
fn exploding_a_dotted_hatch_writes_a_zero_length_line_at_each_dot_as_autocad_does() {
    // AutoCAD (probe h5-explode-dots2): every dot is a LINE of length 0 on the hatch's layer.
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 5.0);
    hatch_with_pattern_typed(&mut app, "DOTS", "1");
    explode_selected_hatches(&mut app);
    assert!(hatches(&app).is_empty(), "the hatch is gone");
    let lines = lines_of(&app);
    assert_eq!(lines.len(), AUTOCAD_DOTS_IN_CIRCLE_5.len(), "one LINE per dot");
    assert!(lines.iter().all(|(start, end, _, _)| start == end), "each dot has no length");
    for (x, y) in AUTOCAD_DOTS_IN_CIRCLE_5 {
        assert!(
            lines.iter().any(|(start, _, _, _)| {
                (start[0] - x).abs() < 1.0e-3 && (start[1] - y).abs() < 1.0e-3
            }),
            "AutoCAD has a dot at ({x}, {y})"
        );
    }
}

#[test]
fn exploding_an_ar_sand_hatch_writes_its_dots_as_autocad_does() {
    // AutoCAD (probe h5-explode-sand2): AR-SAND at scale 1 in a circle of radius 5 gives two
    // zero-length LINEs, both at the origin, where two of its families have a dot at their base.
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 5.0);
    hatch_with_pattern_typed(&mut app, "AR-SAND", "1");
    explode_selected_hatches(&mut app);
    let lines = lines_of(&app);
    assert_eq!(lines.len(), 2, "AutoCAD writes two dots here");
    for (start, end, _, _) in &lines {
        assert_eq!(start, end, "a dot has no length");
        assert!(start[0].abs() < 1.0e-9 && start[1].abs() < 1.0e-9, "at the origin: {start:?}");
    }
}
