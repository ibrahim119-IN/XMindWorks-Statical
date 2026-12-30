use super::*;
use crate::app::test_outcome::{refused, reply_ok, succeeds};
use codec::entities::Hatch;
use codec::{CadDocument, DxfVersion};

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    reply_ok(&app.automation_op(r#"{"op":"new"}"#));
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = 6;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app
}

fn send(app: &mut OpenCADStudio, message: Message) {
    succeeds(app, |app| app.update(message));
}

fn type_line(app: &mut OpenCADStudio, text: &str) {
    send(app, Message::CommandInput(text.to_owned()));
    send(app, Message::CommandSubmit);
}

fn doc(app: &OpenCADStudio) -> &CadDocument {
    &app.tabs[app.active_tab].scene.document
}

fn layer<'a>(app: &'a OpenCADStudio, name: &str) -> &'a codec::tables::Layer {
    doc(app)
        .layers
        .get(name)
        .expect("the structural layer exists")
}

fn draw_column(app: &mut OpenCADStudio, state: &str, at: &str) -> Handle {
    type_line(app, "COLUMN");
    type_line(app, "30x70");
    type_line(app, "S");
    type_line(app, state);
    type_line(app, at);
    type_line(app, "");
    doc(app)
        .entities()
        .filter_map(|entity| {
            matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Object(StructKind::Column { .. })))
            )
            .then_some(entity.common().handle)
        })
        .max_by_key(|handle| handle.value())
        .expect("a column was drawn")
}

fn draw_beam(app: &mut OpenCADStudio, section: &str, kind: &str, points: &[&str]) {
    type_line(app, "BEAM");
    type_line(app, section);
    type_line(app, "K");
    type_line(app, kind);
    for point in points {
        type_line(app, point);
    }
    type_line(app, "");
    type_line(app, "");
}

fn draw_bay(app: &mut OpenCADStudio) {
    draw_beam(app, "30x70", "D", &["0,0", "6,0"]);
    draw_beam(app, "30x70", "D", &["6,0", "6,4"]);
    draw_beam(app, "30x70", "D", &["6,4", "0,4"]);
    draw_beam(app, "30x70", "D", &["0,4", "0,0"]);
}

fn draw_slab(app: &mut OpenCADStudio, kind: &str) {
    type_line(app, "SLAB");
    type_line(app, "T");
    type_line(app, kind);
    for point in ["0,0", "6,0", "6,4", "0,4"] {
        type_line(app, point);
    }
    type_line(app, "");
    type_line(app, "");
}

fn hatch(app: &OpenCADStudio, parent: Handle) -> (Handle, Hatch) {
    if matches!(doc(app).get_entity(parent), Some(EntityType::Insert(_))) {
        return crate::modules::structure::column::test_support::hatch(doc(app), parent);
    }
    doc(app).entities().find_map(|entity| {
        let EntityType::Hatch(hatch) = entity else { return None };
        matches!(StructRecord::from_xdata(&hatch.common.extended_data),
            Ok(Some(StructRecord::Piece { parent: owner, part: PieceKind::ColumnHatch })) if owner == parent)
            .then(|| (hatch.common.handle, hatch.clone()))
    }).expect("the wall has its hatch piece")
}

