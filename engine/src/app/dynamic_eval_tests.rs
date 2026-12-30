//! Dynamic-block evaluation through the app owners: the door-shaped fixture
//! built here follows the AutoCAD "Door - Metric" definition (door size 750,
//! wall 100, a hinge flip about the door's centre line, a swing flip about the
//! wall centre line, stretch, move, scale and flip actions). Expected geometry
//! is written in closed form, independent of the evaluator.

use std::f64::consts::PI;

use codec::entities::{Arc, Insert, Line, LwPolyline, LwVertex};
use codec::objects::{
    BlockAction, BlockActionOffsets, BlockActionWithBasePoint, BlockArrayAction,
    BlockBasePointAction, BlockConnection, BlockElement, BlockEvalExpression, BlockFlipAction,
    BlockFlipParameter, BlockLinearParameter, BlockMoveAction, BlockParameter,
    BlockParameterValueSet, BlockRotationParameter, BlockScaleAction, BlockStretchAction,
    BlockStretchHandle, BlockTwoPointParameter, DynamicBlockData, DynamicBlockObject, ObjectType,
    BLOCK_ELEMENT_TAG_APP,
};
use codec::tables::BlockRecord;
use codec::types::{Vector2, Vector3};
use codec::xdata::{ExtendedData, ExtendedDataRecord, XDataValue};
use codec::{CadDocument, DxfWriter, EntityType, Handle};

use super::dynamic_eval::{self, DynamicModel, ParamValues, ValueSet};
use super::dynamic_params::reference_model;
use super::OpenCADStudio;

pub(super) fn autocad_reference(name: &str) -> Option<CadDocument> {
    let relative = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("plan/autocad/ref")
        .join(name);
    let main = std::path::Path::new("L:/TYREX_CAD/TYREX-CAD/plan/autocad/ref").join(name);
    let path = if relative.is_file() { relative } else { main };
    if !path.is_file() {
        eprintln!("Skipping {name}: plan/autocad/ref is absent.");
        return None;
    }
    Some(
        crate::io::load_bytes(
            name,
            std::fs::read(path).expect("read the AutoCAD reference"),
        )
        .expect("load the AutoCAD reference"),
    )
}

#[test]
fn authored_linear_scale_uses_the_dependent_or_typed_independent_base() {
    use super::block_author_tests::{action_editor, answer, run, select_and_enter};
    for independent in [false, true] {
        let (mut app, insert, members) = action_editor(
            "BPARAMETER L N Length 0,0 10,0 0,20 2", "Length", "S",
        );
        answer(&mut app, if independent { "I" } else { "D" });
        if independent { answer(&mut app, "5,0"); }
        select_and_enter(&mut app, &members[..1]);
        run(&mut app, "BSAVE");
        run(&mut app, "BCLOSE");
        let i = app.active_tab;
        let doc = &app.tabs[i].scene.document;
        let tag = codec::objects::block_element_tag(&doc.get_entity(members[0]).unwrap().common().extended_data).unwrap();
        let model = model_of_doc(doc, insert);
        let mut values = ParamValues::defaults(&model);
        values.distance.insert(model.linear[0].node, 20.0);
        app.apply_dynamic_values(i, insert, values).unwrap();
        let doc = &app.tabs[i].scene.document;
        let geometry = geometry_of_block(doc, &insert_block_name(doc, insert));
        // Factor 20/10=2: p' = b+2*(p-b). At b=(5,0), 0->-5 and 10->15.
        let expected = if independent { [(-5.0, 0.0), (15.0, 0.0)] } else { [(0.0, 0.0), (20.0, 0.0)] };
        assert_points(&points(member(&geometry, tag)), &expected);
    }
}

#[test]
fn authored_arrays_use_the_unit_cell_column_distance_and_polar_direction() {
    use super::block_author_tests::{action_editor, answer, run, select_and_enter};
    for kind in ["XY", "Linear", "Polar"] {
        let parameter = match kind {
            "XY" => "BPARAMETER X N Span 0,0 10,10",
            "Linear" => "BPARAMETER L N Span 0,0 10,0 0,20 2",
            _ => "BPARAMETER P N Span 0,0 10,0 0,10",
        };
        let (mut app, insert, members) = action_editor(parameter, "Span", "A");
        select_and_enter(&mut app, &members[..1]);
        if kind == "XY" {
            answer(&mut app, "0,0");
            answer(&mut app, "10,10");
        } else {
            answer(&mut app, "10");
        }
        run(&mut app, "BSAVE");
        run(&mut app, "BCLOSE");
        let doc = &app.tabs[app.active_tab].scene.document;
        let tag = codec::objects::block_element_tag(&doc.get_entity(members[0]).unwrap().common().extended_data).unwrap();
        if kind == "XY" {
            app = viewport_app(doc.clone());
            select(&mut app, insert);
            press_grip(&mut app, super::dynamic_params::DYN_GRIP_BASE + 24);
            // The fixture inserts at (100,0): local (30,20) is world (130,20).
            let world = glam::DVec3::new(130.0, 20.0, 0.0);
            let i = app.active_tab;
            app.drag_dynamic_grip_to(i, world);
            app.finish_reference_grip_edit(i);
        } else {
            select(&mut app, insert);
            if kind == "Linear" {
                commit_custom(&mut app, "dyn_distance_0", "30");
            } else {
                commit_custom(&mut app, "dyn_point_x_0", "20");
                commit_custom(&mut app, "dyn_point_y_0", "90");
            }
        }
        let doc = &app.tabs[app.active_tab].scene.document;
        let geometry = geometry_of_block(doc, &insert_block_name(doc, insert));
        let copies: Vec<_> = geometry.iter().filter(|(id, _)| *id == tag).collect();
        // XY: floor(30/10)*floor(20/10)=3*2 cells, offsets (0,10,20)x(0,10).
        // Linear: floor(30/10)=3 cells. Polar: floor(20/10)=2 cells along +Y.
        let offsets = match kind {
            "XY" => vec![(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (0.0, 10.0), (10.0, 10.0), (20.0, 10.0)],
            "Linear" => vec![(0.0, 0.0), (10.0, 0.0), (20.0, 0.0)],
            _ => vec![(0.0, 0.0), (0.0, 10.0)],
        };
        assert_eq!(copies.len(), offsets.len());
        for (copy, (x, y)) in copies.iter().zip(offsets) {
            assert_points(&points(&copy.1), &[(x, y), (x + 10.0, y)]);
        }
    }
}

#[test]
fn authored_polar_stretch_rectangles_and_polygons_evaluate_both_ties_and_rotate_sets() {
    use super::block_author_tests::{action_editor, answer, run, select_and_enter};
    for base_tied in [false, true] {
        for polygon in [false, true] {
            let (mut app, insert, members) = action_editor(
                "BPARAMETER P N Arm 0,0 10,0 0,10", "Arm", "P",
            );
            answer(&mut app, if base_tied { "T" } else { "S" });
            if polygon {
                answer(&mut app, "CP");
                for point in ["5,-5", "15,-5", "15,5", "5,5"] { answer(&mut app, point); }
                answer(&mut app, "");
            } else {
                answer(&mut app, "5,-5");
                answer(&mut app, "15,5");
            }
            select_and_enter(&mut app, &members[..1]);
            select_and_enter(&mut app, &members[2..3]);
            run(&mut app, "BSAVE");
            run(&mut app, "BCLOSE");
            let i = app.active_tab;
            let doc = &app.tabs[i].scene.document;
            let tags: Vec<_> = members.iter().map(|h| codec::objects::block_element_tag(&doc.get_entity(*h).unwrap().common().extended_data).unwrap()).collect();
            select(&mut app, insert);
            commit_custom(&mut app, "dyn_point_x_0", "20");
            commit_custom(&mut app, "dyn_point_y_0", "90");
            let doc = &app.tabs[i].scene.document;
            let geometry = geometry_of_block(doc, &insert_block_name(doc, insert));
            // End: (10,0)->(0,20), delta=(-10,20); (20,0)-(30,0) turns to +Y.
            // Base: the fixed (0,0) base ignores edits to the end, so both sets stay.
            let stretched = if base_tied { [(0.0, 0.0), (10.0, 0.0)] } else { [(0.0, 0.0), (0.0, 20.0)] };
            let rotated = if base_tied { [(20.0, 0.0), (30.0, 0.0)] } else { [(0.0, 20.0), (0.0, 30.0)] };
            assert_points(&points(member(&geometry, tags[0])), &stretched);
            assert_points(&points(member(&geometry, tags[2])), &rotated);
        }
    }
}

#[test]
fn authored_linear_cpolygon_stretches_inside_and_edge_points_only() {
    use super::block_author_tests::{action_editor, answer, run, select_and_enter};
    let (mut app, insert, members) = action_editor(
        "BPARAMETER L N Length 0,0 10,0 0,20 2", "Length", "T",
    );
    answer(&mut app, "S");
    answer(&mut app, "CP");
    // The triangular frame contains (10,0), has (20,0) on its edge, and excludes 0,30,40.
    for point in ["5,-5", "20,0", "5,5"] { answer(&mut app, point); }
    answer(&mut app, "");
    select_and_enter(&mut app, &members);
    super::block_author_tests::save_and_reopen_action(&mut app, insert);
    run(&mut app, "BCLOSE");
    let i = app.active_tab;
    let doc = &app.tabs[i].scene.document;
    let tags: Vec<_> = members.iter().map(|h| codec::objects::block_element_tag(&doc.get_entity(*h).unwrap().common().extended_data).unwrap()).collect();
    let model = model_of_doc(doc, insert);
    let mut values = ParamValues::defaults(&model);
    values.distance.insert(model.linear[0].node, 20.0);
    app.apply_dynamic_values(i, insert, values).unwrap();
    let doc = &app.tabs[i].scene.document;
    let geometry = geometry_of_block(doc, &insert_block_name(doc, insert));
    // Delta=(20-10,0)=(10,0); only endpoints at x=10 and x=20 move.
    for (tag, expected) in tags.iter().zip([
        [(0.0, 0.0), (20.0, 0.0)], [(20.0, 0.0), (30.0, 0.0)],
        [(30.0, 0.0), (30.0, 0.0)], [(30.0, 0.0), (40.0, 0.0)],
    ]) { assert_points(&points(member(&geometry, *tag)), &expected); }
}

#[test]
fn polar_stretch_nondefault_offsets_evaluate_identically_after_bedit_bsave() {
    use super::block_author_tests::{action_editor, answer, run, select_and_enter};
    let (mut app, insert, members) = action_editor(
        "BPARAMETER P N Arm 0,0 10,0 0,10", "Arm", "P",
    );
    answer(&mut app, "S");
    answer(&mut app, "5,-5");
    answer(&mut app, "15,5");
    select_and_enter(&mut app, &members[..1]);
    select_and_enter(&mut app, &members[2..3]);
    run(&mut app, "BSAVE");
    run(&mut app, "BCLOSE");
    let i = app.active_tab;
    for object in app.tabs[i].scene.document.objects.values_mut() {
        if let ObjectType::DynamicBlock(object) = object {
            if let DynamicBlockData::PolarStretchAction(action) = &mut object.data {
                action.distance_multiplier = 2.0;
                action.angle_offset = PI / 2.0;
            }
        }
    }
    let original = app.tabs[i].scene.document.clone();
    for reopen in [false, true] {
        let mut app = app_with(original.clone());
        let i = app.active_tab;
        if reopen {
            super::dynamic_author_tests::begin(&mut app, insert);
            run(&mut app, "BSAVE");
            run(&mut app, "BCLOSE");
        }
        let doc = &app.tabs[i].scene.document;
        let tags: Vec<_> = members.iter().map(|h| codec::objects::block_element_tag(&doc.get_entity(*h).unwrap().common().extended_data).unwrap()).collect();
        let model = model_of_doc(doc, insert);
        let mut values = ParamValues::defaults(&model);
        values.point.insert(model.points[0].node, Vector2::new(0.0, 20.0));
        app.apply_dynamic_values(i, insert, values).unwrap();
        let doc = &app.tabs[i].scene.document;
        let geometry = geometry_of_block(doc, &insert_block_name(doc, insert));
        // 2*((0,20)-(10,0))=(-20,40); a quarter turn gives (-40,-20).
        // The bound (10,0) becomes (-30,-20); the rotate-only line turns about (0,0).
        assert_points(&points(member(&geometry, tags[0])), &[(0.0, 0.0), (-30.0, -20.0)]);
        assert_points(&points(member(&geometry, tags[2])), &[(0.0, 20.0), (0.0, 30.0)]);
    }
}

#[test]
fn authored_polar_stretch_uses_the_endpoint_displacement() {
    let (mut app, insert, _) = super::block_author_tests::author_planar_block(true);
    super::block_author_tests::run(&mut app, "BCLOSE");
    let i = app.active_tab;
    select(&mut app, insert);
    commit_custom(&mut app, "dyn_point_x_0", "20");
    commit_custom(&mut app, "dyn_point_y_0", "90");
    let document = &app.tabs[i].scene.document;
    let geometry = geometry_of_block(document, &insert_block_name(document, insert));
    // Arm (10,0) -> (0,20), so displacement is (-10,20).
    // Only the rectangle's shared (40,0) corner lies in the crossing frame.
    assert_points(&points(&geometry[0].1), &[(0.0, 0.0), (30.0, 20.0)]);
    assert_points(&points(&geometry[1].1), &[(30.0, 20.0), (40.0, 10.0)]);
    assert_points(&points(&geometry[2].1), &[(40.0, 10.0), (0.0, 10.0)]);
}

#[test]
fn authored_alignment_types_rotate_to_a_line_and_base_point_only_changes_insertion() {
    use super::block_author_tests::run;
    use super::dynamic_params::DYN_GRIP_BASE;
    for (command, expected) in [
        ("BPARAMETER A 0,0 10,0", PI),
        ("BPARAMETER A 0,0 Type 10,0", PI / 2.0),
    ] {
        let (mut app, insert, _) = super::dynamic_author_tests::fixture();
        super::dynamic_author_tests::begin(&mut app, insert);
        run(&mut app, command);
        run(&mut app, "BSAVE");
        run(&mut app, "BCLOSE");
        super::dynamic_author_tests::begin(&mut app, insert);
        run(&mut app, "BSAVE");
        run(&mut app, "BCLOSE");
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .document
            .add_entity(EntityType::Line({
                let mut target = Line::new();
                // The reference is inserted at (100,0); its target is a vertical line.
                target.start = v3(110.0, -10.0);
                target.end = v3(110.0, 10.0);
                target
            }))
            .unwrap();
        let mut app = viewport_app(app.tabs[i].scene.document.clone());
        let i = app.active_tab;
        select(&mut app, insert);
        let world = grip_world(&app, DYN_GRIP_BASE + 24);
        assert!(app.press_reference_grip(i, insert, DYN_GRIP_BASE + 24, world));
        app.drag_dynamic_grip_to(i, glam::DVec3::new(110.0, 0.0, 0.0));
        app.finish_reference_grip_edit(i);
        let EntityType::Insert(reference) = app.tabs[i].scene.document.get_entity(insert).unwrap()
        else {
            panic!("reference")
        };
        // The +X arm turns +90 degrees to the vertical line; perpendicular
        // adds another +90 degrees, giving pi instead of pi/2.
        assert!(kernel::geom2d::Tolerance::default().are_equal(reference.rotation, expected));
    }
    let (mut app, insert, _) = super::dynamic_author_tests::fixture();
    super::dynamic_author_tests::begin(&mut app, insert);
    run(&mut app, "BPARAMETER B 0,0");
    run(&mut app, "BSAVE");
    run(&mut app, "BCLOSE");
    super::dynamic_author_tests::begin(&mut app, insert);
    run(&mut app, "BSAVE");
    run(&mut app, "BCLOSE");
    app.finish_all_pending_history();
    let i = app.active_tab;
    select(&mut app, insert);
    let world = grip_world(&app, DYN_GRIP_BASE + 24);
    let undo = app.tabs[i].history.undo_stack.len();
    assert!(app.press_reference_grip(i, insert, DYN_GRIP_BASE + 24, world));
    app.drag_dynamic_grip_to(i, world + glam::DVec3::new(10.0, 20.0, 0.0));
    app.finish_reference_grip_edit(i);
    app.finish_all_pending_history();
    let document = &app.tabs[i].scene.document;
    let EntityType::Insert(reference) = document.get_entity(insert).unwrap() else {
        panic!("reference")
    };
    // Insertion (100,0) + (10,20) = (110,20).
    assert_eq!(reference.insert_point, v3(110.0, 20.0));
    let geometry = geometry_of_block(document, &insert_block_name(document, insert));
    // Insertion +(10,20), local geometry -(10,20): WCS endpoints stay fixed.
    assert_points(&points(&geometry[0].1), &[(-10.0, -20.0), (0.0, -20.0)]);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo + 1);
}

#[test]
fn authored_chained_point_carried_by_move_or_stretch_drives_its_own_move_after_resave() {
    use super::block_author_tests::{run, select_and_enter};
    for carrier in ["BACTION Grid M", "BACTION Grid T -5,-5 5,5"] {
        let (mut app, insert, members) = super::dynamic_author_tests::fixture();
        let i = app.active_tab;
        // U11b-1's chained shape is the diagonal of a 10 by 10 cell.
        if let Some(EntityType::Line(line)) = app.tabs[i].scene.document.get_entity_mut(members[0]) {
            line.end.y = 10.0;
        }
        super::dynamic_author_tests::begin(&mut app, insert);
        run(&mut app, "BPARAMETER X N Grid 0,0 10,10");
        run(&mut app, "BPARAMETER O N Carried C Yes 0,0 0,20");
        run(&mut app, "BACTION Carried M 0,20");
        select_and_enter(&mut app, &members[..1]);
        run(&mut app, "BSAVE");
        let carried = app.tabs[app.active_tab].scene.document.objects.iter()
            .find_map(|(handle, object)| match object {
                ObjectType::DynamicBlock(object)
                    if matches!(&object.data, DynamicBlockData::PointParameter(p)
                        if p.parameter.parameter.element.name == "Carried") => Some(*handle),
                _ => None,
            }).unwrap();
        run(&mut app, carrier);
        select_and_enter(&mut app, &[carried]);
        run(&mut app, "BSAVE");
        run(&mut app, "BCLOSE");
        super::dynamic_author_tests::begin(&mut app, insert);
        run(&mut app, "BSAVE");
        run(&mut app, "BCLOSE");
        let i = app.active_tab;
        let model = reference_model(&app.tabs[i].scene.document, insert)
            .unwrap()
            .unwrap();
        let grid = model.points.iter().find(|p| p.name == "Grid").unwrap().node;
        let mut values = ParamValues::defaults(&model);
        values.point.insert(grid, Vector2::new(20.0, 10.0));
        app.apply_dynamic_values(i, insert, values).unwrap();
        let document = &app.tabs[i].scene.document;
        let geometry = geometry_of_block(document, &insert_block_name(document, insert));
        // Grid end +(10,0) carries Carried; its Move takes the diagonal
        // (0,0),(10,10) to (10,0),(20,10), leaving member 1 unchanged.
        assert_points(&points(&geometry[0].1), &[(10.0, 0.0), (20.0, 10.0)]);
        assert_points(&points(&geometry[1].1), &[(10.0, 0.0), (20.0, 0.0)]);
    }
}

#[test]
fn reopen_bsave_preserves_stretch_multiplier_and_angle_offset_and_evaluation() {
    use super::block_author_tests::run;
    let (mut app, insert, _) = super::block_author_tests::author_planar_block(true);
    run(&mut app, "BCLOSE");
    let i = app.active_tab;
    for object in app.tabs[i].scene.document.objects.values_mut() {
        if let ObjectType::DynamicBlock(object) = object {
            if let DynamicBlockData::StretchAction(action) = &mut object.data {
                action.offsets.distance_multiplier = 2.0;
                action.offsets.angle_offset = PI / 2.0;
            }
        }
    }
    let model = reference_model(&app.tabs[i].scene.document, insert)
        .unwrap()
        .unwrap();
    let mut values = ParamValues::defaults(&model);
    values
        .point
        .insert(model.points[0].node, Vector2::new(0.0, 20.0));
    let before = dynamic_eval::evaluate(&app.tabs[i].scene.document, &model, &values).unwrap();
    super::dynamic_author_tests::begin(&mut app, insert);
    run(&mut app, "BSAVE");
    run(&mut app, "BCLOSE");
    let model = reference_model(&app.tabs[i].scene.document, insert)
        .unwrap()
        .unwrap();
    let mut values = ParamValues::defaults(&model);
    values
        .point
        .insert(model.points[0].node, Vector2::new(0.0, 20.0));
    app.apply_dynamic_values(i, insert, values).unwrap();
    let document = &app.tabs[i].scene.document;
    let geometry = geometry_of_block(document, &insert_block_name(document, insert));
    // End delta (-10,20) * 2 -> (-20,40), rotated +90 -> (-40,-20).
    // The shared (40,0) corner therefore becomes (0,-20).
    assert_points(&points(&geometry[0].1), &[(0.0, 0.0), (0.0, -20.0)]);
    assert_points(&points(&before.members[0].1), &[(0.0, 0.0), (0.0, -20.0)]);
    assert!(document.objects.values().any(|object| matches!(object,
        ObjectType::DynamicBlock(object) if matches!(&object.data,
            DynamicBlockData::StretchAction(action) if action.offsets.distance_multiplier == 2.0 && action.offsets.angle_offset == PI / 2.0))));
}

