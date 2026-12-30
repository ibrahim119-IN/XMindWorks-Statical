//! T6-D3 item 2-3: authoring a visibility parameter and a linear parameter with a
//! stretch action in an open Block Editor session, saved by BSAVE, written to DXF
//! and read back. The operations are the app owners in `dynamic_author`; the
//! saved objects are read through the document and the T6-D2 model.

#[cfg(test)]
use crate::app::test_outcome::succeeds;
use super::dynamic_author::{
    load_draft, ActionDraft, ActionKind, DynamicDraft, FlipDraft, RotationDraft, ValueSetSpec,
};
use super::dynamic_eval::{DynamicModel, ParamValues};
use super::OpenCADStudio;
use codec::entities::{Insert, Line};
use codec::objects::{DynamicBlockData, ObjectType};
use codec::tables::BlockRecord;
use codec::types::{Vector2, Vector3};
use codec::{CadDocument, DxfWriter, EntityType, Handle};

const BLOCK: &str = "T6D3_AUTHOR";

/// Four collinear lines in block coordinates, and a reference to the block.
pub(crate) fn fixture() -> (OpenCADStudio, Handle, Vec<Handle>) {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    let definition = app.tabs[i].scene.document.allocate_handle();
    let block_handle = app.tabs[i].scene.document.allocate_handle();
    let end_handle = app.tabs[i].scene.document.allocate_handle();
    let mut record = BlockRecord::new(BLOCK);
    record.handle = definition;
    record.block_entity_handle = block_handle;
    record.block_end_handle = end_handle;
    app.tabs[i]
        .scene
        .document
        .block_records
        .add(record)
        .unwrap();
    // The BLOCK and ENDBLK entities every block definition has.
    let mut block = codec::entities::Block::new(BLOCK, Vector3::new(0.0, 0.0, 0.0));
    block.common.handle = block_handle;
    block.common.owner_handle = definition;
    app.tabs[i]
        .scene
        .document
        .add_entity(EntityType::Block(block))
        .unwrap();
    let mut block_end = codec::entities::BlockEnd::new();
    block_end.common.handle = end_handle;
    block_end.common.owner_handle = definition;
    app.tabs[i]
        .scene
        .document
        .add_entity(EntityType::BlockEnd(block_end))
        .unwrap();
    let mut members = Vec::new();
    for from in [0.0, 10.0, 20.0, 30.0] {
        let mut line = Line::new();
        line.start = Vector3::new(from, 0.0, 0.0);
        line.end = Vector3::new(from + 10.0, 0.0, 0.0);
        line.common.owner_handle = definition;
        members.push(
            app.tabs[i]
                .scene
                .document
                .add_entity(EntityType::Line(line))
                .unwrap(),
        );
    }
    let insert = Insert::new(BLOCK, Vector3::new(100.0, 0.0, 0.0));
    let insert = app.tabs[i]
        .scene
        .document
        .add_entity(EntityType::Insert(insert))
        .unwrap();
    (app, insert, members)
}

pub(crate) fn begin(app: &mut OpenCADStudio, insert: Handle) {
    succeeds(app, |a| a.dispatch_command(&format!("BEDIT_BEGIN:{}", insert.value())));
    let i = app.active_tab;
    assert!(
        app.tabs[i].active_block_edit.is_some(),
        "BEDIT opens the editor"
    );
}

pub(crate) fn definition(app: &OpenCADStudio) -> Handle {
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .block_records
        .get(BLOCK)
        .expect("the block is defined")
        .handle
}

pub(crate) fn doc(app: &OpenCADStudio) -> &CadDocument {
    &app.tabs[app.active_tab].scene.document
}

fn stretch_action() -> ActionDraft {
    ActionDraft {
        name: "Stretch1".into(),
        parameter: 0,
        display: Vector3::new(300.0, 20.0, 0.0),
        multiplier: 1.0,
        parameter_ids: Vec::new(),
        kind: ActionKind::Stretch {
            frame: (Vector2::new(25.0, -5.0), Vector2::new(45.0, 5.0)),
            members: Vec::new(),
            dependencies: Vec::new(),
        },
    }
}

/// Builds the sample block: a visibility parameter with states Small (members 0,
/// 1) and Large (members 2, 3); a linear parameter 600/700/800 driving a stretch of
/// members 2 and 3; then BSAVE. Returns the member handles.
fn author_sample(app: &mut OpenCADStudio, members: &[Handle]) {
    let i = app.active_tab;
    app.author_add_visibility(i, "Size", "Block size", Vector3::new(0.0, 40.0, 0.0))
        .unwrap();
    app.author_add_state(i, "Small").unwrap();
    app.author_add_state(i, "Large").unwrap();
    app.author_make_current(i, "Small").unwrap();
    app.author_set_visibility(i, &members[0..2], true, false)
        .unwrap();
    app.author_make_current(i, "Large").unwrap();
    app.author_set_visibility(i, &members[2..4], true, false)
        .unwrap();
    app.author_make_current(i, "Small").unwrap();
    app.author_add_linear(
        i,
        "Width",
        "Width of the block",
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(600.0, 0.0, 0.0),
        ValueSetSpec::List(vec![600.0, 700.0, 800.0]),
    )
    .unwrap();
    let mut action = stretch_action();
    action.kind = ActionKind::Stretch {
        frame: (Vector2::new(25.0, -5.0), Vector2::new(45.0, 5.0)),
        members: vec![(members[2], vec![1]), (members[3], vec![1])],
        dependencies: vec![members[2], members[3]],
    };
    app.author_add_action(i, action).unwrap();
    succeeds(app, |a| a.dispatch_command("BSAVE"));
}

fn graph_of(doc: &CadDocument, definition: Handle) -> &codec::objects::BlockEvaluationGraph {
    doc.objects
        .values()
        .find_map(|object| match object {
            ObjectType::DynamicBlock(value) => match &value.data {
                DynamicBlockData::EvaluationGraph(graph)
                    if doc.owner_chain_reaches(value.owner, definition) =>
                {
                    Some(graph)
                }
                _ => None,
            },
            _ => None,
        })
        .expect("the saved block has an evaluation graph")
}

#[test]
fn bsave_writes_the_visibility_linear_and_stretch_objects_with_one_graph() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_sample(&mut app, &members);
    let d = definition(&app);
    let doc = doc(&app);

    // Member identity tags: every member carries one, so references match them.
    for member in &members {
        assert!(
            codec::objects::block_element_tag(
                &doc.get_entity(*member).unwrap().common().extended_data
            )
            .is_some(),
            "member {:X} carries an AcDbBlockRepETag",
            member.value()
        );
    }

    // The visibility parameter: two states listing the members that are visible.
    let vis = doc
        .block_visibility_param_for_def(d)
        .expect("visibility parameter");
    assert_eq!(vis.name, "Size");
    assert_eq!(vis.states.len(), 2);
    assert_eq!(vis.states[0].name, "Small");
    assert_eq!(vis.states[0].visible_blocks, members[0..2].to_vec());
    assert_eq!(vis.states[1].visible_blocks, members[2..4].to_vec());
    assert_eq!(vis.all_blocks, members);

    // One graph: 4 visibility nodes, then the linear group (4) and its stretch (1).
    let graph = graph_of(doc, d);
    assert_eq!(graph.nodes.len(), 9);
    assert_eq!(graph.edges.len(), 7);
    assert_eq!(graph.first_node_id, 9);

    // The linear parameter and its value set, and the stretch action it drives.
    let model = DynamicModel::build(doc, d).expect("the saved block is evaluable");
    assert_eq!(model.linear.len(), 1);
    assert_eq!(model.linear[0].name, "Width");
    assert_eq!(model.linear[0].set.check("Width", 700.0), Ok(700.0));
    assert!(model.linear[0].set.check("Width", 650.0).is_err());
    assert_eq!(model.actions.len(), 1);
}

