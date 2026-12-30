//! S1-G2: the Structure tab edits the running tool or the Properties selection.

use codec::{CadDocument, EntityType, Handle};

use crate::app::test_outcome::{refused, succeeds};
use crate::app::{Message, OpenCADStudio};
use crate::modules::structure::ribbon::{StructureControl, StructureField, StructureKind, StructurePanel};
use crate::structural::{BeamKind, ColumnState, PieceKind, SlabType, StructKind, StructRecord};

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = 6;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    let structure = crate::modules::registry::all_modules().iter()
        .position(|module| module.id() == "structure").expect("the Structure tab");
    send(&mut app, Message::RibbonSelectTab(structure));
    app
}

fn send(app: &mut OpenCADStudio, message: Message) {
    succeeds(app, |app| app.update(message));
}

fn type_line(app: &mut OpenCADStudio, text: &str) {
    send(app, Message::CommandInput(text.to_owned()));
    send(app, Message::CommandSubmit);
}

fn set_field(app: &mut OpenCADStudio, field: StructureField, typed: &str) {
    send(app, Message::StructurePanelDraft(field, typed.to_owned()));
    send(app, Message::StructurePanelSubmit(field));
}

#[test]
fn slab_band_field_uses_the_running_settings_and_selected_slab_blur_apply_and_undo() {
    let mut app = fresh_app();
    for (a, b) in [("0,0", "6,0"), ("6,0", "6,4"), ("6,4", "0,4"), ("0,4", "0,0")] {
        for text in ["BEAM", "30x70", a, b, "", ""] { type_line(&mut app, text); }
    }
    type_line(&mut app, "SLAB");
    assert_eq!(panel(&app).band, Some(30.0));
    set_field(&mut app, StructureField::Band, "45");
    assert_eq!(app.tabs[app.active_tab].slab_settings.band_cm, 45.0);
    for text in ["0,0", "6,0", "6,4", "0,4", "", ""] { type_line(&mut app, text); }
    let slab = objects(&app).into_iter().find(|&handle| matches!(StructRecord::read(doc(&app), handle),
        Ok(Some(StructRecord::Object(StructKind::Slab { .. }))))).unwrap();
    select(&mut app, &[slab]);
    assert!(panel(&app).has_field(StructureField::Band));
    assert_eq!(panel(&app).band, Some(45.0));
    let before = by_handle(&app);
    let i = app.active_tab;
    let undo = app.tabs[i].history.undo_stack.len();
    send(&mut app, Message::StructurePanelDraft(StructureField::Band, "30".to_owned()));
    send(&mut app, Message::PropSyncActive(None));
    assert_eq!(panel(&app).band, Some(30.0));
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo + 1);
    let band = doc(&app).entities().find_map(|entity| {
        if !matches!(StructRecord::from_xdata(&entity.common().extended_data),
            Ok(Some(StructRecord::Piece { part: PieceKind::SolidBand, parent })) if parent == slab) { return None; }
        match entity { EntityType::LwPolyline(poly) => Some(poly), _ => None }
    }).unwrap();
    // .30/2 + .30 = .45 m from the dropped beam's centreline.
    assert!(band.vertices.iter().any(|v| (v.location.x - 0.45).abs() < 1e-9 && (v.location.y - 0.45).abs() < 1e-9));
    send(&mut app, Message::Undo);
    assert_eq!(by_handle(&app), before);
    for typed in ["0", "400"] {
        send(&mut app, Message::StructurePanelDraft(StructureField::Band, typed.to_owned()));
        refused(&mut app, "Band must be a finite length", |app| app.update(Message::StructurePanelSubmit(StructureField::Band)));
        assert_eq!(by_handle(&app), before);
    }
}

/// The drawing's entities by handle: undo restores every entity, not their order.
fn by_handle(app: &OpenCADStudio) -> Vec<EntityType> {
    let mut entities: Vec<_> = doc(app).entities().cloned().map(crate::structural::without_path_ids).collect();
    entities.sort_by_key(|entity| entity.common().handle);
    entities
}

fn doc(app: &OpenCADStudio) -> &CadDocument {
    &app.tabs[app.active_tab].scene.document
}

fn panel(app: &OpenCADStudio) -> StructurePanel {
    app.ribbon.structure_panel().cloned().expect("Structure Options are shown")
}

fn prompt(app: &OpenCADStudio) -> String {
    app.tabs[app.active_tab].active_cmd.as_ref().expect("a running tool").prompt()
}

fn objects(app: &OpenCADStudio) -> Vec<Handle> {
    doc(app).entities().filter_map(|entity| {
        matches!(StructRecord::from_xdata(&entity.common().extended_data),
            Ok(Some(StructRecord::Object(_)))).then_some(entity.common().handle)
    }).collect()
}

fn select(app: &mut OpenCADStudio, handles: &[Handle]) {
    let request = serde_json::json!({
        "op": "select",
        "handles": handles.iter().map(|handle| format!("{:X}", handle.value())).collect::<Vec<_>>(),
        "clear": handles.is_empty(),
    });
    assert_eq!(app.automation_op(&request.to_string())["ok"], true);
    send(app, Message::Noop);
}

#[test]
fn column_options_show_settings_and_width_applies_at_the_centre_step() {
    let mut app = fresh_app();
    let tab = app.ribbon.active_index();
    type_line(&mut app, "COLUMN");
    let settings = app.tabs[app.active_tab].column_settings;
    let shown = panel(&app);
    assert_eq!(shown.kind, StructureKind::Column);
    assert!(shown.creating);
    assert_eq!(shown.width, Some(settings.width_cm));
    assert_eq!(shown.depth, Some(settings.depth_cm));
    assert_eq!(shown.angle, Some(settings.angle_deg));
    assert_eq!(shown.state, Some(settings.state));
    set_field(&mut app, StructureField::Width, "50");
    assert_eq!(panel(&app).width, Some(50.0));
    assert_eq!(app.tabs[app.active_tab].column_settings.width_cm, 50.0);
    assert!(prompt(&app).contains("Specify centre point"));
    type_line(&mut app, "0,0");
    let column = objects(&app)[0];
    assert!(matches!(
        StructRecord::read(doc(&app), column),
        Ok(Some(StructRecord::Object(StructKind::Column {
            width_cm: 50.0,
            ..
        })))
    ));
    let poly = crate::modules::structure::column::test_support::outline(doc(&app), column);
    // 50 cm / 100 cm per metre = 0.5 m along the width at angle zero.
    assert_eq!(
        poly.vertices[1].location.x - poly.vertices[0].location.x,
        0.5
    );
    type_line(&mut app, "");
    assert!(app.ribbon.structure_panel().is_none());
    assert_eq!(app.ribbon.active_index(), tab);
}

#[test]
fn a_ribbon_width_below_one_cm_is_refused_and_returns_to_the_command_value() {
    let mut app = fresh_app();
    type_line(&mut app, "COLUMN");
    let before = panel(&app);
    let i = app.active_tab;
    let undo = app.tabs[i].history.undo_stack.len();
    let revision = app.tabs[i].scene.geometry_epoch;
    send(&mut app, Message::StructurePanelDraft(StructureField::Width, "0.05".to_owned()));
    refused(&mut app, "from 1 to 1000", |app| app.update(Message::StructurePanelSubmit(StructureField::Width)));
    assert_eq!(panel(&app), before);
    assert!(app.ribbon.take_structure_draft(StructureField::Width).is_none());
    assert!(prompt(&app).contains("Specify centre point"));
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    assert_eq!(app.tabs[i].scene.geometry_epoch, revision);
    assert!(doc(&app).entities().next().is_none());
}

