//! Dynamic-block basics through the app owners: a DXF-loaded reference keeps
//! its link to the definition, visibility states map by identity tag, ATTSYNC
//! reaches the anonymous copies, and RESETBLOCK returns a reference to its
//! definition.
//!
//! The fixture is a small dynamic block built here. Its anonymous copy lists
//! the members in the reverse of the definition's order, so a state applied by
//! position would show the wrong members; the identity tags are what is right.

#[cfg(test)]
use crate::app::test_outcome::succeeds;
use super::OpenCADStudio;
use codec::entities::{AttributeDefinition, Insert, Line};
use codec::objects::{
    BlockRepresentationData, BlockVisibilityParameter, BlockVisibilityState, Dictionary,
    DynamicBlockData, DynamicBlockObject, ObjectType, BLOCK_ELEMENT_TAG_APP,
};
use codec::tables::BlockRecord;
use codec::types::Vector3;
use codec::xdata::{ExtendedData, ExtendedDataRecord, XDataValue};
use codec::{CadDocument, DxfWriter, EntityType, Handle};

const DEFINITION: &str = "T6D1_Lamp";
const ANONYMOUS: &str = "*U77";
const LINK_KEY: &str = "AcDbBlockRepresentation";

/// The handles of the lamp fixture, all needed by the assertions.
struct Lamp {
    doc: CadDocument,
    insert: Handle,
    definition: Handle,
    representation: Handle,
    /// Definition members, by identity tag 1..=4 (tag 4 is the attribute definition).
    def_members: Vec<Handle>,
    /// Anonymous copy members, in the anonymous block's (reversed) order.
    anon_members: Vec<Handle>,
}

fn tag_xdata(tag: i32, own: Handle) -> ExtendedData {
    let mut record = ExtendedDataRecord::new("AcDbBlockRepETag");
    record.add_value(XDataValue::Integer16(1));
    record.add_value(XDataValue::Integer32(tag));
    record.add_value(XDataValue::Handle(own));
    let mut xdata = ExtendedData::new();
    xdata.add_record(record);
    xdata
}

/// A line member carrying its identity tag. Its own handle is preallocated so
/// the tag can name it, as AutoCAD does.
fn member_line(from: f64, to: f64, owner: Handle, tag: i32, handle: Handle) -> EntityType {
    let mut entity = Line::new();
    entity.start = Vector3::new(from, 0.0, 0.0);
    entity.end = Vector3::new(to, 0.0, 0.0);
    entity.common.handle = handle;
    entity.common.owner_handle = owner;
    entity.common.extended_data = tag_xdata(tag, handle);
    EntityType::Line(entity)
}

/// Builds the lamp: definition with lines tags 1-3 and attribute tag 4, a
/// visibility parameter with "Small" (1, 2, 4) and "Large" (2, 3, 4), an
/// anonymous copy holding the same members reversed and showing "Small", and a
/// reference to the copy linked through its extension dictionary.
fn lamp() -> Lamp {
    let mut doc = CadDocument::new();
    doc.app_ids
        .add(codec::tables::AppId::new(BLOCK_ELEMENT_TAG_APP))
        .unwrap();

    let definition = doc.allocate_handle();
    let mut def_record = BlockRecord::new(DEFINITION);
    def_record.handle = definition;
    doc.block_records.add(def_record).unwrap();

    let anonymous = doc.allocate_handle();
    let mut anon_record = BlockRecord::new(ANONYMOUS);
    anon_record.handle = anonymous;
    doc.block_records.add(anon_record).unwrap();

    // Definition members: identity tags 1, 2, 3 (lines) and 4 (attribute definition).
    let mut def_members = Vec::new();
    for (tag, from, to) in [(1, 0.0, 10.0), (2, 10.0, 20.0), (3, 20.0, 30.0)] {
        let handle = doc.allocate_handle();
        let mut entity = member_line(from, to, definition, tag, handle);
        if tag == 3 {
            entity.common_mut().invisible = true;
        }
        doc.add_entity(entity).unwrap();
        def_members.push(handle);
    }
    let attdef_handle = doc.allocate_handle();
    let mut attdef = AttributeDefinition::new("TAG1".into(), "Tag one?".into(), "x".into());
    attdef.common.handle = attdef_handle;
    attdef.common.owner_handle = definition;
    attdef.common.extended_data = tag_xdata(4, attdef_handle);
    doc.add_entity(EntityType::AttributeDefinition(attdef))
        .unwrap();
    def_members.push(attdef_handle);

    // The anonymous copy: the same tags, in reverse order. Tag 3 is hidden (Small).
    let mut anon_members = Vec::new();
    for (tag, from, to) in [
        (4, 0.0, 0.0),
        (3, 20.0, 30.0),
        (2, 10.0, 20.0),
        (1, 0.0, 10.0),
    ] {
        let handle = doc.allocate_handle();
        if tag == 4 {
            let mut attdef = AttributeDefinition::new("TAG1".into(), "Tag one?".into(), "x".into());
            attdef.common.handle = handle;
            attdef.common.owner_handle = anonymous;
            attdef.common.extended_data = tag_xdata(4, handle);
            doc.add_entity(EntityType::AttributeDefinition(attdef))
                .unwrap();
        } else {
            let mut entity = member_line(from, to, anonymous, tag, handle);
            entity.common_mut().invisible = tag == 3;
            doc.add_entity(entity).unwrap();
        }
        anon_members.push(handle);
    }

    // Visibility parameter of the definition: one parameter, two states.
    let parameter = doc.allocate_handle();
    let param = BlockVisibilityParameter {
        handle: parameter,
        owner: definition,
        name: "Size".into(),
        show_properties: true,
        all_blocks: vec![def_members[0], def_members[1], def_members[2]],
        states: vec![
            BlockVisibilityState {
                name: "Small".into(),
                visible_blocks: vec![def_members[0], def_members[1], def_members[3]],
                visible_params: Vec::new(),
            },
            BlockVisibilityState {
                name: "Large".into(),
                visible_blocks: vec![def_members[1], def_members[2], def_members[3]],
                visible_params: Vec::new(),
            },
        ],
        ..Default::default()
    };
    doc.block_visibility_params.insert(parameter, param.clone());
    doc.objects
        .insert(parameter, ObjectType::BlockVisibilityParameter(param));

    // The reference, its extension dictionary and the representation record that links them.
    let insert = doc.allocate_handle();
    let dictionary = doc.allocate_handle();
    let representation = doc.allocate_handle();
    let mut reference = Insert::new(ANONYMOUS, Vector3::new(100.0, 0.0, 0.0));
    reference.common.handle = insert;
    reference.common.xdictionary_handle = Some(dictionary);
    doc.add_entity(EntityType::Insert(reference)).unwrap();

    let mut dict = Dictionary::new();
    dict.handle = dictionary;
    dict.owner = insert;
    dict.entries = vec![(LINK_KEY.into(), representation)];
    dict.hard_owner_entries = vec![LINK_KEY.into()];
    doc.objects.insert(dictionary, ObjectType::Dictionary(dict));

    let link = DynamicBlockObject {
        handle: representation,
        owner: dictionary,
        reactors: Vec::new(),
        xdictionary_handle: None,
        dxf_name: "ACDB_BLOCKREPRESENTATION_DATA".into(),
        cpp_class_name: "AcDbBlockRepresentationData".into(),
        data: DynamicBlockData::Representation(BlockRepresentationData {
            flags: 1,
            block: definition,
        }),
    };
    doc.objects
        .insert(representation, ObjectType::DynamicBlock(link));
    doc.block_representations.insert(representation, definition);

    Lamp {
        doc,
        insert,
        definition,
        representation,
        def_members,
        anon_members,
    }
}