#[test]
fn the_saved_block_reads_back_from_dxf_with_the_same_parameters() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_sample(&mut app, &members);
    let d = definition(&app);
    let bytes = DxfWriter::new(doc(&app)).write_to_vec().unwrap();
    let reopened = crate::io::load_bytes("t6d3-author.dxf", bytes).expect("reopen the saved block");
    let d2 = reopened
        .block_records
        .get(BLOCK)
        .expect("the block is read back")
        .handle;
    let vis = reopened
        .block_visibility_param_for_def(d2)
        .expect("visibility parameter read back");
    assert_eq!(
        vis.states
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["Small", "Large"]
    );
    assert_eq!(vis.states[1].visible_blocks.len(), 2);
    let model = DynamicModel::build(&reopened, d2).expect("the read-back block is evaluable");
    assert_eq!(model.linear.len(), 1);
    assert_eq!(model.linear[0].set.check("Width", 800.0), Ok(800.0));
    assert_eq!(model.actions.len(), 1);
    let _ = d;
}

#[test]
fn discard_returns_to_the_last_bsave_and_refused_edits_change_nothing() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_sample(&mut app, &members);
    let i = app.active_tab;

    // Edits after the save, then Discard: the saved states come back.
    app.author_add_state(i, "Extra").unwrap();
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_DISCARD"));
    let d = definition(&app);
    assert_eq!(
        doc(&app)
            .block_visibility_param_for_def(d)
            .unwrap()
            .states
            .len(),
        2,
        "Discard keeps the saved objects, not the unsaved state"
    );

    // Refused operations leave the draft exactly as it was.
    begin(&mut app, insert);
    let i = app.active_tab;
    let before = app.tabs[i].block_edits[0].dynamic.clone();
    assert!(
        app.author_add_visibility(i, "Again", "", Vector3::new(0.0, 0.0, 0.0))
            .is_err(),
        "second visibility parameter"
    );
    assert!(app.author_add_state(i, "Small").is_err(), "duplicate state");
    assert!(
        app.author_rename_state(i, "Small", "Large").is_err(),
        "rename to an existing state"
    );
    assert!(app.author_make_current(i, "Nope").is_err(), "unknown state");
    assert!(
        app.author_set_visibility(i, &[Handle::new(999_999)], true, true)
            .is_err(),
        "a handle that is not a member"
    );
    assert!(
        app.author_add_linear(
            i,
            "Bad",
            "",
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
            ValueSetSpec::Increment {
                minimum: 8.0,
                maximum: 2.0,
                increment: 1.0
            }
        )
        .is_err(),
        "a maximum below the minimum"
    );
    assert!(
        app.author_add_linear(
            i,
            "Zero",
            "",
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(0.0, 0.0, 0.0),
            ValueSetSpec::None
        )
        .is_err(),
        "a zero-length parameter"
    );
    assert!(
        app.author_add_action(
            i,
            ActionDraft {
                parameter: 9,
                ..stretch_action()
            }
        )
        .is_err(),
        "an action without its parameter"
    );
    assert_eq!(
        app.tabs[i].block_edits[0].dynamic, before,
        "refused edits leave the draft unchanged"
    );
}

/// Reads an AutoCAD re-save of the sample block (`T6D3_ACAD_RESAVE` = its path) and
/// checks that the parameters, states, value set and stretch action are the ones
/// TYREX authored. Runs only when the variable is set; `T6D3_ACAD_STATES` names the
/// states the file must hold (default "Small,Large").
#[ignore = "set T6D3_ACAD_RESAVE and run with --ignored"]
#[test]
fn t6d3_read_autocad_resave_keeps_the_authored_block() {
    let Some(path) = std::env::var_os("T6D3_ACAD_RESAVE") else {
        return;
    };
    let bytes = std::fs::read(&path).expect("read the AutoCAD re-save");
    let reopened =
        crate::io::load_bytes("t6d3-acad-resave.dxf", bytes).expect("TYREX reads the AutoCAD file");
    let d = reopened
        .block_records
        .get(BLOCK)
        .expect("the block is read back")
        .handle;
    let vis = reopened
        .block_visibility_param_for_def(d)
        .expect("visibility parameter read back");
    let states: Vec<(&str, usize)> = vis
        .states
        .iter()
        .map(|s| (s.name.as_str(), s.visible_blocks.len()))
        .collect();
    // `T6D3_ACAD_STATES` lists the state names the file must hold, in order.
    let expected = std::env::var("T6D3_ACAD_STATES").unwrap_or_else(|_| "Small,Large".into());
    let names: Vec<&str> = states.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, expected.split(',').collect::<Vec<_>>());
    assert_eq!(states[0].1, 2, "Small keeps its two members");
    let model = DynamicModel::build(&reopened, d).expect("the AutoCAD file evaluates");
    assert_eq!(model.linear.len(), 1);
    assert_eq!(model.linear[0].name, "Width");
    let set = &model.linear[0].set;
    assert_eq!(set.check("Width", 600.0), Ok(600.0));
    assert_eq!(set.check("Width", 800.0), Ok(800.0));
    assert!(set.check("Width", 650.0).is_err(), "650 is not in the list");
    assert_eq!(model.actions.len(), 1);
    match &model.actions[0] {
        super::dynamic_eval::DynAction::Stretch { handles, .. } => assert_eq!(handles.len(), 2),
        other => panic!("expected the stretch action, got {other:?}"),
    }
}

/// The first INSERT of the drawing (the reference to the authored block).
pub(crate) fn first_insert(doc: &CadDocument) -> Handle {
    doc.entities()
        .find_map(|entity| match entity {
            EntityType::Insert(insert) => Some(insert.common.handle),
            _ => None,
        })
        .expect("the drawing has a reference")
}

/// The T6-D2 evaluator, through its owner: the Width row of a reference of the
/// authored block takes a listed value and the stretch moves the members.
#[test]
fn the_evaluator_drives_a_reference_of_the_authored_block_through_the_owner() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_sample(&mut app, &members);
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));
    let i = app.active_tab;
    let insert = first_insert(doc(&app));

    app.set_dynamic_distance(i, insert, 0, 700.0)
        .expect("700 is a listed width");
    let block = match doc(&app).get_entity(first_insert(doc(&app))) {
        Some(EntityType::Insert(reference)) => reference.block_name.clone(),
        _ => panic!("the reference is still there"),
    };
    assert!(
        block.starts_with("*U"),
        "the reference has its own copy: {block}"
    );
    let copy = doc(&app)
        .block_records
        .get(&block)
        .expect("the copy exists");
    let mut ends: Vec<(f64, f64)> = copy
        .entity_handles
        .iter()
        .filter_map(|h| match doc(&app).get_entity(*h) {
            Some(EntityType::Line(line)) => Some((line.start.x, line.end.x)),
            _ => None,
        })
        .collect();
    ends.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(
        ends,
        vec![(0.0, 10.0), (10.0, 20.0), (20.0, 130.0), (30.0, 140.0)],
        "the stretch moves the end points of the two stretched members by 100"
    );

    let error = app
        .set_dynamic_distance(i, first_insert(doc(&app)), 0, 650.0)
        .expect_err("650 is not in the list");
    assert!(error.contains("one of"), "{error}");
}

