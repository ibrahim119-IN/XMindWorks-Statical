//! T6-L2 layouts: creation, deletion and messages, driven through the real app
//! owners (Layout Manager messages, the layout tab, the control API).
use super::{Message, OpenCADStudio};
use crate::scene::Scene;
use codec::entities::Viewport;
use codec::objects::{Layout, ObjectType, PlotPaperUnits};
use codec::EntityType;

pub(super) fn app_with_units(insunits: i16) -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = insunits;
    app
}

pub(super) fn layout<'a>(scene: &'a Scene, name: &str) -> &'a Layout {
    scene
        .document
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::Layout(layout) if layout.name == name => Some(layout),
            _ => None,
        })
        .unwrap_or_else(|| panic!("layout {name} exists"))
}

/// The viewports owned by the named layout's paper block, by id.
pub(super) fn layout_viewports<'a>(scene: &'a Scene, name: &str) -> Vec<&'a Viewport> {
    let block = layout(scene, name).block_record;
    let mut viewports: Vec<&Viewport> = scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Viewport(vp) if vp.common.owner_handle == block => Some(vp),
            _ => None,
        })
        .collect();
    viewports.sort_by_key(|vp| vp.id);
    viewports
}

pub(super) fn history(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

pub(super) fn layout_names(app: &OpenCADStudio) -> Vec<String> {
    app.tabs[app.active_tab].scene.layout_names()
}

#[test]
fn layout_manager_new_in_a_metric_drawing_is_a_usable_a4_sheet_with_a_fitted_viewport() {
    let mut app = app_with_units(4);
    let _ = app.update(Message::LayoutManagerNew);
    let name = app.layout_manager_selected.clone();
    let scene = &app.tabs[app.active_tab].scene;

    let sheet = layout(scene, &name);
    assert_eq!(sheet.paper_size, "ISO_A4_(210.00_x_297.00_MM)");
    assert_eq!(
        sheet.plot_paper_units,
        PlotPaperUnits::Millimeters.to_code()
    );
    assert_eq!(
        scene.layout_paper_limits(&name),
        Some(((0.0, 0.0), (297.0, 210.0)))
    );

    let viewports = layout_viewports(scene, &name);
    assert_eq!(
        viewports.len(),
        2,
        "the sheet viewport and one default viewport"
    );
    assert_eq!(viewports[0].id, 1);
    assert_eq!((viewports[0].width, viewports[0].height), (297.0, 210.0));
    // LAYOUTCREATEVIEWPORT: 80% of the printable sheet, centred.
    assert_eq!(viewports[1].id, 2);
    assert!(
        (viewports[1].width - 237.6).abs() < 1e-9,
        "{}",
        viewports[1].width
    );
    assert!(
        (viewports[1].height - 168.0).abs() < 1e-9,
        "{}",
        viewports[1].height
    );
    assert_eq!(
        (viewports[1].center.x, viewports[1].center.y),
        (148.5, 105.0)
    );
    assert!(!viewports[1].status.non_rectangular_clipping);
    assert!(viewports[1].status.is_on);
}

#[test]
fn layout_manager_new_in_an_imperial_drawing_is_ansi_a_in_inches() {
    let mut app = app_with_units(1);
    let _ = app.update(Message::LayoutManagerNew);
    let name = app.layout_manager_selected.clone();
    let scene = &app.tabs[app.active_tab].scene;

    let sheet = layout(scene, &name);
    assert_eq!(sheet.paper_size, "ANSI_A_(8.50_x_11.00_Inches)");
    assert_eq!(sheet.plot_paper_units, PlotPaperUnits::Inches.to_code());
    let ((x0, y0), (x1, y1)) = scene.layout_paper_limits(&name).expect("sheet limits");
    assert!((x0, y0) == (0.0, 0.0));
    assert!(
        (x1 - 11.0).abs() < 1e-9 && (y1 - 8.5).abs() < 1e-9,
        "{x1} x {y1}"
    );
    let overall = layout_viewports(scene, &name)[0];
    assert!((overall.width - 11.0).abs() < 1e-9 && (overall.height - 8.5).abs() < 1e-9);
}

#[test]
fn layout_create_viewport_off_leaves_only_the_sheet_viewport() {
    let mut app = app_with_units(4);
    app.layout_create_viewport = false;
    let _ = app.update(Message::LayoutManagerNew);
    let name = app.layout_manager_selected.clone();
    let viewports = layout_viewports(&app.tabs[app.active_tab].scene, &name);
    assert_eq!(viewports.len(), 1);
    assert_eq!(viewports[0].id, 1);
}

#[test]
fn layout_manager_delete_reports_the_autocad_message_and_removes_the_layout() {
    let mut app = app_with_units(4);
    let _ = app.update(Message::LayoutManagerNew);
    let name = app.layout_manager_selected.clone();
    let _ = app.update(Message::LayoutManagerSelect(name.clone()));
    let _ = app.update(Message::LayoutManagerDelete);

    assert!(!app.tabs[app.active_tab]
        .scene
        .layout_names()
        .contains(&name));
    assert!(
        history(&app).contains(&format!("Layout \"{name}\" deleted.")),
        "{}",
        history(&app)
    );
    assert!(!history(&app).contains("silindi"));
}

/// A paper layout whose block record has the BLOCK and ENDBLK entities a read
/// drawing stores for it: LAYOUT Delete removes the record with both markers.
#[test]
fn layout_delete_removes_the_paper_block_with_both_of_its_markers() {
    let mut app = app_with_units(4);
    let _ = app.update(Message::LayoutManagerNew);
    let name = app.layout_manager_selected.clone();
    let i = app.active_tab;
    let owner = layout(&app.tabs[i].scene, &name).block_record;
    let record_name = app.tabs[i]
        .scene
        .document
        .block_records
        .iter()
        .find(|record| record.handle == owner)
        .map(|record| record.name.clone())
        .expect("the paper block record");
    let document = &mut app.tabs[i].scene.document;
    let begin = document.allocate_handle();
    let end = document.allocate_handle();
    let mut block = codec::entities::Block::new(&record_name, codec::types::Vector3::ZERO);
    block.common.handle = begin;
    block.common.owner_handle = owner;
    document
        .add_entity(EntityType::Block(block))
        .expect("the BLOCK marker");
    let mut block_end = codec::entities::BlockEnd::new();
    block_end.common.handle = end;
    block_end.common.owner_handle = owner;
    document
        .add_entity(EntityType::BlockEnd(block_end))
        .expect("the ENDBLK marker");
    let record = document
        .block_records
        .get_mut(&record_name)
        .expect("the paper block record");
    record.block_entity_handle = begin;
    record.block_end_handle = end;
    assert!(app.tabs[i].scene.document.get_entity(begin).is_some());
    assert!(app.tabs[i].scene.document.get_entity(end).is_some());

    let task = app.dispatch_command("LAYOUT");
    app.drive_headless_task(task).unwrap();
    for token in ["D", name.as_str()] {
        let task = app.feed_active_cmd(token);
        app.drive_headless_task(task).unwrap();
    }

    assert!(!layout_names(&app).contains(&name), "the layout is deleted");
    let document = &app.tabs[i].scene.document;
    assert!(document.block_records.get(&record_name).is_none());
    assert!(
        document.get_entity(begin).is_none(),
        "the BLOCK marker is left behind"
    );
    assert!(
        document.get_entity(end).is_none(),
        "the ENDBLK marker is left behind"
    );
}

#[test]
fn layout_manager_delete_of_a_missing_layout_reports_an_error_and_changes_nothing() {
    let mut app = app_with_units(4);
    let _ = app.update(Message::LayoutManagerNew);
    let name = app.layout_manager_selected.clone();
    let before = app.tabs[app.active_tab].scene.layout_names();
    let undo_before = app.tabs[app.active_tab].history.undo_stack.len();

    let _ = app.update(Message::LayoutManagerSelect("NoSuchLayout".to_string()));
    let _ = app.update(Message::LayoutManagerDelete);

    assert_eq!(app.tabs[app.active_tab].scene.layout_names(), before);
    assert_eq!(
        app.tabs[app.active_tab].history.undo_stack.len(),
        undo_before
    );
    assert!(history(&app).contains("Layout \"NoSuchLayout\" does not exist."));
    assert!(app.tabs[app.active_tab]
        .scene
        .layout_names()
        .contains(&name));
}

#[test]
fn layout_tab_delete_message_is_autocad_english() {
    let mut app = app_with_units(4);
    let _ = app.update(Message::LayoutManagerNew);
    let name = app.layout_manager_selected.clone();
    let _ = app.update(Message::LayoutDelete(name.clone()));
    assert!(
        history(&app).contains(&format!("Layout \"{name}\" deleted.")),
        "{}",
        history(&app)
    );
    assert!(!app.tabs[app.active_tab]
        .scene
        .layout_names()
        .contains(&name));
}

#[test]
fn control_layout_create_uses_the_same_default_sheet_as_the_layout_manager() {
    let mut app = app_with_units(4);
    let state = app.automation_op(r#"{"protocol":1,"op":"state"}"#);
    let doc = state["document_id"].as_u64().unwrap();
    let r = app.automation_op(&format!(
        r#"{{"protocol":1,"op":"layout_create","request_id":"t6l2a","document_id":{doc},"name":"PLAN"}}"#
    ));
    assert_eq!(r["ok"], true, "{}", r["error"]);
    let scene = &app.tabs[app.active_tab].scene;
    assert_eq!(
        scene.layout_paper_limits("PLAN"),
        Some(((0.0, 0.0), (297.0, 210.0)))
    );
    assert_eq!(layout_viewports(scene, "PLAN").len(), 2);
}
