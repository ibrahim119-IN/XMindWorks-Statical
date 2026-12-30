//! T6-L2 LAYOUT command, driven token by token through the command driver:
//! AutoCAD's prompts and messages, copy with its clipped viewport, the DXF
//! round trip, SAveas and template import.
use super::t6l2_layout_tests::{app_with_units, history, layout, layout_names, layout_viewports};
use super::OpenCADStudio;
use crate::command::StepInput;
use codec::entities::{Circle, Viewport};
use codec::objects::ObjectType;
use codec::types::Vector3;
use codec::EntityType;

/// Starts LAYOUT and types `tokens`, one at a time; an empty token is Enter.
fn layout_command(app: &mut OpenCADStudio, tokens: &[&str]) {
    let task = app.dispatch_command("LAYOUT");
    app.drive_headless_task(task).unwrap();
    for token in tokens {
        let task = if token.is_empty() {
            app.feed_command(StepInput::Enter)
        } else {
            app.feed_active_cmd(token)
        };
        app.drive_headless_task(task).unwrap();
    }
}

#[test]
fn layout_command_new_copy_rename_and_delete_report_as_autocad_does() {
    let mut app = app_with_units(4);

    layout_command(&mut app, &["N", "T6L2A"]);
    assert!(layout_names(&app).contains(&"T6L2A".to_string()));
    assert!(
        app.tabs[app.active_tab].active_cmd.is_none(),
        "the command ends after its answer"
    );

    // Enter at the copy name takes AutoCAD's default, "<name> (2)".
    layout_command(&mut app, &["C", "T6L2A", ""]);
    assert!(layout_names(&app).contains(&"T6L2A (2)".to_string()));
    assert!(
        history(&app).contains("Layout \"T6L2A\" copied to \"T6L2A (2)\"."),
        "{}",
        history(&app)
    );

    layout_command(&mut app, &["R", "T6L2A (2)", "T6L2B"]);
    assert!(
        history(&app).contains("Layout \"T6L2A (2)\" renamed to \"T6L2B\"."),
        "{}",
        history(&app)
    );
    assert!(layout_names(&app).contains(&"T6L2B".to_string()));

    layout_command(&mut app, &["D", "T6L2B"]);
    assert!(
        history(&app).contains("Layout \"T6L2B\" deleted."),
        "{}",
        history(&app)
    );
    assert!(!layout_names(&app).contains(&"T6L2B".to_string()));

    layout_command(&mut app, &["?"]);
    assert!(history(&app).contains("Active Layouts:"));
    assert!(
        history(&app).contains("Layout: T6L2A         Block name: *Paper_Space"),
        "{}",
        history(&app)
    );
}

#[test]
fn layout_command_refusals_use_autocads_messages_and_change_nothing() {
    let mut app = app_with_units(4);
    layout_command(&mut app, &["N", "T6L2A"]);
    layout_command(&mut app, &["N", "T6L2F"]);
    let before = layout_names(&app);
    let undo_before = app.tabs[app.active_tab].history.undo_stack.len();

    layout_command(&mut app, &["C", "NoSuch", "X"]);
    assert!(history(&app).contains("Layout \"NoSuch\" does not exist."));
    layout_command(&mut app, &["D", "Model"]);
    assert!(history(&app).contains("May not delete Model tab."));
    layout_command(&mut app, &["D", "NoSuch"]);
    assert!(history(&app).contains("Cannot find layout \"NoSuch\", nothing deleted."));
    layout_command(&mut app, &["R", "Model", "Zed"]);
    assert!(history(&app).contains("May not rename Model Tab."));
    layout_command(&mut app, &["R", "NoSuch", "Zed"]);
    assert!(history(&app).contains("Layout \"NoSuch\" does not exist."));
    layout_command(&mut app, &["S", "NoSuch"]);
    assert!(history(&app).contains("Cannot find layout \"NoSuch\"."));
    layout_command(&mut app, &["C", "T6L2A", "T6L2F"]);
    assert!(
        history(&app).contains("Layout \"T6L2F\" already exists, not copied."),
        "{}",
        history(&app)
    );
    layout_command(&mut app, &["R", "T6L2A", "T6L2F"]);
    assert!(
        history(&app).contains("Layout \"T6L2F\" already exists, not renamed."),
        "{}",
        history(&app)
    );

    assert_eq!(
        layout_names(&app),
        before,
        "refused requests change no layout"
    );
    assert_eq!(
        app.tabs[app.active_tab].history.undo_stack.len(),
        undo_before
    );
}