#[test]
fn reopen_refuses_a_stretch_code_on_a_grip_node_instead_of_writing_it_stale() {
    use super::block_author_tests::run;
    let (mut app, _insert, _) = super::block_author_tests::author_planar_block(true);
    run(&mut app, "BCLOSE");
    let i = app.active_tab;
    let document = &mut app.tabs[i].scene.document;
    let grip = document
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::DynamicBlock(object) => match &object.data {
                DynamicBlockData::XYGrip(grip) | DynamicBlockData::PolarGrip(grip) => {
                    Some(grip.element.eval.node_id)
                }
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    for object in document.objects.values_mut() {
        if let ObjectType::DynamicBlock(object) = object {
            if let DynamicBlockData::StretchAction(action) = &mut object.data {
                action.codes.push(codec::objects::BlockStretchCode {
                    code: grip,
                    indexes: vec![0],
                });
            }
        }
    }
    let error = super::dynamic_author::load_draft(
        &app.tabs[i].scene.document,
        super::dynamic_author_tests::definition(&app),
    )
    .unwrap_err();
    assert!(error.contains("refers to an element this version does not author"), "{error}");
}

#[test]
fn autocad_studsize_lookup_maps_50_x_200_to_184_and_reverse_with_array() {
    let Some(document) = autocad_reference("t6x3c-dxf2018-acad.dxf") else {
        return;
    };
    let object = document
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::DynamicBlock(object) => match &object.data {
                DynamicBlockData::LookupParameter(parameter)
                    if parameter.parameter.parameter.element.name == "studsize" =>
                {
                    Some(object)
                }
                _ => None,
            },
            _ => None,
        })
        .expect("the sample has studsize");
    let definition = document
        .block_records
        .iter()
        .find(|record| document.owner_chain_reaches(object.owner, record.handle))
        .unwrap()
        .handle;
    let lookup = dynamic_eval::LookupModel::build(&document, definition)
        .expect("read the sample's lookup graph");
    // Sample 91C is lookup node 192; its input 914 is linear node 64.
    let table = lookup.table(192).expect("studsize's Size Lookup table");
    let mut values = ParamValues::default();
    table.choose("50 x 200", &mut values).unwrap();
    assert_eq!(values.distance.get(&64), Some(&184.0));
    values.lookup.clear();
    assert_eq!(table.displayed(&values), "50 x 200");
    let name = document
        .block_records
        .iter()
        .find(|record| record.handle == definition)
        .unwrap()
        .name
        .clone();
    let mut document = document;
    let insert = document
        .add_entity(EntityType::Insert(Insert::new(name.clone(), Vector3::ZERO)))
        .unwrap();
    let model = reference_model(&document, insert).unwrap().unwrap();
    dynamic_eval::evaluate(&document, &model, &values).expect("evaluate the Stud array");
}

#[test]
fn autocad_parking_and_window_keep_the_out_of_scope_parameter_refusal() {
    for (sample, block) in [
        ("t6x-ref-db-civil-metric.dxf", "Parking - Metric"),
        ("t6x-ref-db-architectural-metric.dxf", "Window - Metric"),
    ] {
        let Some(document) = autocad_reference(sample) else {
            continue;
        };
        let definition = document
            .block_records
            .get(block)
            .expect("the sample block")
            .handle;
        let error = DynamicModel::build(&document, definition).unwrap_err();
        assert!(
            error.contains("User")
                || error.contains("constraint")
                || error.contains("Properties Table"),
            "{block}: {error}"
        );
        assert!(error.contains("the reference is unchanged"), "{error}");
    }
}

fn sample_geometry(entity: &EntityType) -> serde_json::Value {
    use serde_json::json;
    let angle = |value: f64| [value.cos(), value.sin()];
    match entity {
        EntityType::Line(line) => json!(["Line", line.start, line.end]),
        EntityType::LwPolyline(poly) => json!([
            "Polyline",
            poly.is_closed,
            poly.elevation,
            poly.normal,
            poly.vertices
                .iter()
                .map(|vertex| (
                    vertex.location,
                    vertex.bulge,
                    vertex.start_width,
                    vertex.end_width
                ))
                .collect::<Vec<_>>()
        ]),
        EntityType::Arc(arc) => json!([
            "Arc",
            arc.center,
            arc.normal,
            arc.radius,
            angle(arc.start_angle),
            angle(arc.end_angle)
        ]),
        EntityType::Circle(circle) => {
            json!(["Circle", circle.center, circle.normal, circle.radius])
        }
        EntityType::Point(point) => json!(["Point", point.location]),
        EntityType::Insert(reference) => json!([
            "Insert",
            reference.block_name,
            reference.insert_point,
            reference.normal,
            reference.x_scale(),
            reference.y_scale(),
            reference.z_scale(),
            angle(reference.rotation)
        ]),
        // A justified attribute is placed by its alignment point; AutoCAD
        // recomputes the first point from the text extents in each copy.
        EntityType::AttributeDefinition(attribute) => json!([
            "AttributeDefinition",
            if attribute.horizontal_alignment == codec::entities::HorizontalAlignment::Left
                && attribute.vertical_alignment == codec::entities::VerticalAlignment::Baseline
            {
                Some(attribute.insertion_point)
            } else {
                None
            },
            attribute.alignment_point,
            attribute.normal,
            attribute.height,
            attribute.width_factor,
            angle(attribute.rotation),
            angle(attribute.oblique_angle),
            attribute.tag,
            attribute.default_value
        ]),
        EntityType::Hatch(hatch) => {
            let mut paths = hatch.paths.clone();
            for path in &mut paths {
                path.boundary_handles.clear();
            }
            json!(["Hatch", hatch.normal, hatch.elevation, paths])
        }
        other => panic!("add an exact geometry comparison for {other:?}"),
    }
}

fn sample_geometry_matches(actual: &serde_json::Value, expected: &serde_json::Value) -> bool {
    match (actual, expected) {
        (serde_json::Value::Number(a), serde_json::Value::Number(b)) => a
            .as_f64()
            .zip(b.as_f64())
            .is_some_and(|(a, b)| kernel::geom2d::Tolerance::default().are_equal(a, b)),
        (serde_json::Value::Array(a), serde_json::Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| sample_geometry_matches(a, b))
        }
        (serde_json::Value::Object(a), serde_json::Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, a)| b.get(key).is_some_and(|b| sample_geometry_matches(a, b)))
        }
        _ => actual == expected,
    }
}

#[test]
fn autocad_remaining_kinds_match_every_eligible_anonymous_reference() {
    for (sample, names) in [
        (
            "t6x-ref-db-annotation-metric.dxf",
            &[
                "Tag - Metric",
                "Detail Layout Grid - Metric",
                "Arrows - Metric",
                "Elevation - Metric",
            ][..],
        ),
        (
            "t6x-ref-db-civil-metric.dxf",
            &[
                "Parking - Metric",
                "Road Section - Metric",
                "Road Intersection - Metric",
                "Hex Nut (mm) - Metric",
                "Manhole - Metric",
            ][..],
        ),
        (
            "t6x-ref-db-architectural-metric.dxf",
            &[
                "Door - Metric",
                "Stud - Metric",
                "Toilet - Metric",
                "Window - Metric",
            ][..],
        ),
        (
            "t6x3c-dxf2018-acad.dxf",
            &["Door - Metric", "Stud - Metric"][..],
        ),
    ] {
        let Some(document) = autocad_reference(sample) else {
            continue;
        };
        for name in names {
            let definition = document
                .block_records
                .get(name)
                .unwrap_or_else(|| panic!("{sample} has {name}"))
                .handle;
            let excluded = document.objects.values().any(|object| match object {
                ObjectType::DynamicBlock(object)
                    if document.owner_chain_reaches(object.owner, definition) =>
                {
                    matches!(
                        &object.data,
                        DynamicBlockData::UserParameter(_)
                            | DynamicBlockData::ParameterDependencyBody(_)
                            | DynamicBlockData::AlignedConstraintParameter(_)
                            | DynamicBlockData::LinearConstraintParameter(_)
                            | DynamicBlockData::HorizontalConstraintParameter(_)
                            | DynamicBlockData::VerticalConstraintParameter(_)
                            | DynamicBlockData::AngularConstraintParameter(_)
                            | DynamicBlockData::AngularConstraintParameterEntity(_)
                            | DynamicBlockData::DiametricConstraintParameter(_)
                            | DynamicBlockData::RadialConstraintParameter(_)
                    )
                }
                ObjectType::Unknown {
                    type_name, owner, ..
                } => {
                    type_name == "BLOCKPROPERTIESTABLE"
                        && document.owner_chain_reaches(*owner, definition)
                }
                _ => false,
            });
            if excluded {
                let message = DynamicModel::build(&document, definition).unwrap_err();
                assert!(
                    message.contains("User")
                        || message.contains("constraint")
                        || message.contains("Properties Table"),
                    "{name}: {message}"
                );
                continue;
            }
            let model = DynamicModel::build(&document, definition)
                .unwrap_or_else(|error| panic!("{sample}, {name}: {error}"));
            let defaults = ParamValues::defaults(&model);
            let mut references = 0;
            let mut changed = 0;
            for entity in document.entities() {
                let EntityType::Insert(reference) = entity else {
                    continue;
                };
                if document.dynamic_definition_for_insert(reference.common.handle)
                    != Some(definition)
                    || reference.block_name == *name
                {
                    continue;
                }
                references += 1;
                let values = ParamValues::read(&document, reference.common.handle, &model);
                let tolerance = kernel::geom2d::Tolerance::default();
                if values.distance.iter().any(|(node, value)| {
                    defaults
                        .distance
                        .get(node)
                        .is_some_and(|default| !tolerance.are_equal(*value, *default))
                }) || values.point.iter().any(|(node, value)| {
                    defaults.point.get(node).is_some_and(|default| {
                        !tolerance.are_equal(value.x, default.x)
                            || !tolerance.are_equal(value.y, default.y)
                    })
                }) || values
                    .angle
                    .values()
                    .any(|value| !tolerance.are_equal(*value, 0.0))
                    || values.flipped.values().any(|value| *value)
                {
                    changed += 1;
                }
                let evaluated =
                    dynamic_eval::evaluate(&document, &model, &values).unwrap_or_else(|error| {
                        panic!("{sample}, {name}, {:?}: {error}", reference.common.handle)
                    });
                let copy = document.block_records.get(&reference.block_name).unwrap();
                let mut remaining: Vec<(i32, serde_json::Value)> = copy
                    .entity_handles
                    .iter()
                    .map(|handle| {
                        let entity = document.get_entity(*handle).unwrap();
                        (
                            codec::objects::block_element_tag(&entity.common().extended_data)
                                .expect("anonymous member identity"),
                            sample_geometry(entity),
                        )
                    })
                    .collect();
                assert_eq!(
                    evaluated.members.len(),
                    remaining.len(),
                    "{sample}, {name}, {:?}",
                    reference.common.handle
                );
                for (_, entity) in evaluated.members {
                    let tag =
                        codec::objects::block_element_tag(&entity.common().extended_data).unwrap();
                    let geometry = sample_geometry(&entity);
                    let index = remaining.iter().position(|(expected_tag, expected)| *expected_tag == tag && sample_geometry_matches(&geometry, expected))
                        .unwrap_or_else(|| panic!("{sample}, {name}, {:?}, tag {tag}: no anonymous geometry matches {geometry}", reference.common.handle));
                    remaining.remove(index);
                }
                assert!(remaining.is_empty());
            }
            if references == 0 || changed == 0 {
                eprintln!("{sample}, {name}: {references} anonymous references, {changed} with non-default geometric values; closed-form fixtures cover the remaining cases.");
            }
        }
    }
}

#[test]
fn autocad_record_kinds_follow_the_same_definition_and_graph_expression() {
    for (sample, cases) in [
        (
            "t6x-ref-db-annotation-metric.dxf",
            &[
                ("Tag - Metric", 336, 0x946, (11_323_277, 15_401_870)),
                ("Tag - Metric", 409, 0x94A, (82_519_608, 111_249_311)),
                (
                    "Detail Layout Grid - Metric",
                    640,
                    0x98F,
                    (2_550_941, 3_467_982),
                ),
                ("Arrows - Metric", 28, 0x669, (2_551_693, 3_435_815)),
                ("Arrows - Metric", 21, 0x664, (6_895_636, 9_291_323)),
                ("Arrows - Metric", 29, 0x66A, (4_195_796, 5_656_503)),
                ("Arrows - Metric", 5, 0x657, (50_242_585, 68_333_042)),
                ("Arrows - Metric", 16, 0x65F, (6_887_019, 9_372_877)),
                ("Arrows - Metric", 17, 0x660, (575_085, 763_560)),
                ("Drawing Title - Metric", 77, 0x8AB, (1_553_528, 2_094_574)),
            ][..],
        ),
        (
            "t6x-ref-db-civil-metric.dxf",
            &[
                ("Parking - Metric", 26, 0x1677C, (6_894_073, 9_375_021)),
                (
                    "Road Section - Metric",
                    47,
                    0x118,
                    (82_437_801, 112_294_725),
                ),
                (
                    "Concrete Pipe - Metric",
                    96,
                    0x168EF,
                    (758_938_381, 1_206_874_891),
                ),
                (
                    "Concrete Pipe - Metric",
                    91,
                    0x168EB,
                    (105_960_582, 676_247_459),
                ),
            ][..],
        ),
        (
            "t6x-ref-db-architectural-metric.dxf",
            &[
                ("Window - Metric", 192, 0x333C, (82_446_124, 112_284_408)),
                ("Window - Metric", 200, 0x333D, (6_886_097, 9_208_651)),
            ][..],
        ),
    ] {
        let Some(document) = autocad_reference(sample) else {
            continue;
        };
        for (name, node, expression, expected_kind) in cases {
            let definition = document
                .block_records
                .get(name)
                .expect("sample definition")
                .handle;
            let expression = Handle::new(*expression);
            assert!(document.objects.values().any(|object| matches!(object,
                ObjectType::DynamicBlock(object) if document.owner_chain_reaches(object.owner, definition)
                    && matches!(&object.data, DynamicBlockData::EvaluationGraph(graph)
                        if graph.nodes.iter().any(|entry| entry.next_id == *node && entry.expression == expression)))),
                "{sample}, {name}: graph node {node} must point to {expression:?}");
            assert!(document.objects.values().any(|object| matches!(object,
                ObjectType::DynamicBlock(object) if object.handle == expression && document.owner_chain_reaches(object.owner, definition))));
            let found = document
                .entities()
                .filter_map(|entity| match entity {
                    EntityType::Insert(reference)
                        if document.dynamic_definition_for_insert(reference.common.handle)
                            == Some(definition) =>
                    {
                        let records =
                            dynamic_eval::stored_records(&document, reference.common.handle);
                        records.get(&node.to_string()).map(|record| {
                            record
                                .entries
                                .iter()
                                .filter_map(|entry| match entry.value {
                                    codec::objects::XRecordValue::Int32(value)
                                        if entry.code == 1071 =>
                                    {
                                        Some(value)
                                    }
                                    _ => None,
                                })
                                .take(2)
                                .collect::<Vec<_>>()
                        })
                    }
                    _ => None,
                })
                .any(|kind| kind == vec![expected_kind.0, expected_kind.1]);
            assert!(found, "{sample}, {name}, node {node}: {expected_kind:?}");
        }
    }
}

#[test]
fn electrical_sample_moved_point_matches_its_anonymous_geometry_when_present() {
    let Some(document) = autocad_reference("t6x-ref-db-electrical-metric.dxf") else {
        return;
    };
    let tolerance = kernel::geom2d::Tolerance::default();
    let mut compared = false;
    let mut point_references = 0;
    for entity in document.entities() {
        let EntityType::Insert(reference) = entity else {
            continue;
        };
        let Some(definition) = document.dynamic_definition_for_insert(reference.common.handle)
        else {
            continue;
        };
        let has_point = document.objects.values().any(|object| matches!(object,
            ObjectType::DynamicBlock(object) if matches!(object.data, DynamicBlockData::PointParameter(_)) && document.owner_chain_reaches(object.owner, definition)));
        if !has_point {
            continue;
        }
        let model = DynamicModel::build(&document, definition)
            .expect("evaluate the electrical point block");
        point_references += 1;
        let values = ParamValues::read(&document, reference.common.handle, &model);
        let moved = model.points.iter().any(|parameter| {
            values.point.get(&parameter.node).is_some_and(|value| {
                !tolerance.are_equal(value.x, parameter.position.x)
                    || !tolerance.are_equal(value.y, parameter.position.y)
            })
        });
        if !moved {
            continue;
        }
        let evaluated = dynamic_eval::evaluate(&document, &model, &values).unwrap();
        let copy = document.block_records.get(&reference.block_name).unwrap();
        for (handle, geometry) in evaluated.members {
            let tag = codec::objects::block_element_tag(
                &document.get_entity(handle).unwrap().common().extended_data,
            )
            .unwrap();
            let original = copy
                .entity_handles
                .iter()
                .filter_map(|handle| document.get_entity(*handle))
                .find(|entity| {
                    codec::objects::block_element_tag(&entity.common().extended_data) == Some(tag)
                })
                .unwrap();
            assert_same_entity(&geometry, original);
        }
        compared = true;
    }
    assert!(point_references > 0, "the electrical sample has point-parameter references");
    if !compared {
        eprintln!("Electrical sample: no reference has a non-default Point value; the anonymous-geometry comparison is conditional.");
    }
}

#[test]
fn mechanical_sample_references_read_their_stored_point_lookup_and_visibility() {
    let Some(document) = autocad_reference("t6x-ref-db-mechanical-metric.dxf") else {
        return;
    };
    let read = |insert: u64| {
        let insert = Handle::new(insert);
        let definition = document
            .dynamic_definition_for_insert(insert)
            .expect("a dynamic reference");
        let model =
            DynamicModel::build(&document, definition).expect("evaluate the mechanical block");
        ParamValues::read(&document, insert, &model)
    };
    // Reference 157 stores lookup 528 and visibility 905 as "M14" (records 484, 48B).
    let bolt = read(0x157);
    assert_eq!(bolt.lookup.get(&528).map(String::as_str), Some("M14"));
    assert_eq!(bolt.visibility.get(&905).map(String::as_str), Some("M14"));
    // Reference 25A stores point 23 at (2.966.., 4.490..) (record A75).
    let pointed = read(0x25A);
    let point = pointed.point.get(&23).expect("the stored point 23");
    assert!((point.x - 2.966128060534576).abs() < 1e-12, "{point:?}");
    assert!((point.y - 4.490128060534576).abs() < 1e-12, "{point:?}");
}

#[test]
fn autocad_independent_scale_keeps_its_base_in_1011_the_ball_centre() {
    let Some(document) = autocad_reference("t6x-ref-db-mechanical-metric.dxf") else {
        return;
    };
    // ScaleBalla 621 / ScaleBallb 622 scale the bearing balls 5BE / 5C1 about their
    // own centres (the base was snapped there: the coordinates match to the bit),
    // so an independent base is group 1011, read as `offset`, and 1012 is zero.
    // The ball block itself is refused (its PartNo lookup tables), so the reader's
    // use of 1011 is checked by scale_uses_the_independent_base_or_the_dependent_base_offset.
    for (action, ball) in [(0x621, 0x5BE), (0x622, 0x5C1)] {
        let ObjectType::DynamicBlock(object) = &document.objects[&Handle::new(action)] else {
            panic!("AutoCAD ball scale {action:X}")
        };
        let DynamicBlockData::ScaleAction(scale) = &object.data else {
            panic!("a scale action")
        };
        let EntityType::Circle(circle) = document.get_entity(Handle::new(ball)).unwrap() else {
            panic!("the ball circle {ball:X}")
        };
        assert!(!scale.action.dependent);
        assert_eq!(scale.action.offset, circle.center);
        assert_eq!(scale.action.base_point, Vector3::ZERO);
    }
}

const DEF: &str = "T6D2_Door";
const DOOR_SIZE: i32 = 1;
const WALL: i32 = 8;
const HINGE: i32 = 26;
const HINGE_STATE: i32 = 27;
const SWING: i32 = 31;
const SWING_STATE: i32 = 50;
const ANGLE: i32 = 5;