fn app_with(doc: CadDocument) -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.tabs[i].scene.document = doc;
    app
}

/// Round trip through DXF, as a file save and reopen does.
fn dxf_round_trip(doc: &CadDocument) -> CadDocument {
    let bytes = DxfWriter::new(doc).write_to_vec().unwrap();
    crate::io::load_bytes("t6d1-lamp.dxf", bytes).expect("reopen the saved lamp")
}

fn visible(doc: &CadDocument, handle: Handle) -> bool {
    doc.get_entity(handle)
        .map(|e| !e.common().invisible)
        .unwrap_or(false)
}

fn select_and_refresh(app: &mut OpenCADStudio, handle: Handle) {
    let i = app.active_tab;
    app.tabs[i].scene.replace_selection_exact(&[handle]);
    app.refresh_selected_grips();
}

fn reference_lines(app: &OpenCADStudio, insert: Handle) -> Vec<(Vector3, Vector3)> {
    let document = &app.tabs[app.active_tab].scene.document;
    let Some(EntityType::Insert(reference)) = document.get_entity(insert) else {
        panic!("the reference is missing");
    };
    document
        .block_records
        .get(&reference.block_name)
        .unwrap()
        .entity_handles
        .iter()
        .filter_map(|handle| match document.get_entity(*handle) {
            Some(EntityType::Line(line)) => Some((line.start, line.end)),
            _ => None,
        })
        .collect()
}