/// BSAVE through DWG 2018 and reopen: the parameters, states and value set survive.
#[test]
fn the_saved_block_reads_back_from_dwg_with_the_same_parameters() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_sample(&mut app, &members);
    let d = definition(&app);
    let bytes = crate::io::save_to_bytes(doc(&app), "dwg", codec::DxfVersion::AC1032)
        .expect("save the authored block as DWG 2018");
    let reopened = crate::io::load_bytes("t6d3-author.dwg", bytes).expect("reopen the DWG");
    let d2 = reopened
        .block_records
        .get(BLOCK)
        .expect("the block is read back")
        .handle;
    let vis = reopened
        .block_visibility_param_for_def(d2)
        .expect("visibility parameter");
    assert_eq!(vis.states.len(), 2);
    assert_eq!(vis.states[0].visible_blocks.len(), 2);
    let model = DynamicModel::build(&reopened, d2).expect("the DWG copy evaluates");
    assert_eq!(model.linear[0].set.check("Width", 800.0), Ok(800.0));
    assert_eq!(model.actions.len(), 1);
    let _ = d;
}

/// A new application holding `doc` as its drawing (a file just opened).
fn app_with_doc(doc: CadDocument) -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.tabs[i].scene.document = doc;
    app
}

fn graph_handle(doc: &CadDocument, definition: Handle) -> Handle {
    doc.objects
        .iter()
        .find_map(|(handle, object)| match object {
            ObjectType::DynamicBlock(value)
                if matches!(value.data, DynamicBlockData::EvaluationGraph(_))
                    && doc.owner_chain_reaches(value.owner, definition) =>
            {
                Some(*handle)
            }
            _ => None,
        })
        .expect("the block has its evaluation graph")
}

/// BEDIT reopens a saved block: its draft is loaded, so a state can be added and
/// the block saved again with its linear parameter and stretch intact.
#[test]
fn a_saved_block_takes_a_new_state_when_bedit_reopens_it() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_sample(&mut app, &members);
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));

    begin(&mut app, insert);
    let i = app.active_tab;
    app.author_add_state(i, "Third")
        .expect("the reopened block takes a new state");
    succeeds(&mut app, |a| a.dispatch_command("BSAVE"));
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));

    let d = definition(&app);
    let doc = doc(&app);
    let vis = doc
        .block_visibility_param_for_def(d)
        .expect("visibility parameter");
    let names: Vec<&str> = vis.states.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Small", "Large", "Third"]);
    let model = DynamicModel::build(doc, d).expect("the block still evaluates");
    assert_eq!(model.linear.len(), 1);
    assert_eq!(model.actions.len(), 1);
    assert_eq!(
        graph_of(doc, d).nodes.len(),
        9,
        "the graph is rebuilt, not duplicated"
    );
}

/// A DXF saved by TYREX reopens into an editable draft: BEDIT adds a state and
/// BSAVE writes the block again, still readable as the same parameters.
#[test]
fn a_dxf_saved_block_reopens_into_an_editable_draft() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_sample(&mut app, &members);
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));
    let bytes = crate::io::save_to_bytes(doc(&app), "dxf", codec::DxfVersion::AC1032)
        .expect("save the authored block as DXF 2018");
    let reopened = crate::io::load_bytes("t6d3-author.dxf", bytes).expect("reopen the DXF");

    let mut app = app_with_doc(reopened);
    let insert = first_insert(doc(&app));
    begin(&mut app, insert);
    let i = app.active_tab;
    app.author_add_state(i, "Third")
        .expect("the reopened DXF block takes a new state");
    succeeds(&mut app, |a| a.dispatch_command("BSAVE"));
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));

    let bytes = crate::io::save_to_bytes(doc(&app), "dxf", codec::DxfVersion::AC1032)
        .expect("save the edited block as DXF 2018");
    let again = crate::io::load_bytes("t6d3-author-state3.dxf", bytes).expect("reopen again");
    let d = again
        .block_records
        .get(BLOCK)
        .expect("the block is read back")
        .handle;
    let vis = again
        .block_visibility_param_for_def(d)
        .expect("visibility parameter");
    assert_eq!(vis.states.len(), 3);
    assert_eq!(vis.states[2].name, "Third");
    let model = DynamicModel::build(&again, d).expect("the edited block evaluates");
    assert_eq!(model.linear[0].set.check("Width", 700.0), Ok(700.0));
    assert_eq!(model.actions.len(), 1);
}

/// A dynamic block with an object this version does not author opens as geometry
/// and refuses authoring with the existing message.
#[test]
fn a_block_with_another_dynamic_kind_stays_refused_for_authoring() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_sample(&mut app, &members);
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));
    let d = definition(&app);
    let graph = graph_handle(doc(&app), d);
    let flip = app.tabs[app.active_tab].scene.document.allocate_handle();
    let mut object = codec::objects::DynamicBlockObject::new("BLOCKFLIPGRIP", "AcDbBlockFlipGrip");
    object.handle = flip;
    object.owner = graph;
    object.data = DynamicBlockData::FlipGripEntity;
    app.tabs[app.active_tab]
        .scene
        .document
        .objects
        .insert(flip, ObjectType::DynamicBlock(object));

    begin(&mut app, insert);
    let i = app.active_tab;
    assert!(
        app.tabs[app.active_tab].active_block_edit.is_some(),
        "the block opens as geometry"
    );
    let error = app
        .author_add_state(i, "Third")
        .expect_err("a block with another kind is refused for authoring");
    assert!(error.contains("cannot edit"), "got: {error}");
}