/// Member tags, in definition order.
const FRAME: i32 = 0;
const LEAF30: i32 = 1;
const LEAF90: i32 = 2;
const ARC: i32 = 3;
const WALL_A: i32 = 4;
const WALL_B: i32 = 5;
const POINTER: i32 = 6;

struct Door {
    doc: CadDocument,
    insert: Handle,
    definition: Handle,
}

fn tag_xdata(tag: i32, own: Handle) -> ExtendedData {
    let mut record = ExtendedDataRecord::new(BLOCK_ELEMENT_TAG_APP);
    record.add_value(XDataValue::Integer16(1));
    record.add_value(XDataValue::Integer32(tag));
    record.add_value(XDataValue::Handle(own));
    let mut xdata = ExtendedData::new();
    xdata.add_record(record);
    xdata
}

fn v3(x: f64, y: f64) -> Vector3 {
    Vector3::new(x, y, 0.0)
}

fn element(node: i32, name: &str) -> BlockElement {
    BlockElement {
        eval: BlockEvalExpression {
            node_id: node,
            ..Default::default()
        },
        name: name.into(),
        ..Default::default()
    }
}

fn conn(code: i32, name: &str) -> BlockConnection {
    BlockConnection {
        code,
        name: name.into(),
    }
}

fn action(node: i32, name: &str, deps: Vec<Handle>) -> BlockAction {
    BlockAction {
        element: element(node, name),
        dependencies: deps,
        ..Default::default()
    }
}

fn two_point(node: i32, name: &str, base: (f64, f64), end: (f64, f64)) -> BlockTwoPointParameter {
    BlockTwoPointParameter {
        parameter: BlockParameter {
            element: element(node, name),
            show_properties: true,
            ..Default::default()
        },
        definition_base_point: v3(base.0, base.1),
        definition_end_point: v3(end.0, end.1),
        ..Default::default()
    }
}

fn value_set(values: &[f64]) -> BlockParameterValueSet {
    BlockParameterValueSet {
        flags: 8,
        values: values.to_vec(),
        ..Default::default()
    }
}

/// A dynamic object with the class names AutoCAD writes for its kind (the DXF
/// writer needs them to write the object at all).
fn dyn_object(handle: Handle, owner: Handle, data: DynamicBlockData) -> ObjectType {
    let (dxf_name, cpp_class_name) = match &data {
        DynamicBlockData::LinearParameter(_) => {
            ("BLOCKLINEARPARAMETER", "AcDbBlockLinearParameter")
        }
        DynamicBlockData::FlipParameter(_) => ("BLOCKFLIPPARAMETER", "AcDbBlockFlipParameter"),
        DynamicBlockData::RotationParameter(_) => {
            ("BLOCKROTATIONPARAMETER", "AcDbBlockRotationParameter")
        }
        DynamicBlockData::MoveAction(_) => ("BLOCKMOVEACTION", "AcDbBlockMoveAction"),
        DynamicBlockData::StretchAction(_) => ("BLOCKSTRETCHACTION", "AcDbBlockStretchAction"),
        DynamicBlockData::ScaleAction(_) => ("BLOCKSCALEACTION", "AcDbBlockScaleAction"),
        DynamicBlockData::RotateAction(_) => ("BLOCKROTATEACTION", "AcDbBlockRotateAction"),
        DynamicBlockData::FlipAction(_) => ("BLOCKFLIPACTION", "AcDbBlockFlipAction"),
        DynamicBlockData::ArrayAction(_) => ("BLOCKARRAYACTION", "AcDbBlockArrayAction"),
        DynamicBlockData::XYParameter(_) => ("BLOCKXYPARAMETER", "AcDbBlockXYParameter"),
        DynamicBlockData::PolarParameter(_) => ("BLOCKPOLARPARAMETER", "AcDbBlockPolarParameter"),
        DynamicBlockData::PolarStretchAction(_) => {
            ("BLOCKPOLARSTRETCHACTION", "AcDbBlockPolarStretchAction")
        }
        DynamicBlockData::BasePointParameter(_) => {
            ("BLOCKBASEPOINTPARAMETER", "AcDbBlockBasepointParameter")
        }
        DynamicBlockData::AlignmentParameter(_) => {
            ("BLOCKALIGNMENTPARAMETER", "AcDbBlockAlignmentParameter")
        }
        DynamicBlockData::ProxyNode(_) => {
            ("ACDB_DYNAMICBLOCKPROXYNODE", "AcDbDynamicBlockProxyNode")
        }
        _ => ("", ""),
    };
    ObjectType::DynamicBlock(DynamicBlockObject {
        handle,
        owner,
        dxf_name: dxf_name.into(),
        cpp_class_name: cpp_class_name.into(),
        data,
        ..Default::default()
    })
}

fn poly(
    points: &[(f64, f64)],
    closed: bool,
    owner: Handle,
    tag: i32,
    handle: Handle,
) -> EntityType {
    let mut entity = LwPolyline::new();
    entity.vertices = points
        .iter()
        .map(|(x, y)| LwVertex::new(Vector2::new(*x, *y)))
        .collect();
    entity.is_closed = closed;
    entity.common.handle = handle;
    entity.common.owner_handle = owner;
    entity.common.extended_data = tag_xdata(tag, handle);
    EntityType::LwPolyline(entity)
}

fn line(from: (f64, f64), to: (f64, f64), owner: Handle, tag: i32, handle: Handle) -> EntityType {
    let mut entity = Line::new();
    entity.start = v3(from.0, from.1);
    entity.end = v3(to.0, to.1);
    entity.common.handle = handle;
    entity.common.owner_handle = owner;
    entity.common.extended_data = tag_xdata(tag, handle);
    EntityType::Line(entity)
}

/// The door-shaped definition and a reference to it.
fn door() -> Door {
    let mut doc = CadDocument::new();
    doc.app_ids
        .add(codec::tables::AppId::new(BLOCK_ELEMENT_TAG_APP))
        .unwrap();
    let definition = doc.allocate_handle();
    let mut record = BlockRecord::new(DEF);
    record.handle = definition;
    doc.block_records.add(record).unwrap();

    let c = 3f64.sqrt() / 2.0;
    let s = 0.5;
    let frame = doc.allocate_handle();
    let leaf30 = doc.allocate_handle();
    let leaf90 = doc.allocate_handle();
    let arc = doc.allocate_handle();
    let wall_a = doc.allocate_handle();
    let wall_b = doc.allocate_handle();
    let pointer = doc.allocate_handle();

    let members = [
        poly(
            &[(0.0, 0.0), (750.0, 0.0), (750.0, -43.75), (0.0, -43.75)],
            true,
            definition,
            FRAME,
            frame,
        ),
        poly(
            &[
                (0.0, 0.0),
                (750.0 * c, 750.0 * s),
                (760.0 * c, 750.0 * s + 10.0),
                (10.0 * c, 10.0 * s),
            ],
            true,
            definition,
            LEAF30,
            leaf30,
        ),
        poly(
            &[(0.0, 0.0), (0.0, 750.0), (43.75, 750.0), (43.75, 0.0)],
            true,
            definition,
            LEAF90,
            leaf90,
        ),
        {
            let mut entity = Arc::new();
            entity.center = v3(0.0, 0.0);
            entity.radius = 750.0;
            entity.start_angle = 0.0;
            entity.end_angle = PI / 2.0;
            entity.common.handle = arc;
            entity.common.owner_handle = definition;
            entity.common.extended_data = tag_xdata(ARC, arc);
            EntityType::Arc(entity)
        },
        line((0.0, 0.0), (0.0, -100.0), definition, WALL_A, wall_a),
        line((750.0, 0.0), (750.0, -100.0), definition, WALL_B, wall_b),
        line((0.0, 0.0), (10.0, 0.0), definition, POINTER, pointer),
    ];
    for member in members {
        doc.add_entity(member).unwrap();
    }
    let members_order = vec![frame, leaf30, leaf90, arc, wall_a, wall_b, pointer];

    // Parameters: the door size and the wall are linear, the hinge and swing are
    // flips, and the pointer's angle turns it.
    let door_size = doc.allocate_handle();
    let wall = doc.allocate_handle();
    let hinge = doc.allocate_handle();
    let swing = doc.allocate_handle();
    let angle = doc.allocate_handle();
    doc.objects.insert(
        door_size,
        dyn_object(
            door_size,
            definition,
            DynamicBlockData::LinearParameter(BlockLinearParameter {
                parameter: two_point(DOOR_SIZE, "doorsize", (0.0, 0.0), (750.0, 0.0)),
                distance_name: "Door Size".into(),
                value_set: value_set(&[600.0, 700.0, 800.0, 900.0, 1000.0]),
                ..Default::default()
            }),
        ),
    );
    doc.objects.insert(
        wall,
        dyn_object(
            wall,
            definition,
            DynamicBlockData::LinearParameter(BlockLinearParameter {
                parameter: two_point(WALL, "wall", (0.0, 0.0), (0.0, -100.0)),
                distance_name: "Wall Thickness".into(),
                value_set: value_set(&[150.0, 450.0]),
                ..Default::default()
            }),
        ),
    );
    let mut hinge_points = two_point(HINGE, "hinge", (375.0, -312.5), (375.0, 0.0));
    hinge_points.property_states = [HINGE_STATE, 0, 0, 0];
    doc.objects.insert(
        hinge,
        dyn_object(
            hinge,
            definition,
            DynamicBlockData::FlipParameter(BlockFlipParameter {
                parameter: hinge_points,
                flip_label: "Hinge".into(),
                base_state_label: "Left".into(),
                flipped_state_label: "Right".into(),
                ..Default::default()
            }),
        ),
    );
    let mut swing_points = two_point(SWING, "swing", (375.0, -50.0), (0.0, -50.0));
    swing_points.property_states = [SWING_STATE, 0, 0, 0];
    doc.objects.insert(
        swing,
        dyn_object(
            swing,
            definition,
            DynamicBlockData::FlipParameter(BlockFlipParameter {
                parameter: swing_points,
                flip_label: "Swing".into(),
                base_state_label: "Inside".into(),
                flipped_state_label: "Outside".into(),
                ..Default::default()
            }),
        ),
    );
    doc.objects.insert(
        angle,
        dyn_object(
            angle,
            definition,
            DynamicBlockData::RotationParameter(BlockRotationParameter {
                parameter: two_point(ANGLE, "angle", (0.0, 0.0), (10.0, 0.0)),
                definition_base_angle_point: v3(10.0, 0.0),
                angle_name: "Pointer Angle".into(),
                ..Default::default()
            }),
        ),
    );

    // The visibility parameter is a dependency of the flips, as AutoCAD lists it;
    // it carries no geometry, so the evaluator skips it.
    let visibility = doc.allocate_handle();
    let visibility_param = codec::objects::BlockVisibilityParameter {
        handle: visibility,
        owner: definition,
        name: "Opening Angle".into(),
        show_properties: true,
        ..Default::default()
    };
    doc.block_visibility_params
        .insert(visibility, visibility_param.clone());
    doc.objects.insert(
        visibility,
        ObjectType::BlockVisibilityParameter(visibility_param),
    );

    // Actions, in graph-node order.
    let move_action = |node, deps: Vec<Handle>, code, multiplier, angle_offset| {
        DynamicBlockData::MoveAction(BlockMoveAction {
            action: action(node, "Move", deps),
            connections: [conn(code, "EndXDelta"), conn(code, "EndYDelta")],
            offsets: BlockActionOffsets {
                distance_multiplier: multiplier,
                angle_offset,
                flags: 0,
            },
        })
    };
    let stretch = |node, handles: Vec<(Handle, Vec<i32>)>, code, angle_offset| {
        let deps = handles.iter().map(|(h, _)| *h).collect();
        DynamicBlockData::StretchAction(BlockStretchAction {
            action: action(node, "Stretch", deps),
            connections: [conn(code, "EndXDelta"), conn(code, "EndYDelta")],
            handles: handles
                .into_iter()
                .map(|(handle, indexes)| BlockStretchHandle { handle, indexes })
                .collect(),
            offsets: BlockActionOffsets {
                distance_multiplier: 1.0,
                angle_offset,
                flags: 0,
            },
            ..Default::default()
        })
    };
    let flip = |node, deps: Vec<Handle>, code| {
        DynamicBlockData::FlipAction(BlockFlipAction {
            action: action(node, "Flip", deps),
            connections: [
                conn(code, "Flip"),
                conn(code, "UpdatedFlip"),
                conn(code, "UpdatedBase"),
                conn(code, "UpdatedEnd"),
            ],
        })
    };
    let actions = vec![
        (
            65,
            stretch(
                65,
                vec![(frame, vec![1, 2]), (wall_b, vec![0, 1])],
                DOOR_SIZE,
                0.0,
            ),
        ),
        (
            66,
            stretch(66, vec![(leaf30, vec![1, 2])], DOOR_SIZE, PI / 6.0),
        ),
        (
            69,
            stretch(69, vec![(leaf90, vec![1, 2])], DOOR_SIZE, PI / 2.0),
        ),
        (
            70,
            DynamicBlockData::ScaleAction(BlockScaleAction {
                action: BlockActionWithBasePoint {
                    action: action(70, "ScaleArc", vec![arc]),
                    base_point: v3(0.0, 0.0),
                    connections: vec![
                        conn(DOOR_SIZE, "UpdatedBaseX"),
                        conn(DOOR_SIZE, "UpdatedBaseY"),
                    ],
                    ..Default::default()
                },
                connections: vec![
                    conn(DOOR_SIZE, "Scale"),
                    conn(DOOR_SIZE, "XScale"),
                    conn(DOOR_SIZE, "YScale"),
                ],
                flags: 0,
            }),
        ),
        (
            72,
            stretch(72, vec![(wall_a, vec![1]), (wall_b, vec![1])], WALL, 0.0),
        ),
        (74, move_action(74, vec![hinge], DOOR_SIZE, 0.5, 0.0)),
        (75, move_action(75, vec![swing], WALL, 0.5, 0.0)),
        (
            76,
            flip(
                76,
                vec![frame, leaf30, leaf90, arc, wall_a, wall_b, visibility],
                HINGE,
            ),
        ),
        (
            77,
            flip(
                77,
                vec![frame, leaf30, leaf90, arc, wall_a, wall_b, visibility],
                SWING,
            ),
        ),
        (
            29,
            DynamicBlockData::RotateAction(BlockBasePointAction {
                action: BlockActionWithBasePoint {
                    action: action(29, "Rotate", vec![pointer]),
                    base_point: v3(0.0, 0.0),
                    connections: vec![conn(ANGLE, "UpdatedBaseX"), conn(ANGLE, "UpdatedBaseY")],
                    ..Default::default()
                },
                connections: vec![conn(ANGLE, "AngleDelta")],
            }),
        ),
    ];
    for (node, data) in actions {
        let handle = doc.allocate_handle();
        doc.objects
            .insert(handle, dyn_object(handle, definition, data));
        let _ = node;
    }
    let _ = members_order;

    let insert = doc.allocate_handle();
    let mut reference = Insert::new(DEF, v3(0.0, 0.0));
    reference.common.handle = insert;
    doc.add_entity(EntityType::Insert(reference)).unwrap();
    Door {
        doc,
        insert,
        definition,
    }
}

fn planar_fixture(
    parameter: DynamicBlockData,
    make_action: impl FnOnce(Handle) -> DynamicBlockData,
) -> Door {
    let mut doc = CadDocument::new();
    doc.app_ids
        .add(codec::tables::AppId::new(BLOCK_ELEMENT_TAG_APP))
        .unwrap();
    let definition = doc.allocate_handle();
    let mut record = BlockRecord::new(DEF);
    record.handle = definition;
    doc.block_records.add(record).unwrap();
    let member = doc.allocate_handle();
    // A diagonal across the sample Grid's 10 by 10 cell.
    doc.add_entity(line((0.0, 0.0), (10.0, 10.0), definition, 0, member))
        .unwrap();
    for data in [parameter, make_action(member)] {
        let handle = doc.allocate_handle();
        doc.objects
            .insert(handle, dyn_object(handle, definition, data));
    }
    let insert = doc
        .add_entity(EntityType::Insert(Insert::new(DEF, Vector3::ZERO)))
        .unwrap();
    Door {
        doc,
        definition,
        insert,
    }
}

fn xy_parameter() -> DynamicBlockData {
    DynamicBlockData::XYParameter(codec::objects::BlockXYParameter {
        parameter: two_point(1, "XY", (0.0, 0.0), (10.0, 10.0)),
        x_label: "Width".into(),
        y_label: "Height".into(),
        // Three successive cells of the sample Grid: 10, 2*10, 3*10.
        x_value_set: value_set(&[10.0, 20.0, 30.0]),
        y_value_set: value_set(&[10.0, 20.0, 30.0]),
        ..Default::default()
    })
}

fn xy_move(member: Handle) -> DynamicBlockData {
    DynamicBlockData::MoveAction(BlockMoveAction {
        action: action(14, "Move", vec![member]),
        connections: [conn(1, "EndXDelta"), conn(1, "EndYDelta")],
        offsets: BlockActionOffsets {
            distance_multiplier: 1.0,
            ..Default::default()
        },
    })
}

fn only_member_points(app: &OpenCADStudio) -> Vec<(f64, f64)> {
    let doc = &app.tabs[app.active_tab].scene.document;
    let copy = geometry_of_block(doc, &insert_block_name(doc, find_insert(doc)));
    assert_eq!(copy.len(), 1);
    points(&copy[0].1)
}

fn commit_custom(app: &mut OpenCADStudio, field: &'static str, text: &str) {
    use crate::ui::properties::FieldKey;
    let i = app.active_tab;
    app.tabs[i]
        .properties
        .edit_buf
        .insert(FieldKey::Geom(field), text.into());
    let _ = app.update(super::Message::PropGeomCommit(field));
}

#[test]
fn xy_grip_snaps_both_values_and_custom_rows_commit_one_undo_step() {
    use super::dynamic_params::DYN_GRIP_BASE;
    let fixture = planar_fixture(xy_parameter(), xy_move);
    let mut app = viewport_app(fixture.doc);
    let i = app.active_tab;
    select(&mut app, fixture.insert);
    let undo = app.tabs[i].history.undo_stack.len();
    press_grip(&mut app, DYN_GRIP_BASE + 24);
    // (20+1,30+1) snaps to (20,30), the nearest listed pair, moving the
    // original endpoint (10,10) by (10,20).
    app.drag_dynamic_grip_to(i, glam::DVec3::new(21.0, 31.0, 0.0));
    app.finish_reference_grip_edit(i);
    app.finish_all_pending_history();
    assert_points(&only_member_points(&app), &[(10.0, 20.0), (20.0, 30.0)]);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo + 1);
    app.undo_active_tab();
    assert_points(&only_member_points(&app), &[(0.0, 0.0), (10.0, 10.0)]);
    commit_custom(&mut app, "dyn_point_x_0", "20");
    app.finish_all_pending_history();
    assert_points(&only_member_points(&app), &[(10.0, 0.0), (20.0, 10.0)]);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo + 1);
    let cache = crate::entities::object_data::build_cache(&app.tabs[i].scene.document);
    let doc = &app.tabs[i].scene.document;
    let sections = crate::entities::object_data::sections(
        doc,
        &cache,
        fixture.insert,
        doc.get_entity(fixture.insert).unwrap(),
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
                .find(|row| row.field == field)
                .unwrap()
                .label,
            label
        );
    }
}

#[test]
fn xy_invalid_custom_values_leave_document_selection_revision_and_history_unchanged() {
    let fixture = planar_fixture(xy_parameter(), xy_move);
    let mut app = app_with(fixture.doc);
    let i = app.active_tab;
    select(&mut app, fixture.insert);
    let before = DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .unwrap();
    let revision = app.tabs[i].scene.geometry_epoch;
    let undo = app.tabs[i].history.undo_stack.len();
    for text in ["NaN", "11"] {
        commit_custom(&mut app, "dyn_point_x_0", text);
        app.finish_all_pending_history();
        assert_eq!(
            DxfWriter::new(&app.tabs[i].scene.document)
                .write_to_vec()
                .unwrap(),
            before
        );
        assert_eq!(app.tabs[i].scene.geometry_epoch, revision);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
        assert_eq!(app.tabs[i].selected_handle, Some(fixture.insert));
    }
}