#[test]
fn new_structural_layers_take_the_builtin_looks() {
    let mut app = fresh_app();
    draw_column(&mut app, "Continuous", "0,0");
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "H", &["0,0", "6,4"]);
    // Off the bay: a wall on a beam's line would export as that beam's piece.
    type_line(&mut app, "WALL");
    type_line(&mut app, "25");
    type_line(&mut app, "8,0");
    type_line(&mut app, "8,4");
    type_line(&mut app, "");
    type_line(&mut app, "");
    draw_slab(&mut app, "X");
    type_line(&mut app, "OPENING");
    type_line(&mut app, "0,0");
    type_line(&mut app, "2,1");
    type_line(&mut app, "");

    for (name, color) in [
        ("STR COL", 30),
        ("STR COL HATCH", 8),
        ("STR B 30x70", 3),
        ("STR HB 30x70", 6),
        ("STR WALL 25", 25),
        ("STR WALL OUTLINE", 4),
        ("STR X-DIR", 253),
        ("STR SOLID BAND", 4),
        ("STR RIBS", 8),
        ("STR SLAB-MARK", 3),
        ("STR OPENING", 1),
    ] {
        let layer = layer(&app, name);
        assert_eq!(layer.color, Color::Index(color), "{name}");
        assert!(
            layer
                .line_type
                .eq_ignore_ascii_case(if name == "STR SOLID BAND" {
                    "DASHED2"
                } else {
                    "Continuous"
                }),
            "{name}"
        );
        assert_eq!(
            layer.line_weight,
            if name == "STR RIBS" {
                LineWeight::W0_13
            } else {
                LineWeight::Default
            },
            "{name}"
        );
    }
    assert!(doc(&app).line_types.contains("DASHED2"));
    assert!(!layer(&app, "STR X-DIR").is_plottable);

    for entity in doc(&app).entities() {
        let Some(record) = StructRecord::from_xdata(&entity.common().extended_data)
            .expect("the drawing's structural records are readable")
        else {
            continue;
        };
        let expected = match record {
            StructRecord::Object(StructKind::Column { .. } | StructKind::ColumnGroup) => "STR COL",
            StructRecord::Object(StructKind::Beam {
                kind: structural::BeamKind::Dropped,
                ..
            }) => "STR B 30x70",
            StructRecord::Object(StructKind::Beam {
                kind: structural::BeamKind::Hidden,
                ..
            }) => "STR HB 30x70",
            StructRecord::Object(StructKind::Beam {
                kind: structural::BeamKind::RibUnderWall,
                ..
            }) => "STR RIP 30x70",
            StructRecord::Object(StructKind::Beam {
                kind: structural::BeamKind::Inverted,
                ..
            }) => "STR IB 30x70",
            StructRecord::Object(StructKind::Beam {
                kind: structural::BeamKind::Strap,
                ..
            }) => "STR SB 30x70",
            StructRecord::Object(StructKind::Wall { .. }) => "STR WALL 25",
            StructRecord::Object(StructKind::Slab { .. }) => "STR X-DIR",
            StructRecord::Object(StructKind::Opening) => "STR OPENING",
            StructRecord::Object(StructKind::Footing { .. }) => "STR FTG",
            StructRecord::Piece { part, .. } => match part {
                PieceKind::ColumnHatch => "STR COL HATCH",
                PieceKind::SolidBand => "STR SOLID BAND",
                PieceKind::Ribs => "STR RIBS",
                PieceKind::SlabMark => "STR SLAB-MARK",
                PieceKind::RibMark => "STR SLAB-MARK",
                PieceKind::OpeningDiagonal => "STR OPENING",
                PieceKind::WallOutline => "STR WALL OUTLINE",
                PieceKind::ColumnMark => "STR COL LABEL",
                PieceKind::BeamMark => "STR BEAM LABEL",
                PieceKind::WallMark => "STR WALL LABEL",
                PieceKind::SlabLevelMark => "STR SLAB LEVEL",
                PieceKind::SlabSunk => "STR SLAB SUNK",
                PieceKind::SlabArea => "STR SLAB AREA",
                PieceKind::FootingPc => "STR FTG PC",
                PieceKind::FootingName | PieceKind::FootingDepth | PieceKind::FootingLevel => {
                    "STR FTG MARK"
                }
                PieceKind::FootingArea => "STR FTG AREA",
            },
        };
        assert_eq!(entity.common().layer, expected);
    }

    let path = std::env::temp_dir().join(format!(
        "tyrex_etabs_{}_structural_layers.dxf",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    type_line(&mut app, &format!("ETABSOUT {}", path.display()));
    let bytes = std::fs::read(&path).expect("ETABSOUT wrote the DXF");
    let exported = crate::io::load_bytes("etabs.dxf", bytes).expect("the export reloads");
    let _ = std::fs::remove_file(&path);
    let layers: std::collections::BTreeSet<_> = exported
        .model_space_entities()
        .filter(|entity| matches!(entity, EntityType::Line(_) | EntityType::LwPolyline(_)))
        .map(|entity| entity.common().layer.as_str())
        .collect();
    assert_eq!(
        layers,
        [
            "DXF Col",
            "DXF B 30x70",
            "DXF HB 30x70",
            "DXF Wall 25",
            "DXF X-DIR",
            "DXF Opening",
        ]
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
    );
}

/// The wall label layer is created like the beam label layer: neither takes an element's
/// look, so the two come out the same, and neither takes the wall colour that "STR WALL "
/// layers have.
#[test]
fn a_created_wall_label_layer_looks_like_the_beam_label_layer_and_not_like_a_wall() {
    let mut app = fresh_app();
    let i = app.active_tab;
    send(
        &mut app,
        Message::StructuralStyleColor(Element::Wall, Color::Index(1)),
    );
    for name in ["STR BEAM LABEL", "STR WALL LABEL", "STR WALL 25"] {
        assert!(
            structural::ensure_piece_layer(&mut app.tabs[i].scene, name).unwrap(),
            "{name} is created"
        );
    }
    let beam = layer(&app, "STR BEAM LABEL").clone();
    let label = layer(&app, "STR WALL LABEL").clone();
    assert_eq!(label.color, beam.color);
    assert_eq!(label.line_type, beam.line_type);
    assert_eq!(label.line_weight, beam.line_weight);
    // The wall layer next to it did take the wall colour set above.
    assert_eq!(layer(&app, "STR WALL 25").color, Color::Index(1));
    assert_ne!(label.color, Color::Index(1));
}

#[test]
fn ribs_color_from_styles_recolors_the_str_ribs_hatch() {
    let mut app = fresh_app();
    draw_bay(&mut app);
    draw_slab(&mut app, "X");
    send(&mut app, Message::StructureStyleElement(Element::Ribs));
    send(
        &mut app,
        Message::StructuralStyleColor(Element::Ribs, Color::Index(5)),
    );
    let ribs = rib_hatches(&app);
    assert!(!ribs.is_empty());
    for (_, hatch) in ribs {
        assert_eq!(hatch.common.layer, "STR RIBS");
        assert_eq!(hatch.common.color, Color::ByLayer);
        assert_eq!(layer(&app, &hatch.common.layer).color, Color::Index(5));
    }
}

#[test]
fn strselect_replaces_selection_with_structural_entities_and_respects_off_layers() {
    let mut app = fresh_app();
    // Beside the 6 m bay: x=6+4=10 to x=10+2=12.
    for text in ["LINE", "10,0", "12,0", "", "CIRCLE", "10,3", "1"] {
        type_line(&mut app, text);
    }
    draw_column(&mut app, "Continuous", "0,0");
    draw_bay(&mut app);
    for text in ["WALL", "25", "0,0", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    draw_slab(&mut app, "X");
    // The bay ends at x=6; x=6+2=8 to x=6+3=9 keeps this opening outside it.
    for text in ["OPENING", "8,0", "9,1", ""] {
        type_line(&mut app, text);
    }
    let i = app.active_tab;
    let structural: rustc_hash::FxHashSet<_> = doc(&app)
        .entities()
        .filter_map(|entity| {
            StructRecord::from_xdata(&entity.common().extended_data)
                .unwrap()
                .map(|_| entity.common().handle)
        })
        .collect();
    let opening: Vec<_> = doc(&app)
        .entities()
        .filter_map(|entity| {
            matches!(
                StructRecord::from_xdata(&entity.common().extended_data).unwrap(),
                Some(StructRecord::Object(StructKind::Opening))
                    | Some(StructRecord::Piece { part: PieceKind::OpeningDiagonal, .. })
            )
            .then_some(entity.common().handle)
        })
        .collect();
    assert!(!opening.is_empty());
    type_line(&mut app, "SELECTALL");
    assert!(app.tabs[i].scene.selected.len() > structural.len());
    let undo = app.tabs[i].history.undo_stack.len();
    let revision = app.tabs[i].edit_revision;
    let scene_revision = app.tabs[i].scene.entity_revision;
    type_line(&mut app, "STRSELECT");
    assert_eq!(app.tabs[i].scene.selected, structural);
    assert!(app.command_line.history_plain_text().contains(&format!(
        "STRSELECT: {} structural objects selected.",
        structural.len()
    )));
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    assert_eq!(app.tabs[i].edit_revision, revision);
    assert_eq!(app.tabs[i].scene.entity_revision, scene_revision);
    send(&mut app, Message::Undo);
    assert!(opening.iter().all(|handle| doc(&app).get_entity(*handle).is_none()));
    send(&mut app, Message::Redo);
    assert!(opening.iter().all(|handle| doc(&app).get_entity(*handle).is_some()));

    type_line(&mut app, "LAYER OFF \"STR COL\"");
    type_line(&mut app, "LAYER OFF \"STR COL HATCH\"");
    let visible = structural
        .iter()
        .copied()
        .filter(|handle| {
            let layer = &doc(&app).get_entity(*handle).unwrap().common().layer;
            layer != "STR COL" && layer != "STR COL HATCH"
        })
        .collect::<rustc_hash::FxHashSet<_>>();
    assert!(visible.len() < structural.len());
    let undo = app.tabs[i].history.undo_stack.len();
    type_line(&mut app, "STRSELECT");
    assert_eq!(app.tabs[i].scene.selected, visible);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
}

#[test]
fn strselect_without_structure_keeps_the_selection_and_history() {
    let mut app = fresh_app();
    for text in ["LINE", "10,0", "12,0", "", "CIRCLE", "10,3", "1", "SELECTALL"] {
        type_line(&mut app, text);
    }
    let i = app.active_tab;
    let selected = app.tabs[i].scene.selected.clone();
    assert!(!selected.is_empty());
    let undo = app.tabs[i].history.undo_stack.len();
    type_line(&mut app, "STRSELECT");
    assert!(app.command_line.history_plain_text().contains(
        "STRSELECT: no selectable structural objects in this space."
    ));
    assert_eq!(app.tabs[i].scene.selected, selected);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
}

#[test]
fn slab_mark_style_governs_the_new_layer_and_leaves_the_legacy_layer_alone() {
    let mut app = fresh_app();
    let i = app.active_tab;
    app.tabs[i].scene.ensure_layer("SLAB-MARK");
    let legacy = layer(&app, "SLAB-MARK").clone();
    draw_slab(&mut app, "Solid");
    assert_eq!(layer(&app, "STR SLAB-MARK").color, Color::Index(3));
    send(&mut app, Message::StructuralStyleColor(Element::SlabMark, Color::Index(5)));
    assert_eq!(layer(&app, "STR SLAB-MARK").color, Color::Index(5));
    assert_eq!(layer(&app, "SLAB-MARK"), &legacy);
}

#[test]
fn a_beam_color_changes_only_governed_dropped_beam_layers_and_undoes() {
    let mut app = fresh_app();
    draw_beam(&mut app, "30x70", "D", &["0,0", "6,0"]);
    draw_beam(&mut app, "40x80", "D", &["0,4", "6,4"]);
    draw_beam(&mut app, "30x70", "H", &["0,0", "0,4"]);
    let i = app.active_tab;
    app.tabs[i].scene.ensure_layer("STR B 99x99");
    let user = layer(&app, "STR B 99x99").clone();
    let before = app.tabs[i].history.undo_stack.len();
    send(
        &mut app,
        Message::StructuralStyleColor(Element::DroppedBeam, Color::Index(5)),
    );
    assert_eq!(app.tabs[i].history.undo_stack.len(), before + 1);
    for name in ["STR B 30x70", "STR B 40x80"] {
        assert_eq!(layer(&app, name).color, Color::Index(5));
    }
    assert_eq!(layer(&app, "STR HB 30x70").color, Color::Index(6));
    assert_eq!(layer(&app, "STR B 99x99"), &user);
    send(&mut app, Message::Undo);
    for name in ["STR B 30x70", "STR B 40x80"] {
        assert_eq!(layer(&app, name).color, Color::Index(3));
    }
    assert_eq!(
        app.tabs[i]
            .scene
            .structural_style()
            .unwrap()
            .layer(Element::DroppedBeam)
            .color,
        Color::Index(3)
    );
}

#[test]
fn a_column_hatch_style_regenerates_its_associative_piece_and_undoes() {
    let mut app = fresh_app();
    let continuous = draw_column(&mut app, "Continuous", "0,0");
    let stopped = draw_column(&mut app, "Stopped", "6,0");
    let (piece, before) = hatch(&app, continuous);
    let stopped_before = hatch(&app, stopped);
    let outline = doc(&app).get_entity(continuous).cloned().unwrap();
    let i = app.active_tab;
    let undo_before = app.tabs[i].history.undo_stack.len();
    send(
        &mut app,
        Message::StructuralStyleHatch(HatchKind::ColumnContinuous, "ANSI37".to_owned(), Some(2.0)),
    );
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);
    let (after_piece, after) = hatch(&app, continuous);
    assert_eq!(after_piece, piece);
    assert_eq!(after.pattern.name, "ANSI37");
    // Imperial scale 2 in a metre drawing is 2 * 1 / 25.4 drawing units.
    assert_eq!(after.pattern_scale, 2.0 / 25.4);
    assert!(after.is_associative);
    assert!(after.paths.iter().all(|path| path.boundary_handles
        == vec![
            crate::modules::structure::column::test_support::outline_handle(doc(&app), continuous)
        ]));
    assert_eq!(StructRecord::read(doc(&app), piece).unwrap(), None);
    assert_eq!(hatch(&app, stopped), stopped_before);
    assert_eq!(doc(&app).get_entity(continuous).unwrap(), &outline);
    send(&mut app, Message::Undo);
    assert_eq!(hatch(&app, continuous), (piece, before));
    assert_eq!(
        app.tabs[i]
            .scene
            .structural_style()
            .unwrap()
            .hatch(HatchKind::ColumnContinuous)
            .pattern,
        "ANSI31"
    );
}

#[test]
fn unknown_patterns_and_linetypes_refuse_without_a_change_or_undo_step() {
    let mut app = fresh_app();
    draw_column(&mut app, "Continuous", "0,0");
    let i = app.active_tab;
    let before = app.tabs[i].scene.document.snapshot_structure();
    let entities = doc(&app).entities().cloned().collect::<Vec<_>>();
    let undo_before = app.tabs[i].history.undo_stack.len();
    let revision = app.tabs[i].edit_revision;
    let scene_revision = app.tabs[i].scene.entity_revision;
    let selected = app.tabs[i].scene.selected.clone();
    let dirty = app.tabs[i].dirty;
    for (message, expected) in [
        (
            Message::StructuralStyleHatch(
                HatchKind::ColumnContinuous,
                "UNKNOWN_PATTERN".to_owned(),
                Some(2.0),
            ),
            "Unknown hatch pattern",
        ),
        (
            Message::StructuralStyleLinetype(Element::Column, "UNKNOWN_LINETYPE".to_owned()),
            "not loaded",
        ),
    ] {
        refused(&mut app, expected, |app| app.update(message));
        assert!(app.tabs[i].scene.document.structure_matches(&before));
        assert_eq!(doc(&app).entities().cloned().collect::<Vec<_>>(), entities);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
        assert_eq!(app.tabs[i].edit_revision, revision);
        assert_eq!(app.tabs[i].scene.entity_revision, scene_revision);
        assert_eq!(app.tabs[i].scene.selected, selected);
        assert_eq!(app.tabs[i].dirty, dirty);
    }
}

#[test]
fn drawing_styles_survive_dxf_and_dwg_save_and_open() {
    let mut app = fresh_app();
    let column = draw_column(&mut app, "Continuous", "0,0");
    send(
        &mut app,
        Message::StructuralStyleColor(Element::Column, Color::Index(5)),
    );
    send(
        &mut app,
        Message::StructuralStyleLinetype(Element::Column, "DASHED2".to_owned()),
    );
    send(
        &mut app,
        Message::StructuralStyleLineweight(Element::Column, LineWeight::W0_13),
    );
    send(
        &mut app,
        Message::StructuralStyleHatch(HatchKind::ColumnContinuous, "ANSI37".to_owned(), Some(2.0)),
    );
    let expected = app.tabs[app.active_tab].scene.structural_style().unwrap();
    for extension in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(doc(&app), extension, DxfVersion::AC1032)
            .expect("save drawing");
        let loaded =
            crate::io::load_bytes(&format!("style.{extension}"), bytes).expect("open drawing");
        assert_eq!(
            StructStyle::read(&loaded, StructStyle::builtin()).unwrap(),
            expected,
            "{extension}"
        );
        let layer = loaded.layers.get("STR COL").unwrap();
        assert_eq!(layer.color, Color::Index(5));
        assert_eq!(layer.line_type, "DASHED2");
        assert_eq!(layer.line_weight, LineWeight::W0_13);
        assert!(loaded.line_types.contains("DASHED2"));
        assert!(loaded.entities().any(|entity| matches!(entity,
            EntityType::Hatch(hatch) if hatch.pattern.name == "ANSI37"
                && hatch.is_associative && hatch.paths.iter().any(|path| path.boundary_handles.contains(&crate::modules::structure::column::test_support::outline_handle(&loaded, column))))));
    }
}

