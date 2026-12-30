//! T6-D3 round 3 item 1: the Block Editor authoring commands (BPARAMETER, BACTION,
//! -BVSTATE, BVHIDE/BVSHOW, BSAVEAS) through the command line with typed points and
//! keywords (the `run` control request feeds the same dispatcher), the selection
//! steps through the command's own hooks, and one control request carrying a
//! finished step as JSON.

#[cfg(test)]
use crate::app::test_outcome::{refused, succeeds};
use super::dynamic_author::{ActionKind, ValueSetSpec};
use super::dynamic_author_tests::{begin, definition, doc, first_insert, fixture};
use super::OpenCADStudio;
use crate::command::CmdResult;
use codec::Handle;
use crate::modules::draw::modify::block_author::AuthorRequest;

/// Runs one command line through the control request (`run`), as a script would.
pub(super) fn run(app: &mut OpenCADStudio, line: &str) {
    let request = serde_json::json!({ "op": "run", "cmd": line }).to_string();
    let reply = app.automation_op(&request);
    assert_eq!(reply["ok"], true, "run {line:?}: {reply}");
}

/// The selection step: the open command gets `handles` as its object selection and
/// Enter ends the selection. A finished request is dispatched, as the host does; a
/// command that moves on to its next prompt keeps waiting.
pub(super) fn select_and_enter(app: &mut OpenCADStudio, handles: &[Handle]) {
    let i = app.active_tab;
    let result = {
        let command = app.tabs[i]
            .active_cmd
            .as_mut()
            .expect("a command waits for objects");
        command.on_selection_complete(handles.to_vec());
        command.on_enter()
    };
    if let CmdResult::Dispatch(text) = result {
        app.tabs[i].active_cmd = None;
        succeeds(app, |a| a.dispatch_command(&text));
    }
}

fn open_editor() -> (OpenCADStudio, Vec<Handle>) {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    (app, members)
}

fn session(app: &OpenCADStudio) -> &crate::modules::draw::modify::block_edit::BlockEditSession {
    &app.tabs[app.active_tab].block_edits[0]
}

pub(super) fn action_editor(
    parameter: &str,
    name: &str,
    action: &str,
) -> (OpenCADStudio, Handle, Vec<Handle>) {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    run(&mut app, parameter);
    run(&mut app, "BACTION");
    answer(&mut app, name);
    answer(&mut app, action);
    (app, insert, members)
}

pub(super) fn save_and_reopen_action(app: &mut OpenCADStudio, insert: Handle) {
    run(app, "BSAVE");
    let draft = session(app).dynamic.clone();
    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(doc(app), ext, codec::DxfVersion::AC1032).unwrap();
        let reopened = crate::io::load_bytes(&format!("action.{ext}"), bytes).unwrap();
        let restored = super::dynamic_author::load_draft(&reopened, definition(app))
            .unwrap()
            .unwrap();
        assert_eq!(restored.actions, draft.actions, "{ext}");
        assert_eq!(restored.action_frames, draft.action_frames, "{ext}");
        assert_eq!(restored.action_connections, draft.action_connections, "{ext}");
        assert_eq!(restored.action_offsets, draft.action_offsets, "{ext}");
        assert_eq!(restored.planar_actions, draft.planar_actions, "{ext}");
    }
    run(app, "BCLOSE");
    begin(app, insert);
    assert_eq!(session(app).dynamic.actions, draft.actions);
    assert_eq!(session(app).dynamic.action_frames, draft.action_frames);
}

fn assert_sample_action_graph(document: &codec::CadDocument, sample: &codec::CadDocument, handle: Handle) {
    use codec::objects::{DynamicBlockData, ObjectType};
    let ObjectType::DynamicBlock(reference) = &sample.objects[&handle] else { panic!("sample action") };
    let written = document.objects.values().find_map(|object| match object {
        ObjectType::DynamicBlock(object) if std::mem::discriminant(&object.data) == std::mem::discriminant(&reference.data) => Some(object),
        _ => None,
    }).unwrap();
    assert_eq!(written.dxf_name, reference.dxf_name);
    assert_eq!(written.cpp_class_name, reference.cpp_class_name);
    let graph = |document: &codec::CadDocument, owner| match &document.objects[&owner] {
        ObjectType::DynamicBlock(object) => match &object.data {
            DynamicBlockData::EvaluationGraph(graph) => graph.clone(),
            _ => panic!("graph"),
        },
        _ => panic!("graph"),
    };
    let written_graph = graph(document, written.owner);
    let reference_graph = graph(sample, reference.owner);
    let destination = written_graph.nodes.iter().find(|node| node.expression == written.handle).unwrap();
    let reference_destination = reference_graph.nodes.iter().find(|node| node.expression == handle).unwrap();
    assert_eq!(destination.edge_flags, reference_destination.edge_flags);
    let edge = written_graph.edges.iter().find(|edge| edge.destination_node == destination.id).unwrap();
    let reference_edge = reference_graph.edges.iter().find(|edge| edge.destination_node == reference_destination.id).unwrap();
    assert_eq!(edge.incoming_edge, reference_edge.incoming_edge);
    if written_graph.nodes.len() == reference_graph.nodes.len() {
        assert_eq!(written_graph.edges, reference_graph.edges);
        for (written, reference) in written_graph.nodes.iter().zip(&reference_graph.nodes) {
            assert_eq!(written.id, reference.id);
            assert_eq!(written.edge_flags, reference.edge_flags);
            assert_eq!(written.node_data, reference.node_data);
        }
    }
}

#[test]
fn scale_base_types_are_authored_saved_reopened_and_round_tripped_as_the_sample() {
    use codec::objects::{DynamicBlockData, ObjectType};
    for independent in [false, true] {
        let (mut app, insert, members) = action_editor(
            "BPARAMETER L N Length 0,0 10,0 0,20 2", "Length", "S",
        );
        assert_eq!(prompt(&app), "Specify base type [Dependent/Independent] <Dependent>:");
        if independent {
            answer(&mut app, "I");
            assert_eq!(prompt(&app), "Specify base point location:");
            answer(&mut app, "5,0");
        } else {
            answer(&mut app, "D");
        }
        assert_eq!(prompt(&app), "Select objects:");
        select_and_enter(&mut app, &members[..1]);
        assert!(app.tabs[app.active_tab].active_cmd.is_none());
        save_and_reopen_action(&mut app, insert);
        let scale = doc(&app).objects.values().find_map(|object| match object {
            ObjectType::DynamicBlock(object) => match &object.data {
                DynamicBlockData::ScaleAction(action) => Some(action),
                _ => None,
            },
            _ => None,
        }).unwrap();
        assert_eq!(scale.action.dependent, !independent);
        assert_eq!(scale.action.action.dependencies, members[..1]);
        // An independent base goes in group 1011 (the offset field), as
        // AutoCAD's ScaleBalla 621 keeps it; 1012 stays zero.
        assert_eq!(scale.action.offset, codec::types::Vector3::new(
            if independent { 5.0 } else { 0.0 }, 0.0, 0.0,
        ));
        assert_eq!(scale.action.base_point, codec::types::Vector3::ZERO);
        if let Some(sample) = super::dynamic_eval_tests::autocad_reference(
            "t6x-ref-db-architectural-metric.dxf",
        ) {
            let ObjectType::DynamicBlock(object) = &sample.objects[&Handle::new(0x118)] else {
                panic!("Door ScaleArc 118")
            };
            let DynamicBlockData::ScaleAction(reference) = &object.data else { panic!("Scale") };
            assert_sample_action_graph(doc(&app), &sample, Handle::new(0x118));
            assert_eq!(scale.flags, reference.flags);
            // ScaleArc 118 is dependent with no offset.
            if !independent {
                assert_eq!(scale.action.offset, reference.action.offset);
            }
            assert_eq!(scale.action.base_point, reference.action.base_point);
            for (written, reference) in scale.connections.iter().zip(&reference.connections)
                .chain(scale.action.connections.iter().zip(&reference.action.connections))
            {
                assert_eq!(written.name, reference.name);
                assert_eq!(written.code, scale.connections[0].code);
            }
            assert_eq!(scale.connections.len(), reference.connections.len());
            assert_eq!(scale.action.connections.len(), reference.action.connections.len());
        }
    }
}

#[test]
fn xy_array_unit_cell_is_authored_as_the_detail_layout_grid_and_round_trips() {
    use codec::objects::{DynamicBlockData, ObjectType};
    for unit_cell in [true, false] {
        let (mut app, insert, members) = action_editor(
            "BPARAMETER X N Grid 0,0 30,20", "Grid", "A",
        );
        assert_eq!(prompt(&app), "Select objects:");
        select_and_enter(&mut app, &members[..1]);
        assert_eq!(prompt(&app), "Enter the distance between rows or specify unit cell (---):");
        if unit_cell {
            answer(&mut app, "0,0");
            answer(&mut app, "10,10");
        } else {
            answer(&mut app, "10");
            assert_eq!(prompt(&app), "Enter the distance between columns (|||):");
            answer(&mut app, "10");
        }
        assert!(app.tabs[app.active_tab].active_cmd.is_none());
        save_and_reopen_action(&mut app, insert);
        let array = doc(&app).objects.values().find_map(|object| match object {
            ObjectType::DynamicBlock(object) => match &object.data {
                DynamicBlockData::ArrayAction(action) => Some(action),
                _ => None,
            },
            _ => None,
        }).unwrap();
        if let Some(sample) = super::dynamic_eval_tests::autocad_reference(
            "t6x-ref-db-annotation-metric.dxf",
        ) {
            let ObjectType::DynamicBlock(object) = &sample.objects[&Handle::new(0x993)] else {
                panic!("Detail Layout Grid Array 993")
            };
            let DynamicBlockData::ArrayAction(reference) = &object.data else { panic!("Array") };
            assert_sample_action_graph(doc(&app), &sample, Handle::new(0x993));
            assert_eq!(array.column_offset, reference.column_offset);
            assert_eq!(array.row_offset, reference.row_offset);
            for (written, reference) in array.connections.iter().zip(&reference.connections) {
                assert_eq!(written.name, reference.name);
                assert_eq!(written.code, array.connections[0].code);
            }
        }
        assert_eq!(array.action.dependencies, members[..1]);
    }
}