#[test]
fn point_grip_and_properties_move_two_members_and_undo_in_one_step() {
    use crate::ui::properties::FieldKey;
    let (mut app, insert, _) = super::block_author_tests::author_point_block(false);
    succeeds(&mut app, |app| app.run_command_line("BCLOSE"));
    app.finish_all_pending_history();
    let i = app.active_tab;
    select_and_refresh(&mut app, insert);
    let before = reference_lines(&app, insert);
    let grip = app.tabs[i]
        .selected_grips
        .iter()
        .find(|grip| grip.id == super::dynamic_params::DYN_GRIP_BASE + 24)
        .unwrap()
        .clone();
    let depth = app.tabs[i].history.undo_stack.len();
    {
        let bounds = iced::Rectangle::new(iced::Point::ORIGIN, iced::Size::new(200.0, 200.0));
        let camera = app.tabs[i].scene.camera.borrow();
        let screen = camera.project(grip.world, bounds).unwrap();
        let hit = crate::scene::pick::grip::find_hit_grip(
            iced::Point::new(screen.x, screen.y),
            &app.tabs[i].selected_grips,
            &camera,
            bounds,
        )
        .unwrap();
        assert_eq!(
            hit.1, grip.id,
            "the Point grip wins its overlap with the INSERT grip"
        );
    }
    assert!(app.press_reference_grip(i, insert, grip.id, grip.world));
    app.drag_reference_grip(
        i,
        iced::Point::ORIGIN,
        Some(grip.world + glam::DVec3::new(30.0, 10.0, 0.0)),
    );
    app.finish_reference_grip_edit(i);
    let moved = reference_lines(&app, insert);
    for index in 0..2 {
        assert_eq!(
            moved[index].0,
            before[index].0 + Vector3::new(30.0, 10.0, 0.0)
        );
        assert_eq!(
            moved[index].1,
            before[index].1 + Vector3::new(30.0, 10.0, 0.0)
        );
    }
    assert_eq!(&moved[2..], &before[2..]);
    assert_eq!(app.tabs[i].history.undo_stack.len(), depth + 1);
    app.tabs[i]
        .properties
        .edit_buf
        .insert(FieldKey::Geom("dyn_point_x_0"), "60".into());
    let _ = app.update(super::Message::PropGeomCommit("dyn_point_x_0"));
    app.finish_all_pending_history();
    // Properties sets the point's X to 60 (from 30); the moved member follows to 60.
    assert_eq!(reference_lines(&app, insert)[0].0.x, 60.0);
    let _ = app.update(super::Message::Undo);
    assert_eq!(reference_lines(&app, insert), moved);
    let state = edit_state(&app);
    app.tabs[i]
        .properties
        .edit_buf
        .insert(FieldKey::Geom("dyn_point_x_0"), "NaN".into());
    let _ = app.update(super::Message::PropGeomCommit("dyn_point_x_0"));
    assert_eq!(edit_state(&app), state);
    assert_eq!(reference_lines(&app, insert), moved);
    select_and_refresh(&mut app, insert);
    let grip = app.tabs[i]
        .selected_grips
        .iter()
        .find(|grip| grip.id == super::dynamic_params::DYN_GRIP_BASE + 24)
        .unwrap()
        .clone();
    app.press_reference_grip(i, insert, grip.id, grip.world);
    app.command_line.input = "@30,0".into();
    let _ = app.update(super::Message::CommandSubmit);
    assert_eq!(reference_lines(&app, insert)[0].0.x, 60.0);
    let current = reference_lines(&app, insert);
    for ext in ["dxf", "dwg"] {
        let bytes =
            crate::io::save_to_bytes(&app.tabs[i].scene.document, ext, codec::DxfVersion::AC1032)
                .unwrap();
        let reopened = crate::io::load_bytes(&format!("point-reference.{ext}"), bytes).unwrap();
        let model = super::dynamic_params::reference_model(&reopened, insert)
            .unwrap()
            .unwrap();
        let values = super::dynamic_eval::ParamValues::read(&reopened, insert, &model);
        assert_eq!(
            values.point.get(&model.points[0].node),
            Some(&codec::types::Vector2::new(60.0, 10.0))
        );
        assert_eq!(reference_lines(&app_with(reopened), insert), current);
    }
    // A bare number is a distance from the grip toward the cursor, as on a stretch grip.
    select_and_refresh(&mut app, insert);
    let grip = app.tabs[i]
        .selected_grips
        .iter()
        .find(|grip| grip.id == super::dynamic_params::DYN_GRIP_BASE + 24)
        .unwrap()
        .clone();
    app.press_reference_grip(i, insert, grip.id, grip.world);
    assert_eq!(
        app.tabs[i].active_grip.as_ref().map(|grip| grip.mode),
        Some(crate::scene::pick::grip::GripEditMode::DynamicPoint)
    );
    app.tabs[i].last_cursor_world = grip.world + glam::DVec3::new(0.0, 5.0, 0.0);
    app.command_line.input = "15".into();
    let _ = app.update(super::Message::CommandSubmit);
    assert_eq!(reference_lines(&app, insert)[0].0, current[0].0 + Vector3::new(0.0, 15.0, 0.0));
}

#[test]
fn authored_xy_grip_and_custom_rows_move_only_the_two_members_and_undo() {
    use super::dynamic_params::DYN_GRIP_BASE;
    use crate::ui::properties::FieldKey;
    let (mut app, insert, _) = super::block_author_tests::author_planar_block(false);
    super::block_author_tests::run(&mut app, "BCLOSE");
    app.finish_all_pending_history();
    let i = app.active_tab;
    select_and_refresh(&mut app, insert);
    let before = reference_lines(&app, insert);
    let grip = app.tabs[i]
        .selected_grips
        .iter()
        .find(|g| g.id == DYN_GRIP_BASE + 24)
        .unwrap()
        .clone();
    let depth = app.tabs[i].history.undo_stack.len();
    assert!(app.press_reference_grip(i, insert, grip.id, grip.world));
    app.drag_dynamic_grip_to(i, grip.world + glam::DVec3::new(30.0, 10.0, 0.0));
    app.finish_reference_grip_edit(i);
    app.finish_all_pending_history();
    let moved = reference_lines(&app, insert);
    for index in 0..2 {
        assert_eq!(
            moved[index].0,
            before[index].0 + Vector3::new(30.0, 10.0, 0.0)
        );
        assert_eq!(
            moved[index].1,
            before[index].1 + Vector3::new(30.0, 10.0, 0.0)
        );
    }
    assert_eq!(&moved[2..], &before[2..]);
    assert_eq!(app.tabs[i].history.undo_stack.len(), depth + 1);
    let document = &app.tabs[i].scene.document;
    let model = super::dynamic_params::reference_model(document, insert)
        .unwrap()
        .unwrap();
    let values = super::dynamic_eval::ParamValues::read(document, insert, &model);
    assert_eq!(
        values.point.get(&model.points[0].node),
        Some(&codec::types::Vector2::new(70.0, 20.0))
    );
    let cache = crate::entities::object_data::build_cache(document);
    let sections = crate::entities::object_data::sections(
        document,
        &cache,
        insert,
        document.get_entity(insert).unwrap(),
    );
    let custom = sections
        .iter()
        .find(|section| section.title == "Custom")
        .unwrap();
    for (field, label) in [("dyn_point_x_0", "Width"), ("dyn_point_y_0", "Height")] {
        assert_eq!(
            custom
                .props
                .iter()
                .find(|p| p.field == field)
                .unwrap()
                .label,
            label
        );
    }
    let _ = app.update(super::Message::Undo);
    assert_eq!(reference_lines(&app, insert), before);
    app.tabs[i]
        .properties
        .edit_buf
        .insert(FieldKey::Geom("dyn_point_x_0"), "70".into());
    let _ = app.update(super::Message::PropGeomCommit("dyn_point_x_0"));
    app.finish_all_pending_history();
    assert_eq!(
        reference_lines(&app, insert)[0].0,
        before[0].0 + Vector3::new(30.0, 0.0, 0.0)
    );
}