#[test]
fn layout_command_new_with_a_taken_name_creates_nothing() {
    let mut app = app_with_units(4);
    layout_command(&mut app, &["N", "T6L2A"]);
    let before = layout_names(&app);
    layout_command(&mut app, &["N", "T6L2A"]);
    layout_command(&mut app, &["N", "Model"]);
    assert_eq!(layout_names(&app), before);
}

#[test]
fn layout_command_set_makes_the_named_layout_current() {
    let mut app = app_with_units(4);
    layout_command(&mut app, &["N", "T6L2A"]);
    layout_command(&mut app, &["S", "T6L2A"]);
    assert_eq!(app.tabs[app.active_tab].scene.current_layout, "T6L2A");
    layout_command(&mut app, &["S", "Model"]);
    assert_eq!(app.tabs[app.active_tab].scene.current_layout, "Model");
}

/// Adds a circle and a viewport clipped by it to the paper layout `name`.
fn add_clipped_viewport(app: &mut OpenCADStudio, name: &str, radius: f64) -> codec::Handle {
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.center = Vector3::new(40.0, 40.0, 0.0);
    circle.radius = radius;
    let boundary = app.tabs[i]
        .scene
        .document
        .add_entity_to_layout(EntityType::Circle(circle), name)
        .unwrap();
    let mut viewport = Viewport::new();
    viewport.id = 2;
    viewport.center = Vector3::new(40.0, 40.0, 0.0);
    viewport.width = 2.0 * radius;
    viewport.height = 2.0 * radius;
    viewport.clip_boundary_handle = boundary;
    viewport.status.non_rectangular_clipping = true;
    app.tabs[i]
        .scene
        .document
        .add_entity_to_layout(EntityType::Viewport(viewport), name)
        .unwrap();
    boundary
}

/// A copy keeps its viewport's non-rectangular clip: the boundary is a copy of
/// the source's boundary, owned by the copied layout.
#[test]
fn copying_a_layout_copies_its_clipped_viewport_with_its_own_boundary() {
    let mut app = app_with_units(4);
    layout_command(&mut app, &["N", "T6L2A"]);
    let boundary = add_clipped_viewport(&mut app, "T6L2A", 20.0);
    layout_command(&mut app, &["C", "T6L2A", "T6L2COPY"]);

    let i = app.active_tab;
    let scene = &app.tabs[i].scene;
    let copy_block = layout(scene, "T6L2COPY").block_record;
    let source_block = layout(scene, "T6L2A").block_record;
    assert_ne!(copy_block, source_block);
    // Every viewport of the source is copied (the default one LAYOUTCREATEVIEWPORT
    // gave the layout, and the clipped one); the sheet itself is not.
    let source_count = layout_viewports(scene, "T6L2A")
        .iter()
        .filter(|vp| vp.id > 1)
        .count();
    let copied: Vec<&Viewport> = layout_viewports(scene, "T6L2COPY")
        .into_iter()
        .filter(|vp| vp.id > 1)
        .collect();
    assert_eq!(
        copied.len(),
        source_count,
        "the copy has every viewport of the source"
    );
    let clipped: Vec<&&Viewport> = copied
        .iter()
        .filter(|vp| vp.status.non_rectangular_clipping)
        .collect();
    assert_eq!(clipped.len(), 1, "the clipped viewport stays clipped");
    let clip = clipped[0].clip_boundary_handle;
    assert!(
        !clip.is_null() && clip != boundary,
        "the copy has its own boundary"
    );
    let owner = scene
        .document
        .get_entity(clip)
        .unwrap()
        .common()
        .owner_handle;
    assert_eq!(
        owner, copy_block,
        "the copied boundary lives in the copied layout"
    );
    assert_eq!(
        layout_viewports(scene, "T6L2A")
            .iter()
            .filter(|vp| vp.id > 1)
            .count(),
        source_count,
        "the source keeps its viewports"
    );
}