#[test]
fn planted_from_the_ribbon_makes_the_next_column_hatch_solid() {
    let mut app = fresh_app();
    type_line(&mut app, "COLUMN");
    send(&mut app, Message::StructurePanelControl(StructureControl::State(ColumnState::Planted)));
    assert_eq!(panel(&app).state, Some(ColumnState::Planted));
    type_line(&mut app, "0,0");
    let hatch = doc(&app).entities().find_map(|entity| match entity {
        EntityType::Hatch(hatch) => Some(hatch),
        _ => None,
    }).expect("the column's hatch");
    assert!(hatch.is_solid);
    assert_eq!(hatch.pattern.name, "SOLID");
}

#[test]
fn ribbon_beam_justification_changes_a_live_run_and_stays_for_the_tab() {
    use codec::entities::MLineJustification::{Bottom, Top, Zero};
    let mut app = fresh_app();
    type_line(&mut app, "BEAM");
    type_line(&mut app, "0,0");
    for value in [Bottom, Zero, Top] {
        send(&mut app, Message::StructurePanelControl(StructureControl::Justify(value)));
        assert_eq!(panel(&app).beam_justification, Some(value));
        assert!(prompt(&app).contains("Specify next point"));
    }
    for text in ["6,0", "", "", "BEAM"] {
        type_line(&mut app, text);
    }
    assert_eq!(panel(&app).beam_justification, Some(Top));
    let beam = objects(&app)[0];
    let Some(EntityType::MLine(line)) = doc(&app).get_entity(beam) else { panic!("the beam"); };
    assert_eq!(line.justification, Zero);
    // Top's right offset is half the 30 cm section = .15 m below the face line.
    assert_eq!(line.vertices[0].position.y, -0.15);
    assert_eq!(line.vertices[1].position.y, -0.15);
}

#[test]
fn ribbon_slab_thickness_updates_the_mark_in_the_same_undo_step() {
    let mut app = fresh_app();
    for text in ["SLAB", "0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    let slab = objects(&app)[0];
    let value = |app: &OpenCADStudio| {
        doc(app).entities().find_map(|entity| match entity {
            EntityType::Insert(insert) if matches!(StructRecord::read(doc(app), insert.common.handle),
                Ok(Some(StructRecord::Piece { part: PieceKind::SlabMark, parent })) if parent == slab) =>
                Some(insert.attributes[0].value.clone()),
            _ => None,
        }).expect("the slab mark")
    };
    assert_eq!(value(&app), "250");
    select(&mut app, &[slab]);
    let i = app.active_tab;
    let before = app.tabs[i].history.undo_stack.len();
    set_field(&mut app, StructureField::Thickness, "25.5");
    assert_eq!(value(&app), "255");
    assert_eq!(app.tabs[i].history.undo_stack.len(), before + 1);
    send(&mut app, Message::Undo);
    assert_eq!(value(&app), "250");
}

#[test]
fn ribbon_beam_kind_slab_type_and_wall_thickness_reach_their_layers() {
    let mut app = fresh_app();
    type_line(&mut app, "BEAM");
    type_line(&mut app, "0,0");
    send(&mut app, Message::StructurePanelControl(StructureControl::Kind(BeamKind::Hidden)));
    assert!(prompt(&app).contains("Specify next point"));
    type_line(&mut app, "6,0");
    type_line(&mut app, "");
    type_line(&mut app, "");
    assert!(doc(&app).entities().any(|entity| matches!(entity, EntityType::MLine(_)) && entity.common().layer.starts_with("STR HB ")));

    type_line(&mut app, "SLAB");
    send(&mut app, Message::StructurePanelControl(StructureControl::Type(SlabType::Solid)));
    set_field(&mut app, StructureField::Thickness, "20");
    for point in ["0,0", "6,0", "6,4", "0,4"] {
        type_line(&mut app, point);
    }
    type_line(&mut app, "");
    type_line(&mut app, "");
    assert!(doc(&app).entities().any(|entity| entity.common().layer == "STR SOLID 20"));

    type_line(&mut app, "WALL");
    type_line(&mut app, "0,0");
    set_field(&mut app, StructureField::Thickness, "30");
    assert!(prompt(&app).contains("Specify next point"));
    type_line(&mut app, "0,4");
    type_line(&mut app, "");
    assert!(doc(&app).entities().any(|entity| entity.common().layer == "STR WALL 30"));
}

#[test]
fn selected_columns_share_options_resize_with_their_hatches_and_undo_together() {
    let mut app = fresh_app();
    type_line(&mut app, "COLUMN");
    for point in ["0,0", "6,0"] {
        type_line(&mut app, point);
    }
    type_line(&mut app, "");
    let columns = objects(&app);
    assert_eq!(columns.len(), 2);
    select(&mut app, &columns);
    let shown = panel(&app);
    let settings = app.tabs[app.active_tab].column_settings;
    assert!(!shown.creating);
    assert_eq!(shown.width, Some(settings.width_cm));
    assert_eq!(shown.depth, Some(settings.depth_cm));
    assert_eq!(shown.angle, Some(settings.angle_deg));
    assert_eq!(shown.state, Some(settings.state));
    let before: Vec<String> = doc(&app)
        .entities()
        .map(|entity| format!("{entity:?}"))
        .collect();
    let i = app.active_tab;
    let undo = app.tabs[i].history.undo_stack.len();
    // Focus loss sends the same submit as Enter after the ribbon field's draft.
    send(
        &mut app,
        Message::StructurePanelDraft(StructureField::Width, "60".to_owned()),
    );
    send(&mut app, Message::PropSyncActive(None));
    assert_eq!(panel(&app).width, Some(60.0));
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo + 1);
    for &column in &columns {
        assert!(matches!(
            StructRecord::read(doc(&app), column),
            Ok(Some(StructRecord::Object(StructKind::Column {
                width_cm: 60.0,
                ..
            })))
        ));
        let outline =
            crate::modules::structure::column::test_support::outline_handle(doc(&app), column);
        let Some(EntityType::LwPolyline(poly)) = doc(&app).get_entity(outline) else {
            panic!("definition outline")
        };
        let (_, hatch) = crate::modules::structure::column::test_support::hatch(doc(&app), column);
        let codec::entities::hatch::BoundaryEdge::Polyline(boundary) = &hatch.paths[0].edges[0]
        else {
            panic!("the column hatch has a polyline boundary");
        };
        assert_eq!(
            boundary.vertices,
            poly.vertices
                .iter()
                .map(|vertex| {
                    codec::types::Vector3::new(vertex.location.x, vertex.location.y, 0.0)
                })
                .collect::<Vec<_>>()
        );
    }
    type_line(&mut app, "U");
    assert_eq!(
        doc(&app)
            .entities()
            .map(|entity| format!("{entity:?}"))
            .collect::<Vec<_>>(),
        before
    );
    select(&mut app, &[]);
    assert!(app.ribbon.structure_panel().is_none());
}