#[test]
fn xy_typed_grip_point_and_dxf_dwg_round_trips_preserve_the_reference_values() {
    use super::dynamic_params::DYN_GRIP_BASE;
    let fixture = planar_fixture(xy_parameter(), xy_move);
    let mut app = viewport_app(fixture.doc);
    let i = app.active_tab;
    select(&mut app, fixture.insert);
    let before = DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .unwrap();
    let revision = app.tabs[i].scene.geometry_epoch;
    let undo = app.tabs[i].history.undo_stack.len();
    press_grip(&mut app, DYN_GRIP_BASE + 24);
    app.command_line.input = "#21,31".into();
    let _ = app.update(super::Message::CommandSubmit);
    assert!(app.tabs[i].active_grip.is_some());
    assert_eq!(
        DxfWriter::new(&app.tabs[i].scene.document)
            .write_to_vec()
            .unwrap(),
        before
    );
    assert_eq!(app.tabs[i].scene.geometry_epoch, revision);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    app.command_line.input = "#20,30".into();
    let _ = app.update(super::Message::CommandSubmit);
    assert!(app.tabs[i].active_grip.is_none());
    assert_points(&only_member_points(&app), &[(10.0, 20.0), (20.0, 30.0)]);
    let doc = &app.tabs[i].scene.document;
    for reopened in [
        dxf_round_trip(doc),
        crate::io::load_bytes("xy.dwg", codec::DwgWriter::write_to_vec(doc).unwrap()).unwrap(),
    ] {
        let model = model_of_doc(&reopened, fixture.insert);
        let values = ParamValues::read(&reopened, fixture.insert, &model);
        assert_eq!(values.point.get(&1), Some(&Vector2::new(20.0, 30.0)));
        assert_points(
            &only_member_points(&app_with(reopened)),
            &[(10.0, 20.0), (20.0, 30.0)],
        );
    }
}

#[test]
fn xy_scale_uses_xscale_and_yscale_independently() {
    let fixture = planar_fixture(xy_parameter(), |member| {
        DynamicBlockData::ScaleAction(BlockScaleAction {
            action: BlockActionWithBasePoint {
                action: action(14, "Scale", vec![member]),
                ..Default::default()
            },
            connections: vec![conn(1, "Scale"), conn(1, "XScale"), conn(1, "YScale")],
            ..Default::default()
        })
    });
    let mut app = app_with(fixture.doc);
    select(&mut app, fixture.insert);
    commit_custom(&mut app, "dyn_point_x_0", "20");
    commit_custom(&mut app, "dyn_point_y_0", "30");
    // (10,10) * (20/10,30/10) = (20,30).
    assert_points(&only_member_points(&app), &[(0.0, 0.0), (20.0, 30.0)]);
}

#[test]
fn scale_uses_the_independent_base_or_the_dependent_base_offset() {
    for dependent in [false, true] {
        let fixture = planar_fixture(xy_parameter(), |member| {
            DynamicBlockData::ScaleAction(BlockScaleAction {
                action: BlockActionWithBasePoint {
                    action: action(14, "Scale", vec![member]),
                    dependent,
                    // Group 1011 is the base for both base types (ScaleBalla 621):
                    // absolute when independent, from the parameter base when dependent.
                    base_point: Vector3::ZERO,
                    offset: v3(10.0, 10.0),
                    connections: vec![conn(1, "UpdatedBaseX"), conn(1, "UpdatedBaseY")],
                },
                connections: vec![conn(1, "Scale"), conn(1, "XScale"), conn(1, "YScale")],
                ..Default::default()
            })
        });
        let mut app = app_with(fixture.doc);
        select(&mut app, fixture.insert);
        commit_custom(&mut app, "dyn_point_x_0", "20");
        commit_custom(&mut app, "dyn_point_y_0", "30");
        // About (10,10): (0,0)->(10-2*10,10-3*10)=(-10,-20);
        // the other endpoint is the base itself and stays at (10,10).
        assert_points(&only_member_points(&app), &[(-10.0, -20.0), (10.0, 10.0)]);
    }
}

#[test]
fn editing_one_reference_forks_shared_anonymous_geometry_and_keeps_other_values() {
    let fixture = planar_fixture(xy_parameter(), xy_move);
    let mut app = app_with(fixture.doc);
    let i = app.active_tab;
    let second = app.tabs[i]
        .scene
        .document
        .add_entity(EntityType::Insert(Insert::new(DEF, Vector3::ZERO)))
        .unwrap();
    let model = model_of_doc(&app.tabs[i].scene.document, fixture.insert);
    let mut values = ParamValues::defaults(&model);
    values.point.insert(1, Vector2::new(20.0, 30.0));
    for insert in [fixture.insert, second] {
        app.apply_dynamic_values(i, insert, values.clone()).unwrap();
    }
    let shared = insert_block_name(&app.tabs[i].scene.document, fixture.insert);
    // AutoCAD may reuse evaluated geometry for equal values; each reference
    // retains its own representation dictionary and records.
    if let Some(EntityType::Insert(reference)) = app.tabs[i].scene.document.get_entity_mut(second) {
        reference.block_name = shared.clone();
    }
    select(&mut app, fixture.insert);
    commit_custom(&mut app, "dyn_point_x_0", "30");
    let doc = &app.tabs[i].scene.document;
    assert_ne!(insert_block_name(doc, fixture.insert), shared);
    assert_eq!(insert_block_name(doc, second), shared);
    let other = ParamValues::read(doc, second, &model);
    assert_eq!(other.point.get(&1), Some(&Vector2::new(20.0, 30.0)));
    // The other copy still has delta (10,20), not the edited (20,20).
    assert_points(
        &points(&geometry_of_block(doc, &shared)[0].1),
        &[(10.0, 20.0), (20.0, 30.0)],
    );
}

fn array_fixture() -> Door {
    let mut parameter = xy_parameter();
    if let DynamicBlockData::XYParameter(xy) = &mut parameter {
        xy.x_value_set = BlockParameterValueSet::default();
        xy.y_value_set = BlockParameterValueSet::default();
    }
    planar_fixture(parameter, |member| {
        DynamicBlockData::ArrayAction(BlockArrayAction {
            action: action(14, "Array", vec![member]),
            connections: [
                conn(1, "Base"),
                conn(1, "End"),
                conn(1, "UpdatedBase"),
                conn(1, "UpdatedEnd"),
            ],
            column_offset: 10.0,
            row_offset: 10.0,
        })
    })
}

#[test]
fn xy_array_zero_one_multiple_and_negative_spans_keep_identity_and_cell_offsets() {
    for (span, expected) in [
        ((0.0, 0.0), vec![]),
        ((10.0, 10.0), vec![(0.0, 0.0)]),
        (
            (30.0, 20.0),
            vec![
                (0.0, 0.0),
                (10.0, 0.0),
                (20.0, 0.0),
                (0.0, 10.0),
                (10.0, 10.0),
                (20.0, 10.0),
            ],
        ),
        ((-20.0, -10.0), vec![(0.0, 0.0), (-10.0, 0.0)]),
    ] {
        let fixture = array_fixture();
        let mut app = app_with(fixture.doc);
        let i = app.active_tab;
        let model = model_of_doc(&app.tabs[i].scene.document, fixture.insert);
        let mut values = ParamValues::defaults(&model);
        values.point.insert(1, Vector2::new(span.0, span.1));
        app.apply_dynamic_values(i, fixture.insert, values).unwrap();
        let doc = &app.tabs[i].scene.document;
        let copy = geometry_of_block(doc, &insert_block_name(doc, fixture.insert));
        // Grid cells are 10 by 10: 30/10 columns and 20/10 rows, or two
        // columns along -X for -20. floor(0/10) gives zero cells.
        assert_eq!(copy.len(), expected.len());
        for ((tag, geometry), start) in copy.iter().zip(expected) {
            assert_eq!(*tag, 0);
            assert_points(
                &points(geometry),
                &[start, (start.0 + 10.0, start.1 + 10.0)],
            );
        }
    }
}

#[test]
fn an_array_over_the_existing_copy_limit_refuses_without_writing() {
    use super::dynamic_params::DYN_GRIP_BASE;
    let fixture = array_fixture();
    let mut app = viewport_app(fixture.doc);
    let i = app.active_tab;
    select(&mut app, fixture.insert);
    let model = model_of_doc(&app.tabs[i].scene.document, fixture.insert);
    let mut values = ParamValues::defaults(&model);
    // The array control owner limits copies to 50_000; one more cell is
    // (50_000 + 1) * the fixture's column offset of 10.
    values.point.insert(1, Vector2::new(500_010.0, 10.0));
    let before = DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .unwrap();
    let revision = app.tabs[i].scene.geometry_epoch;
    let undo = app.tabs[i].history.undo_stack.len();
    assert!(app.apply_dynamic_values(i, fixture.insert, values).is_err());
    assert_eq!(
        DxfWriter::new(&app.tabs[i].scene.document)
            .write_to_vec()
            .unwrap(),
        before
    );
    assert_eq!(app.tabs[i].scene.geometry_epoch, revision);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    assert_eq!(app.tabs[i].selected_handle, Some(fixture.insert));
    press_grip(&mut app, DYN_GRIP_BASE + 24);
    app.command_line.input = "#500010,10".into();
    let _ = app.update(super::Message::CommandSubmit);
    assert!(app.tabs[i].active_grip.is_some());
    assert_eq!(
        DxfWriter::new(&app.tabs[i].scene.document)
            .write_to_vec()
            .unwrap(),
        before
    );
    assert_eq!(app.tabs[i].scene.geometry_epoch, revision);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    assert_eq!(app.tabs[i].selected_handle, Some(fixture.insert));
}

#[test]
fn linear_array_properties_allow_zero_copies_and_negative_direction_and_keep_the_sign_on_reopen() {
    let fixture = planar_fixture(
        DynamicBlockData::LinearParameter(BlockLinearParameter {
            parameter: two_point(1, "Linear", (0.0, 0.0), (10.0, 0.0)),
            distance_name: "Length".into(),
            ..Default::default()
        }),
        |member| {
            DynamicBlockData::ArrayAction(BlockArrayAction {
                action: action(14, "Array", vec![member]),
                connections: [
                    conn(1, "Base"),
                    conn(1, "End"),
                    conn(1, "UpdatedBase"),
                    conn(1, "UpdatedEnd"),
                ],
                column_offset: 10.0,
                row_offset: 10.0,
            })
        },
    );
    let mut app = app_with(fixture.doc);
    let i = app.active_tab;
    select(&mut app, fixture.insert);
    for (text, distance, offsets) in [
        ("5", 5.0, vec![]),
        ("10", 10.0, vec![0.0]),
        ("30", 30.0, vec![0.0, 10.0, 20.0]),
        ("-20", -20.0, vec![0.0, -10.0]),
    ] {
        commit_custom(&mut app, "dyn_distance_0", text);
        let doc = &app.tabs[i].scene.document;
        let model = model_of_doc(doc, fixture.insert);
        assert_eq!(
            ParamValues::read(doc, fixture.insert, &model).distance[&1],
            distance
        );
        let members = geometry_of_block(doc, &insert_block_name(doc, fixture.insert));
        // floor(5/10)=0, floor(10/10)=1, floor(30/10)=3; the span
        // (-20,0) has length 20, giving two cells along the negative axis.
        assert_eq!(members.len(), offsets.len());
        for ((_, entity), x) in members.iter().zip(offsets) {
            assert_points(&points(entity), &[(x, 0.0), (x + 10.0, 10.0)]);
        }
    }
    let doc = &app.tabs[i].scene.document;
    for reopened in [
        dxf_round_trip(doc),
        crate::io::load_bytes(
            "negative-array.dwg",
            codec::DwgWriter::write_to_vec(doc).unwrap(),
        )
        .unwrap(),
    ] {
        let model = model_of_doc(&reopened, fixture.insert);
        assert_eq!(
            ParamValues::read(&reopened, fixture.insert, &model).distance[&1],
            -20.0
        );
        let evaluated = dynamic_eval::evaluate(
            &reopened,
            &model,
            &ParamValues::read(&reopened, fixture.insert, &model),
        )
        .unwrap();
        assert_eq!(evaluated.members.len(), 2);
        assert_points(
            &points(&evaluated.members[1].1),
            &[(-10.0, 0.0), (0.0, 10.0)],
        );
    }
}

fn polar_parameter() -> DynamicBlockData {
    DynamicBlockData::PolarParameter(codec::objects::BlockPolarParameter {
        parameter: two_point(1, "Polar", (0.0, 0.0), (10.0, 0.0)),
        distance_name: "Length".into(),
        angle_name: "Angle".into(),
        offset: 10.0,
        ..Default::default()
    })
}

#[test]
fn polar_stretch_moves_frame_vertices_and_rotates_the_rotate_set_about_the_base() {
    let mut fixture = planar_fixture(polar_parameter(), |member| {
        DynamicBlockData::PolarStretchAction(codec::objects::BlockPolarStretchAction {
            action: action(14, "Polar Stretch", vec![member]),
            connections: [
                conn(1, "EndXDelta"),
                conn(1, "EndYDelta"),
                conn(1, "Base"),
                conn(1, "End"),
                conn(1, "UpdatedBase"),
                conn(1, "UpdatedEnd"),
            ],
            handles: vec![member],
            distance_multiplier: 1.0,
            ..Default::default()
        })
    });
    let stretched = fixture.doc.allocate_handle();
    fixture
        .doc
        .add_entity(line(
            (0.0, 0.0),
            (10.0, 10.0),
            fixture.definition,
            1,
            stretched,
        ))
        .unwrap();
    for object in fixture.doc.objects.values_mut() {
        if let ObjectType::DynamicBlock(object) = object {
            if let DynamicBlockData::PolarStretchAction(action) = &mut object.data {
                action.action.dependencies.push(stretched);
                action.bindings.push(BlockStretchHandle {
                    handle: stretched,
                    indexes: vec![1],
                });
            }
        }
    }
    let mut app = app_with(fixture.doc);
    let i = app.active_tab;
    select(&mut app, fixture.insert);
    commit_custom(&mut app, "dyn_point_x_0", "20");
    commit_custom(&mut app, "dyn_point_y_0", "90");
    let doc = &app.tabs[i].scene.document;
    let members = geometry_of_block(doc, &insert_block_name(doc, fixture.insert));
    // A quarter turn maps (10,10) to (-10,10). The frame vertex gets the
    // polar endpoint displacement (0,20)-(10,0)=(-10,20): (10,10)->(0,30).
    assert_points(&points(member(&members, 0)), &[(0.0, 0.0), (-10.0, 10.0)]);
    assert_points(&points(member(&members, 1)), &[(0.0, 0.0), (0.0, 30.0)]);
    let before = DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .unwrap();
    for value in ["0", "-20"] {
        commit_custom(&mut app, "dyn_point_x_0", value);
        assert_eq!(
            DxfWriter::new(&app.tabs[i].scene.document)
                .write_to_vec()
                .unwrap(),
            before
        );
    }
}

fn one_point_parameter(node: i32, name: &str) -> codec::objects::BlockOnePointParameter {
    codec::objects::BlockOnePointParameter {
        parameter: BlockParameter {
            element: element(node, name),
            show_properties: true,
            ..Default::default()
        },
        property_count: 1,
        ..Default::default()
    }
}

#[test]
fn base_point_grip_moves_the_insertion_but_keeps_wcs_geometry_and_undo_restores_it() {
    use super::dynamic_params::DYN_GRIP_BASE;
    let fixture = planar_fixture(
        DynamicBlockData::BasePointParameter(codec::objects::BlockBasePointParameter {
            parameter: one_point_parameter(1, "Base Point"),
            ..Default::default()
        }),
        |_| DynamicBlockData::ProxyNode(BlockEvalExpression::default()),
    );
    let mut app = viewport_app(fixture.doc);
    let i = app.active_tab;
    select(&mut app, fixture.insert);
    let undo = app.tabs[i].history.undo_stack.len();
    press_grip(&mut app, DYN_GRIP_BASE + 24);
    app.command_line.input = "#10,20".into();
    let _ = app.update(super::Message::CommandSubmit);
    app.finish_all_pending_history();
    let doc = &app.tabs[i].scene.document;
    let EntityType::Insert(reference) = doc.get_entity(fixture.insert).unwrap() else {
        panic!("reference")
    };
    assert_point(
        (reference.insert_point.x, reference.insert_point.y),
        (10.0, 20.0),
    );
    // Copy endpoints (-10,-20),(0,-10) plus insertion (10,20) retain
    // the original WCS endpoints (0,0),(10,10).
    assert_points(&only_member_points(&app), &[(-10.0, -20.0), (0.0, -10.0)]);
    for local in only_member_points(&app) {
        let world = reference.get_transform().apply(v3(local.0, local.1));
        assert!(kernel::geom2d::Tolerance::default().are_equal(world.x, world.y));
    }
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo + 1);
    app.undo_active_tab();
    assert_points(&only_member_points(&app), &[(0.0, 0.0), (10.0, 10.0)]);
    press_grip(&mut app, DYN_GRIP_BASE + 24);
    app.drag_dynamic_grip_to(i, glam::DVec3::new(10.0, 20.0, 0.0));
    assert!(app.cancel_active_grip_edit());
    let EntityType::Insert(reference) = app.tabs[i]
        .scene
        .document
        .get_entity(fixture.insert)
        .unwrap()
    else {
        panic!("reference")
    };
    assert_point(
        (reference.insert_point.x, reference.insert_point.y),
        (0.0, 0.0),
    );
    assert_eq!(
        insert_block_name(&app.tabs[i].scene.document, fixture.insert),
        DEF
    );
}

#[test]
fn a_moved_chained_parameter_drives_its_move_in_graph_order() {
    for stretch_code in [false, true] {
        let mut fixture = planar_fixture(xy_parameter(), xy_move);
        let chained = fixture.doc.allocate_handle();
        let mut parameter = one_point_parameter(8, "Chained Point");
        parameter.parameter.chain_actions = true;
        fixture.doc.objects.insert(
            chained,
            dyn_object(
                chained,
                fixture.definition,
                DynamicBlockData::PointParameter(codec::objects::BlockPointParameter {
                    parameter,
                    position_name: "Chained Point".into(),
                    ..Default::default()
                }),
            ),
        );
        for object in fixture.doc.objects.values_mut() {
            if let ObjectType::DynamicBlock(object) = object {
                if let DynamicBlockData::MoveAction(action) = &mut object.data {
                    action.action.dependencies = vec![chained];
                    if stretch_code {
                        object.data = DynamicBlockData::StretchAction(BlockStretchAction {
                            action: action.action.clone(),
                            connections: action.connections.clone(),
                            codes: vec![codec::objects::BlockStretchCode {
                                code: 8,
                                indexes: vec![0],
                            }],
                            offsets: action.offsets.clone(),
                            ..Default::default()
                        });
                    }
                }
            }
        }
        let member = fixture.doc.block_records.get(DEF).unwrap().entity_handles[0];
        let action_handle = fixture.doc.allocate_handle();
        fixture.doc.objects.insert(
            action_handle,
            dyn_object(
                action_handle,
                fixture.definition,
                DynamicBlockData::MoveAction(BlockMoveAction {
                    action: action(5, "Chained Move", vec![member]),
                    connections: [conn(8, "XDelta"), conn(8, "YDelta")],
                    offsets: BlockActionOffsets {
                        distance_multiplier: 1.0,
                        ..Default::default()
                    },
                }),
            ),
        );
        let mut app = app_with(fixture.doc);
        select(&mut app, fixture.insert);
        commit_custom(&mut app, "dyn_point_x_0", "20");
        // XY's +10 X displacement carries node 8 before node 5 runs; node 5
        // must follow node 14 despite their numeric order. It
        // therefore moves the diagonal by (10,0), without directly editing node 8.
        assert_points(&only_member_points(&app), &[(10.0, 0.0), (20.0, 10.0)]);
    }
}