#[test]
fn a_copied_clipped_layout_survives_a_dxf_round_trip() {
    let mut app = app_with_units(4);
    layout_command(&mut app, &["N", "T6L2A"]);
    add_clipped_viewport(&mut app, "T6L2A", 15.0);
    layout_command(&mut app, &["C", "T6L2A", "T6L2COPY"]);

    let path = crate::test_temp::TempPath::new("t6l2-layout-copy-roundtrip.dxf");
    crate::io::save(&app.tabs[app.active_tab].scene.document, &path).expect("DXF written");
    let reloaded = crate::io::load_file(&path).expect("DXF read");
    let _ = std::fs::remove_file(&path);

    let copy_block = reloaded
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::Layout(layout) if layout.name == "T6L2COPY" => Some(layout.block_record),
            _ => None,
        })
        .expect("the copied layout is in the file");
    let clipped: Vec<&Viewport> = reloaded
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Viewport(vp) if vp.common.owner_handle == copy_block && vp.id > 1 => {
                Some(vp)
            }
            _ => None,
        })
        .collect();
    assert!(!clipped.is_empty(), "the copied viewports are in the file");
    let clipped: Vec<&Viewport> = clipped
        .into_iter()
        .filter(|vp| vp.status.non_rectangular_clipping)
        .collect();
    assert_eq!(
        clipped.len(),
        1,
        "the clipped viewport survives the round trip"
    );
    let clip = reloaded
        .get_entity(clipped[0].clip_boundary_handle)
        .expect("the boundary is in the file");
    assert_eq!(clip.common().owner_handle, copy_block);
}