#[test]
fn a_saved_user_default_controls_a_new_drawing_and_reset() {
    let mut app = fresh_app();
    draw_column(&mut app, "Continuous", "0,0");
    send(
        &mut app,
        Message::StructuralStyleColor(Element::Column, Color::Index(5)),
    );
    send(&mut app, Message::StructuralStyleSaveDefault);
    let config = serde_json::to_value(app.current_config()).unwrap();
    assert!(config.get("structural_style").is_some());
    let mut reopened = fresh_app();
    reopened.apply_config(serde_json::from_value(config).unwrap());
    reply_ok(&reopened.automation_op(r#"{"op":"new"}"#));
    let i = reopened.active_tab;
    reopened.tabs[i].scene.document.header.insertion_units = 6;
    draw_column(&mut reopened, "Continuous", "0,0");
    assert_eq!(layer(&reopened, "STR COL").color, Color::Index(5));
    send(
        &mut reopened,
        Message::StructuralStyleColor(Element::Column, Color::Index(30)),
    );
    let undo_before = reopened.tabs[i].history.undo_stack.len();
    send(&mut reopened, Message::StructuralStyleReset);
    assert_eq!(reopened.tabs[i].history.undo_stack.len(), undo_before + 1);
    assert_eq!(layer(&reopened, "STR COL").color, Color::Index(5));
    send(&mut reopened, Message::Undo);
    assert_eq!(layer(&reopened, "STR COL").color, Color::Index(30));
}

#[test]
fn slab_outline_visibility_changes_only_its_governed_layers() {
    let mut app = fresh_app();
    draw_column(&mut app, "Continuous", "0,0");
    draw_bay(&mut app);
    for kind in ["X", "Y", "XY", "Solid"] {
        draw_slab(&mut app, kind);
    }
    let names = Element::SlabOutline.governed_layers(doc(&app));
    // X, Y, XY and Solid each create one boundary layer: four layers total.
    assert_eq!(names.len(), 4);
    let others =
        ["STR COL", "STR B 30x70", "STR SOLID BAND", "STR RIBS"].map(|name| (name, layer(&app, name).clone()));
    send(&mut app, Message::StructuralSlabOutlines(false));
    assert!(names.iter().all(|name| layer(&app, name).is_off()));
    assert!(app
        .command_line
        .history
        .iter()
        .any(|entry| entry.text == "4 layer(s) turned off"));
    for (name, before) in &others {
        assert_eq!(layer(&app, name), before);
    }
    send(&mut app, Message::StructuralSlabOutlines(true));
    assert!(names.iter().all(|name| !layer(&app, name).is_off()));
    for (name, before) in &others {
        assert_eq!(layer(&app, name), before);
    }
}

#[test]
fn structural_styles_leave_the_etabs_export_identical() {
    let mut app = fresh_app();
    let column = draw_column(&mut app, "Continuous", "0,0");
    draw_bay(&mut app);
    draw_slab(&mut app, "X");
    let export = |app: &OpenCADStudio| {
        let model = structural::model::Model::read(doc(app)).expect("read the app drawing");
        let export = structural::etabs::export(&model).expect("export the app drawing");
        crate::io::save_to_bytes(&export.document, "dxf", DxfVersion::AC1032)
            .expect("write ETABS DXF")
    };
    let before = export(&app);
    send(
        &mut app,
        Message::StructuralStyleColor(Element::DroppedBeam, Color::Index(5)),
    );
    send(
        &mut app,
        Message::StructuralStyleLinetype(Element::SolidBand, "Continuous".to_owned()),
    );
    send(
        &mut app,
        Message::StructuralStyleLineweight(Element::Column, LineWeight::W0_13),
    );
    send(
        &mut app,
        Message::StructuralStyleHatch(HatchKind::ColumnContinuous, "ANSI37".to_owned(), Some(2.0)),
    );
    send(
        &mut app,
        Message::StructuralStyleHatch(HatchKind::RibsX, "SQUARE".to_owned(), Some(1.5)),
    );
    assert_eq!(layer(&app, "STR B 30x70").color, Color::Index(5));
    assert_eq!(layer(&app, "STR SOLID BAND").line_type, "Continuous");
    assert_eq!(layer(&app, "STR COL").line_weight, LineWeight::W0_13);
    let (_, column_hatch) = hatch(&app, column);
    assert_eq!(column_hatch.pattern.name, "ANSI37");
    // Imperial scale 2 in metres is 2 / 25.4 drawing units.
    assert_eq!(column_hatch.pattern_scale, 2.0 / 25.4);
    assert!(!rib_hatches(&app).is_empty());
    assert!(rib_hatches(&app).iter().all(|(_, hatch)| hatch.pattern.name == "SQUARE"));
    assert_eq!(export(&app), before);
}

fn rib_hatches(app: &OpenCADStudio) -> Vec<(Handle, Hatch)> {
    doc(app).entities().filter_map(|entity| {
        let EntityType::Hatch(hatch) = entity else { return None; };
        matches!(StructRecord::from_xdata(&hatch.common.extended_data),
            Ok(Some(StructRecord::Piece { part: PieceKind::Ribs, .. })))
            .then(|| (hatch.common.handle, hatch.clone()))
    }).collect()
}

#[test]
fn damaged_style_entries_allow_line_and_default_columns_with_one_notice() {
    use codec::objects::{ObjectType, XRecordEntry, XRecordValue};

    let mut app = fresh_app();
    let i = app.active_tab;
    let document = &mut app.tabs[i].scene.document;
    let owner = document.objects.iter().find_map(|(handle, object)| match object {
        ObjectType::Layout(layout) if layout.name.eq_ignore_ascii_case("Model") => Some(*handle),
        _ => None,
    }).unwrap();
    document.ensure_xrecord(owner, "TYREX_STRUCTURAL_STYLE");
    document.xrecord_mut(owner, "TYREX_STRUCTURAL_STYLE").unwrap().entries = vec![
        XRecordEntry::new(1, XRecordValue::String(serde_json::to_string(&(
            "UnknownElement", StructStyle::builtin().layer(Element::Column),
        )).unwrap())),
        XRecordEntry::new(2, XRecordValue::String("bad JSON".to_owned())),
    ];
    for text in ["LINE", "0,0", "6,0", ""] {
        type_line(&mut app, text);
    }
    assert!(doc(&app).entities().any(|entity| matches!(entity, EntityType::Line(_))));
    let first = draw_column(&mut app, "Continuous", "0,0");
    let second = draw_column(&mut app, "Continuous", "6,0");
    assert_eq!(layer(&app, "STR COL").color, Color::Index(30));
    for column in [first, second] {
        let (_, hatch) = hatch(&app, column);
        assert_eq!(hatch.pattern.name, "ANSI31");
        // Default imperial scale 1 in metres is 1 / 25.4 drawing units.
        assert_eq!(hatch.pattern_scale, 1.0 / 25.4);
    }
    assert_eq!(app.command_line.history.iter().filter(|entry| entry.text ==
        "The structural styles stored in this drawing are partly damaged; the default is used for: UnknownElement, bad JSON."
    ).count(), 1);
}

#[test]
fn wall_and_hollow_x_rib_hatch_styles_regenerate_and_undo() {
    let mut app = fresh_app();
    for text in ["WALL", "25", "0,0", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    let wall = doc(&app).entities().find_map(|entity| {
        matches!(StructRecord::from_xdata(&entity.common().extended_data),
            Ok(Some(StructRecord::Object(StructKind::Wall { .. }))))
            .then_some(entity.common().handle)
    }).unwrap();
    let wall_before = hatch(&app, wall);
    send(&mut app, Message::StructuralStyleHatch(
        HatchKind::ColumnContinuous, "ANSI37".to_owned(), Some(2.0),
    ));
    let (piece, after) = hatch(&app, wall);
    assert_eq!(piece, wall_before.0);
    assert_eq!(after.pattern.name, "ANSI37");
    // Imperial scale 2 in metres is 2 / 25.4 drawing units.
    assert_eq!(after.pattern_scale, 2.0 / 25.4);
    assert!(after.is_associative);
    assert_eq!(after.paths, wall_before.1.paths);
    send(&mut app, Message::Undo);
    assert_eq!(hatch(&app, wall), wall_before);

    draw_bay(&mut app);
    draw_slab(&mut app, "X");
    let ribs_before = rib_hatches(&app);
    assert!(!ribs_before.is_empty());
    assert!(ribs_before.iter().all(|(_, hatch)| hatch.pattern.name == "ANSI32"));
    let i = app.active_tab;
    let before = app.tabs[app.active_tab].scene.document.snapshot_structure();
    let entities = doc(&app).entities().cloned().collect::<Vec<_>>();
    let undo_before = app.tabs[i].history.undo_stack.len();
    send(&mut app, Message::StructuralStyleHatch(
        HatchKind::RibsX, "SQUARE".to_owned(), Some(2.0),
    ));
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);
    let ribs_after = rib_hatches(&app);
    assert_eq!(ribs_after.len(), ribs_before.len());
    for (piece, hatch) in ribs_after {
        assert_eq!(hatch.pattern.name, "SQUARE");
        // Imperial scale 2 in metres is 2 / 25.4; the X rib angle stays 315 degrees.
        assert_eq!(hatch.pattern_scale, 2.0 / 25.4);
        assert_eq!(hatch.pattern_angle, 315.0_f64.to_radians());
        assert!(hatch.is_associative);
        assert!(matches!(StructRecord::read(doc(&app), piece).unwrap(),
            Some(StructRecord::Piece { part: PieceKind::Ribs, .. })));
        assert!(hatch.paths.iter().all(|path| !path.boundary_handles.is_empty()
            && path.boundary_handles.iter().all(|handle| doc(&app).get_entity(*handle).is_some())));
    }
    send(&mut app, Message::Undo);
    assert_eq!(rib_hatches(&app), ribs_before);
    // Undo restores the layers, linetypes and stored style; entity undo keeps
    // the removed pieces' owner-list entries and the handle seed by design
    // (`CadDocument::align_added_entity_structure`), so those are not compared.
    let after = doc(&app);
    assert_eq!(after.layers, before.layers);
    assert_eq!(after.line_types, before.line_types);
    assert_eq!(after.objects, before.objects);
    // Model space keeps its draw order; the SLAB-MARK block's own entities are
    // not regenerated, so only their place among the re-added pieces in the
    // document's entity list moves.
    let model = doc(&app).get_entity(wall).unwrap().common().owner_handle;
    let in_model = |list: &[EntityType]| {
        list.iter().filter(|entity| entity.common().owner_handle == model).cloned().map(crate::structural::without_path_ids).collect::<Vec<_>>()
    };
    let restored = doc(&app).entities().cloned().collect::<Vec<_>>();
    assert_eq!(in_model(&restored), in_model(&entities));
    let by_handle = |list: Vec<EntityType>| {
        let mut list: Vec<_> = list.into_iter().map(crate::structural::without_path_ids).collect();
        list.sort_by_key(|entity| entity.common().handle);
        list
    };
    assert_eq!(by_handle(restored), by_handle(entities));
}

#[test]
fn a_column_hatch_style_uses_millimetre_drawing_scale() {
    let mut app = fresh_app();
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = 4;
    let column = draw_column(&mut app, "Continuous", "0,0");
    send(&mut app, Message::StructuralStyleHatch(
        HatchKind::ColumnContinuous, "ANSI37".to_owned(), Some(2.0),
    ));
    let (_, hatch) = hatch(&app, column);
    assert_eq!(hatch.pattern.name, "ANSI37");
    // One metre is 1000 mm: imperial scale 2 becomes 2 * 1000 / 25.4 drawing units.
    assert_eq!(hatch.pattern_scale, 2.0 * 1000.0 / 25.4);
}

#[test]
fn a_locked_column_hatch_layer_refuses_restyle_by_name_without_changes() {
    let mut app = fresh_app();
    draw_column(&mut app, "Continuous", "0,0");
    type_line(&mut app, "LAYER LOCK \"STR COL HATCH\"");
    let i = app.active_tab;
    let before = app.tabs[app.active_tab].scene.document.snapshot_structure();
    let entities = doc(&app).entities().cloned().collect::<Vec<_>>();
    let undo_before = app.tabs[i].history.undo_stack.len();
    let revision = app.tabs[i].edit_revision;
    let scene_revision = app.tabs[i].scene.entity_revision;
    let selected = app.tabs[i].scene.selected.clone();
    let dirty = app.tabs[i].dirty;
    refused(&mut app, "Layer \"STR COL HATCH\" is locked.", |app| app.update(
        Message::StructuralStyleHatch(HatchKind::ColumnContinuous, "ANSI37".to_owned(), Some(2.0)),
    ));
    let tab = app.active_tab;
    assert!(app.tabs[tab].scene.document.structure_matches(&before));
    assert_eq!(doc(&app).entities().cloned().collect::<Vec<_>>(), entities);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    assert_eq!(app.tabs[i].edit_revision, revision);
    assert_eq!(app.tabs[i].scene.entity_revision, scene_revision);
    assert_eq!(app.tabs[i].scene.selected, selected);
    assert_eq!(app.tabs[i].dirty, dirty);
}

#[test]
fn a_new_layer_uses_the_style_stored_in_the_drawing() {
    let mut app = fresh_app();
    send(&mut app, Message::StructuralStyleColor(Element::Column, Color::Index(5)));
    assert!(!doc(&app).layers.contains("STR COL"));
    let bytes = crate::io::save_to_bytes(doc(&app), "dxf", DxfVersion::AC1032).unwrap();
    let loaded = crate::io::load_bytes("style.dxf", bytes).unwrap();
    let i = app.active_tab;
    app.tabs[i].scene.document = loaded;
    assert_eq!(app.structural_style_default.layer(Element::Column).color, Color::Index(30));
    draw_column(&mut app, "Continuous", "0,0");
    assert_eq!(layer(&app, "STR COL").color, Color::Index(5));
}

#[test]
fn a_bylayer_structural_color_is_refused_without_changes() {
    let mut app = fresh_app();
    draw_column(&mut app, "Continuous", "0,0");
    let i = app.active_tab;
    let before = app.tabs[app.active_tab].scene.document.snapshot_structure();
    let entities = doc(&app).entities().cloned().collect::<Vec<_>>();
    let undo_before = app.tabs[i].history.undo_stack.len();
    let revision = app.tabs[i].edit_revision;
    let scene_revision = app.tabs[i].scene.entity_revision;
    let selected = app.tabs[i].scene.selected.clone();
    let dirty = app.tabs[i].dirty;
    refused(&mut app, "is not a layer color", |app| app.update(
        Message::StructuralStyleColor(Element::Column, Color::ByLayer),
    ));
    let tab = app.active_tab;
    assert!(app.tabs[tab].scene.document.structure_matches(&before));
    assert_eq!(doc(&app).entities().cloned().collect::<Vec<_>>(), entities);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    assert_eq!(app.tabs[i].edit_revision, revision);
    assert_eq!(app.tabs[i].scene.entity_revision, scene_revision);
    assert_eq!(app.tabs[i].scene.selected, selected);
    assert_eq!(app.tabs[i].dirty, dirty);
}

#[test]
fn a_column_on_a_foreign_layer_does_not_make_that_layer_governed() {
    let mut app = fresh_app();
    let column = draw_column(&mut app, "Continuous", "0,0");
    let i = app.active_tab;
    // CHPROP cannot leave a column off its layer (follow puts it back on `STR COL`), but
    // a drawing edited elsewhere can: the record still names `STR COL`.
    app.tabs[i]
        .scene
        .document
        .get_entity_mut(column)
        .unwrap()
        .common_mut()
        .layer = "0".to_owned();
    assert_eq!(doc(&app).get_entity(column).unwrap().common().layer, "0");
    let zero = layer(&app, "0").clone();
    send(&mut app, Message::StructuralStyleColor(Element::Column, Color::Index(5)));
    assert_eq!(layer(&app, "0"), &zero);
    assert_eq!(layer(&app, "STR COL").color, Color::Index(5));
    assert_eq!(doc(&app).get_entity(column).unwrap().common().layer, "0");
}

#[test]
fn columns_and_solid_bands_use_the_drawing_units_linetype_scale() {
    // The existing 6 x 4 metre bay is 6000 x 4000 mm (1 m = 1000 mm).
    for (insunits, points, expected) in [
        (6, ["0,0", "6,0", "6,4", "0,4"], 1.0 / 25.4),
        (4, ["0,0", "6000,0", "6000,4000", "0,4000"], 1000.0 / 25.4),
    ] {
        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i].scene.document.header.insertion_units = insunits;
        let column = draw_column(&mut app, "Continuous", "0,0");
        for edge in 0..points.len() {
            draw_beam(
                &mut app,
                "30x70",
                "D",
                &[points[edge], points[(edge + 1) % points.len()]],
            );
        }
        for text in ["SLAB", "T", "X"] {
            type_line(&mut app, text);
        }
        for point in points {
            type_line(&mut app, point);
        }
        type_line(&mut app, "");
        type_line(&mut app, "");
        let poly = crate::modules::structure::column::test_support::outline(doc(&app), column);
        assert_eq!(poly.common.linetype_scale, expected, "INSUNITS {insunits}");
        let bands = doc(&app)
            .entities()
            .filter(|entity| {
                matches!(
                    StructRecord::from_xdata(&entity.common().extended_data),
                    Ok(Some(StructRecord::Piece {
                        part: PieceKind::SolidBand,
                        ..
                    }))
                )
            })
            .collect::<Vec<_>>();
        assert!(
            !bands.is_empty(),
            "the bay has solid bands in INSUNITS {insunits}"
        );
        for band in bands {
            assert_eq!(
                band.common().linetype_scale,
                expected,
                "INSUNITS {insunits}"
            );
        }
    }
}

#[test]
fn a_user_style_saved_before_the_mark_block_takes_the_green_mark_and_keeps_the_rest() {
    // settings.json from an earlier build: no version, the old red text mark.
    let old: crate::app::config::AppConfig = serde_json::from_str(
        r#"{"structural_style":{"elements":{
            "SlabMark":{"color":{"Index":1},"linetype":"Continuous","lineweight":"Default"},
            "Column":{"color":{"Index":5},"linetype":"Continuous","lineweight":"Default"}}}}"#,
    )
    .expect("an old settings file reads");
    assert_eq!(old.structural_style_version, 0);
    let mut app = fresh_app();
    app.apply_config(old);
    assert_eq!(app.structural_style_default.layer(Element::SlabMark).color, Color::Index(3));
    assert_eq!(app.structural_style_default.layer(Element::Column).color, Color::Index(5));
    // Saved by this build, the user's own mark colour is kept.
    let mut saved = app.current_config();
    assert_eq!(saved.structural_style_version, crate::structural::style::STYLE_VERSION);
    if let Some(look) = saved.structural_style.elements.get_mut(&Element::SlabMark) {
        look.color = Color::Index(5);
    }
    app.apply_config(saved);
    assert_eq!(app.structural_style_default.layer(Element::SlabMark).color, Color::Index(5));
}