#[test]
fn a_column_and_a_beam_selection_shares_width_and_depth_without_state() {
    let mut app = fresh_app();
    for text in ["COLUMN", "0,0", "", "BEAM", "0,0", "6,0", "", ""] {
        type_line(&mut app, text);
    }
    let handles = objects(&app);
    assert_eq!(handles.len(), 2);
    select(&mut app, &handles);
    let shown = panel(&app);
    assert!(shown.has_field(StructureField::Width));
    assert!(shown.has_field(StructureField::Depth));
    assert!(!shown.has_field(StructureField::Angle));
    assert!(!shown.has_state());
    assert_eq!(shown.depth, None, "different depths stay blank");
    set_field(&mut app, StructureField::Width, "40");
    set_field(&mut app, StructureField::Depth, "40");
    for handle in handles {
        assert!(matches!(StructRecord::read(doc(&app), handle),
            Ok(Some(StructRecord::Object(StructKind::Column { width_cm: 40.0, depth_cm: 40.0, .. }
                | StructKind::Beam { width_cm: 40.0, depth_cm: 40.0, .. })))));
    }
}

#[test]
fn structural_ribbon_work_is_cached_for_pointer_moves_and_skipped_on_home() {
    use crate::app::update::STRUCTURE_RIBBON_WORK;

    let mut app = fresh_app();
    let entities = (0..5000).map(|index| serde_json::json!({
        "type":"LINE", "start":[0.0,index as f64,0.0], "end":[1.0,index as f64,0.0]
    })).collect::<Vec<_>>();
    let state = app.automation_op(r#"{"protocol":1,"op":"state"}"#);
    let request = serde_json::json!({
        "protocol":1, "op":"entities_create", "request_id":"ribbon-lines",
        "document_id":state["document_id"], "entities":entities
    });
    assert_eq!(app.automation_op(&request.to_string())["ok"], true);
    let selected = app.automation_op(r#"{"op":"select","type":"LINE"}"#);
    assert_eq!(selected["ok"], true);
    assert_eq!(selected["selected"], 5000);
    send(&mut app, Message::Noop);
    let synced = STRUCTURE_RIBBON_WORK.with(|count| count.get());
    // ViewportMove at the 800 x 600 viewport centre: (800 / 2, 600 / 2) = (400, 300).
    send(&mut app, Message::ViewportMove(iced::Point::new(400.0, 300.0)));
    assert_eq!(STRUCTURE_RIBBON_WORK.with(|count| count.get()), synced);

    assert_eq!(app.automation_op(r#"{"op":"select","clear":true}"#)["ok"], true);
    for text in ["COLUMN", "0,0", ""] {
        type_line(&mut app, text);
    }
    let columns = objects(&app);
    assert_eq!(columns.len(), 1);
    let home = crate::modules::registry::all_modules().iter()
        .position(|module| module.id() == "draw").expect("the Home tab");
    send(&mut app, Message::RibbonSelectTab(home));
    let hidden = STRUCTURE_RIBBON_WORK.with(|count| count.get());
    select(&mut app, &columns);
    assert_eq!(STRUCTURE_RIBBON_WORK.with(|count| count.get()), hidden);

    select(&mut app, &[]);
    let structure = crate::modules::registry::all_modules().iter()
        .position(|module| module.id() == "structure").expect("the Structure tab");
    send(&mut app, Message::RibbonSelectTab(structure));
    let before = STRUCTURE_RIBBON_WORK.with(|count| count.get());
    select(&mut app, &columns);
    assert!(STRUCTURE_RIBBON_WORK.with(|count| count.get()) > before);
    assert_eq!(panel(&app).handles, columns);
}

#[test]
fn window_selected_columns_and_their_hatches_show_shared_options() {
    let mut app = fresh_app();
    for text in ["COLUMN", "0,0", "6,0", ""] {
        type_line(&mut app, text);
    }
    send(&mut app, Message::CommandInput("ZOOM EXTENTS".to_owned()));
    let columns = objects(&app);
    assert_eq!(columns.len(), 2);
    let selected = app.automation_op(r#"{"op":"select","window":[-1,-1,7,1]}"#);
    assert_eq!(selected["ok"], true);
    // The window selects two INSERTs; their shared definition members are not separate selections.
    assert_eq!(selected["selected"], 2);
    let i = app.active_tab;
    assert_eq!(
        app.tabs[i]
            .scene
            .selected
            .iter()
            .filter(|&&handle| matches!(
                StructRecord::read(doc(&app), handle),
                Ok(Some(StructRecord::Piece {
                    part: PieceKind::ColumnHatch,
                    ..
                }))
            ))
            .count(),
        0
    );
    send(&mut app, Message::Noop);
    let shown = panel(&app);
    let settings = app.tabs[i].column_settings;
    assert_eq!(shown.kind, StructureKind::Column);
    assert!(!shown.creating);
    assert_eq!(shown.handles.len(), columns.len());
    assert!(columns.iter().all(|handle| shown.handles.contains(handle)));
    assert_eq!(shown.width, Some(settings.width_cm));
    assert_eq!(shown.depth, Some(settings.depth_cm));
    assert_eq!(shown.angle, Some(settings.angle_deg));
    assert_eq!(shown.state, Some(settings.state));
}

#[test]
fn selected_thirty_degree_columns_show_an_exact_shared_angle() {
    let mut app = fresh_app();
    for text in ["COLUMN", "0,0", "6,0", ""] {
        type_line(&mut app, text);
    }
    let columns = objects(&app);
    assert_eq!(columns.len(), 2);
    for &column in &columns {
        select(&mut app, &[column]);
        for text in ["ROTATE", "0,0", "30"] {
            type_line(&mut app, text);
        }
    }
    select(&mut app, &columns[..1]);
    assert_eq!(panel(&app).angle, Some(30.0));
    assert_eq!(panel(&app).angle.map(|angle| angle.to_string()).as_deref(), Some("30"));
    select(&mut app, &columns);
    assert_eq!(panel(&app).angle, Some(30.0));
    assert_eq!(panel(&app).angle.map(|angle| angle.to_string()).as_deref(), Some("30"));
}

#[test]
fn a_locked_col_layer_refuses_ribbon_width_for_both_columns_without_undo() {
    let mut app = fresh_app();
    for text in ["COLUMN", "0,0", "6,0", ""] {
        type_line(&mut app, text);
    }
    send(&mut app, Message::CommandInput("LAYER LOCK \"STR COL\"".to_owned()));
    let columns = objects(&app);
    assert_eq!(columns.len(), 2);
    select(&mut app, &columns);
    assert_eq!(panel(&app).handles, columns);
    let shown = panel(&app);
    let i = app.active_tab;
    let before = app.tabs[app.active_tab].scene.document.snapshot_structure();
    let entities = doc(&app).entities().cloned().collect::<Vec<_>>();
    let undo = app.tabs[i].history.undo_stack.len();
    let revision = app.tabs[i].edit_revision;
    let scene_revision = app.tabs[i].scene.entity_revision;
    let selected = app.tabs[i].scene.selected.clone();
    let dirty = app.tabs[i].dirty;
    send(&mut app, Message::StructurePanelDraft(StructureField::Width, "60".to_owned()));
    refused(&mut app, "Layer \"STR COL\" is locked.", |app| {
        app.update(Message::StructurePanelSubmit(StructureField::Width))
    });
    assert_eq!(panel(&app), shown);
    { let tab = app.active_tab; assert!(app.tabs[tab].scene.document.structure_matches(&before)); }
    assert_eq!(doc(&app).entities().cloned().collect::<Vec<_>>(), entities);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    assert_eq!(app.tabs[i].edit_revision, revision);
    assert_eq!(app.tabs[i].scene.entity_revision, scene_revision);
    assert_eq!(app.tabs[i].scene.selected, selected);
    assert_eq!(app.tabs[i].dirty, dirty);
}

#[test]
fn column_width_blur_applies_fifty_and_keeps_depth_focused() {
    use iced::futures::StreamExt;

    type InputState = iced::widget::text_input::State<
        <iced::Renderer as iced::advanced::text::Renderer>::Paragraph,
    >;
    let mut app = fresh_app();
    app.command_line.visible = true;
    type_line(&mut app, "COLUMN");
    send(&mut app, Message::StructurePanelDraft(StructureField::Width, "50".to_owned()));
    let width_id = StructureField::Width.widget_id();
    let depth_id = StructureField::Depth.widget_id();
    let command_id = iced::widget::Id::new(crate::ui::command_line::CMD_INPUT_ID);
    let mut width = InputState::new();
    let mut depth = InputState::new();
    let mut command = InputState::new();
    depth.focus();
    succeeds(&mut app, |app| {
        let task = app.update(Message::PropSyncActive(Some(depth_id.clone())));
        // Apply the returned runtime operations to Iced's actual input states;
        // dropping the task would miss a focus jump back to the command line.
        if let Some(mut stream) = iced_runtime::task::into_stream(task) {
            iced::futures::executor::block_on(async {
                while let Some(action) = stream.next().await {
                    let iced_runtime::Action::Widget(mut operation) = action else {
                        panic!("a blur commit only returns widget operations");
                    };
                    for (id, state) in [
                        (&width_id, &mut width),
                        (&depth_id, &mut depth),
                        (&command_id, &mut command),
                    ] {
                        operation.focusable(Some(id), iced::Rectangle::default(), state);
                    }
                    let _ = operation.finish();
                }
            });
        }
        iced::Task::none()
    });
    assert_eq!(panel(&app).width, Some(50.0));
    assert_eq!(app.tabs[app.active_tab].column_settings.width_cm, 50.0);
    assert!(prompt(&app).contains("Specify centre point"));
    assert!(depth.is_focused());
    assert!(!width.is_focused());
    assert!(!command.is_focused());
}

#[test]
fn styles_pattern_change_reaches_the_running_column_hatch_preview() {
    use crate::structural::style::{Element, HatchKind};

    let mut app = fresh_app();
    type_line(&mut app, "COLUMN");
    let i = app.active_tab;
    // Centre of the 800 x 600 viewport: (800 / 2, 600 / 2) = (400, 300).
    let cursor = iced::Point::new(400.0, 300.0);
    send(&mut app, Message::ViewportMove(cursor));
    let before = app.tabs[i].scene.preview_hatches.first().expect("the column preview").clone();
    assert_eq!(before.name, "ANSI31");
    send(&mut app, Message::StructureStyleElement(Element::ColumnHatch));
    send(&mut app, Message::StructureStyleHatchKind(HatchKind::ColumnContinuous));
    send(&mut app, Message::StructureStylePattern("ANSI37".to_owned()));
    send(&mut app, Message::ViewportMove(cursor));
    let after = app.tabs[i].scene.preview_hatches.first().expect("the restyled column preview");
    assert_eq!(after.name, "ANSI37");
    assert_ne!(format!("{:?}", after.pattern), format!("{:?}", before.pattern));
    assert_eq!(app.tabs[i].active_cmd.as_ref().map(|command| command.name()), Some("COLUMN"));
}

#[test]
fn no_slab_layers_leave_the_outline_toggle_off_without_a_press_message() {
    use crate::structural::style::Element;

    let app = fresh_app();
    assert!(Element::SlabOutline.governed_layers(doc(&app)).is_empty());
    assert!(!app.ribbon.structure_slab_outlines());
    // Styles passes this Option to on_press_maybe: None offers no message.
    assert_eq!(app.ribbon.structure_slab_outlines_state(), None);
}

#[test]
fn hatch_scale_box_applies_expressions_and_refuses_nonpositive_values_unchanged() {
    use crate::structural::style::{Element, HatchKind};

    let mut app = fresh_app();
    for text in ["COLUMN", "0,0", ""] {
        type_line(&mut app, text);
    }
    send(&mut app, Message::StructureStyleElement(Element::ColumnHatch));
    send(&mut app, Message::StructureStyleHatchKind(HatchKind::ColumnContinuous));
    send(&mut app, Message::StructureStyleScaleDraft("2".to_owned()));
    send(&mut app, Message::StructureStyleScaleSubmit);
    assert_eq!(app.ribbon.structure_hatch().1.scale, Some(2.0));
    let i = app.active_tab;
    let undo = app.tabs[i].history.undo_stack.len();
    send(&mut app, Message::StructureStyleScaleDraft("2*0.5".to_owned()));
    send(&mut app, Message::StructureStyleScaleSubmit);
    // 2 * 0.5 = 1; imperial scale 1 in metres is 1 / 25.4 drawing units.
    assert_eq!(app.ribbon.structure_hatch().1.scale, Some(1.0));
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo + 1);
    let hatch = doc(&app).entities().find_map(|entity| match entity {
        EntityType::Hatch(hatch) => Some(hatch),
        _ => None,
    }).expect("the column hatch");
    assert_eq!(hatch.pattern_scale, 1.0 / 25.4);
    let before = app.tabs[app.active_tab].scene.document.snapshot_structure();
    let entities = doc(&app).entities().cloned().collect::<Vec<_>>();
    let undo = app.tabs[i].history.undo_stack.len();
    let revision = app.tabs[i].edit_revision;
    let scene_revision = app.tabs[i].scene.entity_revision;
    let selected = app.tabs[i].scene.selected.clone();
    let dirty = app.tabs[i].dirty;
    for typed in ["0", "-1"] {
        send(&mut app, Message::StructureStyleScaleDraft(typed.to_owned()));
        refused(&mut app, "Scale must be greater than zero.", |app| {
            app.update(Message::StructureStyleScaleSubmit)
        });
        assert_eq!(app.ribbon.structure_hatch().1.scale, Some(1.0));
        { let tab = app.active_tab; assert!(app.tabs[tab].scene.document.structure_matches(&before)); }
        assert_eq!(doc(&app).entities().cloned().collect::<Vec<_>>(), entities);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
        assert_eq!(app.tabs[i].edit_revision, revision);
        assert_eq!(app.tabs[i].scene.entity_revision, scene_revision);
        assert_eq!(app.tabs[i].scene.selected, selected);
        assert_eq!(app.tabs[i].dirty, dirty);
    }
}

#[test]
fn slab_band_and_column_insert_selections_show_their_objects_options() {
    let mut app = fresh_app();
    for text in [
        "COLUMN", "0,0", "", "SLAB", "0,0", "6,0", "6,4", "0,4", "", "",
    ] {
        type_line(&mut app, text);
    }
    let column = doc(&app)
        .entities()
        .find_map(|entity| {
            matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Object(StructKind::Column { .. })))
            )
            .then_some(entity.common().handle)
        })
        .unwrap();
    let (band, slab) = doc(&app)
        .entities()
        .find_map(
            |entity| match StructRecord::from_xdata(&entity.common().extended_data) {
                Ok(Some(StructRecord::Piece {
                    part: PieceKind::SolidBand,
                    parent,
                })) => Some((entity.common().handle, parent)),
                _ => None,
            },
        )
        .unwrap();
    for (selected, object, kind) in [
        (column, column, StructureKind::Column),
        (band, slab, StructureKind::Slab),
    ] {
        select(&mut app, &[selected]);
        assert_eq!(panel(&app).kind, kind);
        assert_eq!(panel(&app).handles, vec![object]);
        assert!(!app.ribbon.hatch_tab_selected());
        assert!(app.ribbon.structure_tab_visible());
    }
}

#[test]
fn styles_follow_tools_and_selection_kinds_and_keep_a_manual_element() {
    use crate::structural::style::Element;

    let mut app = fresh_app();
    type_line(&mut app, "COLUMN");
    assert_eq!(app.ribbon.structure_element(), Element::Column);
    type_line(&mut app, "");
    type_line(&mut app, "BEAM");
    assert_eq!(app.ribbon.structure_element(), Element::DroppedBeam);
    send(&mut app, Message::StructurePanelControl(StructureControl::Kind(BeamKind::Hidden)));
    assert_eq!(app.ribbon.structure_element(), Element::HiddenBeam);
    type_line(&mut app, "");
    for text in ["WALL", "0,0", "0,4", ""] {
        type_line(&mut app, text);
    }
    // WALL starts a new run after Enter; the next command replaces it.
    let _ = app.run_command_line("SLAB");
    for text in ["0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    let wall = objects(&app).into_iter().find(|&handle| matches!(
        StructRecord::read(doc(&app), handle), Ok(Some(StructRecord::Object(StructKind::Wall { .. })))
    )).expect("the wall");
    let slab = objects(&app).into_iter().find(|&handle| matches!(
        StructRecord::read(doc(&app), handle), Ok(Some(StructRecord::Object(StructKind::Slab { .. })))
    )).expect("the slab");
    select(&mut app, &[wall]);
    assert_eq!(app.ribbon.structure_element(), Element::Wall);
    select(&mut app, &[slab]);
    assert_eq!(app.ribbon.structure_element(), Element::SlabOutline);
    send(&mut app, Message::StructureStyleElement(Element::Ribs));
    send(&mut app, Message::Noop);
    set_field(&mut app, StructureField::Thickness, "40");
    assert_eq!(app.ribbon.structure_element(), Element::Ribs);
    select(&mut app, &[wall]);
    assert_eq!(app.ribbon.structure_element(), Element::Wall);
    select(&mut app, &[]);
    type_line(&mut app, "OPENING");
    assert!(app.ribbon.structure_panel().is_none());
    assert_eq!(app.ribbon.structure_element(), Element::Opening);
    // Away from the slab: an opening over it would cut its ribs (S1-H1).
    for text in ["10,10", "11,11", ""] {
        type_line(&mut app, text);
    }
    let opening = objects(&app).into_iter().find(|&handle| matches!(
        StructRecord::read(doc(&app), handle), Ok(Some(StructRecord::Object(StructKind::Opening)))
    )).expect("the opening");
    select(&mut app, &[wall]);
    select(&mut app, &[opening]);
    assert!(app.ribbon.structure_panel().is_none());
    assert_eq!(app.ribbon.structure_element(), Element::Opening);
}

