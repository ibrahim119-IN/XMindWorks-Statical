//! T6-L2b: viewport identity after a DWG load. DWG keeps no viewport ids, so
//! every paper layout's viewports are numbered on load (the layout's overall
//! viewport is 1, the others follow in entity order), not only the active
//! layout's. Driven through the app's own open, layout and command owners.
use super::t6l2_layout_tests::{app_with_units, history};
use super::{Message, OpenCADStudio};
use crate::command::StepInput;
use codec::entities::Viewport;
use codec::objects::ObjectType;
use codec::{CadDocument, EntityType};

fn feed(app: &mut OpenCADStudio, tokens: &[&str]) {
    for token in tokens {
        let task = if token.is_empty() {
            app.feed_command(StepInput::Enter)
        } else {
            app.feed_active_cmd(token)
        };
        app.drive_headless_task(task).unwrap();
    }
}

fn run(app: &mut OpenCADStudio, command: &str, tokens: &[&str]) {
    let task = app.dispatch_command(command);
    app.drive_headless_task(task).unwrap();
    feed(app, tokens);
}

fn paper_layout(app: &mut OpenCADStudio, name: &str) {
    run(app, "LAYOUT", &["N", name]);
    run(app, "LAYOUT", &["S", name]);
}

/// The layout named `name` in `document`.
fn layout_in<'a>(document: &'a CadDocument, name: &str) -> &'a codec::objects::Layout {
    document
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::Layout(layout) if layout.name == name => Some(layout),
            _ => None,
        })
        .unwrap_or_else(|| panic!("layout {name} is in the file"))
}

/// The ids of the viewports a layout holds in `document`, in id order.
fn ids_in(document: &CadDocument, name: &str) -> Vec<i16> {
    let block = layout_in(document, name).block_record;
    let mut ids: Vec<i16> = document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Viewport(vp) if vp.common.owner_handle == block => Some(vp.id),
            _ => None,
        })
        .collect();
    ids.sort();
    ids
}

/// Two paper layouts with viewports: `T6LBA` has an arrangement of two on top of
/// its own default one, `T6LBB` a single drawn window. The drawing is saved as a
/// DWG named `name` in the temp directory, and that path is returned.
fn two_layouts_saved_as_dwg(name: &str) -> crate::test_temp::TempPath {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6LBA");
    run(&mut app, "MVIEW", &["2", "H", "0,0", "200,100"]);
    paper_layout(&mut app, "T6LBB");
    run(&mut app, "MVIEW", &["0,0", "100,80"]);
    let path = crate::test_temp::TempPath::new(name);
    crate::io::save(&app.tabs[app.active_tab].scene.document, &path).expect("DWG written");
    path
}

#[test]
fn dwg_load_numbers_the_viewports_of_every_paper_layout() {
    let path = two_layouts_saved_as_dwg("t6l2b-two-layouts.dwg");
    let reloaded = crate::io::load_file(&path).expect("DWG read");
    let _ = std::fs::remove_file(&path);

    // The sheet is 1, the layout's own default viewport 2, then the drawn ones.
    assert_eq!(ids_in(&reloaded, "T6LBA"), vec![1, 2, 3, 4]);
    assert_eq!(ids_in(&reloaded, "T6LBB"), vec![1, 2, 3]);
}

#[test]
fn the_sheet_of_each_layout_keeps_id_one_after_a_dwg_load() {
    let path = two_layouts_saved_as_dwg("t6l2b-sheet-ids.dwg");
    let reloaded = crate::io::load_file(&path).expect("DWG read");
    let _ = std::fs::remove_file(&path);

    for name in ["T6LBA", "T6LBB"] {
        let sheet = layout_in(&reloaded, name).viewport;
        let stored = reloaded
            .get_entity(sheet)
            .and_then(|entity| match entity {
                EntityType::Viewport(vp) => Some(vp.id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("the sheet of {name} is a viewport"));
        assert_eq!(stored, 1, "{name}");
    }
}

#[test]
fn vports_question_lists_the_viewports_of_a_layout_that_was_not_active_at_load() {
    let path = two_layouts_saved_as_dwg("t6l2b-vports-list.dwg");
    let reloaded = crate::io::load_file(&path).expect("DWG read");
    let _ = std::fs::remove_file(&path);
    // The loaded drawing replaces the test drawing in its tab. Before the fix the
    // layouts other than the one active at load carried no viewport ids, so their
    // listing found none; LAYOUT S makes T6LBA current and VPORTS ? lists it.
    let mut app = app_with_units(4);
    let i = app.active_tab;
    app.tabs[i].scene.document = reloaded;
    app.tabs[i].scene.bump_layout_epoch();
    app.tabs[i].scene.bump_geometry();
    // The tab switch is the layout tab's own message (the same one a click sends).
    let task = app.update(Message::LayoutSwitch("T6LBA".to_string()));
    app.drive_headless_task(task).unwrap();
    run(&mut app, "VPORTS ?", &[]);
    assert!(
        history(&app).contains("3 viewport(s) in layout \"T6LBA\":"),
        "{}",
        history(&app)
    );
    assert!(
        !history(&app).contains("No viewports."),
        "{}",
        history(&app)
    );
}

#[test]
fn the_arranged_viewports_keep_their_geometry_across_a_dwg_load() {
    let path = two_layouts_saved_as_dwg("t6l2b-geometry.dwg");
    let reloaded = crate::io::load_file(&path).expect("DWG read");
    let _ = std::fs::remove_file(&path);
    let block = layout_in(&reloaded, "T6LBA").block_record;
    let mut arranged: Vec<Viewport> = reloaded
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Viewport(vp) if vp.common.owner_handle == block && vp.id > 2 => {
                Some(vp.clone())
            }
            _ => None,
        })
        .collect();
    arranged.sort_by_key(|vp| vp.id);
    // MVIEW 2 H over the window 0,0 - 200,100: AutoCAD's two stacked windows, in order.
    let geometry: Vec<(f64, f64, f64, f64)> = arranged
        .iter()
        .map(|vp| (vp.center.x, vp.center.y, vp.width, vp.height))
        .collect();
    let expected = [(100.0, 25.0, 200.0, 50.0), (100.0, 75.0, 200.0, 50.0)];
    assert_eq!(geometry.len(), expected.len(), "{geometry:?}");
    for (actual, expect) in geometry.iter().zip(expected) {
        assert!((actual.0 - expect.0).abs() < 1e-9, "{geometry:?}");
        assert!((actual.1 - expect.1).abs() < 1e-9, "{geometry:?}");
        assert!((actual.2 - expect.2).abs() < 1e-9, "{geometry:?}");
        assert!((actual.3 - expect.3).abs() < 1e-9, "{geometry:?}");
    }
}