// AC3-F feature C: the level mark and the sunk hatch in the style.

/// The undo steps so far; a step an edit has begun is finished first (it is pending until the next
/// history operation or sync).
fn undo_steps(app: &mut OpenCADStudio) -> usize {
    let i = app.active_tab;
    app.finish_pending_history(i);
    app.tabs[i].history.undo_stack.len()
}

fn the_slab(app: &OpenCADStudio) -> Handle {
    doc(app)
        .entities()
        .find_map(|entity| {
            matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Object(StructKind::Slab { .. })))
            )
            .then_some(entity.common().handle)
        })
        .expect("a slab")
}

fn level_slab(app: &mut OpenCADStudio, slab: Handle) {
    let i = app.active_tab;
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(&[slab]);
    for text in ["STRLEVEL", "-0.30", ""] {
        type_line(app, text);
    }
}

fn piece_hatches(app: &OpenCADStudio, part: PieceKind) -> Vec<Hatch> {
    doc(app)
        .entities()
        .filter_map(|entity| {
            let EntityType::Hatch(hatch) = entity else { return None };
            matches!(
                StructRecord::from_xdata(&hatch.common.extended_data),
                Ok(Some(StructRecord::Piece { part: found, .. })) if found == part
            )
            .then(|| hatch.clone())
        })
        .collect()
}

