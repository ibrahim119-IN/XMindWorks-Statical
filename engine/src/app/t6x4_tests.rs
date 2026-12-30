//! T6-X4 item 3: what a save leaves out is shown on the command line for a user
//! save, and an autosave recovery copy names it once per drawing (IO1-013).
use super::{Message, OpenCADStudio, SaveContinuation, SaveOutcome, SavePurpose};
use codec::objects::{
    Assoc2dConstraintGroup, AssocAction, AssociativeData, AssociativeObject, ObjectType,
};
use serde_json::json;

const NOTICE: &str = "geometric constraint network";

/// A new drawing whose DWG-read constraint network is marked lossy, so a save
/// removes it from the copy and reports it.
fn app_with_lossy_network() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    let doc = &mut app.tabs[i].scene.document;
    let owner = doc.header.named_objects_dict_handle;
    let network = doc.allocate_handle();
    doc.objects.insert(
        network,
        ObjectType::Associative(AssociativeObject {
            handle: network,
            owner,
            dxf_name: "ASSOC2DCONSTRAINTGROUP".to_string(),
            cpp_class_name: "AcDbAssoc2dConstraintGroup".to_string(),
            data: AssociativeData::ConstraintGroup(Assoc2dConstraintGroup {
                action: AssocAction {
                    class_version: 2,
                    ..Default::default()
                },
                version: 2,
                ..Default::default()
            }),
            ..Default::default()
        }),
    );
    doc.lossy_constraint_networks = vec![network];
    app
}