#[test]
fn wall_and_slab_share_thickness_and_column_and_wall_share_state() {
    let mut app = fresh_app();
    for text in ["COLUMN", "0,0", "", "WALL", "0,0", "0,4", ""] {
        type_line(&mut app, text);
    }
    // WALL starts a new run after Enter; the next command replaces it.
    let _ = app.run_command_line("SLAB");
    for text in ["TH", "20", "0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    let find = |kind: StructureKind| objects(&app).into_iter().find(|&handle| {
        matches!(StructRecord::read(doc(&app), handle), Ok(Some(StructRecord::Object(record)))
            if StructurePanel::of(&record).is_some_and(|panel| panel.kind == kind))
    }).expect("the structural object");
    let column = find(StructureKind::Column);
    let wall = find(StructureKind::Wall);
    let slab = find(StructureKind::Slab);
    select(&mut app, &[wall, slab]);
    let shown = panel(&app);
    assert!(shown.has_field(StructureField::Thickness));
    assert_eq!(shown.thickness, None, "different thicknesses stay blank");
    assert!(!shown.has_state());
    set_field(&mut app, StructureField::Thickness, "40");
    for handle in [wall, slab] {
        assert!(matches!(StructRecord::read(doc(&app), handle),
            Ok(Some(StructRecord::Object(StructKind::Wall { thickness_cm: 40.0, .. }
                | StructKind::Slab { thickness_cm: 40.0, .. })))));
    }
    select(&mut app, &[column, wall]);
    let shown = panel(&app);
    assert!(shown.has_state());
    assert!(!shown.has_field(StructureField::Width));
    assert!(!shown.has_field(StructureField::Thickness));
    send(&mut app, Message::StructurePanelControl(StructureControl::State(ColumnState::Planted)));
    for handle in [column, wall] {
        assert!(matches!(StructRecord::read(doc(&app), handle),
            Ok(Some(StructRecord::Object(StructKind::Column { state: ColumnState::Planted, .. }
                | StructKind::Wall { state: ColumnState::Planted, .. })))));
    }
}