#[test]
fn point_stretch_moves_only_member_points_inside_the_crossing_frame() {
    let (mut app, insert, _) = super::block_author_tests::author_point_block(true);
    succeeds(&mut app, |app| app.run_command_line("BCLOSE"));
    let i = app.active_tab;
    select_and_refresh(&mut app, insert);
    let before = reference_lines(&app, insert);
    let grip = app.tabs[i]
        .selected_grips
        .iter()
        .find(|grip| grip.id == super::dynamic_params::DYN_GRIP_BASE + 24)
        .unwrap()
        .clone();
    app.press_reference_grip(i, insert, grip.id, grip.world);
    app.drag_dynamic_grip_to(i, grip.world + glam::DVec3::new(30.0, 10.0, 0.0));
    app.finish_reference_grip_edit(i);
    let after = reference_lines(&app, insert);
    // Frame x=25..45, y=-5..5 contains the shared (40,0) corner only;
    // (40,0) + (30,10) = (70,10).
    assert_eq!(after[0].0, before[0].0);
    assert_eq!(after[0].1, Vector3::new(70.0, 10.0, 0.0));
    assert_eq!(after[1].0, Vector3::new(70.0, 10.0, 0.0));
    assert_eq!(after[1].1, before[1].1);
    assert_eq!(&after[2..], &before[2..]);
}