#[test]
fn polar_stretch_sets_frames_and_offsets_survive_bedit_bsave_dxf_and_dwg() {
    use codec::objects::{DynamicBlockData, ObjectType};
    let sample = crate::io::load_bytes("polar.dwg", include_bytes!(
        "../../vendor/opencadcodec/tests/fixtures/dynamic-blocks/polar.dwg"
    ).to_vec()).unwrap();
    for base_tied in [false, true] {
        for polygon in [false, true] {
            let (mut app, insert, members) = action_editor(
                "BPARAMETER P N Arm 0,0 10,0 0,10", "Arm", "P",
            );
            assert_eq!(prompt(&app), "Specify parameter point to associate with action or enter [sTart point/Second point] <Second>:");
            answer(&mut app, if base_tied { "T" } else { "" });
            if polygon {
                answer(&mut app, "CP");
                for point in ["5,-5", "15,-5", "15,5", "5,5"] { answer(&mut app, point); }
                answer(&mut app, "");
            } else {
                answer(&mut app, "5,-5");
                answer(&mut app, "15,5");
            }
            assert_eq!(prompt(&app), "Select objects to stretch");
            select_and_enter(&mut app, &members[..1]);
            assert_eq!(prompt(&app), "Select objects to rotate only");
            select_and_enter(&mut app, &members[2..3]);
            save_and_reopen_action(&mut app, insert);
            let (handle, action) = doc(&app).objects.iter().find_map(|(handle, object)| match object {
                ObjectType::DynamicBlock(object) => match &object.data {
                    DynamicBlockData::PolarStretchAction(action) => Some((*handle, action)),
                    _ => None,
                },
                _ => None,
            }).unwrap();
            let ObjectType::DynamicBlock(object) = &sample.objects[&Handle::new(0x3CB)] else { panic!("Polar Stretch1") };
            let DynamicBlockData::PolarStretchAction(reference) = &object.data else { panic!("Polar Stretch") };
            assert_sample_action_graph(doc(&app), &sample, Handle::new(0x3CB));
            assert_eq!(action.action.dependencies, members[..1]);
            assert_eq!(action.handles, members[2..3]);
            assert_eq!(action.bindings.len(), reference.bindings.len());
            assert_eq!(action.bindings[0].handle, members[0]);
            assert_eq!(action.bindings[0].indexes, reference.bindings[0].indexes);
            assert_eq!(action.points.len(), if polygon { 4 } else { reference.points.len() });
            assert_eq!(action.codes, reference.codes);
            assert_eq!(action.extra, reference.extra);
            assert_eq!(action.distance_multiplier, reference.distance_multiplier);
            assert_eq!(action.angle_offset, reference.angle_offset);
            for (index, (written, reference)) in action.connections.iter().zip(&reference.connections).enumerate() {
                if base_tied || index >= 2 { assert_eq!(written.name, reference.name); }
                assert_eq!(written.code, action.connections[0].code);
            }
            if !base_tied {
                let sample = super::dynamic_eval_tests::autocad_reference("t6x-ref-db-annotation-metric.dxf").unwrap();
                let ObjectType::DynamicBlock(object) = &sample.objects[&Handle::new(0x94A)] else { panic!("94A") };
                let DynamicBlockData::PolarStretchAction(reference) = &object.data else { panic!("Polar Stretch") };
                assert_sample_action_graph(doc(&app), &sample, Handle::new(0x94A));
                assert_eq!(action.connections[0].name, reference.connections[0].name);
                assert_eq!(action.connections[1].name, reference.connections[1].name);
            }
            run(&mut app, "BCLOSE");
            let i = app.active_tab;
            let ObjectType::DynamicBlock(object) = app.tabs[i].scene.document.objects.get_mut(&handle).unwrap() else { panic!("action") };
            let DynamicBlockData::PolarStretchAction(action) = &mut object.data else { panic!("Polar Stretch") };
            action.distance_multiplier = 2.0;
            action.angle_offset = std::f64::consts::FRAC_PI_2;
            begin(&mut app, insert);
            save_and_reopen_action(&mut app, insert);
            assert_eq!(session(&app).dynamic.actions[0].multiplier, 2.0);
            let ActionKind::PolarStretch { angle_offset, .. } = &session(&app).dynamic.actions[0].kind else { panic!("Polar Stretch") };
            assert_eq!(*angle_offset, std::f64::consts::FRAC_PI_2);
        }
    }
}

#[test]
fn new_action_errors_reask_and_leave_the_draft_and_document_unchanged() {
    let (mut app, _, members) = action_editor(
        "BPARAMETER L N Length 0,0 10,0 0,20 2", "Length", "P",
    );
    let before = session(&app).dynamic.clone();
    let drawing = codec::DxfWriter::new(doc(&app)).write_to_vec().unwrap();
    let i = app.active_tab;
    let revision = app.tabs[i].scene.geometry_epoch;
    let undo = app.tabs[i].history.undo_stack.len();
    assert!(app.command_line.history_plain_text().contains("Polar Stretch requires a Polar parameter."));
    assert_eq!(prompt(&app), "Enter action type [Array/Move/Scale/sTretch]:");
    answer(&mut app, "A");
    select_and_enter(&mut app, &members[..1]);
    for invalid in ["0", "-10", "NaN"] {
        answer(&mut app, invalid);
        assert_eq!(prompt(&app), "Enter the distance between columns (|||):");
        assert!(app.command_line.history_plain_text().contains("The array offset must be a finite distance larger than zero."));
        assert_eq!(session(&app).dynamic, before);
        assert_eq!(codec::DxfWriter::new(doc(&app)).write_to_vec().unwrap(), drawing);
    }
    let _ = app.update(super::Message::CommandEscape);
    run(&mut app, "BACTION Length T 0,0");
    answer(&mut app, "CP");
    answer(&mut app, "0,0");
    answer(&mut app, "10,10");
    answer(&mut app, "10,10");
    assert!(app.command_line.history_plain_text().contains("CPolygon cannot repeat consecutive points."));
    answer(&mut app, "");
    assert!(app.command_line.history_plain_text().contains("CPolygon needs at least three points."));
    answer(&mut app, "0,10");
    answer(&mut app, "10,0");
    assert!(app.command_line.history_plain_text().contains("CPolygon must not self-intersect."));
    assert_eq!(prompt(&app), "Specify polygon point:");
    assert_eq!(session(&app).dynamic, before);
    assert_eq!(codec::DxfWriter::new(doc(&app)).write_to_vec().unwrap(), drawing);
    assert_eq!(app.tabs[i].scene.geometry_epoch, revision);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    answer(&mut app, "-5,5");
    answer(&mut app, "");
    select_and_enter(&mut app, &members[..1]);
    let frame = &session(&app).dynamic.action_frames[&0];
    assert_eq!(frame.iter().map(|p| [p.x, p.y]).collect::<Vec<_>>(), vec![[0.0, 0.0], [10.0, 10.0], [0.0, 10.0], [-5.0, 5.0]]);
    run(&mut app, "BPARAMETER X N Grid 0,0 30,20");
    run(&mut app, "BACTION");
    answer(&mut app, "Grid");
    answer(&mut app, "S");
    answer(&mut app, "D");
    let before = session(&app).dynamic.clone();
    let drawing = codec::DxfWriter::new(doc(&app)).write_to_vec().unwrap();
    answer(&mut app, "X");
    assert!(app.command_line.history_plain_text().contains("XY scale type X is not supported in this version."));
    assert_eq!(prompt(&app), "Enter scale type [X/Y/XY] <XY>:");
    assert_eq!(session(&app).dynamic, before);
    assert_eq!(codec::DxfWriter::new(doc(&app)).write_to_vec().unwrap(), drawing);
    answer(&mut app, "XY");
    select_and_enter(&mut app, &members[..1]);
    assert!(matches!(session(&app).dynamic.actions.last().map(|action| &action.kind), Some(ActionKind::Scale { .. })));
}