/// Acceptance generator for the headless AutoCAD check (plan/autocad/scripts
/// t6d3-acc-*.scr). It runs only when `T6D3_ACCEPT_DIR` names a directory and
/// writes three files there:
/// - `t6d3-author-2018.dxf` and `t6d3-author-2018.dwg`: the sample block as authored;
/// - `t6d3-author-state3-2018.dxf`: the same file reopened, edited in BEDIT (a state
///   named "Third" added), saved with BSAVE and written as DXF 2018.
#[ignore = "set T6D3_ACCEPT_DIR and run with --ignored"]
#[test]
fn t6d3_write_acceptance_files() {
    let Some(dir) = std::env::var_os("T6D3_ACCEPT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_sample(&mut app, &members);
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));
    for (ext, name) in [
        ("dxf", "t6d3-author-2018.dxf"),
        ("dwg", "t6d3-author-2018.dwg"),
    ] {
        let bytes = crate::io::save_to_bytes(doc(&app), ext, codec::DxfVersion::AC1032)
            .expect("save the authored block");
        std::fs::write(dir.join(name), bytes).expect("write the acceptance file");
    }

    let bytes = crate::io::save_to_bytes(doc(&app), "dxf", codec::DxfVersion::AC1032)
        .expect("save the authored block as DXF");
    let reopened = crate::io::load_bytes("t6d3-author-2018.dxf", bytes).expect("reopen");
    let mut app = app_with_doc(reopened);
    let insert = first_insert(doc(&app));
    begin(&mut app, insert);
    let i = app.active_tab;
    app.author_add_state(i, "Third").expect("add a state");
    succeeds(&mut app, |a| a.dispatch_command("BSAVE"));
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));
    let bytes = crate::io::save_to_bytes(doc(&app), "dxf", codec::DxfVersion::AC1032)
        .expect("save the edited block");
    std::fs::write(dir.join("t6d3-author-state3-2018.dxf"), bytes).expect("write the file");
    // The polyline rectangle with a stretch over two of its vertices and a circle.
    let (mut poly, poly_insert, poly_members) = polyline_block();
    begin(&mut poly, poly_insert);
    let pi = poly.active_tab;
    poly.author_add_linear(
        pi,
        "Width",
        "",
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(600.0, 0.0, 0.0),
        ValueSetSpec::List(vec![600.0, 700.0]),
    )
    .expect("the polyline block's linear parameter");
    poly.apply_author_request(
        pi,
        crate::modules::draw::modify::block_author::AuthorRequest::Stretch {
            name: "Stretch".into(),
            parameter: "Width".into(),
            display: [0.0, 0.0, 0.0],
            frame: [[35.0, -5.0], [70.0, 25.0]],
            members: poly_members.iter().map(|h| h.value()).collect(),
        },
    )
    .expect("the polyline stretch");
    succeeds(&mut poly, |a| a.dispatch_command("BSAVE"));
    succeeds(&mut poly, |a| a.dispatch_command("BEDIT_SAVE"));
    let bytes = crate::io::save_to_bytes(doc(&poly), "dxf", codec::DxfVersion::AC1032)
        .expect("save the polyline block");
    std::fs::write(dir.join("t6d3-polyline-2018.dxf"), bytes).expect("write the file");
}

/// BSAVE and BEDIT_SAVE in one session leave the existing reference dynamic: the
/// Properties panel shows its Custom row and the parameter grip, with no reopen.
#[test]
fn a_saved_block_is_dynamic_in_the_same_session_without_a_reopen() {
    let (mut app, insert, _members) = fixture();
    begin(&mut app, insert);
    let i = app.active_tab;
    app.author_add_linear(
        i,
        "Width",
        "",
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(600.0, 0.0, 0.0),
        ValueSetSpec::List(vec![600.0, 700.0, 800.0]),
    )
    .expect("add the linear parameter");
    succeeds(&mut app, |a| a.dispatch_command("BSAVE"));
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));

    let reference = first_insert(doc(&app));
    app.tabs[i].scene.replace_selection_exact(&[reference]);
    app.refresh_selected_grips();
    app.refresh_properties();

    let custom = app.tabs[i]
        .properties
        .sections
        .iter()
        .find(|s| s.title == "Custom")
        .expect("the reference shows a Custom section without a reopen");
    assert!(
        custom.props.iter().any(|p| p.label.contains("Width")),
        "the Width row is listed: {:?}",
        custom
            .props
            .iter()
            .map(|p| p.label.clone())
            .collect::<Vec<_>>()
    );
    assert!(
        app.tabs[i]
            .selected_grips
            .iter()
            .any(|g| crate::app::dynamic_params::is_reference_grip(g.id)),
        "the reference offers its parameter grip"
    );
    app.set_dynamic_distance(i, reference, 0, 700.0)
        .expect("the Width row takes 700 in the same session");
}

/// The Block Editor overlay: parameters, grips and action markers are wires in block
/// coordinates, appear while the editor is open, and add nothing to the document.
#[test]
fn the_overlay_draws_parameters_and_actions_without_document_geometry() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    let i = app.active_tab;
    app.author_add_linear(
        i,
        "Width",
        "",
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(600.0, 0.0, 0.0),
        ValueSetSpec::List(vec![600.0, 700.0, 800.0]),
    )
    .expect("add the linear parameter");
    let entities_before = doc(&app).entities().count();
    let linear_only = app.tabs[i].scene.block_editor_overlay.clone();
    // The segment first, then the two end ticks and the grip square.
    assert_eq!(linear_only.len(), 4, "a segment, two ticks and a grip");
    assert_eq!(wire_points(&linear_only[0])[0], [0.0, 0.0, 0.0]);
    assert_eq!(wire_points(&linear_only[0])[1], [600.0, 0.0, 0.0]);

    app.author_add_action(i, stretch_action_over(&members, 0))
        .expect("add the stretch");
    let overlay = app.tabs[i].scene.block_editor_overlay.clone();
    assert_eq!(overlay.len(), 5, "the action adds one marker");
    assert_eq!(
        doc(&app).entities().count(),
        entities_before,
        "the overlay is not written to the document"
    );

    // Highlighting an action adds its two member lines in the highlight colour.
    app.refresh_block_overlay(i, Some(0));
    assert_eq!(app.tabs[i].scene.block_editor_overlay.len(), 7);

    // Saving and closing leave the editor, so its overlay goes.
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));
    assert!(app.tabs[i].scene.block_editor_overlay.is_empty());
}

/// A stretch action over `members[2..4]`, with the frame of the stretch tests.
fn stretch_action_over(members: &[Handle], parameter: usize) -> ActionDraft {
    ActionDraft {
        kind: ActionKind::Stretch {
            frame: (Vector2::new(25.0, -5.0), Vector2::new(45.0, 5.0)),
            members: vec![(members[2], vec![1]), (members[3], vec![1])],
            dependencies: vec![members[2], members[3]],
        },
        parameter,
        ..stretch_action()
    }
}

/// The f64 points of a wire: the high and residual parts added back together.
fn wire_points(wire: &crate::scene::model::wire_model::WireModel) -> Vec<[f64; 3]> {
    wire.points
        .iter()
        .zip(wire.points_low.iter())
        .map(|(hi, lo)| {
            [
                hi[0] as f64 + lo[0] as f64,
                hi[1] as f64 + lo[1] as f64,
                hi[2] as f64 + lo[2] as f64,
            ]
        })
        .collect()
}

/// A block of a rectangle polyline (0,0) (40,0) (40,20) (0,20), closed, and a
/// circle of radius 3 at (60,10). Returns the app, the reference, and the members.
fn polyline_block() -> (OpenCADStudio, Handle, Vec<Handle>) {
    let (mut app, insert, _lines) = fixture();
    let i = app.active_tab;
    let definition = definition(&app);
    let mut poly = codec::entities::LwPolyline::from_points(vec![
        Vector2::new(0.0, 0.0),
        Vector2::new(40.0, 0.0),
        Vector2::new(40.0, 20.0),
        Vector2::new(0.0, 20.0),
    ]);
    poly.is_closed = true;
    poly.common.owner_handle = definition;
    let poly = app.tabs[i]
        .scene
        .document
        .add_entity(EntityType::LwPolyline(poly))
        .unwrap();
    let mut circle = codec::entities::Circle::new();
    circle.center = Vector3::new(60.0, 10.0, 0.0);
    circle.radius = 3.0;
    circle.common.owner_handle = definition;
    let circle = app.tabs[i]
        .scene
        .document
        .add_entity(EntityType::Circle(circle))
        .unwrap();
    (app, insert, vec![poly, circle])
}