#[test]
fn lookup_choice_applies_inputs_and_stretch_in_one_undo_step_and_tracks_grip_edits() {
    use crate::scene::model::object::PropValue;
    let (mut app, insert) = super::block_author_tests::author_lookup_block();
    succeeds(&mut app, |app| app.run_command_line("BCLOSE"));
    app.finish_all_pending_history();
    let i = app.active_tab;
    select_and_refresh(&mut app, insert);
    let before = reference_lines(&app, insert);
    let depth = app.tabs[i].history.undo_stack.len();
    let _ = app.update(super::Message::PropGeomChoiceChanged {
        field: "dyn_lookup_0",
        value: "Medium".into(),
    });
    app.finish_all_pending_history();
    // Width increases by 900 - 600 = 300: the frame's endpoint is 30 + 300 = 330.
    assert_eq!(reference_lines(&app, insert)[2].1.x, 330.0);
    assert_eq!(app.tabs[i].history.undo_stack.len(), depth + 1);
    let selected = |app: &OpenCADStudio, insert: Handle| {
        let document = &app.tabs[app.active_tab].scene.document;
        let cache = crate::entities::object_data::build_cache(document);
        crate::entities::object_data::sections(
            document,
            &cache,
            insert,
            document.get_entity(insert).unwrap(),
        )
        .into_iter()
        .flat_map(|section| section.props)
        .find(|row| row.field == "dyn_lookup_0")
        .unwrap()
        .value
    };
    assert!(
        matches!(selected(&app, insert), PropValue::Choice { selected, .. } if selected == "Medium")
    );
    let _ = app.update(super::Message::Undo);
    assert_eq!(reference_lines(&app, insert), before);
    select_and_refresh(&mut app, insert);
    assert!(app.open_reference_popup(
        super::dynamic_params::DYN_GRIP_BASE + 40,
        iced::Point::ORIGIN
    ));
    assert_eq!(
        app.visibility_popup.as_ref().unwrap().items,
        ["Small", "Medium", "Large"]
    );
    let _ = app.update(super::Message::VisibilityPick(1));
    app.finish_all_pending_history();
    assert_eq!(reference_lines(&app, insert)[2].1.x, 330.0);
    let _ = app.update(super::Message::Undo);
    assert_eq!(reference_lines(&app, insert), before);
    select_and_refresh(&mut app, insert);
    let grip = app.tabs[i]
        .selected_grips
        .iter()
        .find(|grip| grip.id == super::dynamic_params::DYN_GRIP_BASE)
        .unwrap()
        .clone();
    app.press_reference_grip(i, insert, grip.id, grip.world);
    // The insert is at (100,0), so a world X of 1300 gives a local width of 1200.
    app.drag_dynamic_grip_to(i, glam::DVec3::new(1300.0, 0.0, 0.0));
    app.finish_reference_grip_edit(i);
    assert!(
        matches!(selected(&app, insert), PropValue::Choice { selected, .. } if selected == "Large")
    );
    let (mut sparse, reference) =
        super::block_author_tests::author_lookup_rows(&["600;Small", "900;Medium"], true);
    succeeds(&mut sparse, |app| app.run_command_line("BCLOSE"));
    select_and_refresh(&mut sparse, reference);
    let _ = sparse.update(super::Message::PropGeomChoiceChanged {
        field: "dyn_distance_0",
        value: "1200".into(),
    });
    assert!(
        matches!(selected(&sparse, reference), PropValue::Choice { selected, .. } if selected == "Custom")
    );
    let (mut chooser, reference) = super::block_author_tests::author_lookup_rows(
        &["600;Small", "900;Medium", "1200;Large"],
        false,
    );
    succeeds(&mut chooser, |app| app.run_command_line("BCLOSE"));
    select_and_refresh(&mut chooser, reference);
    let _ = chooser.update(super::Message::PropGeomChoiceChanged {
        field: "dyn_lookup_0",
        value: "Medium".into(),
    });
    let _ = chooser.update(super::Message::PropGeomChoiceChanged {
        field: "dyn_distance_0",
        value: "1200".into(),
    });
    assert!(
        matches!(selected(&chooser, reference), PropValue::Choice { selected, .. } if selected == "Medium")
    );
    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(
            &chooser.tabs[chooser.active_tab].scene.document,
            ext,
            codec::DxfVersion::AC1032,
        )
        .unwrap();
        let reopened = crate::io::load_bytes(&format!("lookup-reference.{ext}"), bytes).unwrap();
        assert!(
            matches!(selected(&app_with(reopened), reference), PropValue::Choice { selected, .. } if selected == "Medium")
        );
    }
    let (mut combined, reference) = super::block_author_tests::author_lookup_block();
    let i = combined.active_tab;
    let definition = combined.tabs[i].block_edits[0].br_handle;
    let members = combined.tabs[i]
        .scene
        .document
        .block_records
        .iter()
        .find(|record| record.handle == definition)
        .unwrap()
        .entity_handles
        .clone();
    combined
        .author_add_visibility(i, "View", "", Vector3::new(0.0, 40.0, 0.0))
        .unwrap();
    combined.author_add_state(i, "Small").unwrap();
    combined.author_add_state(i, "Large").unwrap();
    combined.author_make_current(i, "Small").unwrap();
    combined
        .author_set_visibility(i, &members[..2], true, false)
        .unwrap();
    combined.author_make_current(i, "Large").unwrap();
    combined
        .author_set_visibility(i, &members[2..], true, false)
        .unwrap();
    combined.author_make_current(i, "Small").unwrap();
    let run = |app: &mut OpenCADStudio, line: &str| {
        let reply = app.automation_op(&serde_json::json!({"op": "run", "cmd": line}).to_string());
        assert_eq!(reply["ok"], true, "{reply}");
    };
    run(&mut combined, "BPARAMETER U N Combined 0,40 1");
    run(&mut combined, "BACTION Combined 0,40");
    // A run line ends with Enter; the table's free-text answers go to the open command.
    for answer in ["Width,View", "600;Small;Small", "900;Large;Large", "done", "Yes"] {
        let _ = combined.feed_active_cmd(answer);
    }
    assert!(combined.tabs[i].active_cmd.is_none(), "{}", combined.command_line.history_plain_text());
    for line in ["BSAVE", "BCLOSE"] {
        run(&mut combined, line);
    }
    select_and_refresh(&mut combined, reference);
    combined.finish_all_pending_history();
    let depth = combined.tabs[i].history.undo_stack.len();
    let _ = combined.update(super::Message::PropGeomChoiceChanged {
        field: "dyn_lookup_1",
        value: "Large".into(),
    });
    combined.finish_all_pending_history();
    assert_eq!(reference_lines(&combined, reference)[2].1.x, 330.0);
    let document = &combined.tabs[i].scene.document;
    let Some(EntityType::Insert(insert)) = document.get_entity(reference) else {
        panic!("the reference");
    };
    let members = &document
        .block_records
        .get(&insert.block_name)
        .unwrap()
        .entity_handles;
    assert!(!visible(document, members[0]));
    assert!(visible(document, members[2]));
    assert_eq!(combined.tabs[i].history.undo_stack.len(), depth + 1);
    // The popup's Small over the stored "Large", then a distance edit:
    // the shown state wins, so Small stays.
    let small = combined.tabs[i]
        .scene
        .document
        .dynamic_visibility_for_insert(reference)
        .and_then(|(_, parameter)| parameter.states.iter().position(|state| state.name == "Small"))
        .expect("the Small state");
    combined.apply_visibility_state(reference, small);
    combined.finish_all_pending_history();
    {
        let document = &combined.tabs[i].scene.document;
        let Some(EntityType::Insert(insert)) = document.get_entity(reference) else {
            panic!("the reference");
        };
        let members = &document.block_records.get(&insert.block_name).unwrap().entity_handles;
        assert!(
            visible(document, members[0]) && !visible(document, members[2]),
            "the popup applies Small: {}",
            combined.command_line.history_plain_text()
        );
    }
    combined.set_dynamic_distance(i, reference, 0, 1200.0).unwrap();
    combined.finish_all_pending_history();
    let document = &combined.tabs[i].scene.document;
    let Some(EntityType::Insert(insert)) = document.get_entity(reference) else {
        panic!("the reference");
    };
    let members = &document
        .block_records
        .get(&insert.block_name)
        .unwrap()
        .entity_handles;
    assert!(visible(document, members[0]), "Small stays after the distance edit");
    assert!(!visible(document, members[2]), "Small stays after the distance edit");
}

#[test]
fn dxf_round_trip_keeps_the_definition_link_the_states_and_the_current_state() {
    let lamp = lamp();
    let reopened = dxf_round_trip(&lamp.doc);
    assert_eq!(
        reopened.block_representations.len(),
        1,
        "the representation record must be read back into the link map"
    );
    let mut app = app_with(reopened);
    let i = app.active_tab;
    select_and_refresh(&mut app, lamp.insert);

    let grip = app.tabs[i]
        .visibility_grip
        .clone()
        .expect("a DXF-loaded anonymous reference shows its visibility grip");
    assert_eq!(
        grip.state_names,
        vec!["Small".to_string(), "Large".to_string()]
    );
    assert_eq!(grip.current, Some(0), "the copy shows Small");
}