pub(super) fn author_planar_block(polar: bool) -> (OpenCADStudio, Handle, Vec<Handle>) {
    let (mut app, insert, members) = fixture();
    let i = app.active_tab;
    // The fixture spans 40 units; the rectangle is 40 by 10.
    let corners = [(0.0, 0.0), (40.0, 0.0), (40.0, 10.0), (0.0, 10.0)];
    for (index, member) in members.iter().enumerate() {
        if let Some(codec::EntityType::Line(line)) =
            app.tabs[i].scene.document.get_entity_mut(*member)
        {
            let start = corners[index];
            let end = corners[(index + 1) % corners.len()];
            line.start = codec::types::Vector3::new(start.0, start.1, 0.0);
            line.end = codec::types::Vector3::new(end.0, end.1, 0.0);
        }
    }
    begin(&mut app, insert);
    if polar {
        run(
            &mut app,
            "BPARAMETER P N Arm L Length Angle V List 10,20 List 0,90 C N 0,0 10,0 0,10",
        );
        run(&mut app, "BACTION Arm T 25,-5 45,5");
    } else {
        // The requested drag takes (40,10) to (40+30,10+10) = (70,20).
        run(
            &mut app,
            "BPARAMETER X N Grid L Width Height V List 10,40,70 List 10,20 C N 0,0 40,10",
        );
        run(&mut app, "BACTION Grid M");
    }
    select_and_enter(&mut app, &members[..2]);
    run(&mut app, "BSAVE");
    (app, insert, members)
}

#[test]
fn xy_move_is_authored_saved_reopened_and_round_tripped_like_the_autocad_grid() {
    use codec::objects::{DynamicBlockData, ObjectType};
    let (mut app, insert, _) = author_planar_block(false);
    let parameter = doc(&app)
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::DynamicBlock(object) => match &object.data {
                DynamicBlockData::XYParameter(parameter) => Some(parameter),
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    assert_eq!(
        (&*parameter.x_label, &*parameter.y_label),
        ("Width", "Height")
    );
    assert_eq!(parameter.x_value_set.values, vec![10.0, 40.0, 70.0]);
    assert_eq!(parameter.y_value_set.values, vec![10.0, 20.0]);
    assert!(!parameter.parameter.parameter.chain_actions);
    let sample = super::dynamic_eval_tests::autocad_reference("t6x-ref-db-annotation-metric.dxf");
    if let Some(sample) = sample {
        let ObjectType::DynamicBlock(object) = &sample.objects[&Handle::new(0x98F)] else {
            panic!("AutoCAD Detail Layout Grid XY 98F")
        };
        let DynamicBlockData::XYParameter(reference) = &object.data else {
            panic!("XY")
        };
        assert_eq!(
            parameter.parameter.parameter.element.major,
            reference.parameter.parameter.element.major
        );
        assert_eq!(
            parameter.parameter.parameter.element.minor,
            reference.parameter.parameter.element.minor
        );
        assert_eq!(
            parameter.parameter.parameter.show_properties,
            reference.parameter.parameter.show_properties
        );
        assert_eq!(
            parameter.parameter.parameter.chain_actions,
            reference.parameter.parameter.chain_actions
        );
        assert_eq!(
            parameter.parameter.parameter_base_location,
            reference.parameter.parameter_base_location
        );
        for index in 0..4 {
            assert_eq!(
                parameter.parameter.properties[index]
                    .connections
                    .iter()
                    .map(|c| &c.name)
                    .collect::<Vec<_>>(),
                reference.parameter.properties[index]
                    .connections
                    .iter()
                    .map(|c| &c.name)
                    .collect::<Vec<_>>()
            );
        }
        let authored_grip = parameter.parameter.property_states[1];
        assert_eq!(
            parameter.parameter.property_states,
            [0, authored_grip, 0, 0]
        );
        assert_eq!(reference.parameter.property_states, [0, 648, 0, 0]);
        let grip = doc(&app)
            .objects
            .values()
            .find_map(|object| match object {
                ObjectType::DynamicBlock(object) => match &object.data {
                    DynamicBlockData::XYGrip(grip) => Some(grip),
                    _ => None,
                },
                _ => None,
            })
            .unwrap();
        let ObjectType::DynamicBlock(sample_grip) = &sample.objects[&Handle::new(0x990)] else {
            panic!("grip")
        };
        let DynamicBlockData::XYGrip(sample_grip) = &sample_grip.data else {
            panic!("XY grip")
        };
        assert_eq!(grip.element.name, sample_grip.element.name);
        assert_eq!(grip.insert_cycling, sample_grip.insert_cycling);
        assert_eq!(
            grip.insert_cycling_weight,
            sample_grip.insert_cycling_weight
        );
        let graph = doc(&app)
            .objects
            .values()
            .find_map(|object| match object {
                ObjectType::DynamicBlock(object) => match &object.data {
                    DynamicBlockData::EvaluationGraph(graph) => Some(graph),
                    _ => None,
                },
                _ => None,
            })
            .unwrap();
        let ObjectType::DynamicBlock(sample_graph) = &sample.objects[&Handle::new(0x98E)] else {
            panic!("graph")
        };
        let DynamicBlockData::EvaluationGraph(sample_graph) = &sample_graph.data else {
            panic!("graph")
        };
        assert_eq!(graph.nodes.len(), sample_graph.nodes.len());
        assert_eq!(
            graph
                .nodes
                .iter()
                .map(|node| node.edge_flags)
                .collect::<Vec<_>>(),
            sample_graph
                .nodes
                .iter()
                .map(|node| node.edge_flags)
                .collect::<Vec<_>>()
        );
        // The sample's last node is Array; this block's last node is Move.
        // The parameter/grip/component edges are identical; Move uses kind 2,
        // as the existing linear Move writer does.
        assert_eq!(
            graph.edges[..3]
                .iter()
                .map(|edge| (edge.source_node, edge.destination_node, edge.incoming_edge))
                .collect::<Vec<_>>(),
            sample_graph.edges[..3]
                .iter()
                .map(|edge| (edge.source_node, edge.destination_node, edge.incoming_edge))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            (
                graph.edges[3].source_node,
                graph.edges[3].destination_node,
                graph.edges[3].incoming_edge
            ),
            (0, 4, 2)
        );
    }
    let draft = session(&app).dynamic.clone();
    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(doc(&app), ext, codec::DxfVersion::AC1032).unwrap();
        let reopened = crate::io::load_bytes(&format!("xy.{ext}"), bytes).unwrap();
        let restored = super::dynamic_author::load_draft(&reopened, definition(&app))
            .unwrap()
            .unwrap();
        assert_eq!(restored.xy, draft.xy, "{ext}");
        assert_eq!(restored.actions, draft.actions, "{ext}");
        assert_eq!(restored.planar_actions, draft.planar_actions, "{ext}");
    }
    run(&mut app, "BCLOSE");
    begin(&mut app, insert);
    assert_eq!(session(&app).dynamic.xy, draft.xy);
}

#[test]
fn polar_label_offset_is_signed_and_the_parameter_reopens() {
    use codec::objects::{DynamicBlockData, ObjectType};
    let (mut app, insert, _) = author_planar_block(true);
    let polar = session(&app).dynamic.polar[0].clone();
    // base (0,0), end (10,0), label (0,10): cross((1,0),(0,10))=10.
    assert_eq!(polar.offset, 10.0);
    assert_eq!(polar.distance_value_set.values, vec![10.0, 20.0]);
    assert_eq!(
        polar.angle_value_set.values,
        vec![0.0, std::f64::consts::FRAC_PI_2]
    );
    let wires = super::dynamic_author::overlay_wires(doc(&app), &session(&app).dynamic, None);
    assert!(wires.iter().any(|wire| wire
        .points
        .iter()
        .zip(&wire.points_low)
        .any(|(hi, lo)| hi[1] as f64 + lo[1] as f64 == 10.0)));
    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(doc(&app), ext, codec::DxfVersion::AC1032).unwrap();
        let reopened = crate::io::load_bytes(&format!("polar.{ext}"), bytes).unwrap();
        assert_eq!(
            super::dynamic_author::load_draft(&reopened, definition(&app))
                .unwrap()
                .unwrap()
                .polar,
            vec![polar.clone()]
        );
    }
    run(&mut app, "BCLOSE");
    begin(&mut app, insert);
    assert_eq!(session(&app).dynamic.polar, vec![polar.clone()]);
    // cross((1,0),(0,-10)) = -10; a collinear label has cross product 0.
    run(&mut app, "BPARAMETER P N Right 0,0 10,0 0,-10");
    assert_eq!(session(&app).dynamic.polar[1].offset, -10.0);
    run(&mut app, "BPARAMETER P N OnLine 0,0 10,0 10,0");
    assert_eq!(session(&app).dynamic.polar[2].offset, 0.0);
    // AutoCAD 2027's own polar parameter: the Tag block's 946.
    let Some(reference) =
        super::dynamic_eval_tests::autocad_reference("t6x-ref-db-annotation-metric.dxf")
    else {
        return;
    };
    let ObjectType::DynamicBlock(object) = &reference.objects[&Handle::new(0x946)] else {
        panic!("AutoCAD Tag polar 946")
    };
    let DynamicBlockData::PolarParameter(sample) = &object.data else {
        panic!("polar")
    };
    let connection_names = |parameter: &codec::objects::BlockPolarParameter| {
        parameter
            .parameter
            .properties
            .iter()
            .map(|p| p.connections.iter().map(|c| c.name.clone()).collect::<Vec<_>>())
            .collect::<Vec<_>>()
    };
    let grip_slots = |parameter: &codec::objects::BlockPolarParameter| {
        parameter.parameter.property_states.map(|state| state != 0)
    };
    let version = |parameter: &codec::objects::BlockPolarParameter| {
        let element = &parameter.parameter.parameter.element;
        (element.major, element.minor, element.eval.major, element.eval.minor)
    };
    assert_eq!(version(&polar), version(sample));
    assert_eq!(connection_names(&polar), connection_names(sample));
    assert_eq!(grip_slots(&polar), grip_slots(sample));
    let base = sample.parameter.definition_base_point;
    let end = sample.parameter.definition_end_point;
    let dx = end.x - base.x;
    let dy = end.y - base.y;
    let length = dx.hypot(dy);
    // A point base + offset*(-dy,dx)/length lies at the sample's signed
    // perpendicular offset, because (-dy,dx) is the unit left normal scaled
    // by length. This expected offset comes from the fixture, not the writer.
    let label = [
        base.x - dy / length * sample.offset,
        base.y + dx / length * sample.offset,
        base.z,
    ];
    let request = AuthorRequest::Polar {
        name: "FixtureArm".into(),
        description: String::new(),
        base: [base.x, base.y, base.z],
        end: [end.x, end.y, end.z],
        label_point: label,
        labels: [sample.distance_name.clone(), sample.angle_name.clone()],
        values: [
            crate::modules::draw::modify::block_author::LinearValues::None,
            crate::modules::draw::modify::block_author::LinearValues::None,
        ],
        show_properties: sample.parameter.parameter.show_properties,
    };
    run(
        &mut app,
        &format!("BAUTHOR{}", serde_json::to_string(&request).unwrap()),
    );
    run(&mut app, "BSAVE");
    let written = &session(&app).dynamic.polar[3];
    assert!(kernel::geom2d::Tolerance::default().are_equal(written.offset, sample.offset));
    assert_eq!(written.distance_value_set, sample.distance_value_set);
    assert_eq!(written.angle_value_set, sample.angle_value_set);
    assert_eq!(
        written.parameter.parameter_base_location,
        sample.parameter.parameter_base_location
    );
}