#[test]
fn the_level_and_sunk_layers_take_the_builtin_looks_and_each_row_governs_only_its_own_layer() {
    let mut app = fresh_app();
    draw_slab(&mut app, "Solid");
    let slab = the_slab(&app);
    level_slab(&mut app, slab);
    assert_eq!(layer(&app, "STR SLAB LEVEL").color, Color::Index(3));
    assert_eq!(layer(&app, "STR SLAB SUNK").color, Color::Index(8));
    assert_eq!(layer(&app, "STR SLAB LEVEL").line_type, "Continuous");
    let sunk = piece_hatches(&app, PieceKind::SlabSunk);
    assert_eq!(sunk.len(), 1);
    assert_eq!(sunk[0].pattern.name, "ANSI37");
    // Imperial scale 1.5 in metres is 1.5 / 25.4 drawing units.
    assert_eq!(sunk[0].pattern_scale, 1.5 / 25.4);

    let before = undo_steps(&mut app);
    send(&mut app, Message::StructuralStyleColor(Element::SlabSunk, Color::Index(5)));
    assert_eq!(layer(&app, "STR SLAB SUNK").color, Color::Index(5));
    assert_eq!(layer(&app, "STR SLAB LEVEL").color, Color::Index(3), "the level row is its own");
    assert_eq!(layer(&app, "STR SLAB-MARK").color, Color::Index(3));
    send(&mut app, Message::StructuralStyleColor(Element::SlabLevel, Color::Index(4)));
    assert_eq!(layer(&app, "STR SLAB LEVEL").color, Color::Index(4));
    assert_eq!(layer(&app, "STR SLAB SUNK").color, Color::Index(5));
    assert_eq!(layer(&app, "STR SLAB-MARK").color, Color::Index(3));
    assert_eq!(undo_steps(&mut app), before + 2);
    send(&mut app, Message::Undo);
    send(&mut app, Message::Undo);
    assert_eq!(layer(&app, "STR SLAB SUNK").color, Color::Index(8));
    assert_eq!(layer(&app, "STR SLAB LEVEL").color, Color::Index(3));
}