#[test]
fn alignment_grip_uses_exact_line_arc_and_perpendicular_tangents() {
    use super::dynamic_params::DYN_GRIP_BASE;
    for (arc, perpendicular, expected_angle, x_scale, y_scale, nested) in [
        (false, false, PI / 2.0, 1.0, 1.0, false),
        (true, false, PI / 2.0, 1.0, 1.0, false),
        (false, true, PI, 1.0, 1.0, false),
        (false, false, PI / 2.0, 2.0, 3.0, false),
        (true, false, PI / 2.0, 1.0, 1.0, true),
    ] {
        let mut fixture = planar_fixture(
            DynamicBlockData::AlignmentParameter(codec::objects::BlockAlignmentParameter {
                parameter: two_point(1, "Alignment", (0.0, 0.0), (10.0, 0.0)),
                align_perpendicular: perpendicular,
            }),
            |_| DynamicBlockData::ProxyNode(BlockEvalExpression::default()),
        );
        if let Some(EntityType::Insert(reference)) = fixture.doc.get_entity_mut(fixture.insert) {
            reference.set_x_scale(x_scale);
            reference.set_y_scale(y_scale);
        }
        let mut target = if arc {
            let mut circle_arc = Arc::new();
            circle_arc.center = v3(0.0, 0.0);
            circle_arc.radius = 10.0;
            circle_arc.start_angle = 0.0;
            circle_arc.end_angle = PI;
            EntityType::Arc(circle_arc)
        } else {
            let mut line = Line::new();
            line.start = v3(10.0, -10.0);
            line.end = v3(10.0, 10.0);
            EntityType::Line(line)
        };
        if nested {
            let mut record = BlockRecord::new("AlignmentTarget");
            record.handle = fixture.doc.allocate_handle();
            target.common_mut().owner_handle = record.handle;
            fixture.doc.block_records.add(record).unwrap();
            fixture.doc.add_entity(target).unwrap();
            fixture
                .doc
                .add_entity(EntityType::Insert(Insert::new(
                    "AlignmentTarget",
                    Vector3::ZERO,
                )))
                .unwrap();
        } else {
            fixture.doc.add_entity(target).unwrap();
        }
        let mut app = viewport_app(fixture.doc);
        let i = app.active_tab;
        select(&mut app, fixture.insert);
        let undo = app.tabs[i].history.undo_stack.len();
        press_grip(&mut app, DYN_GRIP_BASE + 24);
        app.drag_dynamic_grip_to(i, glam::DVec3::new(10.0, 0.0, 0.0));
        app.finish_reference_grip_edit(i);
        app.finish_all_pending_history();
        let EntityType::Insert(reference) = app.tabs[i]
            .scene
            .document
            .get_entity(fixture.insert)
            .unwrap()
        else {
            panic!("reference")
        };
        // The vertical line and the circle's tangent at (10,0) both point
        // along +Y. Perpendicular alignment adds a quarter turn, giving pi.
        assert!(
            kernel::geom2d::Tolerance::default().are_equal(reference.rotation, expected_angle),
            "{}",
            reference.rotation
        );
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo + 1);
    }
}

#[test]
fn xy_grid_minimum_and_increment_work_without_a_maximum_and_stretch_the_end() {
    use super::dynamic_params::DYN_GRIP_BASE;
    let mut parameter = xy_parameter();
    if let DynamicBlockData::XYParameter(xy) = &mut parameter {
        // The AutoCAD Grid stores flags 5, minimum 10 and increment 10.
        xy.x_value_set = BlockParameterValueSet {
            flags: 5,
            minimum: 10.0,
            increment: 10.0,
            ..Default::default()
        };
        xy.y_value_set = xy.x_value_set.clone();
    }
    let fixture = planar_fixture(parameter, |member| {
        DynamicBlockData::StretchAction(BlockStretchAction {
            action: action(14, "Stretch", vec![member]),
            connections: [conn(1, "EndXDelta"), conn(1, "EndYDelta")],
            handles: vec![BlockStretchHandle {
                handle: member,
                indexes: vec![1],
            }],
            offsets: BlockActionOffsets {
                distance_multiplier: 1.0,
                ..Default::default()
            },
            ..Default::default()
        })
    });
    let mut app = viewport_app(fixture.doc);
    let i = app.active_tab;
    select(&mut app, fixture.insert);
    press_grip(&mut app, DYN_GRIP_BASE + 24);
    // 10+round((23-10)/10)*10=20; 10+round((34-10)/10)*10=30.
    app.drag_dynamic_grip_to(i, glam::DVec3::new(23.0, 34.0, 0.0));
    app.finish_reference_grip_edit(i);
    assert_points(&only_member_points(&app), &[(0.0, 0.0), (20.0, 30.0)]);
}

#[test]
fn xy_nonuniform_scale_keeps_a_circle_as_an_exact_ellipse() {
    let mut fixture = planar_fixture(xy_parameter(), |member| {
        DynamicBlockData::ScaleAction(BlockScaleAction {
            action: BlockActionWithBasePoint {
                action: action(14, "Scale", vec![member]),
                ..Default::default()
            },
            connections: vec![conn(1, "Scale"), conn(1, "XScale"), conn(1, "YScale")],
            ..Default::default()
        })
    });
    let handle = fixture.doc.block_records.get(DEF).unwrap().entity_handles[0];
    let mut circle = codec::entities::Circle::new();
    circle.common = fixture.doc.get_entity(handle).unwrap().common().clone();
    circle.radius = 10.0;
    *fixture.doc.get_entity_mut(handle).unwrap() = EntityType::Circle(circle);
    let mut app = app_with(fixture.doc);
    select(&mut app, fixture.insert);
    commit_custom(&mut app, "dyn_point_x_0", "20");
    commit_custom(&mut app, "dyn_point_y_0", "30");
    let doc = &app.tabs[app.active_tab].scene.document;
    let copy = geometry_of_block(doc, &insert_block_name(doc, fixture.insert));
    let EntityType::Ellipse(ellipse) = &copy[0].1 else {
        panic!("nonuniform circle must be an ellipse")
    };
    // Radius 10 times (2,3) gives semiaxes 20 and 30: ratio 20/30=2/3.
    let tolerance = kernel::geom2d::Tolerance::default();
    assert!(tolerance.are_equal(ellipse.major_axis.x.hypot(ellipse.major_axis.y), 30.0));
    assert!(tolerance.are_equal(ellipse.minor_axis_ratio, 2.0 / 3.0));
}

#[test]
fn polar_distance_drives_scale_and_array_and_its_angle_sets_the_array_direction() {
    for array in [false, true] {
        let fixture = planar_fixture(polar_parameter(), |member| {
            if array {
                DynamicBlockData::ArrayAction(BlockArrayAction {
                    action: action(14, "Array", vec![member]),
                    connections: [
                        conn(1, "Base"),
                        conn(1, "End"),
                        conn(1, "UpdatedBase"),
                        conn(1, "UpdatedEnd"),
                    ],
                    column_offset: 10.0,
                    row_offset: 10.0,
                })
            } else {
                DynamicBlockData::ScaleAction(BlockScaleAction {
                    action: BlockActionWithBasePoint {
                        action: action(14, "Scale", vec![member]),
                        ..Default::default()
                    },
                    connections: vec![conn(1, "Scale"), conn(1, "XScale"), conn(1, "YScale")],
                    ..Default::default()
                })
            }
        });
        let mut app = app_with(fixture.doc);
        let i = app.active_tab;
        let model = model_of_doc(&app.tabs[i].scene.document, fixture.insert);
        let mut values = ParamValues::defaults(&model);
        values.point.insert(1, Vector2::new(0.0, 30.0));
        app.apply_dynamic_values(i, fixture.insert, values).unwrap();
        let doc = &app.tabs[i].scene.document;
        let members = geometry_of_block(doc, &insert_block_name(doc, fixture.insert));
        if array {
            // floor(30/10)=3 cells, offsets (0,0),(0,10),(0,20).
            assert_eq!(members.len(), 3);
            for ((_, entity), y) in members.iter().zip([0.0, 10.0, 20.0]) {
                assert_points(&points(entity), &[(0.0, y), (10.0, y + 10.0)]);
            }
        } else {
            // The distance ratio 30/10=3 scales both coordinates of (10,10).
            assert_points(&points(&members[0].1), &[(0.0, 0.0), (30.0, 30.0)]);
        }
    }
}

#[test]
fn polar_value_sets_snap_distance_and_angle_across_zero_and_refuse_unlisted_properties() {
    use super::dynamic_params::DYN_GRIP_BASE;
    for list in [false, true] {
        let mut parameter = polar_parameter();
        if let DynamicBlockData::PolarParameter(polar) = &mut parameter {
            polar.distance_value_set = BlockParameterValueSet {
                flags: 7,
                minimum: 10.0,
                maximum: 30.0,
                increment: 10.0,
                ..Default::default()
            };
            polar.angle_value_set = if list {
                value_set(&[0.0, PI / 2.0, PI])
            } else {
                BlockParameterValueSet {
                    flags: 7,
                    minimum: 0.0,
                    maximum: PI,
                    increment: PI / 2.0,
                    ..Default::default()
                }
            };
        }
        let fixture = planar_fixture(parameter, xy_move);
        let mut app = viewport_app(fixture.doc);
        let i = app.active_tab;
        select(&mut app, fixture.insert);
        press_grip(&mut app, DYN_GRIP_BASE + 24);
        // sqrt(500)<25, so distance snaps to 20. atan2(20,10)>45 degrees,
        // so the nearest allowed angle is 90 degrees: endpoint (0,20).
        app.drag_dynamic_grip_to(i, glam::DVec3::new(10.0, 20.0, 0.0));
        app.finish_reference_grip_edit(i);
        assert_points(&only_member_points(&app), &[(-10.0, 20.0), (0.0, 30.0)]);
        let before = DxfWriter::new(&app.tabs[i].scene.document)
            .write_to_vec()
            .unwrap();
        let revision = app.tabs[i].scene.geometry_epoch;
        let undo = app.tabs[i].history.undo_stack.len();
        commit_custom(&mut app, "dyn_point_y_0", "45");
        assert_eq!(
            DxfWriter::new(&app.tabs[i].scene.document)
                .write_to_vec()
                .unwrap(),
            before
        );
        assert_eq!(app.tabs[i].scene.geometry_epoch, revision);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
        press_grip(&mut app, DYN_GRIP_BASE + 24);
        // sqrt(401) is nearest 20; atan2(-1,20) lies between -45 and 0,
        // so the angle snaps through the wrap to 0, not to 180 degrees.
        app.drag_dynamic_grip_to(i, glam::DVec3::new(20.0, -1.0, 0.0));
        app.finish_reference_grip_edit(i);
        assert_points(&only_member_points(&app), &[(10.0, 0.0), (20.0, 10.0)]);
    }
}

#[test]
fn alignment_without_an_object_only_moves_the_reference() {
    use super::dynamic_params::DYN_GRIP_BASE;
    let fixture = planar_fixture(
        DynamicBlockData::AlignmentParameter(codec::objects::BlockAlignmentParameter {
            parameter: two_point(1, "Alignment", (0.0, 0.0), (10.0, 0.0)),
            align_perpendicular: false,
        }),
        |_| DynamicBlockData::ProxyNode(BlockEvalExpression::default()),
    );
    let mut app = viewport_app(fixture.doc);
    let i = app.active_tab;
    select(&mut app, fixture.insert);
    press_grip(&mut app, DYN_GRIP_BASE + 24);
    app.drag_dynamic_grip_to(i, glam::DVec3::new(20.0, 30.0, 0.0));
    app.finish_reference_grip_edit(i);
    let EntityType::Insert(reference) = app.tabs[i]
        .scene
        .document
        .get_entity(fixture.insert)
        .unwrap()
    else {
        panic!("reference")
    };
    assert_point(
        (reference.insert_point.x, reference.insert_point.y),
        (20.0, 30.0),
    );
    assert_eq!(reference.rotation, 0.0);
}

#[test]
fn polar_base_alignment_and_array_values_and_geometry_survive_dxf_and_dwg() {
    // Polar delta (20,30)-(10,0)=(10,30); base-point copies shift by
    // (-20,-30); alignment turns the INSERT, retaining its local diagonal;
    // the array has floor(20/10)*floor(30/10)=6 cells at the listed offsets.
    for (fixture, expected, insertion, rotation) in [
        (
            planar_fixture(polar_parameter(), xy_move),
            vec![vec![(10.0, 30.0), (20.0, 40.0)]],
            (0.0, 0.0),
            0.0,
        ),
        (
            planar_fixture(
                DynamicBlockData::BasePointParameter(codec::objects::BlockBasePointParameter {
                    parameter: one_point_parameter(1, "Base Point"),
                    ..Default::default()
                }),
                |_| DynamicBlockData::ProxyNode(BlockEvalExpression::default()),
            ),
            vec![vec![(-20.0, -30.0), (-10.0, -20.0)]],
            (20.0, 30.0),
            0.0,
        ),
        (
            planar_fixture(
                DynamicBlockData::AlignmentParameter(codec::objects::BlockAlignmentParameter {
                    parameter: two_point(1, "Alignment", (0.0, 0.0), (10.0, 0.0)),
                    align_perpendicular: false,
                }),
                |_| DynamicBlockData::ProxyNode(BlockEvalExpression::default()),
            ),
            vec![vec![(0.0, 0.0), (10.0, 10.0)]],
            (20.0, 30.0),
            PI / 2.0,
        ),
        (
            array_fixture(),
            vec![
                vec![(0.0, 0.0), (10.0, 10.0)],
                vec![(10.0, 0.0), (20.0, 10.0)],
                vec![(0.0, 10.0), (10.0, 20.0)],
                vec![(10.0, 10.0), (20.0, 20.0)],
                vec![(0.0, 20.0), (10.0, 30.0)],
                vec![(10.0, 20.0), (20.0, 30.0)],
            ],
            (0.0, 0.0),
            0.0,
        ),
    ] {
        let mut app = app_with(fixture.doc);
        let i = app.active_tab;
        let model = model_of_doc(&app.tabs[i].scene.document, fixture.insert);
        let mut values = ParamValues::defaults(&model);
        values.point.insert(1, Vector2::new(20.0, 30.0));
        let alignment = matches!(
            &model.points[0].kind,
            dynamic_eval::PointKind::Alignment { .. }
        );
        if alignment {
            values.angle.insert(1, PI / 2.0);
        }
        app.apply_dynamic_values(i, fixture.insert, values).unwrap();
        let doc = &app.tabs[i].scene.document;
        for reopened in [
            dxf_round_trip(doc),
            crate::io::load_bytes("planar.dwg", codec::DwgWriter::write_to_vec(doc).unwrap())
                .unwrap(),
        ] {
            let model = model_of_doc(&reopened, fixture.insert);
            let values = ParamValues::read(&reopened, fixture.insert, &model);
            assert_eq!(values.point.get(&1), Some(&Vector2::new(20.0, 30.0)));
            if alignment {
                assert!(kernel::geom2d::Tolerance::default().are_equal(values.angle[&1], PI / 2.0));
            }
            let actual =
                geometry_of_block(&reopened, &insert_block_name(&reopened, fixture.insert));
            assert_eq!(actual.len(), expected.len());
            for ((tag, actual), expected) in actual.iter().zip(&expected) {
                assert_eq!(*tag, 0);
                assert_points(&points(actual), expected);
            }
            let EntityType::Insert(reference) = reopened.get_entity(fixture.insert).unwrap() else {
                panic!("reference")
            };
            assert_point(
                (reference.insert_point.x, reference.insert_point.y),
                insertion,
            );
            assert!(kernel::geom2d::Tolerance::default().are_equal(reference.rotation, rotation));
        }
    }
}

fn app_with(doc: CadDocument) -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.tabs[i].scene.document = doc;
    app
}

fn dxf_round_trip(doc: &CadDocument) -> CadDocument {
    let bytes = DxfWriter::new(doc).write_to_vec().unwrap();
    crate::io::load_bytes("t6d2-door.dxf", bytes).expect("reopen the saved door")
}

/// The vertices of a polyline, or the two ends of a line, as plain pairs.
fn points(entity: &EntityType) -> Vec<(f64, f64)> {
    match entity {
        EntityType::LwPolyline(p) => p
            .vertices
            .iter()
            .map(|v| (v.location.x, v.location.y))
            .collect(),
        EntityType::Line(l) => vec![(l.start.x, l.start.y), (l.end.x, l.end.y)],
        other => panic!("no points for {other:?}"),
    }
}

fn assert_point(actual: (f64, f64), expected: (f64, f64)) {
    assert_points(&[actual], &[expected]);
}

fn assert_points(actual: &[(f64, f64)], expected: &[(f64, f64)]) {
    assert_eq!(actual.len(), expected.len(), "vertex count: {actual:?}");
    for (a, e) in actual.iter().zip(expected) {
        assert!(
            (a.0 - e.0).abs() < 1e-6 && (a.1 - e.1).abs() < 1e-6,
            "expected {e:?}, got {a:?} (all {actual:?})"
        );
    }
}

/// The evaluated member of the definition with `tag`, from [`dynamic_eval::evaluate`].
fn evaluated(door: &Door, values: &ParamValues) -> Vec<(i32, EntityType)> {
    let model = reference_model(&door.doc, door.insert).unwrap().unwrap();
    let eval = dynamic_eval::evaluate(&door.doc, &model, values).unwrap();
    eval.members
        .into_iter()
        .map(|(handle, entity)| {
            let tag = codec::objects::block_element_tag(&entity.common().extended_data)
                .unwrap_or_else(|| panic!("member {handle:?} has no tag"));
            (tag, entity)
        })
        .collect()
}

fn member(members: &[(i32, EntityType)], tag: i32) -> &EntityType {
    &members.iter().find(|(t, _)| *t == tag).unwrap().1
}

fn model_of(door: &Door) -> DynamicModel {
    reference_model(&door.doc, door.insert).unwrap().unwrap()
}

fn values_with(
    door: &Door,
    distance: Option<f64>,
    wall: Option<f64>,
    hinge: bool,
    swing: bool,
) -> ParamValues {
    let model = model_of(door);
    let mut values = ParamValues::defaults(&model);
    if let Some(d) = distance {
        values.distance.insert(DOOR_SIZE, d);
    }
    if let Some(w) = wall {
        values.distance.insert(WALL, w);
    }
    values.flipped.insert(HINGE, hinge);
    values.flipped.insert(SWING, swing);
    values
}

#[test]
fn defaults_reproduce_the_definition_geometry() {
    let door = door();
    let model = model_of(&door);
    let members = evaluated(&door, &ParamValues::defaults(&model));
    for (tag, entity) in &members {
        let original = door.doc.get_entity(
            door.doc
                .block_records
                .iter()
                .find(|b| b.handle == door.definition)
                .unwrap()
                .entity_handles
                .iter()
                .copied()
                .find(|h| {
                    codec::objects::block_element_tag(
                        &door.doc.get_entity(*h).unwrap().common().extended_data,
                    ) == Some(*tag)
                })
                .unwrap(),
        );
        assert_same_entity(entity, original.unwrap());
    }
}

/// Two entities hold the same geometry: arcs by centre, radius and angles,
/// other kinds by their points.
fn assert_same_entity(actual: &EntityType, expected: &EntityType) {
    match (actual, expected) {
        (EntityType::Arc(a), EntityType::Arc(b)) => {
            assert!(
                (a.center.x - b.center.x).abs() < 1e-6 && (a.center.y - b.center.y).abs() < 1e-6
            );
            assert!(
                (a.radius - b.radius).abs() < 1e-6,
                "radius {} vs {}",
                a.radius,
                b.radius
            );
            assert!(
                (a.start_angle - b.start_angle).abs() < 1e-9,
                "start {} vs {}",
                a.start_angle,
                b.start_angle
            );
            assert!(
                (a.end_angle - b.end_angle).abs() < 1e-9,
                "end {} vs {}",
                a.end_angle,
                b.end_angle
            );
        }
        (a, b) => assert_points(&points(a), &points(b)),
    }
}

#[test]
fn door_size_900_stretches_the_leaves_frame_and_wall_and_scales_the_arc() {
    let door = door();
    let members = evaluated(&door, &values_with(&door, Some(900.0), None, false, false));
    let d = 150.0;
    let c = 3f64.sqrt() / 2.0;
    let s = 0.5;
    // The 90-degree leaf: its far vertices move straight along +y.
    assert_points(
        &points(member(&members, LEAF90)),
        &[
            (0.0, 0.0),
            (0.0, 750.0 + d),
            (43.75, 750.0 + d),
            (43.75, 0.0),
        ],
    );
    // The 30-degree leaf: its far vertices move along the 30-degree direction.
    assert_points(
        &points(member(&members, LEAF30)),
        &[
            (0.0, 0.0),
            (750.0 * c + d * c, 750.0 * s + d * s),
            (760.0 * c + d * c, 750.0 * s + 10.0 + d * s),
            (10.0 * c, 10.0 * s),
        ],
    );
    // The frame and the right wall follow the door's right side.
    assert_points(
        &points(member(&members, FRAME)),
        &[
            (0.0, 0.0),
            (750.0 + d, 0.0),
            (750.0 + d, -43.75),
            (0.0, -43.75),
        ],
    );
    assert_points(
        &points(member(&members, WALL_B)),
        &[(750.0 + d, 0.0), (750.0 + d, -100.0)],
    );
    // The left wall does not move with the door size.
    assert_points(
        &points(member(&members, WALL_A)),
        &[(0.0, 0.0), (0.0, -100.0)],
    );
    // The swing arc scales about the origin by 900 / 750.
    match member(&members, ARC) {
        EntityType::Arc(arc) => {
            assert!((arc.radius - 900.0).abs() < 1e-9, "radius {}", arc.radius);
            assert!(arc.start_angle.abs() < 1e-9);
            assert!((arc.end_angle - PI / 2.0).abs() < 1e-9);
        }
        other => panic!("expected an arc, got {other:?}"),
    }
}