#[test]
fn alignment_types_base_point_and_chain_are_saved_and_reopened() {
    let (mut app, members) = open_editor();
    run(&mut app, "BPARAMETER A N Normal 0,0 10,0");
    run(&mut app, "BPARAMETER A N Along 0,0 Type 10,0");
    run(&mut app, "BPARAMETER B 10,20");
    run(&mut app, "BPARAMETER O N Carried C Y 0,0 0,20");
    run(&mut app, "BPARAMETER L N Carrier C Y 0,0 10,0 0,20 2");
    run(&mut app, "BPARAMETER X N Grid C Y 0,0 10,10");
    run(&mut app, "BPARAMETER P N Arm C Y 0,0 10,0 0,10");
    run(&mut app, "BACTION Carried M 0,20");
    select_and_enter(&mut app, &members[..1]);
    run(&mut app, "BSAVE");
    let restored = super::dynamic_author::load_draft(doc(&app), definition(&app))
        .unwrap()
        .unwrap();
    assert!(restored.alignments[0].align_perpendicular);
    assert!(!restored.alignments[1].align_perpendicular);
    assert_eq!(
        restored.base_points[0].parameter.definition_point,
        codec::types::Vector3::new(10.0, 20.0, 0.0)
    );
    assert!(restored.points[0].chain_actions);
    assert!(restored
        .chain_parameters
        .iter()
        .any(|name| name == "Carrier"));
    assert!(restored.xy[0].parameter.parameter.chain_actions);
    assert!(restored.polar[0].parameter.parameter.chain_actions);
    if let Some(sample) =
        super::dynamic_eval_tests::autocad_reference("t6x-ref-db-architectural-metric.dxf")
    {
        let codec::objects::ObjectType::DynamicBlock(object) = &sample.objects[&Handle::new(0x10F)]
        else {
            panic!("Door alignment")
        };
        let codec::objects::DynamicBlockData::AlignmentParameter(reference) = &object.data else {
            panic!("alignment")
        };
        let parameter = &restored.alignments[0];
        assert_eq!(parameter.align_perpendicular, reference.align_perpendicular);
        assert_eq!(
            parameter.parameter.properties,
            reference.parameter.properties
        );
        assert_eq!(
            parameter.parameter.parameter.element.major,
            reference.parameter.parameter.element.major
        );
        assert_eq!(
            parameter.parameter.parameter.element.minor,
            reference.parameter.parameter.element.minor
        );
        assert_eq!(
            parameter.parameter.parameter.show_properties,
            reference.parameter.parameter.show_properties
        );
        assert_eq!(
            parameter.parameter.parameter.chain_actions,
            reference.parameter.parameter.chain_actions
        );
        assert_eq!(
            parameter.parameter.property_states[1..],
            reference.parameter.property_states[1..]
        );
    }
    if let Some(sample) =
        super::dynamic_eval_tests::autocad_reference("t6x-ref-db-civil-metric.dxf")
    {
        let codec::objects::ObjectType::DynamicBlock(object) = &sample.objects[&Handle::new(0x118)]
        else {
            panic!("Road Section base point")
        };
        let codec::objects::DynamicBlockData::BasePointParameter(reference) = &object.data else {
            panic!("base point")
        };
        let parameter = &restored.base_points[0];
        assert_eq!(
            parameter.parameter.properties,
            reference.parameter.properties
        );
        assert_eq!(
            parameter.parameter.property_count,
            reference.parameter.property_count
        );
        assert_eq!(
            parameter.parameter.parameter.element.name,
            reference.parameter.parameter.element.name
        );
        assert_eq!(
            parameter.parameter.parameter.element.major,
            reference.parameter.parameter.element.major
        );
        assert_eq!(
            parameter.parameter.parameter.element.minor,
            reference.parameter.parameter.element.minor
        );
        assert_eq!(
            parameter.point - parameter.parameter.definition_point,
            reference.point - reference.parameter.definition_point
        );
        assert_eq!(
            parameter.base_point - parameter.parameter.definition_point,
            reference.base_point - reference.parameter.definition_point
        );
    }
}

#[test]
fn polar_zero_arm_alignment_action_and_duplicate_name_reask_without_changes() {
    let (mut app, members) = open_editor();
    run(&mut app, "BPARAMETER A N Normal 0,0 10,0");
    let before = session(&app).dynamic.clone();
    let drawing = codec::DxfWriter::new(doc(&app)).write_to_vec().unwrap();
    run(&mut app, "BPARAMETER P N Arm 0,0");
    answer(&mut app, "0,0");
    assert!(app
        .command_line
        .last_error
        .as_deref()
        .unwrap_or_default()
        .contains("different points"));
    assert_eq!(prompt(&app), "Specify endpoint:");
    assert_eq!(session(&app).dynamic, before);
    assert_eq!(
        codec::DxfWriter::new(doc(&app)).write_to_vec().unwrap(),
        drawing
    );
    let _ = app.update(super::Message::CommandEscape);
    run(&mut app, "BACTION");
    answer(&mut app, "Normal");
    assert!(app
        .command_line
        .last_error
        .as_deref()
        .unwrap_or_default()
        .contains("Normal\" has no actions"));
    assert_eq!(prompt(&app), "Select parameter:");
    assert_eq!(session(&app).dynamic, before);
    let _ = app.update(super::Message::CommandEscape);
    // The line runner ends with Enter, so the Name keyword is typed at the prompt.
    run(&mut app, "BPARAMETER X");
    answer(&mut app, "N");
    answer(&mut app, "Normal");
    assert!(app
        .command_line
        .last_error
        .as_deref()
        .unwrap_or_default()
        .contains("already exists"));
    assert_eq!(session(&app).dynamic, before);
    assert_eq!(
        codec::DxfWriter::new(doc(&app)).write_to_vec().unwrap(),
        drawing
    );
    let _ = app.update(super::Message::CommandEscape);
    run(&mut app, "BPARAMETER X N Grid 0,0 10,10");
    run(&mut app, "BACTION Grid T 10,10 20,20");
    let before = session(&app).dynamic.clone();
    let _ = app.feed_command(crate::command::StepInput::SelectionComplete(
        members[..1].to_vec(),
    ));
    let _ = app.feed_command(crate::command::StepInput::Enter);
    assert!(app
        .command_line
        .last_error
        .as_deref()
        .unwrap_or_default()
        .contains("no point"));
    assert_eq!(prompt(&app), "Select objects:");
    assert_eq!(session(&app).dynamic, before);
    assert_eq!(
        codec::DxfWriter::new(doc(&app)).write_to_vec().unwrap(),
        drawing
    );
}

pub(super) fn author_point_block(stretch: bool) -> (OpenCADStudio, Handle, Vec<Handle>) {
    let (mut app, insert, members) = fixture();
    let i = app.active_tab;
    // A rectangle using the fixture's 40-unit overall width and its 10-unit segment length.
    let corners = [(0.0, 0.0), (40.0, 0.0), (40.0, 10.0), (0.0, 10.0)];
    for (index, member) in members.iter().enumerate() {
        let start = corners[index];
        let end = corners[(index + 1) % corners.len()];
        if let Some(codec::EntityType::Line(line)) =
            app.tabs[i].scene.document.get_entity_mut(*member)
        {
            line.start = codec::types::Vector3::new(start.0, start.1, 0.0);
            line.end = codec::types::Vector3::new(end.0, end.1, 0.0);
        }
    }
    begin(&mut app, insert);
    run(
        &mut app,
        "BPARAMETER O N Anchor L Position D Connector 0,0 0,20",
    );
    if stretch {
        run(&mut app, "BACTION Anchor T 0,20 25,-5 45,5");
    } else {
        run(&mut app, "BACTION Anchor M 0,20");
    }
    select_and_enter(&mut app, &members[..2]);
    run(&mut app, "BSAVE");
    (app, insert, members)
}