#[test]
fn saveas_writes_a_template_that_template_import_reads_back() {
    let mut app = app_with_units(4);
    layout_command(&mut app, &["N", "T6L2A"]);
    let path = crate::test_temp::TempPath::new("t6l2-layout-template.dwt");
    let _ = std::fs::remove_file(&path);
    let file = path.to_string_lossy().into_owned();
    layout_command(&mut app, &["SA", "T6L2A", &file]);
    assert!(path.exists(), "the template is written");

    // Import into a fresh drawing: the layout arrives with its page setup.
    let mut other = app_with_units(4);
    layout_command(&mut other, &["T", &file, "T6L2A"]);
    assert!(layout_names(&other).contains(&"T6L2A".to_string()));
    let copied = layout(&other.tabs[other.active_tab].scene, "T6L2A");
    assert_eq!(copied.paper_size, "ISO_A4_(210.00_x_297.00_MM)");

    // The same name again takes the default new name in front, as AutoCAD does.
    layout_command(&mut other, &["T", &file, "T6L2A"]);
    let names = layout_names(&other);
    // This drawing holds Layout1, so the default new name is Layout2.
    assert!(names.contains(&"Layout2-T6L2A".to_string()), "{names:?}");

    // A name the template does not hold is reported, and the prompt asks again.
    layout_command(&mut other, &["T", &file, "Nope"]);
    assert!(history(&other).contains(&format!(
        "The specified layout(s) were not found in {file}."
    )));
    assert!(
        other.tabs[other.active_tab].active_cmd.is_some(),
        "the import prompt is still open"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn template_names_question_lists_the_templates_layouts() {
    let mut app = app_with_units(4);
    layout_command(&mut app, &["N", "T6L2A"]);
    let path = crate::test_temp::TempPath::new("t6l2-layout-list.dwt");
    let file = path.to_string_lossy().into_owned();
    layout_command(&mut app, &["SA", "T6L2A", &file]);
    layout_command(&mut app, &["T", &file, "?"]);
    assert!(
        history(&app).contains("Layout(s) in drawing:"),
        "{}",
        history(&app)
    );
    assert!(history(&app).contains("T6L2A"));
    let _ = std::fs::remove_file(&path);
}

/// Types the answers of a LAYOUT prompt that is already open, one at a time.
fn feed_layout_answers(app: &mut OpenCADStudio, tokens: &[&str]) {
    for token in tokens {
        let task = app.feed_active_cmd(token);
        app.drive_headless_task(task).unwrap();
    }
}

/// Asserts that no two paper layouts share a name, ignoring case.
fn assert_layout_names_unique(app: &OpenCADStudio, label: &str) {
    let names = layout_names(app);
    for (index, name) in names.iter().enumerate() {
        assert!(
            !names[index + 1..]
                .iter()
                .any(|other| other.eq_ignore_ascii_case(name)),
            "{label}: layout names {names:?} repeat {name} ignoring case"
        );
    }
    assert!(
        !history(app).contains("already exists"),
        "{label}: {}",
        history(app)
    );
    assert!(
        !history(app).contains("Failed to create"),
        "{label}: {}",
        history(app)
    );
}

/// Deleting the first of two layouts frees its block name and tab position.
/// Every route that creates a layout must then succeed: the LAYOUT New prompt,
/// the layout tab's plus, the Layout Manager's New, LAYOUT Copy, and a layout
/// read from a template.
#[test]
fn every_layout_route_creates_after_the_first_of_two_is_deleted() {
    let mut template_source = app_with_units(4);
    layout_command(&mut template_source, &["N", "T6TPL"]);
    let template =
        std::env::temp_dir().join(format!("t6l2-cmd-template-{}.dwg", std::process::id()));
    crate::io::save(
        &template_source.tabs[template_source.active_tab]
            .scene
            .document,
        &template,
    )
    .expect("the template is written");

    type Route = fn(&mut OpenCADStudio, &std::path::Path);
    let routes: [(&str, Route); 5] = [
        ("LAYOUT New", |app, _| {
            layout_command(app, &["N", "T6L2NEW"])
        }),
        ("tab plus", |app, _| {
            let _ = app.update(super::Message::LayoutCreate);
        }),
        ("Layout Manager New", |app, _| {
            let _ = app.update(super::Message::LayoutManagerNew);
        }),
        ("LAYOUT Copy", |app, _| {
            layout_command(app, &["C", "T6L2B", "T6L2COPY"])
        }),
        ("template", |app, path| {
            let _ = app.update(super::Message::LayoutFromTemplatePicked(Some(
                path.to_path_buf(),
            )));
            feed_layout_answers(app, &["T6TPL"]);
        }),
    ];
    for (label, create) in routes {
        let mut app = app_with_units(4);
        layout_command(&mut app, &["N", "T6L2A"]);
        layout_command(&mut app, &["N", "T6L2B"]);
        layout_command(&mut app, &["D", "T6L2A"]);
        assert!(!layout_names(&app).contains(&"T6L2A".to_string()));
        let before = layout_names(&app).len();

        create(&mut app, &template);

        assert_eq!(
            layout_names(&app).len(),
            before + 1,
            "{label} creates one layout after the first was deleted: {:?}\n{}",
            layout_names(&app),
            history(&app)
        );
        assert_layout_names_unique(&app, label);
    }
    let _ = std::fs::remove_file(&template);
}

/// A name taken in another case is taken: the tab plus and the Layout Manager's
/// New skip it, rather than creating a second layout whose name differs only
/// by case.
#[test]
fn new_layouts_skip_a_name_taken_in_another_case() {
    // A new drawing has Model and Layout1. The tab plus names its layout
    // Layout<count>, here Layout3, so a layout typed as "layout3" is the
    // collision it must skip.
    let mut app = app_with_units(4);
    layout_command(&mut app, &["N", "layout3"]);
    let before = layout_names(&app).len();
    let _ = app.update(super::Message::LayoutCreate);
    assert_eq!(
        layout_names(&app).len(),
        before + 1,
        "{:?}\n{}",
        layout_names(&app),
        history(&app)
    );
    assert_layout_names_unique(&app, "tab plus");

    // Layout1 exists, so the Layout Manager's next name is Layout2.
    let mut app = app_with_units(4);
    layout_command(&mut app, &["N", "layout2"]);
    let before = layout_names(&app).len();
    let _ = app.update(super::Message::LayoutManagerNew);
    assert_eq!(
        layout_names(&app).len(),
        before + 1,
        "{:?}\n{}",
        layout_names(&app),
        history(&app)
    );
    assert_layout_names_unique(&app, "Layout Manager New");
}

/// Renaming in the Layout Manager cannot take another layout's name, in the
/// same case or another. Renaming a layout to another case of its own name is
/// allowed.
#[test]
fn layout_manager_rename_refuses_a_name_taken_in_any_case() {
    let mut app = app_with_units(4);
    layout_command(&mut app, &["N", "T6L2A"]);
    layout_command(&mut app, &["N", "T6L2B"]);

    for taken in ["T6L2B", "t6l2b"] {
        let _ = app.update(super::Message::LayoutManagerSelect("T6L2A".to_string()));
        let _ = app.update(super::Message::LayoutManagerRenameBuf(taken.to_string()));
        let _ = app.update(super::Message::LayoutManagerRenameCommit);
        assert_eq!(
            layout_names(&app)
                .iter()
                .filter(|n| n.eq_ignore_ascii_case("T6L2B"))
                .count(),
            1,
            "renaming to {taken} must not repeat T6L2B: {:?}",
            layout_names(&app)
        );
        assert!(layout_names(&app).contains(&"T6L2A".to_string()));
    }

    let _ = app.update(super::Message::LayoutManagerSelect("T6L2A".to_string()));
    let _ = app.update(super::Message::LayoutManagerRenameBuf("t6l2a".to_string()));
    let _ = app.update(super::Message::LayoutManagerRenameCommit);
    assert!(
        layout_names(&app).contains(&"t6l2a".to_string()),
        "{:?}\n{}",
        layout_names(&app),
        history(&app)
    );
    assert_layout_names_unique(&app, "rename");
}