fn history(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

/// A finished save of the active tab, as the save worker reports it.
fn finished_save(
    app: &mut OpenCADStudio,
    purpose: SavePurpose,
    path: std::path::PathBuf,
    notices: Vec<String>,
) {
    let i = app.active_tab;
    let tab_id = app.tabs[i].id;
    let job_id = 9_001u64;
    app.active_save_jobs.insert(tab_id, job_id);
    let outcome = SaveOutcome {
        job_id,
        tab_id,
        epoch: app.tabs[i].scene.geometry_epoch,
        revision: app.tabs[i].edit_revision,
        camera_generation: app.tabs[i].scene.camera_generation,
        path,
        version: app.tabs[i].scene.document.version,
        previous_autosave: None,
        set_current_path: false,
        purpose,
        continuation: SaveContinuation::None,
        refreshed_preview: None,
        result: Ok(notices),
    };
    let _ = app.update(Message::SaveFinished(outcome));
}

#[test]
fn a_user_save_shows_what_the_saved_copy_left_out() {
    let mut app = app_with_lossy_network();
    let dir = crate::test_temp::TempPath::new("t6x4-save-notice-user");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("user.dwg");

    let reply = app.automation_op(
        &json!({"op": "save", "path": path.to_string_lossy(), "allow_lossy": true}).to_string(),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(
        history(&app).contains(NOTICE),
        "a user save names what it left out: {}",
        history(&app)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A .dwt save goes through the same lossy gate and reports the same notices
/// as a DWG save: what the template left out is named in the reply and on the
/// command line, not dropped silently.
#[test]
fn a_dwt_save_names_what_the_template_left_out() {
    let mut app = app_with_lossy_network();
    let dir = crate::test_temp::TempPath::new("t6x4-dwt-save-notice");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("template.dwt");

    let reply = app.automation_op(
        &json!({"op": "save", "path": path.to_string_lossy()}).to_string(),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["dropped_on_save"], 0, "{reply}");
    assert!(
        reply["notices"]
            .as_array()
            .is_some_and(|notices| !notices.is_empty()),
        "the reply carries no notices: {reply}"
    );
    assert!(
        history(&app).contains(NOTICE),
        "a .dwt save names what it left out: {}",
        history(&app)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_save_that_finishes_on_the_worker_shows_its_notices_for_a_user_save() {
    let mut app = app_with_lossy_network();
    let notice = "1 geometric constraint network".to_string();
    finished_save(
        &mut app,
        SavePurpose::Manual,
        crate::test_temp::TempPath::new("t6x4-no-such-user-save.dwg").to_path_buf(),
        vec![notice.clone()],
    );
    assert!(history(&app).contains(&notice), "{}", history(&app));
}

/// C4-013 on the queued route: a DWG save that wrote no fresh thumbnail keeps the
/// drawing's previous one, and the command line says so.
#[test]
fn a_queued_dwg_save_without_a_captured_view_says_its_thumbnail_is_old() {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    finished_save(
        &mut app,
        SavePurpose::Manual,
        crate::test_temp::TempPath::new("t6x4-queued-thumbnail.dwg").to_path_buf(),
        Vec::new(),
    );
    assert!(
        history(&app).contains("previous preview"),
        "the queued save names the thumbnail it keeps: {}",
        history(&app)
    );
}

/// What a recovery copy leaves out is named on the command line at the first
/// autosave of its drawing, and not repeated by later copies of that drawing.
#[test]
fn an_autosave_recovery_copy_names_what_it_left_out_once_per_drawing() {
    let mut app = app_with_lossy_network();
    let notice = "1 geometric constraint network".to_string();
    let copy = || crate::test_temp::TempPath::new("t6x4-no-such-autosave.sv$").to_path_buf();
    finished_save(
        &mut app,
        SavePurpose::Autosave,
        copy(),
        vec![notice.clone()],
    );
    assert!(
        history(&app).contains(&notice),
        "the first recovery copy names what it left out: {}",
        history(&app)
    );
    let named = history(&app).matches(&notice).count();
    finished_save(
        &mut app,
        SavePurpose::Autosave,
        copy(),
        vec![notice.clone()],
    );
    assert_eq!(
        history(&app).matches(&notice).count(),
        named,
        "later recovery copies of the same drawing do not repeat it: {}",
        history(&app)
    );
}

/// The handle of the named view `name` in the active drawing.
fn view_handle(app: &OpenCADStudio, name: &str) -> codec::types::Handle {
    app.tabs[app.active_tab]
        .scene
        .document
        .views
        .get(name)
        .map(|view| view.handle)
        .expect("the view is saved")
}

#[test]
fn a_named_view_saved_with_view_s_has_a_real_handle_and_keeps_it_when_replaced() {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    assert_eq!(
        app.automation_op(r#"{"op":"run","cmd":"VIEW S T6X4VIEW"}"#)["ok"],
        true
    );
    let first = view_handle(&app, "T6X4VIEW");
    assert!(
        !first.is_null(),
        "a view under the null handle is dropped by AutoCAD"
    );
    assert_eq!(
        app.automation_op(r#"{"op":"run","cmd":"VIEW S T6X4VIEW"}"#)["ok"],
        true
    );
    assert_eq!(view_handle(&app, "T6X4VIEW"), first);
}

#[test]
fn an_associative_dimension_keeps_its_association_in_an_acad_dimassoc_dictionary() {
    use super::t6x4_corpus::steps;
    use codec::objects::ObjectType;
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    assert_eq!(
        app.automation_op(r#"{"op":"run","cmd":"LINE 0,0 100,0"}"#)["ok"],
        true
    );
    let mut failures = Vec::new();
    steps(
        &mut app,
        "dimassoc",
        "DIMLINEAR",
        &["#1:50,0", "50,-15"],
        &mut failures,
    );
    assert!(failures.is_empty(), "{failures:?}");

    let i = app.active_tab;
    let dimension = app.tabs[i]
        .scene
        .document
        .entities()
        .find(|entity| matches!(entity, codec::EntityType::Dimension(_)))
        .map(|entity| entity.common().handle)
        .expect("the linear dimension exists");
    let document = &app.tabs[i].scene.document;
    let dictionary = document
        .extension_dictionary_handle(dimension)
        .expect("the dimension has an extension dictionary");
    let Some(ObjectType::Dictionary(dict)) = document.objects.get(&dictionary) else {
        panic!("the extension dictionary is a DICTIONARY object");
    };
    let association = dict
        .entries
        .iter()
        .find(|(key, _)| key == "ACAD_DIMASSOC")
        .map(|(_, handle)| *handle)
        .expect("the dictionary holds ACAD_DIMASSOC");
    assert!(dict
        .hard_owner_entries
        .iter()
        .any(|key| key == "ACAD_DIMASSOC"));
    let Some(ObjectType::Associative(object)) = document.objects.get(&association) else {
        panic!("ACAD_DIMASSOC names a DIMASSOC object");
    };
    assert_eq!(
        object.owner, dictionary,
        "the DIMASSOC is owned by its dictionary"
    );

    // One undo removes the dimension and every association object it made.
    assert_eq!(app.automation_op(r#"{"op":"undo"}"#)["ok"], true);
    let document = &app.tabs[i].scene.document;
    assert!(
        !document
            .objects
            .values()
            .any(|object| matches!(object, ObjectType::Associative(a) if a.dxf_name == "DIMASSOC")),
        "undo leaves no DIMASSOC behind"
    );
}

#[test]
fn a_polygonal_wipeout_is_written_with_a_closed_boundary_as_autocad_stores_it() {
    use super::t6x4_corpus::steps;
    use codec::entities::EntityType;
    use codec::types::DxfVersion;
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let mut failures = Vec::new();
    steps(
        &mut app,
        "wipeout",
        "WIPEOUT",
        &["40,0", "70,0", "70,30", "40,30", "C"],
        &mut failures,
    );
    assert!(failures.is_empty(), "{failures:?}");

    let i = app.active_tab;
    let mut doc = app.tabs[i].scene.document.clone();
    doc.version = DxfVersion::AC1015;
    let bytes = codec::DxfWriter::new(&doc)
        .write_to_vec()
        .expect("DXF write");
    let read = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
        .expect("DXF reader")
        .read()
        .expect("DXF read");
    let saved: Vec<codec::types::Vector2> = read
        .entities()
        .find_map(|entity| match entity {
            EntityType::Wipeout(wipeout) => Some(wipeout.clip_boundary_vertices.clone()),
            _ => None,
        })
        .expect("the wipeout is written");
    assert_eq!(saved.len(), 5, "four corners and the closing vertex");
    assert_eq!(saved.first(), saved.last(), "the boundary is closed");

    // The open drawing keeps its four corners: only the saved copy is closed.
    let open = app.tabs[i]
        .scene
        .document
        .entities()
        .find_map(|entity| match entity {
            EntityType::Wipeout(wipeout) => Some(wipeout.clip_boundary_vertices.len()),
            _ => None,
        });
    assert_eq!(open, Some(4));
}

#[test]
fn a_dimension_block_does_not_share_the_dimension_dictionary_or_its_reactors() {
    use super::t6x4_corpus::steps;
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    assert_eq!(
        app.automation_op(r#"{"op":"run","cmd":"LINE 0,0 100,0"}"#)["ok"],
        true
    );
    let mut failures = Vec::new();
    steps(
        &mut app,
        "dimblock",
        "DIMLINEAR",
        &["#1:50,0", "50,-15"],
        &mut failures,
    );
    assert!(failures.is_empty(), "{failures:?}");

    let i = app.active_tab;
    let mut doc = app.tabs[i].scene.document.clone();
    let dimension = doc
        .entities()
        .find(|entity| matches!(entity, codec::EntityType::Dimension(_)))
        .map(|entity| entity.common().handle)
        .expect("the linear dimension exists");
    let dictionary = doc
        .extension_dictionary_handle(dimension)
        .expect("the dimension has an extension dictionary");
    crate::modules::draw::modify::explode::bake_dimension_blocks(&mut doc);
    let sharing: Vec<codec::types::Handle> = doc
        .entities()
        .filter(|entity| {
            entity.common().handle != dimension
                && entity.common().xdictionary_handle == Some(dictionary)
        })
        .map(|entity| entity.common().handle)
        .collect();
    assert!(
        sharing.is_empty(),
        "entities that name the dimension's dictionary: {sharing:?}"
    );
}