#[test]
fn the_sunk_hatch_row_restyles_the_sunk_hatch_and_not_the_level_quadrants() {
    let mut app = fresh_app();
    draw_slab(&mut app, "Solid");
    let slab = the_slab(&app);
    level_slab(&mut app, slab);
    let quadrants_before = piece_hatches(&app, PieceKind::SlabLevelMark);
    assert_eq!(quadrants_before.len(), 1);
    assert!(quadrants_before[0].is_solid);
    let before = undo_steps(&mut app);
    send(
        &mut app,
        Message::StructuralStyleHatch(HatchKind::SlabSunk, "SQUARE".to_owned(), Some(2.0)),
    );
    assert_eq!(undo_steps(&mut app), before + 1);
    let sunk = piece_hatches(&app, PieceKind::SlabSunk);
    assert_eq!(sunk.len(), 1);
    assert_eq!(sunk[0].pattern.name, "SQUARE");
    assert_eq!(sunk[0].pattern_scale, 2.0 / 25.4);
    let quadrants = piece_hatches(&app, PieceKind::SlabLevelMark);
    assert_eq!(quadrants.len(), 1);
    assert!(quadrants[0].is_solid, "the quadrants stay SOLID");
    assert_eq!(quadrants[0].pattern.name, quadrants_before[0].pattern.name);
    assert_eq!(quadrants[0].paths, quadrants_before[0].paths);
    send(&mut app, Message::Undo);
    assert_eq!(piece_hatches(&app, PieceKind::SlabSunk)[0].pattern.name, "ANSI37");
}