#[test]
fn ribbon_flat_sets_the_running_slab_and_edits_a_selected_slab_in_one_undo_step() {
    let mut app = fresh_app();
    type_line(&mut app, "SLAB");
    send(&mut app, Message::StructurePanelControl(StructureControl::Type(SlabType::Flat)));
    assert_eq!(panel(&app).slab_type, Some(SlabType::Flat));
    for text in ["0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    let slab = objects(&app)[0];
    assert!(matches!(StructRecord::read(doc(&app), slab),
        Ok(Some(StructRecord::Object(StructKind::Slab { slab_type: SlabType::Flat, .. })))));
    select(&mut app, &[slab]);
    send(&mut app, Message::StructurePanelControl(StructureControl::Type(SlabType::Solid)));
    let before = StructRecord::read(doc(&app), slab).expect("the slab record");
    let i = app.active_tab;
    let undo = app.tabs[i].history.undo_stack.len();
    send(&mut app, Message::StructurePanelControl(StructureControl::Type(SlabType::Flat)));
    assert_eq!(panel(&app).slab_type, Some(SlabType::Flat));
    assert!(matches!(StructRecord::read(doc(&app), slab),
        Ok(Some(StructRecord::Object(StructKind::Slab { slab_type: SlabType::Flat, .. })))));
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo + 1);
    send(&mut app, Message::Undo);
    assert_eq!(StructRecord::read(doc(&app), slab).expect("the slab record"), before);
}

#[test]
fn selected_column_angle_edits_the_insert_rotation_and_undoes() {
    let mut app = fresh_app();
    for text in ["COLUMN", "0,0", ""] {
        type_line(&mut app, text);
    }
    let column = objects(&app)[0];
    select(&mut app, &[column]);
    assert!(panel(&app).field_editable(StructureField::Angle));
    assert_eq!(panel(&app).field_tooltip(StructureField::Angle), None);
    let i = app.active_tab;
    let before = doc(&app).get_entity(column).unwrap().clone();
    let undo = app.tabs[i].history.undo_stack.len();
    let selected = app.tabs[i].scene.selected.clone();
    set_field(&mut app, StructureField::Angle, "30");
    let Some(EntityType::Insert(insert)) = doc(&app).get_entity(column) else {
        panic!("column INSERT")
    };
    // Thirty degrees is pi/6 radians.
    assert!((insert.rotation - std::f64::consts::PI / 6.0).abs() < 1e-12);
    assert_eq!(panel(&app).angle, Some(30.0));
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo + 1);
    assert_eq!(app.tabs[i].scene.selected, selected);
    send(&mut app, Message::Undo);
    assert_eq!(doc(&app).get_entity(column), Some(&before));
}