#[test]
fn point_parameter_move_is_authored_saved_reopened_and_round_tripped() {
    let (mut app, insert, _) = author_point_block(false);
    let point = doc(&app)
        .objects
        .values()
        .find_map(|object| match object {
            codec::objects::ObjectType::DynamicBlock(object) => match &object.data {
                codec::objects::DynamicBlockData::PointParameter(point) => Some(point),
                _ => None,
            },
            _ => None,
        })
        .expect("BSAVE writes BLOCKPOINTPARAMETER");
    assert_eq!(point.parameter.parameter.element.name, "Anchor");
    assert_eq!(point.position_name, "Position");
    assert_eq!(point.position_description, "Connector");
    let graph = doc(&app)
        .objects
        .values()
        .find_map(|object| match object {
            codec::objects::ObjectType::DynamicBlock(object) => match &object.data {
                codec::objects::DynamicBlockData::EvaluationGraph(graph) => Some(graph),
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    // Point, XY grip, X component, Y component, Move: five nodes, four edges.
    assert_eq!(graph.nodes.len(), 5);
    assert_eq!(
        graph
            .edges
            .iter()
            .map(|edge| (edge.source_node, edge.destination_node, edge.incoming_edge))
            .collect::<Vec<_>>(),
        vec![(0, 2, 1), (0, 3, 1), (1, 0, 2), (0, 4, 2)]
    );
    assert_eq!(
        point.parameter.properties[0].connections[0].name,
        "DisplacementX"
    );
    assert_eq!(
        point.parameter.properties[1].connections[0].name,
        "DisplacementY"
    );
    assert_eq!(session(&app).dynamic.actions.len(), 1);
    let draft = session(&app).dynamic.clone();
    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(doc(&app), ext, codec::DxfVersion::AC1032).unwrap();
        let reopened = crate::io::load_bytes(&format!("point.{ext}"), bytes).unwrap();
        let restored = super::dynamic_author::load_draft(&reopened, definition(&app))
            .unwrap()
            .unwrap();
        assert_eq!(
            restored.points, draft.points,
            "{ext} keeps the point fields"
        );
        assert_eq!(restored.actions, draft.actions, "{ext} keeps the action");
        assert_eq!(
            restored.point_actions, draft.point_actions,
            "{ext} keeps the point's actions"
        );
        assert_eq!(
            restored.parameter_options, draft.parameter_options,
            "{ext} keeps the label and palette options"
        );
    }
    run(&mut app, "BCLOSE");
    begin(&mut app, insert);
    assert_eq!(session(&app).dynamic.points, draft.points);
}

pub(super) fn author_lookup_block() -> (OpenCADStudio, Handle) {
    author_lookup_rows(&["600;Small", "900;Medium", "1200;Large"], true)
}

pub(super) fn author_lookup_rows(rows: &[&str], reverse: bool) -> (OpenCADStudio, Handle) {
    let (mut app, insert, members) = fixture();
    begin(&mut app, insert);
    run(
        &mut app,
        "BPARAMETER LINEAR N Width V LIST 600,900,1200 0,0 600,0 0,20 2",
    );
    run(&mut app, "BACTION Width T 0,0 25,-5 45,5");
    select_and_enter(&mut app, &members[2..]);
    run(&mut app, "BPARAMETER U N Size 0,40 1");
    run(&mut app, "BACTION Size 0,40");
    answer(&mut app, "Width");
    for row in rows {
        answer(&mut app, row);
    }
    answer(&mut app, "done");
    answer(&mut app, if reverse { "Yes" } else { "No" });
    assert!(app.tabs[app.active_tab].active_cmd.is_none(), "{}", app.command_line.history_plain_text());
    run(&mut app, "BSAVE");
    (app, insert)
}

#[test]
fn lookup_table_is_saved_and_restored_by_bedit() {
    let (mut app, insert) = author_lookup_block();
    let draft = session(&app).dynamic.clone();
    assert_eq!(draft.lookups.len(), 1);
    assert_eq!(draft.lookup_actions.len(), 1);
    let graph = doc(&app)
        .objects
        .values()
        .find_map(|object| match object {
            codec::objects::ObjectType::DynamicBlock(object) => match &object.data {
                codec::objects::DynamicBlockData::EvaluationGraph(graph) => Some(graph),
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    // Width occupies nodes 0..3, Size 4..7, Lookup 8, Stretch 9.
    // Each parameter has three grip/component edges, Stretch one, Lookup four: 11 edges.
    assert_eq!(graph.nodes.len(), 10);
    assert_eq!(
        graph
            .edges
            .iter()
            .map(|edge| (edge.source_node, edge.destination_node, edge.incoming_edge))
            .collect::<Vec<_>>(),
        vec![
            (0, 2, 1),
            (0, 3, 1),
            (1, 0, 2),
            (5, 4, 1),
            (4, 6, 1),
            (4, 7, 1),
            (0, 9, 2),
            (0, 8, 1),
            (8, 0, 1),
            (8, 4, 1),
            (4, 8, 1)
        ]
    );
    assert_eq!(graph.nodes[0].node_data, [2, 8, 0, 7]);
    assert_eq!(graph.edges[2].outgoing_edges[1], 8);
    assert_eq!(graph.edges[8].outgoing_edges[0], 2);
    // Lookup 8 <-> Width 0 are each other's reverse edge.
    assert_eq!(graph.edges[7].outgoing_edges[4], 8);
    assert_eq!(graph.edges[8].outgoing_edges[4], 7);
    assert_eq!(graph.edges[0].outgoing_edges[4], -1);
    run(&mut app, "BCLOSE");
    begin(&mut app, insert);
    assert_eq!(session(&app).dynamic.lookups, draft.lookups);
    assert_eq!(session(&app).dynamic.lookup_actions, draft.lookup_actions);
}

#[test]
fn a_chained_rotation_keeps_its_chain_flag_through_bedit_and_bsave() {
    use codec::objects::{DynamicBlockData, ObjectType};
    let (mut app, insert, _) = fixture();
    begin(&mut app, insert);
    run(&mut app, "BPARAMETER ROTATION N Angle 0,0 10,0");
    run(&mut app, "BSAVE");
    run(&mut app, "BCLOSE");
    let rotation_chained = |app: &OpenCADStudio| {
        doc(app).objects.values().find_map(|object| match object {
            ObjectType::DynamicBlock(object) => match &object.data {
                DynamicBlockData::RotationParameter(p) => Some(p.parameter.parameter.chain_actions),
                _ => None,
            },
            _ => None,
        })
    };
    assert_eq!(rotation_chained(&app), Some(false));
    let i = app.active_tab;
    for object in app.tabs[i].scene.document.objects.values_mut() {
        if let ObjectType::DynamicBlock(object) = object {
            if let DynamicBlockData::RotationParameter(p) = &mut object.data {
                p.parameter.parameter.chain_actions = true;
            }
        }
    }
    begin(&mut app, insert);
    run(&mut app, "BSAVE");
    run(&mut app, "BCLOSE");
    assert_eq!(rotation_chained(&app), Some(true));
}

#[test]
fn lookup_invalid_inputs_and_rows_reask_without_writing() {
    let (mut app, _) = author_lookup_block();
    run(&mut app, "BPARAMETER U N Size2 0,80 1");
    run(&mut app, "BPARAMETER ROTATION N Angle 0,0 10,0");
    run(
        &mut app,
        "BPARAMETER FLIP 0,0 0,10 10,10 Mirror Base;Flipped",
    );
    let before = session(&app).dynamic.clone();
    let revision = app.tabs[app.active_tab].scene.geometry_epoch;
    let objects = doc(&app).objects.clone();
    let unchanged = |app: &OpenCADStudio| {
        assert_eq!(session(app).dynamic, before);
        assert_eq!(app.tabs[app.active_tab].scene.geometry_epoch, revision);
        assert_eq!(doc(app).objects, objects);
    };
    // Finished requests, as BAUTHOR applies them.
    let request = |parameter: &str, inputs: &[&str], rows: &[&[&str]]| AuthorRequest::LookupAction {
        parameter: parameter.into(),
        display: [0.0, 80.0, 0.0],
        inputs: inputs.iter().map(|s| s.to_string()).collect(),
        rows: rows
            .iter()
            .map(|row| row.iter().map(|s| s.to_string()).collect())
            .collect(),
        reverse: true,
    };
    let i = app.active_tab;
    for (request, message) in [
        (
            request("Size", &["Width"], &[&["600", "Small"]]),
            "This lookup parameter already has a lookup action.",
        ),
        (
            request("Size2", &["Width", "width"], &[&["600", "600", "Small"]]),
            "\"width\" is listed twice as an input property.",
        ),
        (
            request("Size2", &["Width"], &[&["700", "Outside"]]),
            "Width must be one of: 600, 900, 1200.",
        ),
        (
            request("Size2", &["Width"], &[]),
            "A lookup table needs at least one row.",
        ),
        (
            request("Size2", &[], &[&["Small"]]),
            "A lookup table needs at least one input property.",
        ),
        (
            request("Size2", &["Width"], &[&["600", "Small"], &["900", " small "]]),
            "A lookup name \"small\" already exists.",
        ),
    ] {
        assert_eq!(app.apply_author_request(i, request), Err(message.to_string()));
        unchanged(&app);
    }
    // The same checks on the command line re-ask the prompt.
    run(&mut app, "BACTION Size2 0,80");
    let inputs = "Enter input properties (parameter names, comma-separated):";
    let rows = "Enter lookup row <value; value; ...; lookup name> or <done>:";
    for (text, message, next) in [
        ("Unknown", Some("There is no parameter \"Unknown\"."), inputs),
        (
            "Angle",
            Some("Lookup input from a rotation or flip parameter is not supported in this version."),
            inputs,
        ),
        (
            "Mirror",
            Some("Lookup input from a rotation or flip parameter is not supported in this version."),
            inputs,
        ),
        ("Width,Width", Some("\"Width\" is listed twice as an input property."), inputs),
        ("Width", None, rows),
        ("700;Outside", Some("Width must be one of: 600, 900, 1200."), rows),
        (
            "600",
            Some("A lookup row needs one value per input property and a lookup name."),
            rows,
        ),
        ("600;Small", None, rows),
        ("900;Small", Some("A lookup name \"Small\" already exists."), rows),
    ] {
        answer(&mut app, text);
        unchanged(&app);
        if let Some(message) = message {
            assert!(
                app.command_line.history_plain_text().contains(message),
                "{text}: {}",
                app.command_line.history_plain_text()
            );
        }
        assert_eq!(prompt(&app), next, "after {text}");
    }
    assert!(app.tabs[app.active_tab].active_cmd.is_some());
}

#[test]
fn description_and_palette_are_written_and_palette_no_hides_custom_rows() {
    let (mut app, insert, _) = fixture();
    begin(&mut app, insert);
    run(
        &mut app,
        "BPARAMETER LINEAR N Width L Distance D Description P No 0,0 600,0 0,20 2",
    );
    run(&mut app, "BSAVE");
    let parameter = doc(&app)
        .objects
        .values()
        .find_map(|object| match object {
            codec::objects::ObjectType::DynamicBlock(object) => match &object.data {
                codec::objects::DynamicBlockData::LinearParameter(parameter) => Some(parameter),
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    assert_eq!(parameter.parameter.parameter.element.name, "Width");
    assert_eq!(parameter.distance_name, "Distance");
    assert_eq!(parameter.distance_description, "Description");
    assert!(!parameter.parameter.parameter.show_properties);
    let cache = crate::entities::object_data::build_cache(doc(&app));
    let sections = crate::entities::object_data::sections(
        doc(&app),
        &cache,
        insert,
        doc(&app).get_entity(insert).unwrap(),
    );
    assert!(!sections
        .iter()
        .flat_map(|section| &section.props)
        .any(|row| row.label == "Distance"));
    for (command, label) in [
        ("BPARAMETER ROTATION N Angle L Turn D Description P No 0,0 10,0", "Turn"),
        (
            "BPARAMETER FLIP N Mirror L State D Description P No 0,0 0,10 10,10 Mirror Base;Flipped",
            "State",
        ),
        ("BPARAMETER VISIBILITY N View L Display D Description P No 0,40 1", "Display"),
        ("BPARAMETER O N Anchor L Position D Description P No 0,0 0,20", "Position"),
        ("BPARAMETER U N Size L Choice D Description P No 0,40 1", "Choice"),
    ] {
        let (mut app, insert, _) = fixture();
        begin(&mut app, insert);
        run(&mut app, command);
        run(&mut app, "BSAVE");
        for object in doc(&app).objects.values() {
            match object {
                codec::objects::ObjectType::DynamicBlock(object) => {
                    let fields = match &object.data {
                        codec::objects::DynamicBlockData::RotationParameter(parameter) => {
                            Some((&parameter.parameter.parameter, &parameter.angle_description))
                        }
                        codec::objects::DynamicBlockData::FlipParameter(parameter) => Some((
                            &parameter.parameter.parameter,
                            &parameter.flip_label_description,
                        )),
                        codec::objects::DynamicBlockData::PointParameter(parameter) => Some((
                            &parameter.parameter.parameter,
                            &parameter.position_description,
                        )),
                        codec::objects::DynamicBlockData::LookupParameter(parameter) => Some((
                            &parameter.parameter.parameter,
                            &parameter.lookup_description,
                        )),
                        _ => None,
                    };
                    if let Some((parameter, description)) = fields {
                        assert!(!parameter.show_properties, "{command}: {}", parameter.element.name);
                        assert_eq!(description, "Description", "{command}");
                    }
                }
                codec::objects::ObjectType::BlockVisibilityParameter(parameter) => {
                    assert!(!parameter.show_properties);
                    assert_eq!(parameter.description, "Description");
                    assert_eq!(parameter.element_name, "Visibility State");
                    assert_eq!(parameter.name, "Display");
                }
                _ => {}
            }
        }
        let cache = crate::entities::object_data::build_cache(doc(&app));
        let sections = crate::entities::object_data::sections(
            doc(&app),
            &cache,
            insert,
            doc(&app).get_entity(insert).unwrap(),
        );
        assert!(
            !sections
                .iter()
                .flat_map(|section| &section.props)
                .any(|row| row.label == label),
            "{command}: Palette No hides the {label} row"
        );
    }
}

#[test]
fn bparameter_linear_is_typed_on_the_command_line_with_a_list() {
    let (mut app, _members) = open_editor();
    run(
        &mut app,
        "BPARAMETER LINEAR N Width V LIST 600,700,800 0,0 600,0 0,20 2",
    );
    let linear = &session(&app).dynamic.linear;
    assert_eq!(linear.len(), 1, "one linear parameter is added");
    assert_eq!(linear[0].name, "Width");
    assert_eq!(
        linear[0].values,
        ValueSetSpec::List(vec![600.0, 700.0, 800.0])
    );
    assert_eq!(linear[0].end.x, 600.0);
    assert!(
        app.tabs[app.active_tab].active_cmd.is_none(),
        "the command ends"
    );
}

#[test]
fn bparameter_visibility_takes_a_location_and_a_name() {
    let (mut app, _members) = open_editor();
    run(&mut app, "BPARAMETER VISIBILITY N Size 0,40 1");
    let visibility = session(&app)
        .dynamic
        .visibility
        .clone()
        .expect("a visibility parameter");
    assert_eq!(visibility.name, "Size");
    assert_eq!(visibility.grip.y, 40.0);
}

#[test]
fn the_commands_refuse_outside_the_block_editor() {
    let (mut app, _insert, _members) = fixture();
    let reply = app.automation_op(r#"{"op":"run","cmd":"BPARAMETER"}"#);
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        reply["error"]
            .as_str()
            .unwrap_or_default()
            .contains("BEDIT"),
        "the refusal says how to open a block: {reply}"
    );
    assert!(
        app.tabs[app.active_tab].active_cmd.is_none(),
        "no command starts"
    );
}

#[test]
fn bvstate_adds_sets_and_deletes_states_on_the_command_line() {
    let (mut app, _members) = open_editor();
    run(&mut app, "BPARAMETER VISIBILITY N Size 0,40 1");
    run(&mut app, "BVSTATE NEW Small");
    run(&mut app, "BVSTATE NEW Large");
    run(&mut app, "BVSTATE SET Large");
    assert_eq!(
        session(&app).dynamic.visibility.as_ref().unwrap().current,
        2,
        "SET makes Large the current state"
    );
    run(&mut app, "BVSTATE DELETE Small");
    let states: Vec<String> = session(&app)
        .dynamic
        .visibility
        .as_ref()
        .unwrap()
        .states
        .iter()
        .map(|s| s.name.clone())
        .collect();
    assert_eq!(
        states,
        vec!["VisibilityState0".to_string(), "Large".to_string()]
    );
}

#[test]
fn bactions_stretch_and_move_take_a_frame_and_objects() {
    let (mut app, members) = open_editor();
    run(&mut app, "BPARAMETER LINEAR 0,0 600,0 0,20 2");
    run(&mut app, "BACTION Linear1 T 0,0 25,-5 45,5");
    select_and_enter(&mut app, &members[2..4]);
    let actions = &session(&app).dynamic.actions;
    assert_eq!(actions.len(), 1, "the stretch is added");
    match &actions[0].kind {
        ActionKind::Stretch { members: moved, .. } => {
            let indexes: Vec<(Handle, Vec<i32>)> = moved.clone();
            // Line 2 (20..30): only its end point (30) is in the frame. Line 3 (30..40): both.
            assert!(indexes.contains(&(members[2], vec![1])));
            assert!(indexes.contains(&(members[3], vec![0, 1])));
        }
        other => panic!("expected a stretch, got {other:?}"),
    }
    run(&mut app, "BACTION Linear1 M 0,0");
    select_and_enter(&mut app, &members[0..1]);
    assert_eq!(session(&app).dynamic.actions.len(), 2, "the move is added");
}

#[test]
fn bsaveas_copies_the_block_and_the_editor_continues_on_the_copy() {
    let (mut app, _members) = open_editor();
    run(&mut app, "BPARAMETER LINEAR 0,0 600,0 0,20 2");
    run(&mut app, "BSAVEAS Copy");
    assert_eq!(
        session(&app).block_name,
        "Copy",
        "the editor continues on the copy"
    );
    let d = definition(&app);
    let copy_members = doc(&app)
        .block_records
        .iter()
        .find(|b| b.handle == d)
        .map(|b| b.entity_handles.len())
        .unwrap_or(0);
    assert_eq!(copy_members, 4, "the copy has the members of the block");
    assert_eq!(session(&app).dynamic.linear.len(), 1, "and the parameter");
}

#[test]
fn escape_cancels_an_authoring_command_without_changes() {
    let (mut app, _members) = open_editor();
    run(&mut app, "BPARAMETER LINEAR 0,0");
    assert!(
        app.tabs[app.active_tab].active_cmd.is_some(),
        "the command waits"
    );
    let _ = app.update(crate::app::Message::CommandEscape);
    assert!(
        app.tabs[app.active_tab].active_cmd.is_none(),
        "Escape ends it"
    );
    assert!(
        session(&app).dynamic.linear.is_empty(),
        "nothing is changed"
    );
}

#[test]
fn a_control_request_applies_one_finished_step() {
    let (mut app, _members) = open_editor();
    // One compact JSON token: the control line has no spaces, so it is one command.
    let request = serde_json::json!({
        "kind": "visibility",
        "name": "Size",
        "description": "",
        "grip": [0.0, 40.0, 0.0]
    });
    let line = format!("BAUTHOR{request}");
    let reply = app.automation_op(&serde_json::json!({ "op": "run", "cmd": line }).to_string());
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        session(&app)
            .dynamic
            .visibility
            .as_ref()
            .map(|v| v.name.clone()),
        Some("Size".to_string())
    );
}

/// BACTION takes a pick on a linear parameter: a point on the parameter chooses it, a
/// point away from every parameter asks again, and the typed name still works.
#[test]
fn bactions_parameter_is_picked_on_the_drawing_or_typed() {
    let (mut app, members) = open_editor();
    run(&mut app, "BPARAMETER LINEAR 0,0 600,0 0,20 2");
    // 300,50 is 50 units off the parameter (the tolerance is 3% of its length): a miss,
    // so BACTION asks again, and the typed name then chooses the parameter.
    run(&mut app, "BACTION 300,50 Linear1 T 0,0 25,-5 45,5");
    assert!(
        app.tabs[app.active_tab].active_cmd.is_some(),
        "the stretch waits for its objects"
    );
    select_and_enter(&mut app, &members[2..4]);
    let actions = &session(&app).dynamic.actions;
    assert_eq!(
        actions.len(),
        1,
        "the stretch is added on the typed parameter"
    );
    assert_eq!(actions[0].parameter, 0);
    // A pick on the parameter itself chooses it too.
    run(&mut app, "BACTION 300,0 M 0,0");
    select_and_enter(&mut app, &members[0..1]);
    assert_eq!(
        session(&app).dynamic.actions.len(),
        2,
        "the move is added on the picked parameter"
    );
}

/// Every Block Editor side-panel tool shows its command name in its tooltip, and no
/// two tools share a label.
#[test]
fn every_block_editor_tool_names_its_command() {
    let tools = crate::modules::draw::modify::block_edit::block_edit_tools();
    let mut labels = std::collections::HashSet::new();
    for tool in &tools {
        assert!(tool.label.contains('('), "{} names its command", tool.label);
        assert!(labels.insert(tool.label), "{} is unique", tool.label);
    }
    assert!(
        tools.len() >= 9,
        "the Block Editor panel has its nine tools"
    );
}

/// T6-D3b: a flip is typed as its axis, label point and state names.
#[test]
fn bparameter_flip_is_typed_on_the_command_line() {
    let (mut app, _members) = open_editor();
    run(&mut app, "BPARAMETER FLIP 0,0 0,100 -50,0 Hinge Left;Right");
    let flips = &session(&app).dynamic.flips;
    assert_eq!(flips.len(), 1, "one flip parameter is added");
    assert_eq!(flips[0].name, "Hinge");
    assert_eq!(flips[0].base_state, "Left");
    assert_eq!(flips[0].flipped_state, "Right");
    assert_eq!(flips[0].end.y, 100.0);
    assert_eq!(flips[0].label.x, -50.0);
    assert!(
        app.tabs[app.active_tab].active_cmd.is_none(),
        "the command ends"
    );
}

/// T6-D3b: a rotation takes a name, a value list in degrees (stored in radians)
/// and its base point and default arm end.
#[test]
fn bparameter_rotation_takes_a_name_a_list_in_degrees_and_two_points() {
    let (mut app, _members) = open_editor();
    run(
        &mut app,
        "BPARAMETER ROTATION N Angle V LIST 0,90 200,0 250,0",
    );
    let rotations = &session(&app).dynamic.rotations;
    assert_eq!(rotations.len(), 1, "one rotation parameter is added");
    assert_eq!(rotations[0].name, "Angle");
    assert_eq!(rotations[0].base.x, 200.0);
    assert_eq!(rotations[0].angle_point.x, 250.0);
    match &rotations[0].values {
        ValueSetSpec::List(values) => {
            assert_eq!(values.len(), 2);
            assert!(
                (values[1] - std::f64::consts::FRAC_PI_2).abs() < 1e-12,
                "90 degrees is pi/2: {values:?}"
            );
        }
        other => panic!("expected a list of radians, got {other:?}"),
    }
}

/// T6-D3b: BACTION picks a flip or a rotation by name, then its action point (and
/// base point for a rotation), then the objects.
#[test]
fn bactions_flip_and_rotate_take_their_parameter_then_objects() {
    let (mut app, members) = open_editor();
    run(&mut app, "BPARAMETER FLIP 0,0 0,100 -50,0 Hinge Left;Right");
    run(&mut app, "BPARAMETER ROTATION 200,0 250,0");
    run(&mut app, "BACTION Hinge -60,40");
    select_and_enter(&mut app, &members[0..2]);
    run(&mut app, "BACTION Angle1 260,0 200,0");
    select_and_enter(&mut app, &members[2..4]);
    let actions = &session(&app).dynamic.actions;
    assert_eq!(actions.len(), 2, "both actions are added");
    assert_eq!(
        actions[0].kind,
        ActionKind::Flip {
            members: members[0..2].to_vec()
        }
    );
    match &actions[1].kind {
        ActionKind::Rotate {
            base,
            members: moved,
        } => {
            assert_eq!(base.x, 200.0);
            assert_eq!(moved, &members[2..4].to_vec());
        }
        other => panic!("expected the rotate action, got {other:?}"),
    }
}

/// The prompt the open command shows now.
fn prompt(app: &OpenCADStudio) -> String {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|c| c.prompt())
        .unwrap_or_default()
}

/// Types one answer into the open command, the way the command line feeds each token.
pub(super) fn answer(app: &mut OpenCADStudio, token: &str) {
    let _ = app.feed_active_cmd(token);
}

/// Item 4: the AutoCAD 2027 prompts, answered one at a time on the command line.
#[test]
fn item4_linear_prompts_are_the_autocad_strings() {
    let (mut app, _members) = open_editor();
    run(&mut app, "BPARAMETER");
    assert_eq!(
        prompt(&app),
        "Enter parameter type [Alignment/Base/pOint/Linear/Polar/Xy/Rotation/Flip/Visibility/lookUp]:"
    );
    answer(&mut app, "L");
    assert_eq!(
        prompt(&app),
        "Specify start point or [Name/Label/Chain/Description/Base/Palette/Value set]:"
    );
    answer(&mut app, "0,0");
    assert_eq!(prompt(&app), "Specify endpoint:");
    answer(&mut app, "600,0");
    assert_eq!(prompt(&app), "Specify label location:");
    answer(&mut app, "0,20");
    assert_eq!(prompt(&app), "Enter number of grips [0/1/2] <2>:");
    answer(&mut app, "2");
    assert!(
        app.tabs[app.active_tab].active_cmd.is_none(),
        "the command ends"
    );
    let linear = &session(&app).dynamic.linear;
    assert_eq!(linear.len(), 1);
    assert_eq!(linear[0].name, "Linear1", "the default parameter name");
}

#[test]
fn item4_linear_value_set_prompts_and_comma_lists() {
    let (mut app, _members) = open_editor();
    run(&mut app, "BPARAMETER");
    answer(&mut app, "L");
    answer(&mut app, "N");
    answer(&mut app, "Width");
    answer(&mut app, "V");
    assert_eq!(
        prompt(&app),
        "Enter distance value set type [None/List/Increment] <None> :"
    );
    answer(&mut app, "LIST");
    assert_eq!(
        prompt(&app),
        "Enter list of distance values (separated by commas):"
    );
    answer(&mut app, "600,700,800");
    answer(&mut app, "0,0");
    answer(&mut app, "600,0");
    answer(&mut app, "0,20");
    answer(&mut app, "2");
    let linear = &session(&app).dynamic.linear;
    assert_eq!(linear[0].name, "Width");
    assert_eq!(
        linear[0].values,
        ValueSetSpec::List(vec![600.0, 700.0, 800.0])
    );
}

#[test]
fn item4_visibility_prompts_and_the_default_first_state() {
    let (mut app, _members) = open_editor();
    run(&mut app, "BPARAMETER");
    answer(&mut app, "V");
    assert_eq!(
        prompt(&app),
        "Specify parameter location or [Name/Label/Description/Palette]:"
    );
    answer(&mut app, "0,40");
    assert_eq!(prompt(&app), "Enter number of grips [0/1] <1>:");
    answer(&mut app, "1");
    let visibility = session(&app)
        .dynamic
        .visibility
        .clone()
        .expect("a visibility parameter");
    assert_eq!(visibility.name, "Visibility1");
    assert_eq!(visibility.grip.y, 40.0);
    assert_eq!(visibility.states.len(), 1);
    assert_eq!(visibility.states[0].name, "VisibilityState0");
}

#[test]
fn item4_action_prompts_refusals_and_the_stretch_message() {
    let (mut app, members) = open_editor();
    run(&mut app, "BPARAMETER LINEAR 0,0 600,0 0,20 2");
    run(&mut app, "BACTION");
    assert_eq!(prompt(&app), "Select parameter:");
    answer(&mut app, "Linear1");
    assert_eq!(
        prompt(&app),
        "Enter action type [Array/Move/Scale/sTretch]:"
    );
    answer(&mut app, "S");
    assert_eq!(
        prompt(&app),
        "Specify base type [Dependent/Independent] <Dependent>:"
    );
    let _ = app.update(super::Message::CommandEscape);
    run(&mut app, "BACTION");
    answer(&mut app, "Linear1");
    answer(&mut app, "T");
    assert_eq!(
        prompt(&app),
        "Specify parameter point to associate with action or enter [sTart point/Second point] <Start>:"
    );
    answer(&mut app, "0,0");
    assert_eq!(
        prompt(&app),
        "Specify first corner of stretch frame or [CPolygon]:"
    );
    answer(&mut app, "25,-5");
    assert_eq!(prompt(&app), "Specify opposite corner:");
    answer(&mut app, "45,5");
    assert_eq!(prompt(&app), "Select objects:");
    select_and_enter(&mut app, &members[2..4]);
    assert!(
        app.tabs[app.active_tab].active_cmd.is_none(),
        "the stretch is written"
    );
    assert_eq!(session(&app).dynamic.actions.len(), 1);
}

#[test]
fn item4_action_lists_offer_each_parameter_kind_its_actions() {
    for (parameter, expected) in [
        ("BPARAMETER L N P 0,0 10,0 0,20 2", "Enter action type [Array/Move/Scale/sTretch]:"),
        ("BPARAMETER X N P 0,0 30,20", "Enter action type [Array/Move/Scale/sTretch]:"),
        ("BPARAMETER P N P 0,0 10,0 0,10", "Enter action type [Array/Move/Scale/sTretch/Polar sTretch]:"),
        ("BPARAMETER O N P 0,0 0,20", "Enter action type [Move/sTretch]:"),
        ("BPARAMETER FLIP 0,0 0,10 0,20 P Left;Right", "Enter action type [Flip]:"),
        ("BPARAMETER R N P 0,0 10,0", "Enter action type [Rotate]:"),
    ] {
        let (mut app, _, _) = action_editor(parameter, "P", "invalid");
        assert_eq!(prompt(&app), expected);
        let options = app.tabs[app.active_tab].active_cmd.as_ref().unwrap().options();
        for keyword in expected.split('[').nth(1).unwrap().split(']').next().unwrap().split('/') {
            assert!(options.iter().any(|option| option.label == keyword));
        }
        let _ = app.update(super::Message::CommandEscape);
    }
}

/// The dynamic objects a drawing holds.
fn dynamic_object_count(doc: &codec::CadDocument) -> usize {
    doc.objects
        .values()
        .filter(|object| matches!(object, codec::objects::ObjectType::DynamicBlock(_)))
        .count()
}

/// T6-D3b item 3: BTESTBLOCK opens a copy of the drawing that holds the open block's
/// unsaved draft, and its reference takes the draft's values like any dynamic reference.
#[test]
fn btestblock_copies_the_unsaved_draft_and_its_reference_works() {
    let (mut app, _members) = open_editor();
    run(
        &mut app,
        "BPARAMETER LINEAR N Width V LIST 600,700,800 0,0 600,0 0,20 2",
    );
    let origin = app.active_tab;
    let origin_id = app.tabs[origin].id;
    let draft_before = app.tabs[origin].block_edits[0].dynamic.clone();
    let origin_dynamic = dynamic_object_count(doc(&app));
    run(&mut app, "BTESTBLOCK");
    let copy = app.active_tab;
    assert_ne!(copy, origin, "the copy is the active tab");
    assert_eq!(
        app.tabs[copy].block_test.as_ref().map(|t| t.origin_tab),
        Some(origin_id),
        "the copy names the drawing it came from"
    );
    let reference = first_insert(doc(&app));
    app.set_dynamic_distance(copy, reference, 0, 700.0)
        .expect("the copy's reference takes a listed width");
    let error = app
        .set_dynamic_distance(copy, reference, 0, 650.0)
        .expect_err("650 is not in the copy's list");
    assert!(error.contains("one of"), "{error}");
    // The drawing, its Block Editor and its draft are as they were.
    assert_eq!(app.tabs[origin].active_block_edit, Some(0));
    assert_eq!(app.tabs[origin].block_edits[0].dynamic, draft_before);
    assert_eq!(
        dynamic_object_count(&app.tabs[origin].scene.document),
        origin_dynamic
    );
}

#[test]
fn bclose_in_a_test_block_returns_to_the_block_editor_unchanged() {
    let (mut app, _members) = open_editor();
    run(&mut app, "BPARAMETER LINEAR 0,0 600,0 0,20 2");
    let origin = app.active_tab;
    run(&mut app, "BTESTBLOCK");
    let copy = app.active_tab;
    let reference = first_insert(doc(&app));
    app.set_dynamic_distance(copy, reference, 0, 600.0)
        .expect("600 is listed in the copy");
    run(&mut app, "BCLOSE");
    assert!(
        app.tabs.iter().all(|tab| tab.block_test.is_none()),
        "the copy is closed"
    );
    assert_eq!(app.active_tab, origin, "the drawing is shown again");
    assert_eq!(
        app.tabs[origin].active_block_edit,
        Some(0),
        "the Block Editor is still open"
    );
    assert_eq!(app.tabs[origin].block_edits[0].dynamic.linear.len(), 1);
}

#[test]
fn btestblock_is_refused_without_an_open_block_editor() {
    let (mut app, _insert, _members) = fixture();
    let tabs = app.tabs.len();
    refused(&mut app, "No block editor is open.", |a| a.dispatch_command("BTESTBLOCK"));
    assert_eq!(app.tabs.len(), tabs, "no copy is opened");
}

#[test]
fn a_state_rename_follows_lookup_rows_and_a_used_state_is_not_deleted() {
    let (mut app, _members) = open_editor();
    run(&mut app, "BPARAMETER VISIBILITY N Size 0,40 1");
    run(&mut app, "BVSTATE NEW Small");
    run(&mut app, "BVSTATE NEW Large");
    run(&mut app, "BPARAMETER U N Pick 0,80 1");
    run(&mut app, "BACTION Pick 0,80");
    answer(&mut app, "Size");
    answer(&mut app, "Small;S");
    answer(&mut app, "Large;L");
    answer(&mut app, "done");
    answer(&mut app, "No");
    assert!(app.tabs[app.active_tab].active_cmd.is_none(), "{}", app.command_line.history_plain_text());
    let i = app.active_tab;
    app.author_rename_state(i, "Small", "Tiny").unwrap();
    assert_eq!(
        session(&app).dynamic.lookup_actions[0].rows,
        vec![vec!["Tiny".to_string(), "S".to_string()], vec!["Large".to_string(), "L".to_string()]]
    );
    let before = session(&app).dynamic.clone();
    assert_eq!(
        app.author_delete_state(i, "Large"),
        Err("The visibility state \"Large\" is used by a lookup table; change the table first.".to_string())
    );
    assert_eq!(session(&app).dynamic, before);
    // The state no row names can go.
    app.author_delete_state(i, "VisibilityState0").unwrap();
}

/// The automation `select` picks the members of the block open in the Block Editor (the
/// editor's own entities, as a click picks them) and still refuses them outside it.
#[test]
fn automation_select_picks_the_open_block_editor_members_only_inside_it() {
    let (mut app, insert, members) = fixture();
    let select = |handle: Handle| {
        serde_json::json!({ "op": "select", "handles": [format!("{:X}", handle.value())] })
            .to_string()
    };
    let refused = app.automation_op(&select(members[0]));
    assert_eq!(refused["ok"], false, "{refused}");
    begin(&mut app, insert);
    let picked = app.automation_op(&select(members[0]));
    assert_eq!(picked["ok"], true, "{picked}");
    assert_eq!(app.tabs[app.active_tab].scene.selected_handles_in_order(), members[..1]);
    let record = doc(&app)
        .block_records
        .iter()
        .find(|record| record.handle == definition(&app))
        .unwrap()
        .clone();
    for marker in [record.block_entity_handle, record.block_end_handle] {
        let reply = app.automation_op(&select(marker));
        assert_eq!(reply["ok"], false, "the BLOCK/ENDBLK marker stays refused: {reply}");
    }
    run(&mut app, "BCLOSE");
    let closed = app.automation_op(&select(members[0]));
    assert_eq!(closed["ok"], false, "refused again after BCLOSE: {closed}");
}