/// Stretch over a polyline and a circle: the polyline's vertices inside the frame
/// move by their index, and a circle wholly inside the frame moves as a whole.
#[test]
fn a_polyline_and_a_circle_stretch_by_the_stretch_command_rules() {
    let (mut app, insert, members) = polyline_block();
    begin(&mut app, insert);
    let i = app.active_tab;
    app.author_add_linear(
        i,
        "Width",
        "",
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(600.0, 0.0, 0.0),
        ValueSetSpec::List(vec![600.0, 700.0]),
    )
    .expect("the linear parameter");
    // The frame holds the two right-hand vertices (40,0) and (40,20) and the whole
    // circle (57..63, 7..13).
    let frame = (Vector2::new(35.0, -5.0), Vector2::new(70.0, 25.0));
    app.author_add_action(
        i,
        ActionDraft {
            name: "Stretch1".into(),
            parameter: 0,
            display: Vector3::new(0.0, 0.0, 0.0),
            multiplier: 1.0,
            parameter_ids: Vec::new(),
            kind: ActionKind::Stretch {
                frame,
                members: vec![(members[0], vec![1, 2]), (members[1], Vec::new())],
                dependencies: members.clone(),
            },
        },
    )
    .expect("the stretch over the polyline and the circle");
    succeeds(&mut app, |a| a.dispatch_command("BSAVE"));
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));

    let reference = first_insert(doc(&app));
    app.set_dynamic_distance(i, reference, 0, 700.0)
        .expect("Width takes 700");
    let block = match doc(&app).get_entity(reference) {
        Some(EntityType::Insert(insert)) => insert.block_name.clone(),
        _ => panic!("the reference is there"),
    };
    let copy = doc(&app)
        .block_records
        .get(&block)
        .expect("the copy exists");
    let mut polyline = None;
    let mut circle_center = None;
    for handle in &copy.entity_handles {
        match doc(&app).get_entity(*handle) {
            Some(EntityType::LwPolyline(poly)) => polyline = Some(poly.vertices.clone()),
            Some(EntityType::Circle(c)) => circle_center = Some(c.center.x),
            _ => {}
        }
    }
    let vertices = polyline.expect("the polyline copy");
    let xs: Vec<f64> = vertices.iter().map(|v| v.location.x).collect();
    assert_eq!(
        xs,
        vec![0.0, 140.0, 140.0, 0.0],
        "vertices 1 and 2 move by 100"
    );
    assert_eq!(
        circle_center,
        Some(160.0),
        "the circle moves as a whole by 100"
    );
}

/// BACTION's frame rule computes the indexes itself: a polyline's vertices inside the
/// frame and a circle wholly inside it, with no vertex indexes for the circle.
#[test]
fn the_stretch_request_computes_polyline_vertex_indexes_and_whole_circles() {
    use crate::modules::draw::modify::block_author::AuthorRequest;
    let (mut app, insert, members) = polyline_block();
    begin(&mut app, insert);
    let i = app.active_tab;
    app.author_add_linear(
        i,
        "Width",
        "",
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(600.0, 0.0, 0.0),
        ValueSetSpec::List(vec![600.0, 700.0]),
    )
    .expect("the linear parameter");
    app.apply_author_request(
        i,
        AuthorRequest::Stretch {
            name: "Stretch".into(),
            parameter: "Width".into(),
            display: [0.0, 0.0, 0.0],
            frame: [[35.0, -5.0], [70.0, 25.0]],
            members: members.iter().map(|h| h.value()).collect(),
        },
    )
    .expect("the stretch is added from the frame");
    let action = &app.tabs[i].block_edits[0].dynamic.actions[0];
    match &action.kind {
        ActionKind::Stretch { members: moved, .. } => {
            assert!(
                moved.contains(&(members[0], vec![1, 2])),
                "polyline vertices 1 and 2: {moved:?}"
            );
            assert!(
                moved.contains(&(members[1], Vec::new())),
                "the circle as a whole: {moved:?}"
            );
        }
        other => panic!("expected a stretch, got {other:?}"),
    }
}

/// Reads AutoCAD's re-save of the polyline block (`T6D3_ACAD_POLYLINE` = its path): the
/// stretch keeps the polyline's vertices 1 and 2 and the circle as a whole member.
#[ignore = "set T6D3_ACAD_POLYLINE and run with --ignored"]
#[test]
fn t6d3_read_autocad_polyline_stretch() {
    let Some(path) = std::env::var_os("T6D3_ACAD_POLYLINE") else {
        return;
    };
    let bytes = std::fs::read(&path).expect("read the AutoCAD re-save");
    let reopened =
        crate::io::load_bytes("t6d3-acad-polyline.dxf", bytes).expect("TYREX reads the file");
    let d = reopened.block_records.get(BLOCK).expect("the block").handle;
    let model = DynamicModel::build(&reopened, d).expect("the file evaluates");
    assert_eq!(model.actions.len(), 1);
    match &model.actions[0] {
        super::dynamic_eval::DynAction::Stretch { handles, .. } => {
            let indexes: Vec<Vec<i32>> = handles.iter().map(|(_, i)| i.clone()).collect();
            assert!(
                indexes.contains(&vec![1, 2]),
                "polyline vertices 1 and 2: {indexes:?}"
            );
            assert!(
                indexes.contains(&Vec::new()),
                "the circle as a whole: {indexes:?}"
            );
        }
        other => panic!("expected the stretch, got {other:?}"),
    }
}

// ---- T6-D3b: flip and rotation parameters and actions ----

fn flip_hinge() -> FlipDraft {
    FlipDraft {
        name: "Hinge".into(),
        description: "Sets the hinge side".into(),
        base: Vector3::new(0.0, 0.0, 0.0),
        end: Vector3::new(0.0, 100.0, 0.0),
        label: Vector3::new(-50.0, 0.0, 0.0),
        base_state: "Left".into(),
        flipped_state: "Right".into(),
    }
}

fn rotation_arm() -> RotationDraft {
    RotationDraft {
        name: "Angle".into(),
        description: "Sets the rotation angle in plan view".into(),
        base: Vector3::new(200.0, 0.0, 0.0),
        angle_point: Vector3::new(250.0, 0.0, 0.0),
        values: ValueSetSpec::None,
    }
}