#[test]
fn a_rib_row_edit_on_a_hollow_slab_with_a_level_keeps_the_level_quadrants_solid() {
    let mut app = fresh_app();
    draw_bay(&mut app);
    draw_slab(&mut app, "X");
    let slab = the_slab(&app);
    level_slab(&mut app, slab);
    assert!(piece_hatches(&app, PieceKind::SlabSunk).is_empty(), "a hollow slab has no sunk hatch");
    send(
        &mut app,
        Message::StructuralStyleHatch(HatchKind::RibsX, "SQUARE".to_owned(), Some(2.0)),
    );
    let quadrants = piece_hatches(&app, PieceKind::SlabLevelMark);
    assert_eq!(quadrants.len(), 1);
    assert!(quadrants[0].is_solid, "the quadrants stay SOLID");
    assert!(rib_hatches(&app).iter().all(|(_, hatch)| hatch.pattern.name == "SQUARE"));
    send(&mut app, Message::StructuralStyleColor(Element::Ribs, Color::Index(5)));
    assert_eq!(layer(&app, "STR SLAB LEVEL").color, Color::Index(3));
    assert!(piece_hatches(&app, PieceKind::SlabLevelMark)[0].is_solid);
}

#[test]
fn a_style_with_the_sunk_rows_round_trips_and_an_older_one_falls_back_to_the_builtin_look() {
    let style = StructStyle::default();
    let json = serde_json::to_string(&style).expect("the style writes");
    let back: StructStyle = serde_json::from_str(&json).expect("the style reads");
    assert_eq!(back, style);
    assert_eq!(back.layer(Element::SlabSunk).color, Color::Index(8));
    assert_eq!(back.hatch(HatchKind::SlabSunk).pattern, "ANSI37");

    // A style saved before the level existed has neither row: the built-in look is used.
    let mut old = style.clone();
    old.elements.remove(&Element::SlabSunk);
    old.elements.remove(&Element::SlabLevel);
    old.hatches.remove(&HatchKind::SlabSunk);
    let json = serde_json::to_string(&old).expect("the old style writes");
    let read: StructStyle = serde_json::from_str(&json).expect("the old style reads");
    assert_eq!(read.layer(Element::SlabSunk).color, Color::Index(8));
    assert_eq!(read.layer(Element::SlabLevel).color, Color::Index(3));
    assert_eq!(read.hatch(HatchKind::SlabSunk).pattern, "ANSI37");
    assert_eq!(read.hatch(HatchKind::SlabSunk).scale, Some(1.5));
}

#[test]
fn the_hatch_kind_lists_of_the_style_rows_cover_every_kind_once() {
    let mut listed: Vec<HatchKind> = HatchKind::COLUMN
        .iter()
        .chain(HatchKind::RIBS.iter())
        .chain(HatchKind::SUNK.iter())
        .copied()
        .collect();
    listed.sort();
    let mut all = HatchKind::ALL.to_vec();
    all.sort();
    assert_eq!(listed, all);
    assert_eq!(HatchKind::SUNK, [HatchKind::SlabSunk]);
}