#[test]
fn wall_150_moves_the_wall_ends_and_the_swing_axis() {
    let door = door();
    let model = model_of(&door);
    let values = values_with(&door, None, Some(150.0), false, false);
    let eval = dynamic_eval::evaluate(&door.doc, &model, &values).unwrap();
    let members = evaluated(&door, &values);
    assert_points(
        &points(member(&members, WALL_A)),
        &[(0.0, 0.0), (0.0, -150.0)],
    );
    assert_points(
        &points(member(&members, WALL_B)),
        &[(750.0, 0.0), (750.0, -150.0)],
    );
    // The swing axis is the wall centre line: it moves half the wall change.
    let (base, end) = eval.flip_axes[&SWING];
    assert!(
        (base.x - 375.0).abs() < 1e-9 && (base.y + 75.0).abs() < 1e-9,
        "{base:?}"
    );
    assert!(
        (end.x - 0.0).abs() < 1e-9 && (end.y + 75.0).abs() < 1e-9,
        "{end:?}"
    );
}

#[test]
fn hinge_flip_mirrors_the_leaves_about_the_moved_hinge_axis() {
    let door = door();
    let model = model_of(&door);
    let values = values_with(&door, Some(900.0), None, true, false);
    let eval = dynamic_eval::evaluate(&door.doc, &model, &values).unwrap();
    let members = evaluated(&door, &values);
    // The hinge axis follows half the door-size change: x = 375 + 75 = 450.
    let (base, end) = eval.flip_axes[&HINGE];
    assert!((base.x - 450.0).abs() < 1e-9 && (end.x - 450.0).abs() < 1e-9);
    let c = 3f64.sqrt() / 2.0;
    let d = 150.0;
    // Mirror about x = 450: x' = 900 - x.
    assert_points(
        &points(member(&members, LEAF90)),
        &[
            (900.0, 0.0),
            (900.0, 750.0 + d),
            (856.25, 750.0 + d),
            (856.25, 0.0),
        ],
    );
    assert_points(&points(member(&members, LEAF30))[..1], &[(900.0, 0.0)]);
    let leaf = points(member(&members, LEAF30));
    assert!((leaf[1].0 - (900.0 - (750.0 * c + d * c))).abs() < 1e-6);
    assert!((leaf[1].1 - (750.0 * 0.5 + d * 0.5)).abs() < 1e-6);
}

#[test]
fn swing_flip_mirrors_the_walls_about_the_moved_swing_axis() {
    let door = door();
    let values = values_with(&door, None, Some(150.0), false, true);
    let members = evaluated(&door, &values);
    // The swing axis is at y = -75 once the wall is 150: mirror y' = -150 - y.
    assert_points(
        &points(member(&members, WALL_A)),
        &[(0.0, -150.0), (0.0, 0.0)],
    );
    assert_points(
        &points(member(&members, WALL_B)),
        &[(750.0, -150.0), (750.0, 0.0)],
    );
}

#[test]
fn rotation_turns_the_members_of_its_rotate_action() {
    let door = door();
    let mut values = values_with(&door, None, None, false, false);
    values.angle.insert(ANGLE, PI / 2.0);
    let members = evaluated(&door, &values);
    assert_points(
        &points(member(&members, POINTER)),
        &[(0.0, 0.0), (0.0, 10.0)],
    );
}

#[test]
fn list_values_reject_unlisted_typed_entries_and_snap_dragged_ones() {
    let set = ValueSet {
        flags: 8,
        values: vec![600.0, 700.0, 800.0, 900.0, 1000.0],
        minimum: 0.0,
        maximum: 0.0,
        increment: 0.0,
    };
    assert!(set.check("Door Size", 750.0).is_err());
    assert_eq!(set.check("Door Size", 800.0), Ok(800.0));
    assert_eq!(set.snap(760.0), 800.0);
    assert_eq!(set.snap(640.0), 600.0);
    let range = ValueSet {
        flags: 7,
        values: Vec::new(),
        minimum: 100.0,
        maximum: 300.0,
        increment: 25.0,
    };
    assert!(range.check("Width", 310.0).is_err());
    assert_eq!(range.snap(137.0), 125.0);
    assert_eq!(range.snap(999.0), 300.0);
}

#[test]
fn a_definition_with_an_out_of_scope_parameter_is_refused_with_its_kind() {
    let mut door = door();
    let array = door.doc.allocate_handle();
    door.doc.objects.insert(
        array,
        dyn_object(
            array,
            door.definition,
            DynamicBlockData::UserParameter(codec::objects::BlockUserParameter {
                ..Default::default()
            }),
        ),
    );
    let error = reference_model(&door.doc, door.insert).unwrap_err();
    assert!(error.contains("User"), "{error}");
    assert!(error.contains("unchanged"), "{error}");
}

#[test]
fn applying_values_writes_one_undo_step_and_undo_restores_the_definition_copy() {
    let mut app = app_with(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    let undo_before = app.tabs[i].history.undo_stack.len();
    app.set_dynamic_distance(i, insert, 0, 900.0).unwrap();
    app.finish_all_pending_history();
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);

    let block = insert_block_name(&app.tabs[i].scene.document, insert);
    assert!(
        block.starts_with("*U"),
        "the reference now has its own copy: {block}"
    );
    let values = ParamValues::read(
        &app.tabs[i].scene.document,
        insert,
        &model_of_doc(&app.tabs[i].scene.document, insert),
    );
    assert_eq!(values.distance.get(&DOOR_SIZE).copied(), Some(900.0));

    app.undo_active_tab();
    assert_eq!(insert_block_name(&app.tabs[i].scene.document, insert), DEF);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
}