/// A flip about the Y axis (base (0,0), end (0,100)) driving a flip action on
/// members 0 and 1, and a rotation about (200,0) with its arm to (250,0) driving a
/// rotate action on members 2 and 3. Then BSAVE.
fn author_flip_and_rotation(app: &mut OpenCADStudio, members: &[Handle]) {
    let i = app.active_tab;
    app.author_add_flip(i, flip_hinge())
        .expect("the flip parameter");
    app.author_add_action(
        i,
        ActionDraft {
            name: "FlipHinge".into(),
            parameter: 0,
            display: Vector3::new(-60.0, 40.0, 0.0),
            multiplier: 1.0,
            parameter_ids: Vec::new(),
            kind: ActionKind::Flip {
                members: vec![members[0], members[1]],
            },
        },
    )
    .expect("the flip action");
    app.author_add_rotation(i, rotation_arm())
        .expect("the rotation parameter");
    app.author_add_action(
        i,
        ActionDraft {
            name: "RotatePlan".into(),
            parameter: 0,
            display: Vector3::new(260.0, 0.0, 0.0),
            multiplier: 1.0,
            parameter_ids: Vec::new(),
            kind: ActionKind::Rotate {
                base: Vector3::new(200.0, 0.0, 0.0),
                members: vec![members[2], members[3]],
            },
        },
    )
    .expect("the rotate action");
    succeeds(app, |a| a.dispatch_command("BSAVE"));
}

/// The dynamic objects the saved definition holds, in no particular order.
fn saved_data(doc: &CadDocument) -> Vec<&DynamicBlockData> {
    doc.objects
        .values()
        .filter_map(|object| match object {
            ObjectType::DynamicBlock(value) => Some(&value.data),
            _ => None,
        })
        .collect()
}

/// The location component named `name`: its own eval node and its grip type.
fn component_named(data: &[&DynamicBlockData], name: &str) -> (i32, i32) {
    data.iter()
        .find_map(|d| match d {
            DynamicBlockData::GripLocationComponent(c) if c.expression == name => {
                Some((c.eval.node_id, c.grip_type))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("the component {name} is written"))
}

/// The draft the open Block Editor edits.
fn draft_of(app: &OpenCADStudio) -> DynamicDraft {
    let i = app.active_tab;
    let index = app.tabs[i]
        .active_block_edit
        .expect("a block editor is open");
    app.tabs[i].block_edits[index].dynamic.clone()
}

#[test]
fn a_rotate_base_off_the_parameter_base_is_written_as_its_1011_offset() {
    use super::dynamic_eval::{self, ParamValues};
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    let i = app.active_tab;
    app.author_add_rotation(i, rotation_arm())
        .expect("the rotation parameter");
    app.author_add_action(
        i,
        ActionDraft {
            name: "RotateAbout50".into(),
            parameter: 0,
            display: Vector3::new(260.0, 0.0, 0.0),
            multiplier: 1.0,
            parameter_ids: Vec::new(),
            kind: ActionKind::Rotate {
                base: Vector3::new(50.0, 0.0, 0.0),
                members: vec![members[2]],
            },
        },
    )
    .expect("the rotate action");
    succeeds(&mut app, |a| a.dispatch_command("BSAVE"));
    // AutoCAD turns a dependent rotate about the parameter base (200,0) plus group
    // 1011, so the point (50,0) is written as the offset (-150,0); 1012 stays zero.
    let rotate = saved_data(doc(&app))
        .into_iter()
        .find_map(|d| match d {
            DynamicBlockData::RotateAction(action) => Some(action.action.clone()),
            _ => None,
        })
        .expect("a rotate action is written");
    assert!(rotate.dependent);
    assert_eq!(rotate.offset, Vector3::new(-150.0, 0.0, 0.0));
    assert_eq!(rotate.base_point, Vector3::ZERO);
    // BEDIT reads the same point back.
    let reopened = super::dynamic_author::load_draft(doc(&app), definition(&app))
        .unwrap()
        .unwrap();
    assert!(matches!(&reopened.actions[0].kind,
        ActionKind::Rotate { base, .. } if *base == Vector3::new(50.0, 0.0, 0.0)));
    // The reference turns the member about (50,0).
    succeeds(&mut app, |a| a.dispatch_command("BCLOSE"));
    let document = &app.tabs[i].scene.document;
    let model = super::dynamic_params::reference_model(document, insert)
        .unwrap()
        .unwrap();
    let line_of = |values: &ParamValues| {
        let eval = dynamic_eval::evaluate(document, &model, values).unwrap();
        match eval.members.iter().find(|(h, _)| *h == members[2]).map(|(_, e)| e) {
            Some(EntityType::Line(line)) => (line.start, line.end),
            other => panic!("member 2 is a line, got {other:?}"),
        }
    };
    let (start, end) = line_of(&ParamValues::defaults(&model));
    let mut values = ParamValues::defaults(&model);
    values
        .angle
        .insert(model.rotations[0].node, std::f64::consts::FRAC_PI_2);
    let (turned_start, turned_end) = line_of(&values);
    let quarter = |p: Vector3| Vector3::new(50.0 - p.y, p.x - 50.0, p.z);
    for (got, want) in [(turned_start, quarter(start)), (turned_end, quarter(end))] {
        assert!((got.x - want.x).abs() < 1e-9 && (got.y - want.y).abs() < 1e-9, "{got:?} vs {want:?}");
    }
}

#[test]
fn authored_flip_and_rotation_are_written_as_autocad_writes_them() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_flip_and_rotation(&mut app, &members);
    let data = saved_data(doc(&app));

    let flip = data
        .iter()
        .find_map(|d| match d {
            DynamicBlockData::FlipParameter(p) => Some(p),
            _ => None,
        })
        .expect("a flip parameter is written");
    let flip_node = flip.parameter.parameter.element.eval.node_id;
    let grip_node = flip.parameter.property_states[0];
    assert_eq!(flip.flip_label, "Hinge");
    assert_eq!(flip.base_state_label, "Left");
    assert_eq!(flip.flipped_state_label, "Right");
    assert_eq!(flip.definition_label_point, Vector3::new(-50.0, 0.0, 0.0));
    assert_eq!(
        flip.flags_96, grip_node,
        "AutoCAD repeats the flip grip's node in flags 96"
    );
    let grip = data
        .iter()
        .find_map(|d| match d {
            DynamicBlockData::FlipGrip(g) => Some(g),
            _ => None,
        })
        .expect("a flip grip is written");
    assert_eq!(grip.grip.element.eval.node_id, grip_node);
    assert_eq!(grip.grip.location, Vector3::new(0.0, 0.0, 0.0));
    assert_eq!(grip.orientation, Vector3::new(0.0, 100.0, 0.0));
    let (combined, combined_type) = component_named(&data, "UpdatedFlip");
    assert_eq!(grip.combined_state, combined);
    assert_eq!(
        combined_type, flip_node,
        "a location component's grip type is the parameter it belongs to"
    );
    let (x, x_type) = component_named(&data, "UpdatedBaseX");
    let (y, _) = component_named(&data, "UpdatedBaseY");
    assert_eq!((grip.grip.flags_91, grip.grip.flags_92), (x, y));
    assert_eq!(x_type, flip_node);

    let flip_action = data
        .iter()
        .find_map(|d| match d {
            DynamicBlockData::FlipAction(a) => Some(a),
            _ => None,
        })
        .expect("a flip action is written");
    assert!(
        flip_action.connections.iter().all(|c| c.code == flip_node),
        "all four flip connections name the parameter"
    );
    assert_eq!(
        flip_action.action.dependencies,
        vec![members[0], members[1]]
    );

    let rotation = data
        .iter()
        .find_map(|d| match d {
            DynamicBlockData::RotationParameter(p) => Some(p),
            _ => None,
        })
        .expect("a rotation parameter is written");
    let rot_node = rotation.parameter.parameter.element.eval.node_id;
    let rot_grip_node = rotation.parameter.property_states[1];
    assert_eq!(rotation.angle_name, "Angle");
    assert_eq!(
        rotation.definition_base_angle_point,
        Vector3::new(250.0, 0.0, 0.0)
    );
    assert_eq!(rotation.angle, 0.0, "the arm is the default angle");
    assert_eq!(
        rotation.value_set.flags, 3,
        "any angle is flags 3, as AutoCAD writes it"
    );
    assert!((rotation.value_set.maximum - std::f64::consts::TAU).abs() < 1e-12);
    assert_eq!(
        rotation.parameter.properties[2].connections[0].name,
        "DisplacementX"
    );
    let rot_grip = data
        .iter()
        .find_map(|d| match d {
            DynamicBlockData::RotationGrip(g) => Some(g),
            _ => None,
        })
        .expect("a rotation grip is written");
    assert_eq!(rot_grip.element.eval.node_id, rot_grip_node);
    assert_eq!(rot_grip.location, Vector3::new(250.0, 0.0, 0.0));
    assert!(rot_grip.insert_cycling);
    assert_eq!(component_named(&data, "UpdatedEndX").1, rot_node);

    let rotate = data
        .iter()
        .find_map(|d| match d {
            DynamicBlockData::RotateAction(a) => Some(a),
            _ => None,
        })
        .expect("a rotate action is written");
    assert_eq!(rotate.connections[0].code, rot_node);
    assert_eq!(rotate.connections[0].name, "AngleDelta");
    // AutoCAD's own rotate actions (every one in the t6x-ref-db samples) are
    // dependent with 1011 = 1012 = 0: the turn is about the parameter base.
    assert_eq!(rotate.action.offset, Vector3::ZERO);
    assert_eq!(rotate.action.base_point, Vector3::ZERO);
    assert!(rotate.action.dependent);
    assert_eq!(
        rotate.action.action.dependencies,
        vec![members[2], members[3]]
    );

    let graph = graph_of(doc(&app), definition(&app));
    assert_eq!(
        graph.nodes.len(),
        11,
        "flip group 5 + rotation group 4 + two actions"
    );
}

#[test]
fn authored_flip_and_rotation_read_back_from_dxf_as_the_same_draft() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_flip_and_rotation(&mut app, &members);
    let written = draft_of(&app);
    let bytes = DxfWriter::new(doc(&app)).write_to_vec().unwrap();
    let reopened =
        crate::io::load_bytes("t6d3b-flip-rotation.dxf", bytes).expect("reopen the saved block");
    let d = reopened
        .block_records
        .get(BLOCK)
        .expect("the block is read back")
        .handle;
    let read = load_draft(&reopened, d)
        .expect("the saved block loads")
        .expect("it has a graph");
    assert_eq!(read.flips, written.flips);
    assert_eq!(read.rotations, written.rotations);
    assert_eq!(read.actions.len(), 2);
    assert_eq!(read.actions[0].kind, written.actions[0].kind);
    assert_eq!(read.actions[1].kind, written.actions[1].kind);
    let model = DynamicModel::build(&reopened, d).expect("the read-back block evaluates");
    assert_eq!(model.flips.len(), 1);
    assert_eq!(model.rotations.len(), 1);
    assert_eq!(model.actions.len(), 2);
}