#[test]
fn a_state_hides_the_copy_members_its_identity_tags_do_not_list() {
    let lamp = lamp();
    let mut app = app_with(dxf_round_trip(&lamp.doc));
    let i = app.active_tab;
    select_and_refresh(&mut app, lamp.insert);

    app.apply_visibility_state(lamp.insert, 1); // Large: tags 2, 3, 4

    let doc = &app.tabs[i].scene.document;
    // anon order is [tag 4, tag 3, tag 2, tag 1]
    assert!(
        visible(doc, lamp.anon_members[0]),
        "attribute tag 4 is in both states"
    );
    assert!(visible(doc, lamp.anon_members[1]), "tag 3 is in Large");
    assert!(visible(doc, lamp.anon_members[2]), "tag 2 is in Large");
    assert!(
        !visible(doc, lamp.anon_members[3]),
        "tag 1 is only in Small"
    );
    // The definition itself is untouched.
    assert!(
        !visible(doc, lamp.def_members[2]),
        "definition tag 3 keeps its own flag"
    );
    assert!(
        visible(doc, lamp.def_members[0]),
        "definition tag 1 is still visible"
    );

    select_and_refresh(&mut app, lamp.insert);
    assert_eq!(
        app.tabs[i].visibility_grip.as_ref().and_then(|g| g.current),
        Some(1),
        "after Large is applied the copy reports Large"
    );
}

#[test]
fn a_state_on_a_reference_to_the_definition_gives_it_an_anonymous_copy() {
    let mut lamp = lamp();
    // The reference names the definition itself, as a plain INSERT of a
    // dynamic block does before its first dynamic change.
    if let Some(EntityType::Insert(ins)) = lamp.doc.get_entity_mut(lamp.insert) {
        ins.block_name = DEFINITION.into();
    }
    let mut app = app_with(lamp.doc.clone());
    let i = app.active_tab;
    let before: Vec<bool> = lamp
        .def_members
        .iter()
        .map(|h| visible(&app.tabs[i].scene.document, *h))
        .collect();

    app.apply_visibility_state(lamp.insert, 1); // Large

    let doc = &app.tabs[i].scene.document;
    let after: Vec<bool> = lamp.def_members.iter().map(|h| visible(doc, *h)).collect();
    assert_eq!(
        before, after,
        "the definition must not change for one reference"
    );
    let Some(EntityType::Insert(ins)) = doc.get_entity(lamp.insert) else {
        panic!("the reference is missing");
    };
    assert!(
        ins.block_name.starts_with("*U"),
        "the reference now has its own copy"
    );
    assert!(
        crate::app::dynamic_reference::representation_link(doc, lamp.insert).is_some(),
        "the copy is linked to the definition"
    );
    // The copy shows Large: tag 1 hidden, tags 2, 3 and the attribute visible.
    let copy = doc
        .block_records
        .get(&ins.block_name)
        .unwrap()
        .entity_handles
        .clone();
    assert_eq!(
        copy.len(),
        4,
        "the copy holds every member of the definition"
    );
    let shown = copy.iter().filter(|h| visible(doc, **h)).count();
    assert_eq!(shown, 3, "Large shows three members");

    select_and_refresh(&mut app, lamp.insert);
    assert_eq!(
        app.tabs[i].visibility_grip.as_ref().and_then(|g| g.current),
        Some(1),
        "the copy reports Large"
    );

    // The copy survives a DXF round trip with its state and link.
    let reopened = dxf_round_trip(&app.tabs[i].scene.document);
    let mut again = app_with(reopened);
    let j = again.active_tab;
    select_and_refresh(&mut again, lamp.insert);
    assert_eq!(
        again.tabs[j]
            .visibility_grip
            .as_ref()
            .and_then(|g| g.current),
        Some(1),
        "Large is still the current state after reopen"
    );
}

#[test]
fn two_visibility_parameters_in_one_definition_are_reported_not_chosen() {
    let mut lamp = lamp();
    let second = lamp.doc.allocate_handle();
    let extra = BlockVisibilityParameter {
        handle: second,
        owner: lamp.definition,
        name: "Second".into(),
        ..Default::default()
    };
    lamp.doc
        .block_visibility_params
        .insert(second, extra.clone());
    lamp.doc
        .objects
        .insert(second, ObjectType::BlockVisibilityParameter(extra));
    let mut app = app_with(lamp.doc.clone());
    let i = app.active_tab;
    select_and_refresh(&mut app, lamp.insert);
    assert!(
        app.tabs[i].visibility_grip.is_none(),
        "no single state list is offered for two parameters"
    );
}

#[test]
fn attsync_by_definition_name_reaches_the_anonymous_reference() {
    let lamp = lamp();
    let mut app = app_with(lamp.doc.clone());
    let i = app.active_tab;

    // The prompt takes the block name as typed; a space would end the answer.
    succeeds(&mut app, |a| a.run_command_line("ATTSYNC"));
    let _ = app.update(super::Message::CommandInput("T6D1_Lamp".into()));
    let _ = app.update(super::Message::CommandSubmit);

    let Some(EntityType::Insert(ins)) = app.tabs[i].scene.document.get_entity(lamp.insert) else {
        panic!("the reference is missing");
    };
    let log: Vec<String> = app
        .command_line
        .history
        .iter()
        .map(|e| e.text.clone())
        .collect();
    assert_eq!(
        ins.attributes.len(),
        1,
        "ATTSYNC adds the definition's attribute; log {log:?}"
    );
    assert_eq!(ins.attributes[0].tag, "TAG1");
}