#[test]
fn slab_clicks_yield_to_columns_and_beam_bodies_and_ribs_pick_the_slab() {
    use glam::DVec3;
    use iced::{Point, Rectangle, Size};

    let mut app = fresh_app();
    send(&mut app, Message::CommandInput("UCSICON OFF".to_owned()));
    for text in [
        "COLUMN", "0,0", "6,0", "6,4", "0,4", "",
        "BEAM", "0,0", "6,0", "", "",
        "BEAM", "6,0", "6,4", "", "",
        "BEAM", "6,4", "0,4", "", "",
        "BEAM", "0,4", "0,0", "", "",
        "SLAB", "P", "3,2", "",
    ] {
        type_line(&mut app, text);
    }
    send(&mut app, Message::CommandInput("ZOOM EXTENTS".to_owned()));
    let find = |kind: StructureKind| objects(&app).into_iter().find(|&handle| {
        matches!(StructRecord::read(doc(&app), handle), Ok(Some(StructRecord::Object(record)))
            if StructurePanel::of(&record).is_some_and(|panel| panel.kind == kind))
    }).expect("the structural object");
    let column = find(StructureKind::Column);
    let beam = find(StructureKind::Beam);
    let slab = find(StructureKind::Slab);
    let click_at = |app: &mut OpenCADStudio, x, y| {
        select(app, &[]);
        let at = app.tabs[app.active_tab].scene.camera.borrow()
            .project(DVec3::new(x, y, 0.0), Rectangle::with_size(Size::new(800.0, 600.0)))
            .expect("the point is in view");
        send(app, Message::ViewportMove(Point::new(at.x, at.y)));
        send(app, Message::ViewportLeftPress);
        send(app, Message::ViewportLeftRelease);
    };
    for (x, y, target, kind) in [
        (0.0, 0.0, column, StructureKind::Column),
        (3.0, 0.0, beam, StructureKind::Beam),
        (1.0, 2.0, slab, StructureKind::Slab),
    ] {
        click_at(&mut app, x, y);
        assert_eq!(app.tabs[app.active_tab].scene.selected_handles_in_order(), vec![target]);
        assert_eq!(panel(&app).kind, kind);
        assert!(!app.ribbon.hatch_tab_selected());
        assert!(app.ribbon.structure_tab_visible());
    }
    select(&mut app, &[]);
    // The same 6 x 4 m bay translated 10 m in X: 0 + 10 = 10, 6 + 10 = 16.
    for text in ["SLAB", "T", "Solid", "10,0", "16,0", "16,4", "10,4", "", ""] {
        type_line(&mut app, text);
    }
    let free_slab = objects(&app).into_iter().find(|&handle| handle != slab && matches!(
        StructRecord::read(doc(&app), handle), Ok(Some(StructRecord::Object(StructKind::Slab { .. })))
    )).expect("the slab with free edges");
    send(&mut app, Message::CommandInput("ZOOM EXTENTS".to_owned()));
    click_at(&mut app, 16.0, 2.0);
    assert_eq!(app.tabs[app.active_tab].scene.selected_handles_in_order(), vec![free_slab]);
    assert_eq!(panel(&app).kind, StructureKind::Slab);
}