/// A reference of the authored block: the flip mirrors members 0 and 1 about the Y
/// axis, and the turn of 90 degrees rotates members 2 and 3 about (200, 0).
#[test]
fn the_evaluator_flips_and_turns_a_reference_of_the_authored_block() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_flip_and_rotation(&mut app, &members);
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));
    let i = app.active_tab;
    let reference = first_insert(doc(&app));
    app.set_dynamic_flip(i, reference, 0, true)
        .expect("the flip is set");
    app.set_dynamic_turn(i, reference, 0, std::f64::consts::FRAC_PI_2)
        .expect("the rotation turns");

    let block = match doc(&app).get_entity(first_insert(doc(&app))) {
        Some(EntityType::Insert(r)) => r.block_name.clone(),
        _ => panic!("the reference is still there"),
    };
    assert!(block.starts_with("*U"), "the reference has its own copy");
    let copy = doc(&app)
        .block_records
        .get(&block)
        .expect("the copy exists");
    let mut lines: Vec<[f64; 4]> = copy
        .entity_handles
        .iter()
        .filter_map(|h| match doc(&app).get_entity(*h) {
            Some(EntityType::Line(line)) => Some([
                round6(line.start.x),
                round6(line.start.y),
                round6(line.end.x),
                round6(line.end.y),
            ]),
            _ => None,
        })
        .collect();
    lines.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut expected = vec![
        [0.0, 0.0, -10.0, 0.0],
        [-10.0, 0.0, -20.0, 0.0],
        [200.0, -180.0, 200.0, -170.0],
        [200.0, -170.0, 200.0, -160.0],
    ];
    expected.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(lines, expected);
}

/// DU1-008: a typed turn is kept as the canonical signed turn, the one the grip
/// path and the readback use, so 270 degrees reads back as -90 degrees.
#[test]
fn a_typed_turn_reads_back_as_the_canonical_signed_turn() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_flip_and_rotation(&mut app, &members);
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));
    let i = app.active_tab;
    let reference = first_insert(doc(&app));
    app.set_dynamic_turn(i, reference, 0, 3.0 * std::f64::consts::FRAC_PI_2)
        .expect("the rotation turns");
    let model = super::dynamic_params::reference_model(doc(&app), reference)
        .expect("the reference reads")
        .expect("the reference is dynamic");
    let read = ParamValues::read(doc(&app), reference, &model);
    let turn = read.angle[&model.rotations[0].node];
    assert!(
        (turn + std::f64::consts::FRAC_PI_2).abs() < 1e-12,
        "a 270 degree turn reads as -90 degrees, got {turn}"
    );
}

fn round6(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

#[test]
fn bad_flip_and_rotation_requests_are_refused_and_change_nothing() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    let i = app.active_tab;
    app.author_add_flip(i, flip_hinge()).expect("a valid flip");
    let before = draft_of(&app);

    let mut same_point = flip_hinge();
    same_point.name = "Other".into();
    same_point.end = same_point.base;
    let error = app
        .author_add_flip(i, same_point)
        .expect_err("a flip axis needs two points");
    assert!(error.contains("two different points"), "{error}");

    let mut no_arm = rotation_arm();
    no_arm.name = "Other".into();
    no_arm.angle_point = no_arm.base;
    let error = app
        .author_add_rotation(i, no_arm)
        .expect_err("a rotation needs a radius point");
    assert!(error.contains("radius point"), "{error}");

    let error = app
        .author_add_linear(
            i,
            "Hinge",
            "",
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
            ValueSetSpec::None,
        )
        .expect_err("parameter names are unique across kinds");
    assert!(error.contains("already exists"), "{error}");

    let error = app
        .author_add_action(
            i,
            ActionDraft {
                name: "Rotate1".into(),
                parameter: 0,
                display: Vector3::new(0.0, 0.0, 0.0),
                multiplier: 1.0,
                parameter_ids: Vec::new(),
                kind: ActionKind::Rotate {
                    base: Vector3::new(0.0, 0.0, 0.0),
                    members: vec![members[0]],
                },
            },
        )
        .expect_err("a rotate action needs a rotation parameter");
    assert!(error.contains("rotation parameter"), "{error}");

    let error = app
        .author_add_action(
            i,
            ActionDraft {
                name: "Flip1".into(),
                parameter: 0,
                display: Vector3::new(0.0, 0.0, 0.0),
                multiplier: 1.0,
                parameter_ids: Vec::new(),
                kind: ActionKind::Flip {
                    members: vec![Handle::new(0xFFFF)],
                },
            },
        )
        .expect_err("a flip can only move members of the block");
    assert!(error.contains("is not in this block"), "{error}");

    assert_eq!(draft_of(&app), before, "a refused request changes nothing");
}