#[test]
fn resetblock_points_the_reference_back_at_its_definition() {
    let lamp = lamp();
    let mut app = app_with(lamp.doc.clone());
    let i = app.active_tab;
    select_and_refresh(&mut app, lamp.insert);

    succeeds(&mut app, |a| a.run_command_line("RESETBLOCK"));
    let _ = app.update(super::Message::CommandSubmit);

    let doc = &app.tabs[i].scene.document;
    let Some(EntityType::Insert(ins)) = doc.get_entity(lamp.insert) else {
        panic!("the reference is missing");
    };
    assert_eq!(
        ins.block_name, DEFINITION,
        "the reference names its definition again"
    );
    assert!(
        !doc.block_representations.contains_key(&lamp.representation),
        "the link record is dropped"
    );
    assert!(doc.objects.get(&lamp.representation).is_none());
    assert!(
        matches!(
            doc.objects.get(&ins.common.xdictionary_handle.unwrap()),
            Some(ObjectType::Dictionary(d)) if d.entries.iter().all(|(k, _)| k != LINK_KEY)
        ),
        "the dictionary no longer names the link"
    );
    assert!(
        doc.block_records.get(ANONYMOUS).is_none(),
        "the anonymous copy block goes once no INSERT names it (B1-018)"
    );
    assert!(
        doc.block_records
            .get(DEFINITION)
            .unwrap()
            .entity_handles
            .len()
            == 4
    );
    // The definition's own flags are untouched.
    assert!(!visible(doc, lamp.def_members[2]));
}

#[test]
fn a_reset_reference_round_trips_through_dxf_as_a_definition_reference() {
    let lamp = lamp();
    let mut app = app_with(lamp.doc.clone());
    select_and_refresh(&mut app, lamp.insert);
    succeeds(&mut app, |a| a.run_command_line("RESETBLOCK"));
    let _ = app.update(super::Message::CommandSubmit);
    let reopened = dxf_round_trip(&app.tabs[app.active_tab].scene.document);
    let Some(EntityType::Insert(ins)) = reopened.get_entity(lamp.insert) else {
        panic!("the reference is missing after reopen");
    };
    assert_eq!(ins.block_name, DEFINITION);
    assert!(reopened.block_representations.is_empty());
}

#[test]
fn custom_section_offers_the_visibility_list_with_the_current_state() {
    use crate::scene::model::object::PropValue;
    let lamp = lamp();
    let doc = dxf_round_trip(&lamp.doc);
    let cache = crate::entities::object_data::build_cache(&doc);
    let entity = doc.get_entity(lamp.insert).unwrap();
    let sections = crate::entities::object_data::sections(&doc, &cache, lamp.insert, entity);
    let custom = sections
        .iter()
        .find(|s| s.title == "Custom")
        .expect("a dynamic reference has a Custom section");
    let list = custom
        .props
        .iter()
        .find(|p| p.field == "dyn_visibility_state")
        .expect("the visibility list is in Custom");
    assert_eq!(list.label, "Size");
    assert_eq!(
        list.value,
        PropValue::Choice {
            selected: "Small".into(),
            options: vec!["Small".into(), "Large".into()],
        }
    );
}

#[test]
fn custom_visibility_list_applies_the_chosen_state_through_the_property_choice() {
    let lamp = lamp();
    let mut app = app_with(dxf_round_trip(&lamp.doc));
    let i = app.active_tab;
    select_and_refresh(&mut app, lamp.insert);

    let _ = app.update(super::Message::PropGeomChoiceChanged {
        field: "dyn_visibility_state",
        value: "Large".into(),
    });

    let doc = &app.tabs[i].scene.document;
    assert!(!visible(doc, lamp.anon_members[3]), "Large hides tag 1");
    assert!(visible(doc, lamp.anon_members[1]), "Large shows tag 3");
    select_and_refresh(&mut app, lamp.insert);
    assert_eq!(
        app.tabs[i].visibility_grip.as_ref().and_then(|g| g.current),
        Some(1)
    );
}

#[test]
fn custom_section_lists_named_polar_parameters_as_editable_values() {
    use crate::scene::model::object::PropValue;
    let mut doc = crate::io::load_bytes(
        "polar.dwg",
        include_bytes!("../../vendor/opencadcodec/tests/fixtures/dynamic-blocks/polar.dwg")
            .to_vec(),
    )
    .expect("the ACadSharp polar fixture");
    // A definition that owns a polar parameter, and that parameter's names.
    let (definition_name, names) = doc
        .block_records
        .iter()
        .find_map(|record| {
            let names: Vec<String> = doc
                .objects
                .values()
                .filter_map(|object| match object {
                    ObjectType::DynamicBlock(value) => match &value.data {
                        DynamicBlockData::PolarParameter(p)
                            if doc.owner_chain_reaches(value.owner, record.handle) =>
                        {
                            Some([p.angle_name.clone(), p.distance_name.clone()])
                        }
                        _ => None,
                    },
                    _ => None,
                })
                .flatten()
                .collect();
            (!names.is_empty()).then(|| (record.name.clone(), names))
        })
        .expect("the polar fixture has a polar parameter");
    let insert = doc.allocate_handle();
    let mut reference = Insert::new(definition_name, Vector3::ZERO);
    reference.common.handle = insert;
    doc.add_entity(EntityType::Insert(reference)).unwrap();

    let cache = crate::entities::object_data::build_cache(&doc);
    let entity = doc.get_entity(insert).unwrap();
    let sections = crate::entities::object_data::sections(&doc, &cache, insert, entity);
    let custom = sections
        .iter()
        .find(|s| s.title == "Custom")
        .expect("the reference has a Custom section");
    for name in names.iter().filter(|n| !n.is_empty()) {
        let row = custom
            .props
            .iter()
            .find(|p| &p.label == name)
            .unwrap_or_else(|| panic!("Custom lists the parameter {name}"));
        assert!(
            matches!(&row.value, PropValue::EditText(_)),
            "polar values are editable through the reference evaluator: {:?}",
            row.value
        );
    }
}