#[test]
fn values_and_geometry_survive_a_dxf_round_trip() {
    let mut app = app_with(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    app.set_dynamic_distance(i, insert, 0, 900.0).unwrap();
    app.set_dynamic_flip(i, insert, 0, true).unwrap();
    let reopened = dxf_round_trip(&app.tabs[i].scene.document);
    let insert = find_insert(&reopened);
    let model = model_of_doc(&reopened, insert);
    let values = ParamValues::read(&reopened, insert, &model);
    assert_eq!(values.distance.get(&DOOR_SIZE).copied(), Some(900.0));
    assert_eq!(values.flipped.get(&HINGE).copied(), Some(true));
    let block = insert_block_name(&reopened, insert);
    let copy = geometry_of_block(&reopened, &block);
    let expected = dynamic_eval::evaluate(&reopened, &model, &values).unwrap();
    for (handle, entity) in &expected.members {
        let tag = codec::objects::block_element_tag(&entity.common().extended_data).unwrap_or_else(
            || {
                panic!(
                    "member {handle:?} lost its tag: {:?}",
                    entity.common().extended_data
                )
            },
        );
        let stored = copy.iter().find(|(t, _)| *t == tag).unwrap_or_else(|| {
            panic!(
                "copy {block} has no tag {tag}; copy has {:?}",
                copy.iter().map(|(t, _)| *t).collect::<Vec<_>>()
            )
        });
        assert_same_entity(&stored.1, entity);
    }
}

#[test]
fn the_stored_values_use_autocad_record_names_and_kinds() {
    let mut app = app_with(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    app.set_dynamic_distance(i, insert, 0, 900.0).unwrap();
    let doc = &app.tabs[i].scene.document;
    let records = dynamic_eval::stored_records(doc, insert);
    let mut keys: Vec<&str> = records.keys().map(String::as_str).collect();
    keys.sort_unstable();
    // Door size and wall (linear), the hinge and swing states and axes (flips),
    // and the pointer's angle (rotation), plus the mapped action-cache kinds:
    // rotate 29, stretches 65/66/69/72, scale 70 and moves 74/75.
    assert_eq!(
        keys,
        vec!["1", "26", "27", "29", "31", "5", "50", "65", "66", "69", "70", "72", "74", "75", "8"]
    );
    let linear = records.get("1").expect("door size record");
    assert_eq!(
        linear.entries[0].value,
        codec::objects::XRecordValue::Int32(18_597_260)
    );
    assert_eq!(
        linear.entries[1].value,
        codec::objects::XRecordValue::Int32(25_303_744)
    );
}

#[test]
fn a_refused_edit_leaves_the_document_and_history_unchanged() {
    let mut app = app_with(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    let before_block = insert_block_name(&app.tabs[i].scene.document, insert);
    let undo_before = app.tabs[i].history.undo_stack.len();
    assert!(
        app.set_dynamic_distance(i, insert, 0, 750.0).is_err(),
        "750 is not listed"
    );
    assert!(
        app.set_dynamic_distance(i, insert, 0, -5.0).is_err(),
        "negative distance"
    );
    assert_eq!(
        insert_block_name(&app.tabs[i].scene.document, insert),
        before_block
    );
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
}

#[test]
fn reset_returns_the_reference_to_the_definition() {
    let mut app = app_with(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    app.set_dynamic_distance(i, insert, 0, 900.0).unwrap();
    assert!(dynamic_eval_reset(&mut app, i, insert));
    assert_eq!(insert_block_name(&app.tabs[i].scene.document, insert), DEF);
    assert!(dynamic_eval::stored_records(&app.tabs[i].scene.document, insert).is_empty());
}

#[test]
fn reset_removes_the_private_copy_with_both_of_its_block_markers() {
    let mut app = app_with(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    app.set_dynamic_distance(i, insert, 0, 900.0).unwrap();
    let copy = insert_block_name(&app.tabs[i].scene.document, insert);
    assert!(
        copy.starts_with("*U"),
        "the edit made a private copy, got {copy}"
    );
    let markers = {
        let record = app.tabs[i]
            .scene
            .document
            .block_records
            .get(&copy)
            .expect("the copy has a record");
        [record.block_entity_handle, record.block_end_handle]
    };
    for marker in markers {
        assert!(app.tabs[i].scene.document.get_entity(marker).is_some());
    }
    assert!(dynamic_eval_reset(&mut app, i, insert));
    let document = &app.tabs[i].scene.document;
    assert!(document.block_records.get(&copy).is_none());
    for marker in markers {
        assert!(
            document.get_entity(marker).is_none(),
            "a BLOCK or ENDBLK marker of the reset copy is left behind"
        );
    }
}

fn dynamic_eval_reset(app: &mut OpenCADStudio, i: usize, insert: Handle) -> bool {
    super::dynamic_reference::reset_to_definition(&mut app.tabs[i].scene.document, insert)
}

fn find_insert(doc: &CadDocument) -> Handle {
    doc.block_records
        .iter()
        .flat_map(|record| record.entity_handles.iter().copied())
        .find(|h| matches!(doc.get_entity(*h), Some(EntityType::Insert(i)) if i.block_name == DEF || i.block_name.starts_with("*U")))
        .expect("the reference")
}

fn insert_block_name(doc: &CadDocument, insert: Handle) -> String {
    match doc.get_entity(insert) {
        Some(EntityType::Insert(i)) => i.block_name.clone(),
        other => panic!("not an insert: {other:?}"),
    }
}

fn model_of_doc(doc: &CadDocument, insert: Handle) -> DynamicModel {
    reference_model(doc, insert).unwrap().unwrap()
}

fn geometry_of_block(doc: &CadDocument, block: &str) -> Vec<(i32, EntityType)> {
    let record = doc.block_records.get(block).unwrap();
    record
        .entity_handles
        .iter()
        .filter_map(|h| doc.get_entity(*h).cloned())
        .filter_map(|entity| {
            let tag = codec::objects::block_element_tag(&entity.common().extended_data)?;
            Some((tag, entity))
        })
        .collect()
}

fn select(app: &mut OpenCADStudio, insert: Handle) {
    let i = app.active_tab;
    app.tabs[i].scene.replace_selection_exact(&[insert]);
    app.refresh_selected_grips();
}

fn leaf90_points(app: &OpenCADStudio) -> Vec<(f64, f64)> {
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    let block = insert_block_name(&app.tabs[i].scene.document, insert);
    let members = geometry_of_block(&app.tabs[i].scene.document, &block);
    points(&members.iter().find(|(tag, _)| *tag == LEAF90).unwrap().1)
}

#[test]
fn custom_rows_offer_the_distances_flips_and_turns_with_their_current_values() {
    use crate::scene::model::object::PropValue;
    let mut app = app_with(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);
    let doc = &app.tabs[i].scene.document;
    let cache = crate::entities::object_data::build_cache(doc);
    let entity = doc.get_entity(insert).unwrap();
    let sections = crate::entities::object_data::sections(doc, &cache, insert, entity);
    let custom = sections
        .iter()
        .find(|s| s.title == "Custom")
        .expect("a dynamic reference has a Custom section");
    // B1-022: the raw dynamic sections and the native record list are not listed.
    assert!(!sections
        .iter()
        .any(|s| matches!(s.title.as_str(), "Dynamic Block" | "Dynamic Parameters / Actions")));
    assert!(custom.props.iter().all(|p| p.label != "Native records"));
    let row = |field: &str| {
        custom
            .props
            .iter()
            .find(|p| p.field == field)
            .unwrap_or_else(|| panic!("row {field} is missing"))
    };
    // Listed distances are dropdowns of their value set; the default is shown
    // even though the list does not hold it.
    assert_eq!(row("dyn_distance_0").label, "Door Size");
    assert_eq!(
        row("dyn_distance_0").value,
        PropValue::Choice {
            selected: "750".into(),
            options: ["600", "700", "800", "900", "1000"]
                .map(String::from)
                .to_vec(),
        }
    );
    assert_eq!(row("dyn_distance_1").label, "Wall Thickness");
    assert_eq!(
        row("dyn_distance_1").value,
        PropValue::Choice {
            selected: "100".into(),
            options: vec!["150".into(), "450".into()],
        }
    );
    assert_eq!(row("dyn_flip_0").label, "Hinge");
    assert_eq!(
        row("dyn_flip_0").value,
        PropValue::Choice {
            selected: "Left".into(),
            options: vec!["Left".into(), "Right".into()],
        }
    );
    assert_eq!(row("dyn_flip_1").label, "Swing");
    // A turn is labelled with the parameter's own name and shown as an angle
    // in the drawing's angle format.
    assert_eq!(row("dyn_turn_0").label, "Pointer Angle");
    assert_eq!(
        row("dyn_turn_0").value,
        PropValue::EditText(crate::entities::common::format_angle(0.0))
    );
    // AutoCAD's order: the parameters in the order the definition holds them,
    // then the visibility list.
    let labels: Vec<&str> = custom.props.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(
        labels,
        vec![
            "Door Size",
            "Wall Thickness",
            "Hinge",
            "Swing",
            "Pointer Angle",
            "Opening Angle",
        ]
    );
    assert_eq!(custom.props.last().unwrap().field, "dyn_visibility_state");
}

#[test]
fn typed_distance_flip_and_turn_entries_apply_through_the_property_messages() {
    use crate::ui::properties::FieldKey;
    let mut app = app_with(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);

    // A distance chosen from its list: 900 is listed, so it applies.
    let _ = app.update(super::Message::PropGeomChoiceChanged {
        field: "dyn_distance_0",
        value: "900".into(),
    });
    assert_point(leaf90_points(&app)[1], (0.0, 900.0));

    // 750 is not listed: refused, the reference keeps 900.
    let _ = app.update(super::Message::PropGeomChoiceChanged {
        field: "dyn_distance_0",
        value: "750".into(),
    });
    assert_point(leaf90_points(&app)[1], (0.0, 900.0));

    // A typed wall thickness that is not listed is refused through the text path.
    app.tabs[i]
        .properties
        .edit_buf
        .insert(FieldKey::Geom("dyn_distance_1"), "120".into());
    let _ = app.update(super::Message::PropGeomCommit("dyn_distance_1"));
    let wall = geometry_of_block(
        &app.tabs[i].scene.document,
        &insert_block_name(&app.tabs[i].scene.document, insert),
    );
    let wall_a = points(&wall.iter().find(|(tag, _)| *tag == WALL_A).unwrap().1);
    assert_point(wall_a[1], (0.0, -100.0));

    // A flip chosen in the Properties panel.
    let _ = app.update(super::Message::PropGeomChoiceChanged {
        field: "dyn_flip_0",
        value: "Right".into(),
    });
    let insert = find_insert(&app.tabs[i].scene.document);
    let model = model_of_doc(&app.tabs[i].scene.document, insert);
    let values = ParamValues::read(&app.tabs[i].scene.document, insert, &model);
    assert_eq!(values.flipped.get(&HINGE).copied(), Some(true));

    // A turn typed in degrees: the pointer turns by a quarter turn.
    app.tabs[i]
        .properties
        .edit_buf
        .insert(FieldKey::Geom("dyn_turn_0"), "90".into());
    let _ = app.update(super::Message::PropGeomCommit("dyn_turn_0"));
    let insert = find_insert(&app.tabs[i].scene.document);
    let block = insert_block_name(&app.tabs[i].scene.document, insert);
    let members = geometry_of_block(&app.tabs[i].scene.document, &block);
    let pointer = points(&members.iter().find(|(tag, _)| *tag == POINTER).unwrap().1);
    assert_points(&pointer, &[(0.0, 0.0), (0.0, 10.0)]);
}

#[test]
fn parameter_grips_sit_at_the_parameter_points_and_a_flip_grip_click_toggles_the_flip() {
    use super::dynamic_params::DYN_GRIP_BASE;
    let mut app = app_with(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);
    let grips: Vec<(usize, (f64, f64))> = app.tabs[i]
        .selected_grips
        .iter()
        .filter(|g| super::dynamic_params::is_reference_grip(g.id))
        .map(|g| (g.id, (g.world.x, g.world.y)))
        .collect();
    let at = |id: usize| grips.iter().find(|(g, _)| *g == id).unwrap().1;
    // Distance grips at the parameter ends, flip grips at the axis bases, the turn grip at the arm end.
    assert_eq!(at(DYN_GRIP_BASE), (750.0, 0.0));
    assert_eq!(at(DYN_GRIP_BASE + 1), (0.0, -100.0));
    assert_eq!(at(DYN_GRIP_BASE + 8), (375.0, -312.5));
    assert_eq!(at(DYN_GRIP_BASE + 9), (375.0, -50.0));
    assert_eq!(at(DYN_GRIP_BASE + 16), (10.0, 0.0));

    // Clicking the hinge flip grip toggles the hinge: one undo step.
    let undo_before = app.tabs[i].history.undo_stack.len();
    assert!(app.press_reference_grip(i, insert, DYN_GRIP_BASE + 8, glam::DVec3::ZERO));
    app.finish_all_pending_history();
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);
    let model = model_of_doc(&app.tabs[i].scene.document, insert);
    let values = ParamValues::read(&app.tabs[i].scene.document, insert, &model);
    assert_eq!(values.flipped.get(&HINGE).copied(), Some(true));
}

#[test]
fn a_dependent_rotate_turns_about_its_rotation_parameter_base_plus_offset() {
    // AutoCAD writes a dependent rotate with 1011 = 0 and 1012 = 0 whatever the
    // rotation parameter's base; the turn is about that base (plus the 1011 offset).
    for (offset, centre) in [((0.0, 0.0), (5.0, 0.0)), ((0.0, 2.0), (5.0, 2.0))] {
        let mut door = door();
        for object in door.doc.objects.values_mut() {
            if let ObjectType::DynamicBlock(DynamicBlockObject { data, .. }) = object {
                match data {
                    DynamicBlockData::RotateAction(action) => {
                        action.action.dependent = true;
                        action.action.offset = v3(offset.0, offset.1);
                        action.action.base_point = Vector3::ZERO;
                    }
                    DynamicBlockData::RotationParameter(parameter) => {
                        let two = &mut parameter.parameter;
                        two.definition_base_point.x += 5.0;
                        two.definition_end_point.x += 5.0;
                        parameter.definition_base_angle_point.x += 5.0;
                    }
                    _ => {}
                }
            }
        }
        let mut values = values_with(&door, None, None, false, false);
        values.angle.insert(ANGLE, PI / 2.0);
        let members = evaluated(&door, &values);
        let pointer = points(member(&members, POINTER));
        // (0,0) and (10,0) turned a quarter about the centre.
        let turn = |(x, y): (f64, f64)| (centre.0 - (y - centre.1), centre.1 + (x - centre.0));
        assert_points(&pointer, &[turn((0.0, 0.0)), turn((10.0, 0.0))]);
    }
}

#[test]
fn a_block_reference_member_turns_and_moves_about_the_rotate_base() {
    let mut door = door();
    // A block reference at (10, 0), turned by 0.5 rad, is a dependency of the pointer's rotate action.
    let mark = door.doc.allocate_handle();
    let mut reference = Insert::new("T6D2_MARK", v3(10.0, 0.0));
    reference.common.handle = mark;
    reference.common.owner_handle = door.definition;
    reference.common.extended_data = tag_xdata(7, mark);
    reference.rotation = 0.5;
    door.doc.add_entity(EntityType::Insert(reference)).unwrap();
    let mut listed = false;
    for object in door.doc.objects.values_mut() {
        if let ObjectType::DynamicBlock(DynamicBlockObject {
            data: DynamicBlockData::RotateAction(action),
            ..
        }) = object
        {
            action.action.action.dependencies.push(mark);
            listed = true;
        }
    }
    assert!(listed, "the fixture has a rotate action");

    let mut values = values_with(&door, None, None, false, false);
    values.angle.insert(ANGLE, PI / 2.0);
    let members = evaluated(&door, &values);
    match member(&members, 7) {
        EntityType::Insert(turned) => {
            assert!(
                (turned.insert_point.x - 0.0).abs() < 1e-9
                    && (turned.insert_point.y - 10.0).abs() < 1e-9,
                "the insertion point turns about the base: {:?}",
                turned.insert_point
            );
            assert!(
                (turned.rotation - (0.5 + PI / 2.0)).abs() < 1e-9,
                "rotation {}",
                turned.rotation
            );
            assert!(
                (turned.x_scale() - 1.0).abs() < 1e-12 && (turned.y_scale() - 1.0).abs() < 1e-12
            );
        }
        other => panic!("expected the block reference, got {other:?}"),
    }
}

#[test]
fn values_and_geometry_survive_a_dwg_round_trip() {
    let mut app = app_with(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    app.set_dynamic_distance(i, insert, 0, 900.0).unwrap();
    app.set_dynamic_flip(i, insert, 0, true).unwrap();
    let bytes = codec::DwgWriter::write_to_vec(&app.tabs[i].scene.document).expect("DWG write");
    let reopened = crate::io::load_bytes("t6d2-door.dwg", bytes).expect("reopen the DWG");
    let insert = find_insert(&reopened);
    let model = model_of_doc(&reopened, insert);
    let values = ParamValues::read(&reopened, insert, &model);
    assert_eq!(values.distance.get(&DOOR_SIZE).copied(), Some(900.0));
    assert_eq!(values.flipped.get(&HINGE).copied(), Some(true));
    let block = insert_block_name(&reopened, insert);
    let copy = geometry_of_block(&reopened, &block);
    let expected = dynamic_eval::evaluate(&reopened, &model, &values).unwrap();
    for (_, entity) in &expected.members {
        let tag = codec::objects::block_element_tag(&entity.common().extended_data).unwrap();
        let stored = copy
            .iter()
            .find(|(t, _)| *t == tag)
            .unwrap_or_else(|| panic!("the reopened copy has no member {tag}"));
        assert_same_entity(&stored.1, entity);
    }
}

/// The viewport the parameter grip tests point at: a fixed size, every snap aid off.
fn viewport_app(doc: CadDocument) -> OpenCADStudio {
    let mut app = app_with(doc);
    let i = app.active_tab;
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app
}

/// The screen point of a model-space point in the grip tests' viewport.
fn screen_of(app: &OpenCADStudio, world: glam::DVec3) -> iced::Point {
    let i = app.active_tab;
    let p = app.tabs[i]
        .scene
        .camera
        .borrow()
        .project(
            world,
            iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
        )
        .expect("the point projects into the viewport");
    iced::Point::new(p.x, p.y)
}

/// The model-space point of a local point of the selected reference.
fn world_of(app: &OpenCADStudio, local: (f64, f64)) -> glam::DVec3 {
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    let Some(EntityType::Insert(reference)) = app.tabs[i].scene.document.get_entity(insert) else {
        panic!("the reference is an insert");
    };
    let w = reference
        .get_transform()
        .apply(Vector3::new(local.0, local.1, 0.0));
    glam::DVec3::new(w.x, w.y, w.z)
}

/// The world point of the selected grip with id `id`.
fn grip_world(app: &OpenCADStudio, id: usize) -> glam::DVec3 {
    let i = app.active_tab;
    app.tabs[i]
        .selected_grips
        .iter()
        .find(|grip| grip.id == id)
        .unwrap_or_else(|| panic!("no grip {id}"))
        .world
}

/// A click on the selected grip with id `id`.
fn press_grip(app: &mut OpenCADStudio, id: usize) {
    let world = grip_world(app, id);
    press_at(app, world);
}

/// The pointer moves to a local point of the selected reference.
fn move_local(app: &mut OpenCADStudio, local: (f64, f64)) {
    let world = world_of(app, local);
    move_to(app, world);
}

/// A click on a grip point: the press, as the pointer makes it.
fn press_at(app: &mut OpenCADStudio, world: glam::DVec3) {
    let i = app.active_tab;
    let p = screen_of(app, world);
    app.tabs[i].scene.selection.borrow_mut().input.last_move_pos = Some(p);
    let _ = app.on_viewport_left_press();
}

/// The pointer moves to a model-space point.
fn move_to(app: &mut OpenCADStudio, world: glam::DVec3) {
    let p = screen_of(app, world);
    let _ = app.on_viewport_move(p);
}

/// The pointer releases.
fn release(app: &mut OpenCADStudio) {
    let _ = app.on_viewport_left_release();
}

/// The Door Size the reference shows now.
fn door_size(app: &OpenCADStudio) -> f64 {
    let doc = &app.tabs[app.active_tab].scene.document;
    let insert = find_insert(doc);
    let model = model_of_doc(doc, insert);
    ParamValues::read(doc, insert, &model).distance[&DOOR_SIZE]
}

/// The Pointer Angle the reference shows now, in radians.
fn pointer_angle(app: &OpenCADStudio) -> f64 {
    let doc = &app.tabs[app.active_tab].scene.document;
    let insert = find_insert(doc);
    let model = model_of_doc(doc, insert);
    let node = model.rotations[0].node;
    ParamValues::read(doc, insert, &model).angle[&node]
}

fn set_dyn_buffer(app: &mut OpenCADStudio, role: crate::command::DynRole, text: &str) {
    let i = app.active_tab;
    let field = app.tabs[i]
        .dyn_fields
        .iter_mut()
        .find(|field| field.role == role)
        .unwrap_or_else(|| panic!("no dynamic field for {role:?}"));
    field.buffer = Some(text.to_string());
}

#[test]
fn dynamic_block_grip_drag_then_ctrl_z_restores_through_update() {
    use super::dynamic_params::DYN_GRIP_BASE;
    use super::Message;
    let mut app = viewport_app(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);
    let grip = screen_of(&app, grip_world(&app, DYN_GRIP_BASE));
    let _ = app.update(Message::ViewportMove(grip));
    let _ = app.update(Message::ViewportLeftPress);
    let destination = screen_of(&app, world_of(&app, (900.0, 0.0)));
    let _ = app.update(Message::ViewportMove(destination));
    let _ = app.update(Message::ViewportLeftRelease);
    assert_eq!(door_size(&app), 900.0);
    let _ = app.update(Message::Undo);
    assert_eq!(door_size(&app), 750.0, "Ctrl+Z restores the fixture's original door size");
}

#[test]
fn a_click_engages_the_distance_grip_and_a_move_then_click_places_it_as_one_undo_step() {
    use super::dynamic_params::DYN_GRIP_BASE;
    use crate::scene::pick::grip::GripEditMode;
    let mut app = viewport_app(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);
    let undo_before = app.tabs[i].history.undo_stack.len();

    press_grip(&mut app, DYN_GRIP_BASE);
    let active = app.tabs[i]
        .active_grip
        .as_ref()
        .expect("the click engages the grip");
    assert_eq!(active.mode, GripEditMode::DynamicDistance);
    assert_eq!(door_size(&app), 750.0, "a click alone changes nothing");

    move_local(&mut app, (800.0, 0.0));
    assert_eq!(door_size(&app), 800.0, "the size follows the cursor");
    move_local(&mut app, (900.0, 0.0));
    assert_eq!(door_size(&app), 900.0);

    release(&mut app);
    assert!(
        app.tabs[i].active_grip.is_none(),
        "the placing click ends the edit"
    );
    app.finish_all_pending_history();
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        undo_before + 1,
        "the edit, with the reference's anonymous copy, is one undo step"
    );
    assert_eq!(door_size(&app), 900.0);
    app.undo_active_tab();
    assert_eq!(
        door_size(&app),
        750.0,
        "one undo restores the size before the edit"
    );
}

#[test]
fn a_press_drag_on_the_distance_grip_still_places_it_on_release() {
    use super::dynamic_params::DYN_GRIP_BASE;
    let mut app = viewport_app(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);
    let undo_before = app.tabs[i].history.undo_stack.len();

    press_grip(&mut app, DYN_GRIP_BASE);
    move_local(&mut app, (900.0, 0.0));
    app.tabs[i].scene.selection.borrow_mut().input.left_dragging = true;
    release(&mut app);
    assert!(
        app.tabs[i].active_grip.is_none(),
        "a drag's release places the grip"
    );
    app.finish_all_pending_history();
    assert_eq!(door_size(&app), 900.0);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);
}

#[test]
fn a_click_without_a_move_leaves_the_grip_engaged_and_the_reference_untouched() {
    use super::dynamic_params::DYN_GRIP_BASE;
    let mut app = viewport_app(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);
    let undo_before = app.tabs[i].history.undo_stack.len();

    press_grip(&mut app, DYN_GRIP_BASE);
    release(&mut app);
    assert!(
        app.tabs[i].active_grip.is_some(),
        "an engaging click stays hot until the placing click"
    );
    app.finish_all_pending_history();
    assert_eq!(door_size(&app), 750.0);
    assert_eq!(insert_block_name(&app.tabs[i].scene.document, insert), DEF);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
}

#[test]
fn a_typed_number_is_a_distance_from_the_grip_toward_the_cursor_and_places_it() {
    use super::dynamic_params::DYN_GRIP_BASE;
    let mut app = viewport_app(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);
    let undo_before = app.tabs[i].history.undo_stack.len();

    press_grip(&mut app, DYN_GRIP_BASE);
    move_local(&mut app, (800.0, 0.0));
    set_dyn_buffer(&mut app, crate::command::DynRole::Distance, "150");
    let _ = app.update(crate::app::Message::CommandSubmit);

    assert!(
        app.tabs[i].active_grip.is_none(),
        "a typed number places the grip"
    );
    app.finish_all_pending_history();
    assert_eq!(door_size(&app), 900.0, "750 + 150 toward the cursor");
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);
}

#[test]
fn the_base_point_is_where_a_typed_distance_is_measured_from() {
    use super::dynamic_params::DYN_GRIP_BASE;
    use crate::ui::popup::context_menu::GripMenuCmd;
    let mut app = viewport_app(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);

    press_grip(&mut app, DYN_GRIP_BASE);
    move_local(&mut app, (600.0, 0.0));
    let _ = app.on_grip_context_pick(GripMenuCmd::BasePoint);
    assert!(app.tabs[i].grip_base_pending);
    release(&mut app);
    assert!(
        !app.tabs[i].grip_base_pending,
        "the base point click takes the base"
    );
    assert!(
        app.tabs[i].active_grip.is_some(),
        "a base point is not a placement"
    );
    // The base is the pointer's point, which reached the owner through the
    // screen (f32): it sits at the listed 600 within a drawing unit.
    let base = app.tabs[i].active_grip.as_ref().unwrap().origin_world;
    assert!((base - world_of(&app, (600.0, 0.0))).length() < 0.5);

    move_local(&mut app, (1000.0, 0.0));
    assert_eq!(door_size(&app), 1000.0);
    set_dyn_buffer(&mut app, crate::command::DynRole::Distance, "100");
    let _ = app.update(crate::app::Message::CommandSubmit);
    assert!(app.tabs[i].active_grip.is_none());
    assert_eq!(
        door_size(&app),
        700.0,
        "600 (the base) + 100 toward the cursor"
    );
}

#[test]
fn undo_puts_the_size_back_and_keeps_the_grip_engaged() {
    use super::dynamic_params::DYN_GRIP_BASE;
    use crate::ui::popup::context_menu::GripMenuCmd;
    let mut app = viewport_app(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);
    let undo_before = app.tabs[i].history.undo_stack.len();

    press_grip(&mut app, DYN_GRIP_BASE);
    move_local(&mut app, (900.0, 0.0));
    let _ = app.on_grip_context_pick(GripMenuCmd::Undo);
    assert_eq!(door_size(&app), 750.0);
    assert!(
        app.tabs[i].active_grip.is_some(),
        "Undo keeps the grip engaged"
    );

    move_local(&mut app, (1000.0, 0.0));
    release(&mut app);
    app.finish_all_pending_history();
    assert_eq!(door_size(&app), 1000.0);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);
}

#[test]
fn escape_puts_the_reference_back_to_its_definition_and_leaves_no_undo_step() {
    use super::dynamic_params::DYN_GRIP_BASE;
    let mut app = viewport_app(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);
    let undo_before = app.tabs[i].history.undo_stack.len();
    let blocks_before = app.tabs[i].scene.document.block_records.len();

    press_grip(&mut app, DYN_GRIP_BASE);
    move_local(&mut app, (900.0, 0.0));
    assert_eq!(door_size(&app), 900.0);
    assert!(app.cancel_active_grip_edit());
    assert!(app.tabs[i].active_grip.is_none());
    app.finish_all_pending_history();
    assert_eq!(door_size(&app), 750.0);
    assert_eq!(insert_block_name(&app.tabs[i].scene.document, insert), DEF);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    assert_eq!(
        app.tabs[i].scene.document.block_records.len(),
        blocks_before,
        "the anonymous copy the drag gave the reference is not left in the drawing"
    );
}

/// A dynamic write that fails after the reference's anonymous copy is made
/// changes nothing. A definition member without its identity tag cannot be
/// matched to its copy, so the write is refused after the copy exists: the
/// reference keeps its block and size, the block table is as it was, and no
/// undo step is left.
#[test]
fn a_dynamic_write_that_fails_after_its_copy_is_made_leaves_the_drawing_unchanged() {
    let door = door();
    let mut doc = door.doc;
    let member = doc
        .block_records
        .iter()
        .find(|record| record.handle == door.definition)
        .and_then(|record| record.entity_handles.first().copied())
        .expect("the definition has a member");
    doc.get_entity_mut(member)
        .expect("the member is in the drawing")
        .common_mut()
        .extended_data = ExtendedData::new();
    let mut app = viewport_app(doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);
    let undo_before = app.tabs[i].history.undo_stack.len();
    let blocks_before = app.tabs[i].scene.document.block_records.len();

    let message = app
        .set_dynamic_distance(i, insert, 0, 900.0)
        .expect_err("the write is refused");
    assert!(message.contains("identity tag"), "{message}");
    app.finish_all_pending_history();
    assert_eq!(door_size(&app), 750.0);
    assert_eq!(insert_block_name(&app.tabs[i].scene.document, insert), DEF);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    assert_eq!(
        app.tabs[i].scene.document.block_records.len(),
        blocks_before,
        "the anonymous copy made before the refused write is not left in the drawing"
    );
}

#[test]
fn the_turn_grip_follows_the_cursor_and_a_typed_angle_turns_from_the_base_point() {
    use super::dynamic_params::DYN_GRIP_BASE;
    use crate::scene::pick::grip::GripEditMode;
    let mut app = viewport_app(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);
    let turn_id = DYN_GRIP_BASE + 16;

    press_grip(&mut app, turn_id);
    assert_eq!(
        app.tabs[i].active_grip.as_ref().map(|grip| grip.mode),
        Some(GripEditMode::DynamicTurn)
    );
    move_local(&mut app, (0.0, 10.0));
    assert!(
        (pointer_angle(&app) - std::f64::consts::FRAC_PI_2).abs() < 1e-9,
        "the cursor at 90 degrees turns the pointer 90 degrees"
    );
    set_dyn_buffer(&mut app, crate::command::DynRole::Angle, "45");
    let _ = app.update(crate::app::Message::CommandSubmit);
    assert!(app.tabs[i].active_grip.is_none());
    assert!(
        (pointer_angle(&app) - std::f64::consts::FRAC_PI_4).abs() < 1e-9,
        "a typed 45 degrees turns from the grip toward the cursor"
    );
}

#[test]
fn an_engaged_parameter_grip_prompts_for_a_point_with_its_own_options() {
    use super::dynamic_params::DYN_GRIP_BASE;
    let mut app = viewport_app(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);

    press_grip(&mut app, DYN_GRIP_BASE);
    assert_eq!(
        app.grip_stretch_prompt().as_deref(),
        Some("Specify point location or [Base point/Undo/eXit]:")
    );
    assert_eq!(
        app.grip_stretch_options().len(),
        3,
        "Base point, Undo and eXit"
    );
}

#[test]
fn an_engaged_distance_grip_marks_each_listed_size_with_a_tick() {
    use super::dynamic_params::DYN_GRIP_BASE;
    use crate::scene::model::object::GripShape;
    let mut app = viewport_app(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    select(&mut app, insert);
    let ticks = |app: &OpenCADStudio| {
        app.tabs[app.active_tab]
            .selected_grips
            .iter()
            .filter(|grip| grip.shape == GripShape::Tick)
            .map(|grip| grip.world)
            .collect::<Vec<_>>()
    };
    assert!(
        ticks(&app).is_empty(),
        "no ticks before the grip is engaged"
    );

    press_grip(&mut app, DYN_GRIP_BASE);
    let model = model_of_doc(&app.tabs[i].scene.document, insert);
    let listed = &model.linear[0].set.values;
    let marks = ticks(&app);
    assert_eq!(marks.len(), listed.len(), "one tick per listed size");
    let at_900 = world_of(&app, (900.0, 0.0));
    assert!(
        marks.iter().any(|mark| (*mark - at_900).length() < 1e-6),
        "a tick sits at the 900 size"
    );
}

/// A door whose size was edited once: its reference names the copy `*U<n>`.
fn edited_door() -> (OpenCADStudio, Handle) {
    let mut app = app_with(door().doc);
    let i = app.active_tab;
    let insert = find_insert(&app.tabs[i].scene.document);
    app.set_dynamic_distance(i, insert, 0, 900.0)
        .expect("the door's size changes");
    let insert = find_insert(&app.tabs[i].scene.document);
    (app, insert)
}

/// The block name of a reference as the document holds it (its copy, when it has one).
fn stored_block_name(app: &OpenCADStudio, insert: Handle) -> String {
    match app.tabs[app.active_tab].scene.document.get_entity(insert) {
        Some(EntityType::Insert(reference)) => reference.block_name.clone(),
        other => panic!("not an insert: {other:?}"),
    }
}

/// Adds an empty block definition named `name` to the active drawing.
fn add_empty_block(app: &mut OpenCADStudio, name: &str) {
    let i = app.active_tab;
    let doc = &mut app.tabs[i].scene.document;
    let mut record = BlockRecord::new(name);
    record.handle = doc.allocate_handle();
    doc.block_records
        .add(record)
        .expect("the block name is free");
}

#[test]
fn a_dynamic_reference_shows_its_definitions_name_wherever_a_user_reads_it() {
    use crate::scene::model::object::PropValue;
    let (app, insert) = edited_door();
    let i = app.active_tab;
    let doc = &app.tabs[i].scene.document;
    assert!(
        stored_block_name(&app, insert).starts_with("*U"),
        "the edit gave the reference its anonymous copy"
    );
    let Some(EntityType::Insert(reference)) = doc.get_entity(insert) else {
        panic!("the reference is an insert");
    };
    assert_eq!(doc.display_block_name(reference), DEF);

    // Properties: the Name row shows the definition, as an editable choice.
    let entity = doc.get_entity(insert).unwrap().clone();
    let (sections, _) = app.entity_property_sections(i, insert, &entity, &Vec::new(), None, 0);
    let name_row = sections
        .iter()
        .flat_map(|section| &section.props)
        .find(|prop| prop.field == "block")
        .expect("the Name row");
    assert!(
        matches!(&name_row.value, PropValue::EditChoice { value, .. } if value == DEF),
        "the Name row shows {DEF}, got {:?}",
        name_row.value
    );

    // Quick Select / FILTER read the same name.
    assert_eq!(
        app.tabs[i]
            .scene
            .entity_property_value(&entity, "block")
            .as_deref(),
        Some(DEF)
    );
    // LIST shows the same name.
    let Some(EntityType::Insert(reference)) = app.tabs[i].scene.document.get_entity(insert) else {
        panic!("the reference is an insert");
    };
    let details =
        crate::app::commands::inquiry::insert_details(&app.tabs[i].scene.document, reference);
    assert!(
        details
            .iter()
            .any(|line| line == &format!("Block Name: \"{DEF}\"")),
        "LIST shows the definition: {details:?}"
    );
    // BCOUNT counts the reference under the definition, not as an anonymous copy.
    let instances = codec::count::block_instances(&app.tabs[i].scene.document, None);
    assert_eq!(
        instances
            .iter()
            .filter(|instance| instance.name == DEF)
            .count(),
        1,
        "the reference is counted"
    );
    // -INSERT ? lists definitions, never the anonymous copies.
    let names = app.tabs[i].scene.custom_block_names();
    assert!(names.iter().any(|name| name == DEF));
    assert!(names.iter().all(|name| !name.starts_with("*U")));
}

#[test]
fn choosing_a_name_in_the_properties_dropdown_still_re_points_a_reference() {
    let (mut app, insert) = edited_door();
    select(&mut app, insert);
    add_empty_block(&mut app, "T6D2_OTHER");

    // Choosing the name the reference already shows keeps its own edit.
    let _ = app.update(crate::app::Message::PropGeomChoiceChanged {
        field: "block",
        value: DEF.to_string(),
    });
    assert!(stored_block_name(&app, insert).starts_with("*U"));
    assert_eq!(door_size(&app), 900.0, "the edit is kept");

    // Choosing another definition re-points the reference.
    let _ = app.update(crate::app::Message::PropGeomChoiceChanged {
        field: "block",
        value: "T6D2_OTHER".to_string(),
    });
    assert_eq!(stored_block_name(&app, insert), "T6D2_OTHER");
}

#[test]
fn renaming_a_dynamic_reference_renames_its_definition() {
    use crate::ui::properties::FieldKey;
    let (mut app, insert) = edited_door();
    let i = app.active_tab;
    select(&mut app, insert);
    app.tabs[i]
        .properties
        .edit_buf
        .insert(FieldKey::Geom("block"), "T6D2_RENAMED".to_string());
    let _ = app.update(crate::app::Message::PropGeomCommit("block"));

    let doc = &app.tabs[i].scene.document;
    assert!(doc.block_records.get(DEF).is_none(), "the old name is gone");
    assert!(doc.block_records.get("T6D2_RENAMED").is_some());
    let Some(EntityType::Insert(reference)) = doc.get_entity(insert) else {
        panic!("the reference is an insert");
    };
    assert_eq!(doc.display_block_name(reference), "T6D2_RENAMED");
    assert_eq!(door_size(&app), 900.0, "the reference keeps its size");
}

#[test]
fn an_unused_dynamic_copy_is_not_saved_and_a_used_one_is() {
    let (mut app, insert) = edited_door();
    let i = app.active_tab;
    let copy = stored_block_name(&app, insert);

    // Esc-style reset: the reference names the definition again, the copy is unused.
    assert!(super::dynamic_reference::reset_to_definition(
        &mut app.tabs[i].scene.document,
        insert
    ));
    assert!(
        app.tabs[i]
            .scene
            .document
            .block_records
            .get(&copy)
            .is_none(),
        "the unused copy and its members leave the open drawing (B1-018)"
    );
    let bytes = crate::io::save_to_bytes(
        &app.tabs[i].scene.document,
        "dxf",
        codec::DxfVersion::AC1032,
    )
    .expect("the drawing saves");
    let saved = crate::io::load_bytes("t6d2-unused-copy.dxf", bytes).expect("reopen");
    assert!(
        saved.block_records.get(&copy).is_none(),
        "the unused copy is not saved"
    );
    assert!(saved.block_records.get(DEF).is_some());
}

#[test]
fn a_used_dynamic_copy_is_saved_with_its_values() {
    let (app, insert) = edited_door();
    let i = app.active_tab;
    let copy = stored_block_name(&app, insert);
    let bytes = crate::io::save_to_bytes(
        &app.tabs[i].scene.document,
        "dxf",
        codec::DxfVersion::AC1032,
    )
    .expect("the drawing saves");
    let saved = crate::io::load_bytes("t6d2-used-copy.dxf", bytes).expect("reopen");
    assert!(
        saved.block_records.get(&copy).is_some(),
        "the used copy is saved"
    );
    let reopened = find_insert(&saved);
    assert_eq!(stored_block_name(&app, insert), copy);
    let model = model_of_doc(&saved, reopened);
    assert_eq!(
        ParamValues::read(&saved, reopened, &model).distance[&DOOR_SIZE],
        900.0,
        "the saved reference keeps its size"
    );
}

#[test]
fn purge_keeps_the_definition_an_edited_dynamic_reference_uses() {
    let (app, _insert) = edited_door();
    let doc = &app.tabs[app.active_tab].scene.document;
    let unused = crate::modules::manage::purge::unreachable_blocks(doc);
    assert!(
        !unused.iter().any(|name| name == DEF),
        "the definition is in use through its copy: {unused:?}"
    );
}

#[test]
fn an_xy_value_set_limits_each_distance_on_either_side_of_the_base() {
    use super::dynamic_params::DYN_GRIP_BASE;
    let fixture = planar_fixture(xy_parameter(), xy_move);
    let mut app = viewport_app(fixture.doc);
    let i = app.active_tab;
    select(&mut app, fixture.insert);
    // -20 is the listed 20 on the -X side: the end (10,10) moves to (-20,10).
    commit_custom(&mut app, "dyn_point_x_0", "-20");
    assert_points(&only_member_points(&app), &[(-30.0, 0.0), (-20.0, 10.0)]);
    let before = DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .unwrap();
    let undo = app.tabs[i].history.undo_stack.len();
    commit_custom(&mut app, "dyn_point_x_0", "-25");
    assert_eq!(
        DxfWriter::new(&app.tabs[i].scene.document)
            .write_to_vec()
            .unwrap(),
        before
    );
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    // A drag to the -Y side snaps each size to the list and keeps its side.
    select(&mut app, fixture.insert);
    press_grip(&mut app, DYN_GRIP_BASE + 24);
    app.drag_dynamic_grip_to(i, glam::DVec3::new(-21.0, -29.0, 0.0));
    app.finish_reference_grip_edit(i);
    assert_points(&only_member_points(&app), &[(-30.0, -40.0), (-20.0, -30.0)]);
}

#[test]
fn an_array_reaches_a_copy_at_an_exact_decimal_multiple_of_its_offset() {
    let mut fixture = array_fixture();
    for object in fixture.doc.objects.values_mut() {
        if let ObjectType::DynamicBlock(object) = object {
            if let DynamicBlockData::ArrayAction(array) = &mut object.data {
                array.column_offset = 0.1;
                array.row_offset = 0.1;
            }
        }
    }
    let mut app = app_with(fixture.doc);
    let i = app.active_tab;
    let model = model_of_doc(&app.tabs[i].scene.document, fixture.insert);
    let mut values = ParamValues::defaults(&model);
    // 0.3 / 0.1 is 2.9999999999999996 in f64; the third column is reached.
    values.point.insert(1, Vector2::new(0.3, 0.1));
    app.apply_dynamic_values(i, fixture.insert, values).unwrap();
    let doc = &app.tabs[i].scene.document;
    let copy = geometry_of_block(doc, &insert_block_name(doc, fixture.insert));
    assert_eq!(copy.len(), 3);
}

/// The XY fixture plus two chained points, 8 and 9, and the moves `(node,
/// driving point, carried points)`, each also carrying the diagonal.
fn chained_points_fixture(moves: &[(i32, i32, &[i32])]) -> Door {
    let mut fixture = planar_fixture(xy_parameter(), xy_move);
    let member = fixture.doc.block_records.get(DEF).unwrap().entity_handles[0];
    let mut handles = std::collections::HashMap::new();
    for node in [8, 9] {
        let handle = fixture.doc.allocate_handle();
        let mut parameter = one_point_parameter(node, "Chained Point");
        parameter.parameter.chain_actions = true;
        fixture.doc.objects.insert(
            handle,
            dyn_object(
                handle,
                fixture.definition,
                DynamicBlockData::PointParameter(codec::objects::BlockPointParameter {
                    parameter,
                    position_name: format!("Point {node}"),
                    ..Default::default()
                }),
            ),
        );
        handles.insert(node, handle);
    }
    for &(node, source, carried) in moves {
        let mut deps = vec![member];
        deps.extend(carried.iter().map(|node| handles[node]));
        let handle = fixture.doc.allocate_handle();
        fixture.doc.objects.insert(
            handle,
            dyn_object(
                handle,
                fixture.definition,
                DynamicBlockData::MoveAction(BlockMoveAction {
                    action: action(node, "Chained Move", deps),
                    connections: [conn(source, "XDelta"), conn(source, "YDelta")],
                    offsets: BlockActionOffsets {
                        distance_multiplier: 1.0,
                        ..Default::default()
                    },
                }),
            ),
        );
    }
    fixture
}

#[test]
fn a_chained_action_that_carries_its_own_parameter_runs_and_a_cycle_is_refused() {
    // A move carrying its own point, and two moves of one point that both
    // carry it, are not waiting on each other.
    for moves in [
        &[(5, 8, &[8][..]), (6, 9, &[][..])][..],
        &[(5, 8, &[8][..]), (6, 8, &[8][..])][..],
    ] {
        let fixture = chained_points_fixture(moves);
        let model = model_of_doc(&fixture.doc, fixture.insert);
        let defaults = ParamValues::defaults(&model);
        dynamic_eval::evaluate(&fixture.doc, &model, &defaults)
            .expect("no action waits for itself or for its own parameter's other actions");
    }

    let fixture = chained_points_fixture(&[(5, 8, &[9]), (6, 9, &[8])]);
    let model = model_of_doc(&fixture.doc, fixture.insert);
    let defaults = ParamValues::defaults(&model);
    let message = dynamic_eval::evaluate(&fixture.doc, &model, &defaults).unwrap_err();
    assert!(
        message.contains("carry each other") && message.contains("(nodes 5, 6)"),
        "{message}"
    );
    let before = DxfWriter::new(&fixture.doc).write_to_vec().unwrap();
    let mut app = app_with(fixture.doc);
    let i = app.active_tab;
    let undo = app.tabs[i].history.undo_stack.len();
    assert!(app
        .apply_dynamic_values(i, fixture.insert, defaults)
        .is_err());
    assert_eq!(
        DxfWriter::new(&app.tabs[i].scene.document)
            .write_to_vec()
            .unwrap(),
        before
    );
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
}

#[test]
fn a_polar_stretch_on_the_base_point_ignores_a_moved_end() {
    let fixture = planar_fixture(polar_parameter(), |member| {
        DynamicBlockData::PolarStretchAction(codec::objects::BlockPolarStretchAction {
            action: action(14, "Polar Stretch", vec![member]),
            connections: [
                conn(1, "BaseXDelta"),
                conn(1, "BaseYDelta"),
                conn(1, "Base"),
                conn(1, "End"),
                conn(1, "UpdatedBase"),
                conn(1, "UpdatedEnd"),
            ],
            handles: vec![member],
            distance_multiplier: 1.0,
            ..Default::default()
        })
    });
    let mut app = app_with(fixture.doc);
    let i = app.active_tab;
    select(&mut app, fixture.insert);
    // The end goes to 20 at 90 degrees; the base stays where it is defined,
    // so the base-tied action neither moves nor turns its members.
    commit_custom(&mut app, "dyn_point_x_0", "20");
    commit_custom(&mut app, "dyn_point_y_0", "90");
    let doc = &app.tabs[i].scene.document;
    let model = model_of_doc(doc, fixture.insert);
    let read = ParamValues::read(doc, fixture.insert, &model).point[&1];
    assert_point((read.x, read.y), (0.0, 20.0));
    assert_points(&only_member_points(&app), &[(0.0, 0.0), (10.0, 10.0)]);
}

#[test]
fn the_visibility_grip_follows_the_move_and_stretch_that_carry_it() {
    use super::visibility::VIS_GRIP_ID;
    for stretch in [false, true] {
        let mut fixture = planar_fixture(xy_parameter(), xy_move);
        let member = fixture.doc.block_records.get(DEF).unwrap().entity_handles[0];
        let visibility = fixture.doc.allocate_handle();
        let parameter = codec::objects::BlockVisibilityParameter {
            handle: visibility,
            owner: fixture.definition,
            name: "State".into(),
            eval_node_id: 20,
            def_point: v3(5.0, 5.0),
            all_blocks: vec![member],
            states: vec![codec::objects::BlockVisibilityState {
                name: "Only".into(),
                visible_blocks: vec![member],
                ..Default::default()
            }],
            ..Default::default()
        };
        fixture
            .doc
            .block_visibility_params
            .insert(visibility, parameter.clone());
        fixture
            .doc
            .objects
            .insert(visibility, ObjectType::BlockVisibilityParameter(parameter));
        for object in fixture.doc.objects.values_mut() {
            if let ObjectType::DynamicBlock(object) = object {
                if let DynamicBlockData::MoveAction(action) = &mut object.data {
                    action.action.dependencies.push(visibility);
                    if stretch {
                        // A stretch carries a parameter by its code, not by
                        // a frame: code 20 index 0 is the visibility point.
                        object.data = DynamicBlockData::StretchAction(BlockStretchAction {
                            action: action.action.clone(),
                            connections: action.connections.clone(),
                            codes: vec![codec::objects::BlockStretchCode {
                                code: 20,
                                indexes: vec![0],
                            }],
                            offsets: action.offsets.clone(),
                            ..Default::default()
                        });
                    }
                }
            }
        }
        let mut app = viewport_app(fixture.doc);
        select(&mut app, fixture.insert);
        commit_custom(&mut app, "dyn_point_x_0", "20");
        commit_custom(&mut app, "dyn_point_y_0", "30");
        select(&mut app, fixture.insert);
        // The XY end moves by (10,20), and the visibility point with it.
        let grip = grip_world(&app, VIS_GRIP_ID);
        assert_point((grip.x, grip.y), (15.0, 25.0));
    }
}

#[test]
fn an_xy_value_on_the_base_snaps_to_the_positive_side() {
    let fixture = planar_fixture(xy_parameter(), xy_move);
    let model = model_of_doc(&fixture.doc, fixture.insert);
    let xy = &model.points[0];
    // -0.0 (a mirrored reference with the cursor on the base x) is no side.
    for x in [0.0, -0.0] {
        let checked = xy.checked_point(Vector2::new(x, 21.0), true).unwrap();
        assert_point((checked.x, checked.y), (10.0, 20.0));
    }
    let checked = xy.checked_point(Vector2::new(-1.0, 21.0), true).unwrap();
    assert_point((checked.x, checked.y), (-10.0, 20.0));
}

#[test]
fn a_base_tied_polar_stretch_follows_a_carried_parameter_and_carries_its_points() {
    let mut fixture = planar_fixture(polar_parameter(), |member| {
        DynamicBlockData::PolarStretchAction(codec::objects::BlockPolarStretchAction {
            action: action(14, "Polar Stretch", vec![member]),
            connections: [
                conn(1, "BaseXDelta"),
                conn(1, "BaseYDelta"),
                conn(1, "Base"),
                conn(1, "End"),
                conn(1, "UpdatedBase"),
                conn(1, "UpdatedEnd"),
            ],
            handles: vec![member],
            distance_multiplier: 1.0,
            ..Default::default()
        })
    });
    let polar = fixture
        .doc
        .objects
        .iter()
        .find_map(|(handle, object)| match object {
            ObjectType::DynamicBlock(object) => {
                matches!(object.data, DynamicBlockData::PolarParameter(_)).then_some(*handle)
            }
            _ => None,
        })
        .unwrap();
    for object in fixture.doc.objects.values_mut() {
        if let ObjectType::DynamicBlock(object) = object {
            if let DynamicBlockData::PolarParameter(parameter) = &mut object.data {
                parameter.parameter.parameter.chain_actions = true;
            }
        }
    }
    let stretched = fixture.doc.allocate_handle();
    fixture
        .doc
        .add_entity(line((0.0, 0.0), (10.0, 10.0), fixture.definition, 1, stretched))
        .unwrap();
    let follower = fixture.doc.allocate_handle();
    fixture
        .doc
        .add_entity(line((20.0, 0.0), (30.0, 0.0), fixture.definition, 2, follower))
        .unwrap();
    // Point 8 rides in the polar stretch's whole set; its move drives the
    // follower line.
    let point = fixture.doc.allocate_handle();
    let mut parameter = one_point_parameter(8, "Carried Point");
    parameter.parameter.chain_actions = true;
    let mut extra = vec![
        (
            point,
            DynamicBlockData::PointParameter(codec::objects::BlockPointParameter {
                parameter,
                position_name: "Carried Point".into(),
                ..Default::default()
            }),
        ),
        (
            fixture.doc.allocate_handle(),
            DynamicBlockData::XYParameter(codec::objects::BlockXYParameter {
                parameter: two_point(2, "Carrier", (0.0, 0.0), (10.0, 10.0)),
                ..Default::default()
            }),
        ),
    ];
    extra.push((
        fixture.doc.allocate_handle(),
        DynamicBlockData::MoveAction(BlockMoveAction {
            action: action(5, "Carry Polar", vec![polar]),
            connections: [conn(2, "EndXDelta"), conn(2, "EndYDelta")],
            offsets: BlockActionOffsets {
                distance_multiplier: 1.0,
                ..Default::default()
            },
        }),
    ));
    extra.push((
        fixture.doc.allocate_handle(),
        DynamicBlockData::MoveAction(BlockMoveAction {
            action: action(6, "Follow Point", vec![follower]),
            connections: [conn(8, "XDelta"), conn(8, "YDelta")],
            offsets: BlockActionOffsets {
                distance_multiplier: 1.0,
                ..Default::default()
            },
        }),
    ));
    for (handle, data) in extra {
        fixture
            .doc
            .objects
            .insert(handle, dyn_object(handle, fixture.definition, data));
    }
    for object in fixture.doc.objects.values_mut() {
        if let ObjectType::DynamicBlock(object) = object {
            if let DynamicBlockData::PolarStretchAction(action) = &mut object.data {
                action.action.dependencies.extend([stretched, point]);
                action.bindings.push(BlockStretchHandle {
                    handle: stretched,
                    indexes: vec![1],
                });
            }
        }
    }
    let mut app = app_with(fixture.doc);
    let i = app.active_tab;
    let model = model_of_doc(&app.tabs[i].scene.document, fixture.insert);
    let mut values = ParamValues::defaults(&model);
    // The carrier's end moves by (0,5) and takes the whole polar parameter
    // with it: its arm keeps its angle, so the rotate set does not turn, and
    // the base shift (0,5) stretches the frame and moves point 8.
    values.point.insert(2, Vector2::new(10.0, 15.0));
    app.apply_dynamic_values(i, fixture.insert, values).unwrap();
    let doc = &app.tabs[i].scene.document;
    let members = geometry_of_block(doc, &insert_block_name(doc, fixture.insert));
    assert_points(&points(member(&members, 0)), &[(0.0, 0.0), (10.0, 10.0)]);
    assert_points(&points(member(&members, 1)), &[(0.0, 0.0), (10.0, 15.0)]);
    assert_points(&points(member(&members, 2)), &[(20.0, 5.0), (30.0, 5.0)]);
}

#[test]
fn a_stretch_code_on_a_flip_parameter_moves_its_mirror_axis() {
    let mut fixture = planar_fixture(xy_parameter(), |member| {
        DynamicBlockData::StretchAction(BlockStretchAction {
            action: action(14, "Stretch", vec![member]),
            connections: [conn(1, "EndXDelta"), conn(1, "EndYDelta")],
            offsets: BlockActionOffsets {
                distance_multiplier: 1.0,
                ..Default::default()
            },
            codes: vec![codec::objects::BlockStretchCode {
                code: 30,
                indexes: vec![0, 1],
            }],
            ..Default::default()
        })
    });
    let member = fixture.doc.block_records.get(DEF).unwrap().entity_handles[0];
    for data in [
        DynamicBlockData::FlipParameter(BlockFlipParameter {
            parameter: two_point(30, "Flip", (0.0, -5.0), (10.0, -5.0)),
            flip_label: "Flip".into(),
            ..Default::default()
        }),
        DynamicBlockData::FlipAction(BlockFlipAction {
            action: action(31, "Flip", vec![member]),
            connections: [
                conn(30, "Flip"),
                conn(30, "UpdatedFlip"),
                conn(30, "UpdatedBase"),
                conn(30, "UpdatedEnd"),
            ],
        }),
    ] {
        let handle = fixture.doc.allocate_handle();
        fixture
            .doc
            .objects
            .insert(handle, dyn_object(handle, fixture.definition, data));
    }
    let mut app = app_with(fixture.doc);
    let i = app.active_tab;
    let model = model_of_doc(&app.tabs[i].scene.document, fixture.insert);
    let mut values = ParamValues::defaults(&model);
    // The XY end moves by (0,10): the stretch takes the axis from y=-5 to
    // y=5 and the flip mirrors the diagonal about it.
    values.point.insert(1, Vector2::new(10.0, 20.0));
    values.flipped.insert(30, true);
    app.apply_dynamic_values(i, fixture.insert, values).unwrap();
    assert_points(&only_member_points(&app), &[(0.0, 10.0), (10.0, 0.0)]);
}