#[test]
fn linear_and_visibility_location_components_carry_their_parameter() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_sample(&mut app, &members);
    let data = saved_data(doc(&app));
    let width = data
        .iter()
        .find_map(|d| match d {
            DynamicBlockData::LinearParameter(p) => Some(p),
            _ => None,
        })
        .expect("the linear parameter is written");
    let width_node = width.parameter.parameter.element.eval.node_id;
    assert_eq!(
        width.parameter.properties[2].connections[0].name,
        "DisplacementX"
    );
    assert_eq!(component_named(&data, "UpdatedEndX").1, width_node);
    assert_eq!(component_named(&data, "UpdatedEndY").1, width_node);
    let visibility = doc(&app)
        .block_visibility_params
        .values()
        .next()
        .expect("the visibility parameter is written")
        .eval_node_id;
    assert_eq!(component_named(&data, "UpdatedX").1, visibility);
}

/// Path for the AutoCAD acceptance files (env-guarded; nothing runs without it).
#[ignore = "set T6D3B_ACCEPT_DIR and run with --ignored"]
#[test]
fn t6d3b_write_acceptance_files() {
    let Some(dir) = std::env::var_os("T6D3B_ACCEPT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_flip_and_rotation(&mut app, &members);
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));
    for (ext, name) in [
        ("dxf", "t6d3b-flip-rotation-2018.dxf"),
        ("dwg", "t6d3b-flip-rotation-2018.dwg"),
    ] {
        let bytes = crate::io::save_to_bytes(doc(&app), ext, codec::DxfVersion::AC1032)
            .expect("save the authored block");
        std::fs::write(dir.join(name), bytes).expect("write the acceptance file");
    }
}

/// Reads the file AutoCAD re-saved (`T6D3B_ACAD_RESAVE`): the flip and rotation
/// survive with their parameters, actions and evaluation.
#[ignore = "set T6D3B_ACAD_RESAVE and run with --ignored"]
#[test]
fn t6d3b_read_autocad_resave_keeps_the_flip_and_rotation() {
    let Some(path) = std::env::var_os("T6D3B_ACAD_RESAVE") else {
        return;
    };
    let bytes = std::fs::read(&path).expect("read the AutoCAD re-save");
    let reopened = crate::io::load_bytes("t6d3b-acad-resave.dxf", bytes)
        .expect("TYREX reads the AutoCAD file");
    let d = reopened
        .block_records
        .get(BLOCK)
        .expect("the block is read back")
        .handle;
    let read = load_draft(&reopened, d)
        .expect("the AutoCAD file loads")
        .expect("it has a graph");
    assert_eq!(read.flips.len(), 1);
    assert_eq!(read.flips[0].name, "Hinge");
    assert_eq!(read.flips[0].base_state, "Left");
    assert_eq!(read.flips[0].flipped_state, "Right");
    assert_eq!(read.rotations.len(), 1);
    assert_eq!(read.rotations[0].name, "Angle");
    assert_eq!(read.rotations[0].values, ValueSetSpec::None);
    assert_eq!(read.actions.len(), 2);
    let model = DynamicModel::build(&reopened, d).expect("the AutoCAD file evaluates");
    assert_eq!(model.flips.len(), 1);
    assert_eq!(model.rotations.len(), 1);
}

/// The authored flip and rotation survive a DWG 2018 save and reopen in TYREX.
#[test]
fn authored_flip_and_rotation_read_back_from_dwg_as_the_same_draft() {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    author_flip_and_rotation(&mut app, &members);
    let written = draft_of(&app);
    let bytes = crate::io::save_to_bytes(doc(&app), "dwg", codec::DxfVersion::AC1032)
        .expect("save the authored block as DWG");
    let reopened = crate::io::load_bytes("t6d3b-flip-rotation.dwg", bytes).expect("reopen the DWG");
    let d = reopened
        .block_records
        .get(BLOCK)
        .expect("the block is read back")
        .handle;
    let read = load_draft(&reopened, d)
        .expect("the saved block loads")
        .expect("it has a graph");
    assert_eq!(read.flips, written.flips);
    assert_eq!(read.rotations, written.rotations);
    assert_eq!(
        read.actions.len(),
        2,
        "the flip and the rotate action both come back"
    );
    assert_eq!(read.actions[0].kind, written.actions[0].kind);
    assert_eq!(read.actions[1].kind, written.actions[1].kind);
}

/// T6-D3b item 2: a stretch takes a text member whose insertion point is inside the
/// frame and moves it as a whole, as STRETCH does; the evaluator moves it the same way.
#[test]
fn a_stretch_moves_a_text_member_by_its_insertion_point() {
    let (mut app, insert, _members) = fixture();
    begin(&mut app, insert);
    let i = app.active_tab;
    let definition = definition(&app);
    let mut text = codec::entities::Text::new();
    text.insertion_point = Vector3::new(30.0, 0.0, 0.0);
    text.common.owner_handle = definition;
    let text_handle = app.tabs[i]
        .scene
        .document
        .add_entity(EntityType::Text(text))
        .expect("the text member");
    app.author_add_linear(
        i,
        "Width",
        "",
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(600.0, 0.0, 0.0),
        ValueSetSpec::None,
    )
    .expect("the linear parameter");
    app.apply_author_request(
        i,
        crate::modules::draw::modify::block_author::AuthorRequest::Stretch {
            name: "Stretch".into(),
            parameter: "Width".into(),
            display: [0.0, 0.0, 0.0],
            frame: [[25.0, -5.0], [45.0, 5.0]],
            members: vec![text_handle.value()],
        },
    )
    .expect("the text is inside the frame");
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_SAVE"));
    let reference = first_insert(doc(&app));
    app.set_dynamic_distance(i, reference, 0, 700.0)
        .expect("the reference takes 700");
    let block = match doc(&app).get_entity(first_insert(doc(&app))) {
        Some(EntityType::Insert(r)) => r.block_name.clone(),
        _ => panic!("the reference is still there"),
    };
    let copy = doc(&app)
        .block_records
        .get(&block)
        .expect("the copy exists");
    let texts: Vec<Vector3> = copy
        .entity_handles
        .iter()
        .filter_map(|h| match doc(&app).get_entity(*h) {
            Some(EntityType::Text(t)) => Some(t.insertion_point),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        vec![Vector3::new(130.0, 0.0, 0.0)],
        "the text moves by the stretch"
    );
}