#[test]
fn a_definition_reference_copy_survives_a_dwg_round_trip() {
    let mut lamp = lamp();
    if let Some(EntityType::Insert(ins)) = lamp.doc.get_entity_mut(lamp.insert) {
        ins.block_name = DEFINITION.into();
    }
    let mut app = app_with(lamp.doc.clone());
    let i = app.active_tab;
    app.apply_visibility_state(lamp.insert, 1);

    let bytes = codec::DwgWriter::write_to_vec(&app.tabs[i].scene.document).expect("DWG write");
    let reopened = crate::io::load_bytes("t6d1-lamp.dwg", bytes).expect("reopen the DWG");
    let mut again = app_with(reopened);
    let j = again.active_tab;
    select_and_refresh(&mut again, lamp.insert);
    let grip = again.tabs[j]
        .visibility_grip
        .clone()
        .expect("the copy keeps its visibility grip in DWG");
    assert_eq!(
        grip.current,
        Some(1),
        "Large is still the current state after a DWG reopen"
    );
    assert_eq!(
        grip.state_names,
        vec!["Small".to_string(), "Large".to_string()]
    );
}

/// What a failed edit must leave as it was: the handles, the entity count, the block
/// names, the revision, the undo depth, the modified flag and the selection (H1-005).
fn edit_state(app: &OpenCADStudio) -> (Vec<u64>, Vec<String>, u64, usize, bool, Vec<u64>) {
    let i = app.active_tab;
    let scene = &app.tabs[i].scene;
    let mut handles: Vec<u64> = scene
        .document
        .entities()
        .map(|e| e.common().handle.value())
        .collect();
    handles.sort_unstable();
    let mut blocks: Vec<String> = scene
        .document
        .block_records
        .iter()
        .map(|b| b.name.clone())
        .collect();
    blocks.sort();
    let mut selected: Vec<u64> = scene.selected.iter().map(|h| h.value()).collect();
    selected.sort_unstable();
    (
        handles,
        blocks,
        scene.geometry_epoch,
        app.tabs[i].history.undo_stack.len(),
        app.tabs[i].dirty,
        selected,
    )
}

/// A write that fails after the reference's anonymous copy was made leaves the
/// drawing as it was: no copy, no rewritten geometry, no half step (H1-005). The
/// definition's member has no identity tag, so matching the copy to it fails.
#[test]
fn a_failed_dynamic_write_leaves_the_drawing_as_it_was() {
    let mut lamp = lamp();
    // The reference names the definition itself, so the write makes its copy.
    if let Some(EntityType::Insert(ins)) = lamp.doc.get_entity_mut(lamp.insert) {
        ins.block_name = DEFINITION.into();
    }
    if let Some(member) = lamp.doc.get_entity_mut(lamp.def_members[0]) {
        member.common_mut().extended_data = ExtendedData::new();
    }
    let mut app = app_with(lamp.doc.clone());
    let i = app.active_tab;
    select_and_refresh(&mut app, lamp.insert);
    let before = edit_state(&app);

    app.apply_visibility_state(lamp.insert, 1);

    assert_eq!(
        edit_state(&app),
        before,
        "a failed write changed the drawing"
    );
    let Some(EntityType::Insert(ins)) = app.tabs[i].scene.document.get_entity(lamp.insert) else {
        panic!("the reference is missing");
    };
    assert_eq!(
        ins.block_name, DEFINITION,
        "the reference still points at the definition"
    );
    assert!(
        app.command_line
            .history_plain_text()
            .contains("identity tag"),
        "the failure is reported"
    );
}

/// Ending a parameter-grip drag whose restoring write fails leaves the drawing as the
/// drag began it: the copy the drag made is taken back, not left behind (H1-005).
#[test]
fn a_grip_drag_whose_restoring_write_fails_leaves_the_drawing_as_it_began() {
    use crate::app::dynamic_eval::ParamValues;
    use crate::app::dynamic_params::{reference_model, DynGripDrag, DynGripKind};

    let mut lamp = lamp();
    if let Some(EntityType::Insert(ins)) = lamp.doc.get_entity_mut(lamp.insert) {
        ins.block_name = DEFINITION.into();
    }
    if let Some(member) = lamp.doc.get_entity_mut(lamp.def_members[0]) {
        member.common_mut().extended_data = ExtendedData::new();
    }
    let mut app = app_with(lamp.doc.clone());
    let i = app.active_tab;
    select_and_refresh(&mut app, lamp.insert);
    let model = reference_model(&app.tabs[i].scene.document, lamp.insert)
        .expect("a dynamic reference")
        .expect("the lamp is dynamic");
    let before = edit_state(&app);

    // The drag began at the values the reference shows and has moved to others.
    app.push_undo_snapshot(i, "Dynamic Block");
    let start = ParamValues::default();
    let mut current = ParamValues::default();
    current.distance.insert(0, 1.0);
    app.dyn_grip_drag = Some(DynGripDrag {
        tab: i,
        insert: lamp.insert,
        kind: DynGripKind::Distance,
        index: 0,
        model,
        start,
        current,
        copied: false,
    });

    assert!(app.cancel_reference_grip_drag(), "the drag was running");

    // The geometry epoch is the cache key: the restore moved it forward, never back.
    // Everything the drawing holds is as the drag began it.
    let after = edit_state(&app);
    assert!(after.2 >= before.2, "the geometry epoch moved backwards");
    assert_eq!(
        (after.0, after.1, after.3, after.4, after.5),
        (before.0, before.1, before.3, before.4, before.5),
        "the restoring write's partial change stayed"
    );
    assert!(
        app.command_line
            .history_plain_text()
            .contains("identity tag"),
        "the failure is reported"
    );
}