/// The AutoCAD plugin's selection edit (`Headless::structure_selection_control`) takes
/// the panel ExtremeCAD's update gives the ribbon for the selection, and only the rows
/// `options()` draws for it; any other row is refused as the edit refuses a row the
/// selection lacks.
#[test]
fn the_selection_edit_takes_the_ribbon_panel_and_the_rows_it_draws() {
    let mut app = fresh_app();
    for text in ["COLUMN", "0,0", "", "WALL", "0,0", "0,4", ""] {
        type_line(&mut app, text);
    }
    // WALL and BEAM start a new run after Enter; the next command replaces it.
    let _ = app.run_command_line("BEAM");
    for text in ["20,0", "26,0", ""] {
        type_line(&mut app, text);
    }
    let _ = app.run_command_line("SLAB");
    for text in ["TH", "20", "0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    assert!(app.tabs[app.active_tab].active_cmd.is_none(), "no tool runs");
    let find = |kind: StructureKind| objects(&app).into_iter().find(|&handle| {
        matches!(StructRecord::read(doc(&app), handle), Ok(Some(StructRecord::Object(record)))
            if StructurePanel::of(&record).is_some_and(|panel| panel.kind == kind))
    }).expect("the structural object");
    let column = find(StructureKind::Column);
    let beam = find(StructureKind::Beam);
    let wall = find(StructureKind::Wall);
    let slab = find(StructureKind::Slab);
    let controls = [
        ("Width", StructureControl::Field(StructureField::Width, "40".to_owned())),
        ("Depth", StructureControl::Field(StructureField::Depth, "40".to_owned())),
        ("Angle", StructureControl::Field(StructureField::Angle, "30".to_owned())),
        ("Thickness", StructureControl::Field(StructureField::Thickness, "40".to_owned())),
        ("Topping", StructureControl::Field(StructureField::Topping, "10".to_owned())),
        ("Band", StructureControl::Field(StructureField::Band, "40".to_owned())),
        ("State", StructureControl::State(ColumnState::Planted)),
        ("Kind", StructureControl::Kind(BeamKind::Hidden)),
        ("Slab type", StructureControl::Type(SlabType::Solid)),
        ("Justify", StructureControl::Justify(codec::entities::MLineJustification::Top)),
    ];
    // The rows `options()` in ui/ribbon/structure_tab.rs draws for each selection.
    let cases: [(&[Handle], &[&str]); 7] = [
        (&[column], &["Width", "Depth", "Angle", "State"]),
        (&[beam], &["Width", "Depth", "Kind"]),
        (&[wall], &["Thickness", "State"]),
        (&[slab], &["Thickness", "Topping", "Band", "Slab type"]),
        (&[column, wall], &["State"]),
        (&[column, beam], &["Width", "Depth"]),
        (&[wall, slab], &["Thickness"]),
    ];
    for (handles, drawn) in cases {
        select(&mut app, handles);
        let shown = panel(&app);
        for (row, control) in &controls {
            let taken = app.structure_selection_panel_for(control);
            if drawn.contains(row) {
                assert_eq!(taken.as_ref(), Ok(&shown), "{row} of {handles:?}");
            } else {
                assert_eq!(
                    taken,
                    Err(format!("None of the selected objects has a {row} setting.")),
                    "{row} of {handles:?}"
                );
            }
        }
    }
}

// AC3-F feature C: the slab level field.

/// The undo steps so far; a step an edit has begun is finished first (it is pending until the next
/// history operation or sync).
fn undo_steps(app: &mut OpenCADStudio) -> usize {
    let i = app.active_tab;
    app.finish_pending_history(i);
    app.tabs[i].history.undo_stack.len()
}

fn slab_panel_slab(app: &mut OpenCADStudio, points: [&str; 4]) -> Handle {
    let before = objects(app);
    type_line(app, "SLAB");
    for text in points {
        type_line(app, text);
    }
    type_line(app, "");
    type_line(app, "");
    objects(app)
        .into_iter()
        .find(|handle| !before.contains(handle))
        .expect("a new slab")
}

fn level_of(app: &OpenCADStudio, slab: Handle) -> Option<crate::structural::SlabLevel> {
    match StructRecord::read(doc(app), slab) {
        Ok(Some(StructRecord::Object(StructKind::Slab { level, .. }))) => level,
        other => panic!("not a readable slab: {other:?}"),
    }
}

#[test]
fn the_level_field_shows_for_selected_slabs_only_and_commits_a_signed_value_in_one_step() {
    let mut app = fresh_app();
    type_line(&mut app, "SLAB");
    assert!(
        !panel(&app).has_field(StructureField::Level),
        "a new slab has no level: the tool shows no Level field"
    );
    for text in ["0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    let slab = objects(&app)[0];
    assert_eq!(level_of(&app, slab), None, "the SLAB tool draws no level");
    select(&mut app, &[slab]);
    let shown = panel(&app);
    assert!(shown.has_field(StructureField::Level));
    assert_eq!(shown.shown(StructureField::Level), Some(String::new()), "no level shows empty");
    let undo = undo_steps(&mut app);
    set_field(&mut app, StructureField::Level, "-0.30");
    assert_eq!(undo_steps(&mut app), undo + 1, "one undo step");
    assert_eq!(panel(&app).shown(StructureField::Level), Some("-0.30".to_owned()));
    let level = level_of(&app, slab).expect("a level");
    assert_eq!(level.cm, -30.0);
    assert_eq!(level.spot, crate::structural::MarkSpot::Centre);
    set_field(&mut app, StructureField::Level, "+0.15");
    assert_eq!(level_of(&app, slab).expect("a level").cm, 15.0);
    assert_eq!(panel(&app).shown(StructureField::Level), Some("+0.15".to_owned()));
    set_field(&mut app, StructureField::Level, "0");
    assert_eq!(level_of(&app, slab), None);
    assert_eq!(panel(&app).shown(StructureField::Level), Some(String::new()));
    send(&mut app, Message::Undo);
    assert_eq!(level_of(&app, slab).expect("a level").cm, 15.0);
}

#[test]
fn the_level_field_is_blank_for_slabs_that_differ_and_hidden_with_other_elements() {
    let mut app = fresh_app();
    let a = slab_panel_slab(&mut app, ["0,0", "6,0", "6,4", "0,4"]);
    let b = slab_panel_slab(&mut app, ["10,0", "16,0", "16,4", "10,4"]);
    select(&mut app, &[a]);
    set_field(&mut app, StructureField::Level, "-0.30");
    select(&mut app, &[a, b]);
    assert_eq!(panel(&app).shown(StructureField::Level), None, "different levels stay blank");
    set_field(&mut app, StructureField::Level, "-0.45");
    for slab in [a, b] {
        assert_eq!(level_of(&app, slab).expect("a level").cm, -45.0);
    }
    assert_eq!(panel(&app).shown(StructureField::Level), Some("-0.45".to_owned()), "a shared level shows");
    // A wall with the slabs: no slab-only field.
    for text in ["WALL", "25", "20,0", "20,4", "", ""] {
        type_line(&mut app, text);
    }
    let wall = objects(&app)
        .into_iter()
        .find(|&handle| matches!(StructRecord::read(doc(&app), handle),
            Ok(Some(StructRecord::Object(StructKind::Wall { .. })))))
        .expect("the wall");
    select(&mut app, &[a, wall]);
    assert!(!panel(&app).has_field(StructureField::Level));
}

#[test]
fn a_level_out_of_range_or_not_a_number_is_refused_and_changes_nothing() {
    let mut app = fresh_app();
    let slab = slab_panel_slab(&mut app, ["0,0", "6,0", "6,4", "0,4"]);
    select(&mut app, &[slab]);
    set_field(&mut app, StructureField::Level, "-0.30");
    let before = by_handle(&app);
    let undo = undo_steps(&mut app);
    for (typed, reason) in [
        ("11", "from -10 to 10"),
        ("-10.01", "from -10 to 10"),
        ("abc", "metres"),
    ] {
        send(&mut app, Message::StructurePanelDraft(StructureField::Level, typed.to_owned()));
        refused(&mut app, reason, |app| app.update(Message::StructurePanelSubmit(StructureField::Level)));
        assert_eq!(by_handle(&app), before, "{typed}");
        assert_eq!(undo_steps(&mut app), undo, "{typed}");
    }
}

// AC3-F feature F7: the topping of a hollow slab.

/// The texts of the slab's mark, in the order of its block: the total thickness, the topping and the
/// rib depth of a hollow slab (millimetres), or the one thickness of a solid or flat one.
fn mark_texts(app: &OpenCADStudio, slab: Handle) -> Vec<String> {
    doc(app)
        .entities()
        .find_map(|entity| match entity {
            EntityType::Insert(insert)
                if matches!(StructRecord::read(doc(app), insert.common.handle),
                    Ok(Some(StructRecord::Piece { part: PieceKind::SlabMark, parent })) if parent == slab) =>
            {
                Some(insert.attributes.iter().map(|attribute| attribute.value.clone()).collect())
            }
            _ => None,
        })
        .expect("the slab mark")
}

/// The type, thickness and topping of the slab record.
fn sizes_of(app: &OpenCADStudio, slab: Handle) -> (SlabType, f64, f64) {
    match StructRecord::read(doc(app), slab) {
        Ok(Some(StructRecord::Object(StructKind::Slab { slab_type, thickness_cm, topping_cm, .. }))) => {
            (slab_type, thickness_cm, topping_cm)
        }
        other => panic!("not a readable slab: {other:?}"),
    }
}

#[test]
fn the_topping_field_is_the_hollow_slabs_in_the_tool_and_in_the_selection() {
    let mut app = fresh_app();
    type_line(&mut app, "SLAB");
    let shown = panel(&app);
    assert!(shown.has_field(StructureField::Topping), "the tool starts as hollow X");
    assert_eq!(shown.topping, Some(7.0));
    assert_eq!(shown.shown(StructureField::Topping), Some("7".to_owned()));
    for slab_type in [SlabType::Solid, SlabType::Flat] {
        send(&mut app, Message::StructurePanelControl(StructureControl::Type(slab_type)));
        assert!(!panel(&app).has_field(StructureField::Topping), "{slab_type:?}");
    }
    for slab_type in [SlabType::HollowY, SlabType::HollowXY, SlabType::HollowX] {
        send(&mut app, Message::StructurePanelControl(StructureControl::Type(slab_type)));
        assert!(panel(&app).has_field(StructureField::Topping), "{slab_type:?}");
        assert_eq!(panel(&app).topping, Some(7.0), "{slab_type:?}");
    }
    for text in ["0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    let hollow = objects(&app)[0];
    // The next slab is a solid one: the type is set while the tool runs.
    type_line(&mut app, "SLAB");
    send(&mut app, Message::StructurePanelControl(StructureControl::Type(SlabType::Solid)));
    for text in ["10,0", "16,0", "16,4", "10,4", "", ""] {
        type_line(&mut app, text);
    }
    let solid = objects(&app).into_iter().find(|&handle| handle != hollow).expect("the solid slab");
    assert_eq!(sizes_of(&app, solid).0, SlabType::Solid);
    for text in ["WALL", "25", "30,0", "30,4", "", ""] {
        type_line(&mut app, text);
    }
    let wall = objects(&app)
        .into_iter()
        .find(|&handle| matches!(StructRecord::read(doc(&app), handle),
            Ok(Some(StructRecord::Object(StructKind::Wall { .. })))))
        .expect("the wall");
    select(&mut app, &[hollow]);
    assert!(panel(&app).has_field(StructureField::Topping));
    assert_eq!(panel(&app).shown(StructureField::Topping), Some("7".to_owned()));
    for other in [&[solid][..], &[hollow, solid], &[hollow, wall]] {
        select(&mut app, other);
        assert!(!panel(&app).has_field(StructureField::Topping), "{other:?}");
    }
    // Two hollow slabs of different toppings show it blank; one value sets both.
    let second = slab_panel_slab(&mut app, ["40,0", "46,0", "46,4", "40,4"]);
    assert_eq!(sizes_of(&app, second).0, SlabType::Solid, "the tool kept the type it had");
    select(&mut app, &[second]);
    send(&mut app, Message::StructurePanelControl(StructureControl::Type(SlabType::HollowX)));
    select(&mut app, &[hollow]);
    set_field(&mut app, StructureField::Topping, "10");
    select(&mut app, &[hollow, second]);
    assert!(panel(&app).has_field(StructureField::Topping));
    assert_eq!(panel(&app).shown(StructureField::Topping), None, "different toppings stay blank");
    set_field(&mut app, StructureField::Topping, "12");
    for slab in [hollow, second] {
        assert_eq!(sizes_of(&app, slab).2, 12.0);
    }
    assert_eq!(panel(&app).shown(StructureField::Topping), Some("12".to_owned()));
}

#[test]
fn a_topping_edit_of_a_selected_slab_is_one_undo_step_and_the_mark_follows_it() {
    let mut app = fresh_app();
    let slab = slab_panel_slab(&mut app, ["0,0", "6,0", "6,4", "0,4"]);
    select(&mut app, &[slab]);
    assert_eq!(mark_texts(&app, slab), ["250", "70", "180"]);
    assert_eq!(sizes_of(&app, slab), (SlabType::HollowX, 25.0, 7.0));
    let undo = undo_steps(&mut app);
    set_field(&mut app, StructureField::Topping, "10");
    assert_eq!(undo_steps(&mut app), undo + 1, "one undo step for the palette edit");
    assert_eq!(sizes_of(&app, slab), (SlabType::HollowX, 25.0, 10.0));
    assert_eq!(mark_texts(&app, slab), ["250", "100", "150"], "total, topping and rib depth in mm");
    assert_eq!(panel(&app).shown(StructureField::Topping), Some("10".to_owned()));
    set_field(&mut app, StructureField::Thickness, "32");
    assert_eq!(undo_steps(&mut app), undo + 2);
    assert_eq!(mark_texts(&app, slab), ["320", "100", "220"]);
    // The refusals say why and change nothing: no record, no mark, no undo step.
    let before = by_handle(&app);
    for (field, typed, reason) in [
        (StructureField::Topping, "32", "must be less than the slab thickness 32 cm"),
        (StructureField::Topping, "40", "must be less than the slab thickness 32 cm"),
        (StructureField::Topping, "0", "more than 0"),
        (StructureField::Topping, "-3", "more than 0"),
        (StructureField::Topping, "abc", "is not a number"),
        (StructureField::Thickness, "10", "must be less than the slab thickness 10 cm"),
        (StructureField::Thickness, "9", "must be less than the slab thickness 9 cm"),
    ] {
        send(&mut app, Message::StructurePanelDraft(field, typed.to_owned()));
        refused(&mut app, reason, |app| app.update(Message::StructurePanelSubmit(field)));
        assert_eq!(by_handle(&app), before, "{typed}");
        assert_eq!(undo_steps(&mut app), undo + 2, "{typed}");
    }
    send(&mut app, Message::Undo);
    assert_eq!(mark_texts(&app, slab), ["250", "100", "150"]);
    send(&mut app, Message::Undo);
    assert_eq!(mark_texts(&app, slab), ["250", "70", "180"]);
    assert_eq!(sizes_of(&app, slab), (SlabType::HollowX, 25.0, 7.0));
}

#[test]
fn a_slab_turned_solid_keeps_its_topping_as_data_and_turning_it_hollow_again_can_be_refused() {
    let mut app = fresh_app();
    let slab = slab_panel_slab(&mut app, ["0,0", "6,0", "6,4", "0,4"]);
    select(&mut app, &[slab]);
    set_field(&mut app, StructureField::Topping, "10");
    send(&mut app, Message::StructurePanelControl(StructureControl::Type(SlabType::Solid)));
    assert!(!panel(&app).has_field(StructureField::Topping));
    assert_eq!(mark_texts(&app, slab), ["250"], "a solid slab's mark is the one circle with its thickness");
    assert_eq!(sizes_of(&app, slab), (SlabType::Solid, 25.0, 10.0), "the topping stays stored");
    send(&mut app, Message::StructurePanelControl(StructureControl::Type(SlabType::HollowXY)));
    assert_eq!(mark_texts(&app, slab), ["250", "100", "150"]);
    // Solid again, thinner than the stored topping: hollow is refused with the reason and the slab stays.
    send(&mut app, Message::StructurePanelControl(StructureControl::Type(SlabType::Solid)));
    set_field(&mut app, StructureField::Thickness, "8");
    let before = by_handle(&app);
    let undo = undo_steps(&mut app);
    refused(&mut app, "must be less than the slab thickness 8 cm", |app| {
        app.update(Message::StructurePanelControl(StructureControl::Type(SlabType::HollowY)))
    });
    assert_eq!(by_handle(&app), before);
    assert_eq!(undo_steps(&mut app), undo);
    assert_eq!(sizes_of(&app, slab), (SlabType::Solid, 8.0, 10.0));
}

#[test]
fn the_topping_field_of_the_slab_tool_sets_the_next_slab_and_refuses_what_is_not_under_the_thickness() {
    let mut app = fresh_app();
    type_line(&mut app, "SLAB");
    set_field(&mut app, StructureField::Topping, "10");
    assert_eq!(panel(&app).topping, Some(10.0));
    assert_eq!(app.tabs[app.active_tab].slab_settings.topping_cm, 10.0);
    // A topping not under the thickness (25 cm), not over 0 or not a number is refused with its
    // reason on the command line (the palette footer shows it) and the tool keeps the value it had.
    for (typed, reason) in [
        ("25", "must be less than the slab thickness 25 cm"),
        ("0", "more than 0"),
        ("abc", "must be a number"),
    ] {
        send(&mut app, Message::StructurePanelDraft(StructureField::Topping, typed.to_owned()));
        refused(&mut app, reason, |app| {
            app.update(Message::StructurePanelSubmit(StructureField::Topping))
        });
        assert_eq!(panel(&app).topping, Some(10.0), "{typed}");
        assert_eq!(app.tabs[app.active_tab].slab_settings.topping_cm, 10.0, "{typed}");
    }
    send(&mut app, Message::StructurePanelDraft(StructureField::Thickness, "10".to_owned()));
    refused(&mut app, "must be less than the slab thickness 10 cm", |app| {
        app.update(Message::StructurePanelSubmit(StructureField::Thickness))
    });
    assert_eq!(panel(&app).thickness, Some(25.0));
    for text in ["0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    let slab = objects(&app)[0];
    assert_eq!(sizes_of(&app, slab), (SlabType::HollowX, 25.0, 10.0));
    assert_eq!(mark_texts(&app, slab), ["250", "100", "150"]);
}
