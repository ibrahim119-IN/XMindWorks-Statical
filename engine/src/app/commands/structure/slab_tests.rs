//! SLAB through the app's own paths: the command line, typed boundaries, Pick,
//! Convert, the Properties panel and the document (S1-D). The band and rib
//! geometry is checked through these paths.

use codec::entities::{AttributeEntity, Hatch, LwPolyline, LwVertex};
use codec::types::Vector2;
use codec::xdata::{ExtendedDataRecord, XDataValue};
use codec::{CadDocument, DxfVersion, EntityType, Handle};
use glam::{DVec2, DVec3};
use iced::{Point, Rectangle, Size};

use crate::app::{Message, OpenCADStudio};
use crate::command::StepInput;
use crate::modules::structure::slab::{left_to_right, regenerate_slab};
use crate::structural::model::Model;
use crate::structural::{
    etabs, ColumnState, PieceKind, RibSpec, SlabType, StructKind, StructRecord,
};

const VP: (f32, f32) = (800.0, 600.0);

#[test]
fn manual_slab_preview_keeps_picked_cursor_and_closing_edges() {
    for picked in [2, 3] {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("SLAB");
        for text in ["0,0", "6,0", "6,4"].into_iter().take(picked) {
            type_line(&mut app, text);
        }
        let i = app.active_tab;
        let cursor = DVec3::new(0.0, 4.0, 0.0);
        let preview = app.dyn_command_preview_wires(i, cursor);
        assert_eq!(preview.len(), 1);
        let actual: Vec<_> = preview[0]
            .points
            .iter()
            .enumerate()
            .map(|(index, high)| {
                let low = preview[0]
                    .points_low
                    .get(index)
                    .copied()
                    .unwrap_or([0.0; 3]);
                std::array::from_fn::<_, 3, _>(|axis| high[axis] as f64 + low[axis] as f64)
            })
            .collect();
        // A, B (+ C), D, A gives three (four) edges, including the closure.
        let mut expected = vec![[0.0, 0.0, 0.0], [6.0, 0.0, 0.0]];
        if picked == 3 {
            expected.push([6.0, 4.0, 0.0]);
        }
        expected.extend([[0.0, 4.0, 0.0], [0.0, 0.0, 0.0]]);
        assert_eq!(actual, expected);
        type_line(&mut app, "0,4");
        type_line(&mut app, "");
        let (_, slab) = the_slab(&app);
        assert!(slab.is_closed);
        assert_eq!(slab.vertices.len() + 1, expected.len());
    }
}

#[test]
fn slab_pick_finds_beams_drawn_in_the_edited_block() {
    use codec::entities::{Insert, Line};
    use codec::tables::BlockRecord;
    use codec::types::Vector3;

    let mut app = fresh_app(6);
    let i = app.active_tab;
    let definition = app.tabs[i].scene.document.allocate_handle();
    let mut block = BlockRecord::new("S1_U2B_BAY");
    block.handle = definition;
    app.tabs[i]
        .scene
        .document
        .block_records
        .add(block)
        .expect("block");
    let mut line = Line::new();
    line.end = Vector3::new(6.0, 0.0, 0.0);
    line.common.owner_handle = definition;
    app.tabs[i]
        .scene
        .document
        .add_entity(EntityType::Line(line))
        .expect("block member");
    let insert = app.tabs[i]
        .scene
        .add_entity(EntityType::Insert(Insert::new("S1_U2B_BAY", Vector3::ZERO)));
    let task = app.dispatch_command(&format!("BEDIT_BEGIN:{}", insert.value()));
    app.drive_headless_task(task).expect("open block editor");
    let i = app.active_tab;
    let owner = app.tabs[i].scene.block_edit_block.expect("edited block");
    draw_bay(&mut app);
    let _ = app.run_command_line("SLAB");
    for text in ["P", "3,2", ""] {
        type_line(&mut app, text);
    }
    let slabs: Vec<_> = app.tabs[i]
        .scene
        .document
        .entities_in_block("S1_U2B_BAY")
        .filter(|entity| {
            matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Object(StructKind::Slab { .. })))
            )
        })
        .collect();
    assert_eq!(slabs.len(), 1, "SLAB Pick finds the edited block's bay");
    assert_eq!(slabs[0].common().owner_handle, owner);
}

/// A new drawing in `insunits` units, with the snap aids off: boundaries are
/// typed or picked exactly.
fn fresh_app(insunits: i16) -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = VP;
    app.tabs[i].scene.document.header.insertion_units = insunits;
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app
}

fn type_line(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_string()));
    let _ = app.update(Message::CommandSubmit);
}

fn feed(app: &mut OpenCADStudio, input: StepInput) {
    let _ = app.feed_command(input);
}

fn undo(app: &mut OpenCADStudio) {
    let _ = app.update(Message::Undo);
}

fn doc(app: &OpenCADStudio) -> &CadDocument {
    &app.tabs[app.active_tab].scene.document
}

fn doc_mut(app: &mut OpenCADStudio) -> &mut CadDocument {
    let i = app.active_tab;
    &mut app.tabs[i].scene.document
}

fn scene_mut(app: &mut OpenCADStudio) -> &mut crate::scene::Scene {
    let i = app.active_tab;
    &mut app.tabs[i].scene
}

fn entity_count(app: &OpenCADStudio) -> usize {
    doc(app).entities().count()
}

fn prompt_of(app: &OpenCADStudio) -> String {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|command| command.prompt())
        .unwrap_or_default()
}

fn active_name(app: &OpenCADStudio) -> Option<&'static str> {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|command| command.name())
}

fn history_texts(app: &OpenCADStudio) -> Vec<String> {
    app.command_line
        .history
        .iter()
        .map(|entry| entry.text.clone())
        .collect()
}

/// One dropped or hidden beam run of section `section` (`30x70`) through
/// `points`, typed. The section and kind are set first, because BEAM keeps the
/// last ones for the tab.
fn draw_beam(app: &mut OpenCADStudio, section: &str, kind: &str, points: &[&str]) {
    let _ = app.run_command_line("BEAM");
    type_line(app, section);
    type_line(app, "K");
    type_line(app, kind);
    for point in points {
        type_line(app, point);
    }
    type_line(app, ""); // Enter ends the run
    type_line(app, ""); // Enter at the start ends BEAM
}

/// Four dropped 30x70 beams on the centrelines of a 6 x 4 m bay.
fn draw_bay(app: &mut OpenCADStudio) {
    draw_beam(app, "30x70", "D", &["0,0", "6,0"]);
    draw_beam(app, "30x70", "D", &["6,0", "6,4"]);
    draw_beam(app, "30x70", "D", &["6,4", "0,4"]);
    draw_beam(app, "30x70", "D", &["0,4", "0,0"]);
}

/// A slab from the typed `points`, closed with Enter, and SLAB ended.
fn draw_slab(app: &mut OpenCADStudio, points: &[&str]) {
    let _ = app.run_command_line("SLAB");
    for point in points {
        type_line(app, point);
    }
    type_line(app, ""); // Enter closes the boundary
    type_line(app, ""); // Enter at the prompt ends SLAB
}

/// The slab objects of the drawing: handle, closed outline and record.
fn slab_objects(app: &OpenCADStudio) -> Vec<(Handle, LwPolyline, StructRecord)> {
    doc(app)
        .entities()
        .filter_map(|entity| {
            let EntityType::LwPolyline(poly) = entity else {
                return None;
            };
            let record = StructRecord::from_xdata(&poly.common.extended_data)
                .ok()
                .flatten()?;
            matches!(record, StructRecord::Object(StructKind::Slab { .. }))
                .then(|| (poly.common.handle, poly.clone(), record))
        })
        .collect()
}

/// The one slab in the drawing.
fn the_slab(app: &OpenCADStudio) -> (Handle, LwPolyline) {
    let mut slabs = slab_objects(app);
    assert_eq!(slabs.len(), 1, "one slab in the drawing");
    let (handle, poly, _) = slabs.remove(0);
    (handle, poly)
}

fn slab_record(app: &OpenCADStudio, object: Handle) -> Option<StructRecord> {
    StructRecord::read(doc(app), object).ok().flatten()
}

/// The drawing-only pieces of `object`, each with its part and entity.
fn pieces_of(app: &OpenCADStudio, object: Handle) -> Vec<(PieceKind, EntityType)> {
    doc(app)
        .entities()
        .filter_map(|entity| {
            match StructRecord::from_xdata(&entity.common().extended_data)
                .ok()
                .flatten()?
            {
                StructRecord::Piece { part, parent } if parent == object => {
                    Some((part, entity.clone()))
                }
                _ => None,
            }
        })
        .collect()
}

fn piece(app: &OpenCADStudio, object: Handle, part: PieceKind) -> Option<EntityType> {
    pieces_of(app, object)
        .into_iter()
        .find(|(kind, _)| *kind == part)
        .map(|(_, entity)| entity)
}

fn piece_handle(app: &OpenCADStudio, object: Handle, part: PieceKind) -> Option<Handle> {
    piece(app, object, part).map(|entity| entity.common().handle)
}

fn corners(poly: &LwPolyline) -> Vec<(f64, f64)> {
    poly.vertices
        .iter()
        .map(|vertex| (vertex.location.x, vertex.location.y))
        .collect()
}

/// The rib type a new hollow slab is written with: `R -<n>`, the default rib width
/// (DEFAULT_RIB_WIDTH_CM = 10 cm) and no reinforcement. A drawing with no rib type
/// names its first one `R -1` (n = 1 when no existing name is `R -k`).
fn automatic(n: u32) -> RibSpec {
    RibSpec {
        name: format!("R -{n}"),
        width_cm: 10.0,
        reinforcement: String::new(),
    }
}

/// The corners of the rectangle from (`x0`, `y0`) to (`x1`, `y1`).
fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<(f64, f64)> {
    vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
}

/// Same corners, in any order, within a nanometre-scale tolerance.
fn assert_corners(actual: &[(f64, f64)], expected: &[(f64, f64)]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?} vs {expected:?}");
    for want in expected {
        assert!(
            actual
                .iter()
                .any(|got| (got.0 - want.0).abs() < 1e-9 && (got.1 - want.1).abs() < 1e-9),
            "{want:?} missing from {actual:?}"
        );
    }
}

fn band_corners(app: &OpenCADStudio, object: Handle) -> Vec<(f64, f64)> {
    match piece(app, object, PieceKind::SolidBand) {
        Some(EntityType::LwPolyline(band)) => {
            assert!(band.is_closed, "the band is a closed ring");
            corners(&band)
        }
        _ => panic!("the slab has no solid band"),
    }
}

fn rib(app: &OpenCADStudio, object: Handle) -> Hatch {
    match piece(app, object, PieceKind::Ribs) {
        Some(EntityType::Hatch(hatch)) => hatch,
        _ => panic!("the slab has no rib hatch"),
    }
}

/// The total thickness text of the slab's mark: the only text of a solid or flat slab's mark, the
/// upper one of a hollow slab's, which has the topping and the rib depth in the parts below it.
fn mark(app: &OpenCADStudio, object: Handle) -> AttributeEntity {
    match piece(app, object, PieceKind::SlabMark) {
        Some(EntityType::Insert(insert)) => {
            let hollow = insert.block_name == "SLAB-MARK-HOLLOW";
            assert!(hollow || insert.block_name == "SLAB-MARK", "{}", insert.block_name);
            assert_eq!(insert.common.layer, "STR SLAB-MARK");
            assert_eq!(insert.attributes.len(), if hollow { 3 } else { 1 });
            let attribute = insert.attributes[0].clone();
            assert_eq!(attribute.tag, "SLAB");
            if !hollow {
                assert_eq!(attribute.alignment_point, insert.insert_point);
            }
            let expected = crate::entities::text_start::attribute_text_start(&attribute, "Arial")
                .expect("Arial metrics").expect("justified mark");
            assert_eq!(attribute.insertion_point, expected);
            assert_eq!(attribute.horizontal_alignment, codec::entities::attribute_definition::HorizontalAlignment::Center);
            assert_eq!(attribute.vertical_alignment, codec::entities::attribute_definition::VerticalAlignment::Middle);
            attribute
        }
        _ => panic!("the slab has no mark"),
    }
}

/// Where the slab's mark stands: the centre of its circle, whichever kind of mark it is.
fn mark_place(app: &OpenCADStudio, object: Handle) -> codec::types::Vector3 {
    match piece(app, object, PieceKind::SlabMark) {
        Some(EntityType::Insert(insert)) => insert.insert_point,
        _ => panic!("the slab has no mark"),
    }
}

/// The mark INSERT of a hollow slab: the circle in three parts.
fn hollow_mark(app: &OpenCADStudio, object: Handle) -> codec::entities::Insert {
    match piece(app, object, PieceKind::SlabMark) {
        Some(EntityType::Insert(insert)) if insert.block_name == "SLAB-MARK-HOLLOW" => insert,
        other => panic!("the slab has no hollow mark: {other:?}"),
    }
}

fn select(app: &mut OpenCADStudio, handle: Handle) {
    let i = app.active_tab;
    app.tabs[i].scene.selected.insert(handle);
    app.tabs[i].properties.source_handles = vec![handle];
}

fn type_in(app: &mut OpenCADStudio, field: &'static str, text: &str) {
    let _ = app.update(Message::PropGeomInput {
        field,
        value: text.to_owned(),
    });
    let _ = app.update(Message::PropGeomCommit(field));
}

fn choose(app: &mut OpenCADStudio, field: &'static str, value: &str) {
    let _ = app.update(Message::PropGeomChoiceChanged {
        field,
        value: value.to_owned(),
    });
}

fn layer_of(app: &OpenCADStudio, handle: Handle) -> String {
    doc(app)
        .get_entity(handle)
        .expect("the entity exists")
        .common()
        .layer
        .clone()
}

#[test]
fn a_typed_bay_gets_a_solid_band_inset_by_its_beams_and_its_rib_hatch() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);

    let (object, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
    assert!(poly.is_closed);
    assert_eq!(poly.common.layer, "STR X-DIR");
    assert!(
        doc(&app).layers.contains("STR X-DIR"),
        "layer created on first use"
    );
    // A new hollow slab in a drawing with no rib type is written with `R -1`.
    assert_eq!(
        slab_record(&app, object),
        Some(StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::HollowX,
            thickness_cm: 25.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: Some(automatic(1)),
            level: None,
        }))
    );

    // Each side of a dropped 30 cm beam: 15 cm to its face plus the 30 cm band.
    assert_corners(&band_corners(&app, object), &rect(0.45, 0.45, 5.55, 3.55));

    let band = piece_handle(&app, object, PieceKind::SolidBand).expect("the band");
    let ribs = rib(&app, object);
    assert_eq!(ribs.pattern.name, "ANSI32");
    assert!(
        (ribs.pattern_angle - 315f64.to_radians()).abs() < 1e-12,
        "metadata"
    );
    // The stored lines are the rib directions: X ribs run parallel to the X axis.
    assert!(!ribs.pattern.lines.is_empty());
    for line in &ribs.pattern.lines {
        assert_parallel_to(line.angle, 0.0);
    }
    assert!((ribs.pattern_scale - 1.5 / 25.4).abs() < 1e-12);
    assert_eq!(
        ribs.paths[0].boundary_handles,
        vec![band],
        "the ribs fill the band"
    );
    assert_eq!(
        app.tabs[app.active_tab]
            .scene
            .document
            .get_entity(band)
            .unwrap()
            .common()
            .layer,
        "STR SOLID BAND"
    );
    assert_eq!(
        layer_of(&app, piece_handle(&app, object, PieceKind::Ribs).unwrap()),
        "STR RIBS"
    );
}

#[test]
fn a_hidden_edge_takes_only_half_its_width() {
    let mut app = fresh_app(6);
    draw_beam(&mut app, "80x50", "H", &["0,0", "6,0"]);
    draw_beam(&mut app, "30x70", "D", &["6,0", "6,4"]);
    draw_beam(&mut app, "30x70", "D", &["6,4", "0,4"]);
    draw_beam(&mut app, "30x70", "D", &["0,4", "0,0"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);

    let (object, _) = the_slab(&app);
    // The hidden bottom edge: 40 cm from the centreline; the dropped sides: 45 cm.
    assert_corners(&band_corners(&app, object), &rect(0.45, 0.40, 5.55, 3.55));
}

#[test]
fn an_inverted_edge_takes_the_solid_band_like_a_dropped_one() {
    let mut app = fresh_app(6);
    draw_beam(&mut app, "80x50", "I", &["0,0", "6,0"]);
    draw_beam(&mut app, "30x70", "D", &["6,0", "6,4"]);
    draw_beam(&mut app, "30x70", "D", &["6,4", "0,4"]);
    draw_beam(&mut app, "30x70", "D", &["0,4", "0,0"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);

    let (object, _) = the_slab(&app);
    // The inverted bottom edge: half its 80 cm width and the 30 cm band, 70 cm from the
    // centreline as a dropped beam takes it (a hidden one stops at 40 cm).
    assert_corners(&band_corners(&app, object), &rect(0.45, 0.70, 5.55, 3.55));
}

#[test]
fn a_rib_under_wall_edge_takes_no_band_like_a_hidden_one() {
    let mut app = fresh_app(6);
    draw_beam(&mut app, "80x50", "R", &["0,0", "6,0"]);
    draw_beam(&mut app, "30x70", "D", &["6,0", "6,4"]);
    draw_beam(&mut app, "30x70", "D", &["6,4", "0,4"]);
    draw_beam(&mut app, "30x70", "D", &["0,4", "0,0"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);

    let (object, _) = the_slab(&app);
    assert_corners(&band_corners(&app, object), &rect(0.45, 0.40, 5.55, 3.55));
}

#[test]
fn an_edge_half_on_a_dropped_beam_and_half_free_steps_its_band() {
    let mut app = fresh_app(6);
    draw_beam(&mut app, "30x70", "D", &["0,0", "3,0"]);
    draw_beam(&mut app, "30x70", "D", &["6,0", "6,4"]);
    draw_beam(&mut app, "30x70", "D", &["6,4", "0,4"]);
    draw_beam(&mut app, "30x70", "D", &["0,4", "0,0"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);

    let (object, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
    // The bottom is inset 45 cm where the beam is, and not at all past x = 3+.30=3.30:
    // the band steps at x = 3.30 from y = 0.45 down to y = 0.
    assert_corners(
        &band_corners(&app, object),
        &[
            (0.45, 0.45),
            (3.3, 0.45),
            (3.3, 0.0),
            (5.55, 0.0),
            (5.55, 3.55),
            (0.45, 3.55),
        ],
    );
}

#[test]
fn a_wall_edge_takes_its_face_plus_the_band_and_a_free_edge_takes_nothing() {
    let mut app = fresh_app(6);
    let wall = add_polyline(&mut app, &[(6.0, 0.0), (6.0, 4.0)], false);
    StructRecord::Object(StructKind::Wall {
        thickness_cm: 25.0,
        state: ColumnState::Continuous,
    })
    .write(doc_mut(&mut app), wall)
    .expect("the wall record is written");
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);

    let (object, _) = the_slab(&app);
    // Only the right edge lies on the wall: 12.5 cm to its face plus 30 cm.
    assert_corners(&band_corners(&app, object), &rect(0.0, 0.0, 5.575, 4.0));
}

#[test]
fn pick_inside_the_bay_gives_the_same_boundary_and_band_as_typed() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    assert!(
        prompt_of(&app).contains("Pick a point"),
        "{}",
        prompt_of(&app)
    );
    type_line(&mut app, "3,2");
    // A second pick in the same bay draws nothing, names the slab that holds it and
    // stays in Pick; Enter then ends SLAB.
    type_line(&mut app, "3,2");
    let (first, _) = the_slab(&app);
    let held = format!(
        "This bay already has slab {}.",
        crate::structural::model::tag(first)
    );
    assert!(prompt_of(&app).contains(&held), "{}", prompt_of(&app));
    assert_eq!(active_name(&app), Some("SLAB"), "still picking");
    type_line(&mut app, "");
    assert_eq!(active_name(&app), None, "Enter ends SLAB");

    let (object, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
    assert_corners(&band_corners(&app, object), &rect(0.45, 0.45, 5.55, 3.55));
}

#[test]
fn pick_inside_a_closed_wall_core_takes_the_walls_as_its_edges() {
    let mut app = fresh_app(6);
    // A 6 x 4 m core of 25 cm walls on its centrelines: the bay inside is the
    // region the pick finds, each edge on a wall loop.
    let _ = app.run_command_line("WALL");
    type_line(&mut app, "25");
    for typed in ["0,0", "6,0", "6,4", "0,4"] {
        type_line(&mut app, typed);
    }
    type_line(&mut app, "C");
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    type_line(&mut app, "3,2");
    type_line(&mut app, "");

    let (object, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
    // Each edge lies on a wall: 12.5 cm to its face plus 30 cm.
    assert_corners(
        &band_corners(&app, object),
        &rect(0.425, 0.425, 5.575, 3.575),
    );
}

#[test]
fn pick_outside_every_closed_region_draws_nothing_and_says_so() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let entities = entity_count(&app);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    type_line(&mut app, "20,20");
    assert_eq!(entity_count(&app), entities, "nothing is drawn");
    assert_eq!(active_name(&app), Some("SLAB"), "still picking");
    assert!(
        prompt_of(&app).contains("No closed region"),
        "{}",
        prompt_of(&app)
    );
}

#[test]
fn slab_pick_and_etabsout_read_columns_and_beams_only_in_model_space() {
    for in_model_space in [false, true] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        add_corner_columns(&mut app);
        let objects = doc(&app)
            .model_space_entities()
            .filter(|entity| {
                matches!(
                    StructRecord::from_xdata(&entity.common().extended_data),
                    Ok(Some(StructRecord::Object(
                        StructKind::Beam { .. } | StructKind::Column { .. }
                    )))
                )
            })
            .cloned()
            .collect::<Vec<_>>();
        let handles = objects
            .iter()
            .map(|entity| entity.common().handle)
            .collect::<Vec<_>>();
        scene_mut(&mut app)
            .define_block_from_owned_entities(objects, "Structural reference", DVec3::ZERO)
            .expect("the definition contains the same columns and beams");
        if !in_model_space {
            scene_mut(&mut app).erase_entities(&handles);
        }
        let _ = app.run_command_line("SLAB");
        type_line(&mut app, "P");
        type_line(&mut app, "3,2");
        if in_model_space {
            let (_, poly) = the_slab(&app);
            assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
        } else {
            assert!(slab_objects(&app).is_empty());
            assert!(prompt_of(&app).contains("No closed region"));
        }
        let _ = app.feed_command(StepInput::Escape);
        let _ = app.feed_command(StepInput::Escape);
        let path = std::env::temp_dir().join(format!(
            "s1-u2a-scope-{}-{in_model_space}.dxf",
            std::process::id()
        ));
        let _ = app.run_command_line(&format!("ETABSOUT {}", path.display()));
        if in_model_space {
            let loaded = crate::io::load_file(&path).expect("the model-space objects export");
            std::fs::remove_file(&path).expect("the test export is removed");
            // The fixtures draw four columns and four beam runs.
            assert_eq!(
                loaded
                    .model_space_entities()
                    .filter(|entity| entity.common().layer == "DXF Col")
                    .count(),
                4
            );
            assert_eq!(
                loaded
                    .model_space_entities()
                    .filter(|entity| entity.common().layer == "DXF B 30x70")
                    .count(),
                4
            );
        } else {
            assert!(!path.exists());
            assert!(history_texts(&app)
                .iter()
                .any(|text| text.contains("No structural objects to export")));
        }
    }
}

#[test]
fn y_and_xy_slabs_take_their_layer_and_rib_pattern() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);

    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "T");
    type_line(&mut app, "Y");
    assert!(
        prompt_of(&app).starts_with("Slab Y-DIR 25."),
        "{}",
        prompt_of(&app)
    );
    for point in ["0,0", "6,0", "6,4", "0,4"] {
        type_line(&mut app, point);
    }
    type_line(&mut app, "");
    type_line(&mut app, "");
    let (object, _) = slab_objects(&app)
        .into_iter()
        .find(|(_, poly, _)| layer_of(&app, poly.common.handle) == "STR Y-DIR")
        .map(|(handle, poly, _)| (handle, poly))
        .expect("the Y slab");
    let ribs = rib(&app, object);
    assert_eq!(ribs.pattern.name, "ANSI32");
    assert!(
        (ribs.pattern_angle - 45f64.to_radians()).abs() < 1e-12,
        "metadata"
    );
    for line in &ribs.pattern.lines {
        assert_parallel_to(line.angle, std::f64::consts::FRAC_PI_2);
    }

    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "T");
    type_line(&mut app, "XY");
    assert!(
        prompt_of(&app).starts_with("Slab XY-DIR 25."),
        "{}",
        prompt_of(&app)
    );
    for point in ["0,0", "6,0", "6,4", "0,4"] {
        type_line(&mut app, point);
    }
    type_line(&mut app, "");
    type_line(&mut app, "");
    let (object, _) = slab_objects(&app)
        .into_iter()
        .find(|(_, poly, _)| layer_of(&app, poly.common.handle) == "STR XY-DIR")
        .map(|(handle, poly, _)| (handle, poly))
        .expect("the XY slab");
    let ribs = rib(&app, object);
    assert_eq!(ribs.pattern.name, "SQUARE");
    assert!(ribs.pattern_angle.abs() < 1e-12);
    // Two-way ribs: the square's lines run along both axes.
    let angles: Vec<f64> = ribs.pattern.lines.iter().map(|line| line.angle).collect();
    assert!(angles.iter().any(|a| parallel(*a, 0.0)), "{angles:?}");
    assert!(
        angles
            .iter()
            .any(|a| parallel(*a, std::f64::consts::FRAC_PI_2)),
        "{angles:?}"
    );
}

/// Whether a stored line angle is `axis` modulo a half turn.
fn parallel(angle: f64, axis: f64) -> bool {
    let turn = (angle - axis).rem_euclid(std::f64::consts::PI);
    turn < 1e-9 || std::f64::consts::PI - turn < 1e-9
}

/// Asserts a stored rib line runs parallel to `axis`.
fn assert_parallel_to(angle: f64, axis: f64) {
    assert!(
        parallel(angle, axis),
        "rib line stored at {}°, not parallel to {}°",
        angle.to_degrees(),
        axis.to_degrees()
    );
}

#[test]
fn a_solid_slab_takes_its_thickness_in_its_layer_and_a_mark_and_no_band() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "T");
    type_line(&mut app, "SOLID");
    type_line(&mut app, "TH");
    type_line(&mut app, "15");
    assert!(
        prompt_of(&app).starts_with("Slab Solid 15."),
        "{}",
        prompt_of(&app)
    );
    for point in ["0,0", "6,0", "6,4", "0,4"] {
        type_line(&mut app, point);
    }
    type_line(&mut app, "");
    type_line(&mut app, "");

    let (object, poly) = the_slab(&app);
    assert_eq!(poly.common.layer, "STR SOLID 15");
    assert!(doc(&app).layers.contains("STR SOLID 15"));
    assert!(
        piece(&app, object, PieceKind::SolidBand).is_none(),
        "no band for a solid slab"
    );
    assert!(piece(&app, object, PieceKind::Ribs).is_none());
    let text = mark(&app, object);
    assert_eq!(text.value, "150");
    assert!((text.alignment_point.x - 3.0).abs() < 1e-9, "centroid x");
    assert!((text.alignment_point.y - 2.0).abs() < 1e-9, "centroid y");
    assert!((text.height - 0.151875).abs() < 1e-12, "the reference ATTRIB height");
    assert_eq!(
        layer_of(
            &app,
            piece_handle(&app, object, PieceKind::SlabMark).unwrap()
        ),
        "STR SLAB-MARK"
    );
}

#[test]
fn one_undo_removes_the_slab_and_all_its_pieces() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let before = entity_count(&app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    // Slab + band + ribs + mark INSERT (4), and the hollow mark block's three ATTDEFs, circle
    // and two lines (6), plus the rib type's label and its Z line (2) and the pick-area hatch (1) = 13.
    assert_eq!(entity_count(&app), before + 13, "slab, pieces and mark definition");
    undo(&mut app);
    assert_eq!(
        entity_count(&app),
        before,
        "one undo removes the whole slab"
    );
    assert!(slab_objects(&app).is_empty());
    assert!(!doc(&app).block_records.contains("SLAB-MARK-HOLLOW"), "and the mark block it defined");
    let _ = app.update(Message::Redo);
    assert_eq!(entity_count(&app), before + 13, "redo brings the slab and the definition back");
    assert_eq!(doc(&app).entities_in_block("SLAB-MARK-HOLLOW").count(), 6);
}

#[test]
fn a_collapsing_inset_draws_the_slab_without_its_band_and_says_why() {
    let mut app = fresh_app(6);
    // A 0.8 m bay: 45 cm from each side leaves nothing inside.
    draw_beam(&mut app, "30x70", "D", &["0,0", "0.8,0"]);
    draw_beam(&mut app, "30x70", "D", &["0.8,0", "0.8,0.8"]);
    draw_beam(&mut app, "30x70", "D", &["0.8,0.8", "0,0.8"]);
    draw_beam(&mut app, "30x70", "D", &["0,0.8", "0,0"]);
    draw_slab(&mut app, &["0,0", "0.8,0", "0.8,0.8", "0,0.8"]);

    let (object, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 0.8, 0.8));
    assert!(piece(&app, object, PieceKind::SolidBand).is_none());
    assert!(piece(&app, object, PieceKind::Ribs).is_none());
    assert!(
        history_texts(&app).iter().any(|text| text
            .contains("beams, walls and columns cover the whole slab; no ribs are drawn.")),
        "{:?}",
        history_texts(&app)
    );
}

#[test]
fn a_boundary_under_three_corners_is_refused_and_keeps_its_corners() {
    let mut app = fresh_app(6);
    let entities = entity_count(&app);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "0,0");
    type_line(&mut app, "6,0");
    type_line(&mut app, "");
    assert_eq!(entity_count(&app), entities, "nothing is drawn");
    assert_eq!(active_name(&app), Some("SLAB"));
    assert!(
        prompt_of(&app).contains("at least three corners"),
        "{}",
        prompt_of(&app)
    );
}

#[test]
fn a_thickness_of_zero_is_refused_and_the_prompt_keeps_the_last_value() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "TH");
    type_line(&mut app, "0");
    assert!(
        prompt_of(&app).contains("Thickness must be"),
        "{}",
        prompt_of(&app)
    );
    assert!(
        prompt_of(&app).contains("Enter thickness in cm <25>"),
        "{}",
        prompt_of(&app)
    );
}

#[test]
fn the_type_and_thickness_last_used_stay_for_the_next_slab() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "T");
    type_line(&mut app, "XY");
    type_line(&mut app, "TH");
    type_line(&mut app, "20");
    type_line(&mut app, ""); // Enter at the prompt ends SLAB
    assert_eq!(active_name(&app), None);

    let _ = app.run_command_line("SLAB");
    assert!(
        prompt_of(&app).starts_with("Slab XY-DIR 20."),
        "{}",
        prompt_of(&app)
    );
}

#[test]
fn a_drawing_without_length_units_does_not_start_slab() {
    let mut app = fresh_app(0);
    let _ = app.run_command_line("SLAB");
    assert_eq!(active_name(&app), Some("UNITS"));
    assert!(prompt_of(&app).contains("Drawing units [Metres/Centimetres/Millimetres]"));
    assert_eq!(entity_count(&app), 0);
}

#[test]
fn regenerate_slab_rebuilds_the_band_after_the_beams_change() {
    let mut app = fresh_app(6);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    assert_corners(&band_corners(&app, object), &rect(0.0, 0.0, 6.0, 4.0));

    draw_bay(&mut app);
    regenerate_slab(scene_mut(&mut app), object).expect("the slab regenerates");
    assert_corners(&band_corners(&app, object), &rect(0.45, 0.45, 5.55, 3.55));
    assert!(piece(&app, object, PieceKind::Ribs).is_some());
    // Pick area, band, ribs and mark (4) + the rib type's label and its Z line (2) = 6.
    assert_eq!(
        pieces_of(&app, object).len(),
        6,
        "the old band, ribs, mark and rib type marks are replaced, not kept"
    );
}

#[test]
fn a_properties_type_edit_turns_a_hollow_slab_solid_and_back() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    select(&mut app, object);

    choose(&mut app, "struct_slab_type", "Solid");
    assert_eq!(layer_of(&app, object), "STR SOLID 25");
    assert!(piece(&app, object, PieceKind::SolidBand).is_none());
    assert!(piece(&app, object, PieceKind::Ribs).is_none());
    assert_eq!(mark(&app, object).value, "250");
    // A solid slab's mark is the one circle with its one text, as it always was.
    match piece(&app, object, PieceKind::SlabMark) {
        Some(EntityType::Insert(insert)) => assert_eq!(insert.block_name, "SLAB-MARK"),
        other => panic!("{other:?}"),
    }

    type_in(&mut app, "struct_thickness", "20");
    assert_eq!(layer_of(&app, object), "STR SOLID 20");
    assert_eq!(mark(&app, object).value, "200");

    choose(&mut app, "struct_slab_type", "Hollow X");
    assert_eq!(layer_of(&app, object), "STR X-DIR");
    assert!(piece(&app, object, PieceKind::Ribs).is_some());
    assert_eq!(mark(&app, object).value, "200");
    // And a hollow one's is the circle in three parts: 200 total, the 7 cm topping, 130 of rib depth.
    let texts: Vec<_> = hollow_mark(&app, object).attributes.iter().map(|a| a.value.clone()).collect();
    assert_eq!(texts, ["200", "70", "130"]);
    assert_corners(&band_corners(&app, object), &rect(0.45, 0.45, 5.55, 3.55));
}

#[test]
fn a_slab_and_its_pieces_survive_a_dxf_and_a_dwg_save() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    for text in ["SLAB", "Band", "45", ""] {
        type_line(&mut app, text);
    }
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);

    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(doc(&app), ext, DxfVersion::AC1032)
            .unwrap_or_else(|e| panic!("save {ext}: {e}"));
        let loaded = crate::io::load_bytes(&format!("slab.{ext}"), bytes)
            .unwrap_or_else(|e| panic!("reload {ext}: {e}"));
        let records: Vec<StructRecord> = loaded
            .entities()
            .filter_map(|entity| {
                StructRecord::from_xdata(&entity.common().extended_data)
                    .ok()
                    .flatten()
            })
            .collect();
        assert!(
            records.contains(&StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::HollowX,
                thickness_cm: 25.0,
                band_cm: 45.0,
                topping_cm: 7.0,
                rib: Some(automatic(1)),
                level: None,
            })),
            "{ext} keeps the slab record"
        );
        for part in [
            PieceKind::SolidBand,
            PieceKind::Ribs,
            PieceKind::SlabMark,
            PieceKind::RibMark,
        ] {
            assert!(
                records.contains(&StructRecord::Piece {
                    part,
                    parent: object,
                }),
                "{ext} keeps the {part:?} piece"
            );
        }
        let insert = loaded.entities().find_map(|entity| match entity {
            EntityType::Insert(insert) if insert.block_name == "SLAB-MARK-HOLLOW" => Some(insert),
            _ => None,
        }).expect("the mark INSERT survives");
        // The band is 45 cm, the thickness 25 cm and the topping 7 cm: 250, 70 and 180 mm.
        let texts: Vec<_> = insert.attributes.iter().map(|a| (a.tag.as_str(), a.value.as_str())).collect();
        assert_eq!(texts, [("SLAB", "250"), ("TOPPING", "70"), ("RIB", "180")], "{ext}");
        assert_eq!(insert.x_scale(), 0.08505);
        assert_hollow_mark_definition(&loaded);
    }
}

#[test]
fn slab_band_option_and_properties_regenerate_and_invalid_widths_leave_everything_unchanged() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    for text in ["SLAB", "Band"] { type_line(&mut app, text); }
    assert_eq!(prompt_of(&app), "Solid band width (cm) <30>:");
    for typed in ["0", "400"] {
        let before = all_entities(&app);
        let i = app.active_tab;
        let revision = app.tabs[i].scene.entity_revision;
        let undo = app.tabs[i].history.undo_stack.len();
        type_line(&mut app, typed);
        assert!(prompt_of(&app).contains("Band must be a finite length"));
        assert_eq!(app.tabs[i].slab_settings.band_cm, 30.0);
        assert_eq!(all_entities(&app), before);
        assert_eq!(app.tabs[i].scene.entity_revision, revision);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    }
    for text in ["45", "0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    let (object, _) = the_slab(&app);
    // Dropped 30 cm beams: .30/2 + .45 = .60 m inset from each centreline;
    // opposite edges are 6-.60=5.40 and 4-.60=3.40.
    assert_corners(&band_corners(&app, object), &rect(0.60, 0.60, 5.40, 3.40));
    assert_eq!(app.tabs[app.active_tab].slab_settings.band_cm, 45.0);
    let entity = doc(&app).get_entity(object).unwrap();
    let section = crate::app::structural_props::section(&entity.common().extended_data, &entity.common().layer).unwrap();
    let row = section.props.iter().find(|row| row.field == "struct_band").unwrap();
    assert_eq!(row.label, "Band (cm)");
    assert!(matches!(&row.value, crate::scene::model::object::PropValue::EditText(value) if value == "45"));
    select(&mut app, object);
    let i = app.active_tab;
    let before = all_entities(&app);
    let undo_depth = app.tabs[i].history.undo_stack.len();
    type_in(&mut app, "struct_band", "30");
    assert_corners(&band_corners(&app, object), &rect(0.45, 0.45, 5.55, 3.55));
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_depth + 1);
    undo(&mut app);
    assert_eq!(all_entities(&app), before);
    for typed in ["0", "400"] {
        let revision = app.tabs[i].scene.entity_revision;
        let undo_depth = app.tabs[i].history.undo_stack.len();
        type_in(&mut app, "struct_band", typed);
        assert!(last_error(&app).contains("Band must be a finite length"));
        assert_eq!(all_entities(&app), before);
        assert_eq!(app.tabs[i].scene.entity_revision, revision);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_depth);
    }
}

#[test]
fn a_band_45_slab_grows_its_opening_by_45_centimetres() {
    let mut app = fresh_app(6);
    opening(&mut app, "2.5,1.5", "3.5,2.5");
    draw_bay(&mut app);
    add_corner_columns(&mut app);
    for text in ["SLAB", "Band", "45", "Pick", "3,1", "", ""] {
        type_line(&mut app, text);
    }
    let (object, _) = the_slab(&app);
    // Beam inset .30/2 + .45 = .60, so the hollow zone is (.6,.6)..(5.4,3.4); the 40 cm corner
    // columns sit on the beams and take no band of their own. Opening (2.5,1.5)..(3.5,2.5)
    // grows .45 m to (2.05,1.05)..(3.95,2.95).
    assert_rib_loops(
        &app,
        object,
        &[corner_column_band(0.45), rect(2.05, 1.05, 3.95, 2.95)],
    );
}

fn assert_mark_definition(doc: &CadDocument) {
    use codec::entities::attribute_definition::{HorizontalAlignment, VerticalAlignment};
    let block = doc.block_records.get("SLAB-MARK").expect("the block definition");
    assert_eq!(block.base_point, codec::types::Vector3::ZERO);
    let circle = doc.entities_in_block("SLAB-MARK").find_map(|entity| match entity {
        EntityType::Circle(circle) => Some(circle),
        _ => None,
    }).expect("the circle");
    assert_eq!(circle.center, codec::types::Vector3::ZERO);
    assert_eq!(circle.radius, 3.1676931331219946);
    assert_eq!(circle.common.layer, "STR SLAB-MARK");
    let definition = doc.entities_in_block("SLAB-MARK").find_map(|entity| match entity {
        EntityType::AttributeDefinition(definition) => Some(definition),
        _ => None,
    }).expect("the ATTDEF");
    assert_eq!(definition.tag, "SLAB");
    assert_eq!(definition.prompt, "S-NO");
    assert_eq!(definition.default_value, "000");
    assert_eq!(definition.height, 2.500000000040359);
    // AutoCAD's start for the tag in romans.shx. Without that font only a stand-in could measure it, so
    // creation keeps this value and the save pass leaves it; with the real font both compute it
    // (logs/ac2/mlprobe/attdef-res.txt).
    let start = definition.insertion_point;
    assert!(
        (start.x + 3.619047619106043).abs() <= 1e-6 && (start.y + 1.2500000000198952).abs() <= 1e-6 && start.z == 0.0,
        "the mark definition starts where AutoCAD puts its tag: {start:?}"
    );
    assert_eq!(definition.alignment_point, codec::types::Vector3::new(-0.00000000000022737367544323206, 0.00000000000028421709430404007, 0.0));
    assert_eq!(definition.width_factor, 0.8);
    assert_eq!(definition.text_style, "ROMANS");
    assert_eq!(definition.common.layer, "STR SLAB-MARK");
    assert_eq!(definition.common.color, codec::types::Color::Index(3));
    assert_eq!(definition.horizontal_alignment, HorizontalAlignment::Center);
    assert_eq!(definition.vertical_alignment, VerticalAlignment::Middle);
}

/// The hollow mark block: the circle of the solid mark, a horizontal diameter and a vertical radius
/// down from the centre, and one attribute definition in each of the three parts (total above,
/// topping lower right, rib depth lower left) at the centroid of its part.
fn assert_hollow_mark_definition(doc: &CadDocument) {
    use codec::entities::attribute_definition::{HorizontalAlignment, VerticalAlignment};
    const RADIUS: f64 = 3.1676931331219946;
    let block = doc.block_records.get("SLAB-MARK-HOLLOW").expect("the block definition");
    assert_eq!(block.base_point, codec::types::Vector3::ZERO);
    let circle = doc
        .entities_in_block("SLAB-MARK-HOLLOW")
        .find_map(|entity| match entity {
            EntityType::Circle(circle) => Some(circle),
            _ => None,
        })
        .expect("the circle");
    assert_eq!(circle.center, codec::types::Vector3::ZERO);
    assert_eq!(circle.radius, RADIUS);
    assert_eq!(circle.common.layer, "STR SLAB-MARK");
    let near = |a: codec::types::Vector3, x: f64, y: f64| {
        (a.x - x).abs() < 1e-9 && (a.y - y).abs() < 1e-9 && a.z == 0.0
    };
    let lines: Vec<_> = doc
        .entities_in_block("SLAB-MARK-HOLLOW")
        .filter_map(|entity| match entity {
            EntityType::Line(line) => Some(line),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 2, "a diameter and a radius");
    assert!(
        lines.iter().any(|line| {
            (near(line.start, -RADIUS, 0.0) && near(line.end, RADIUS, 0.0))
                || (near(line.start, RADIUS, 0.0) && near(line.end, -RADIUS, 0.0))
        }),
        "the horizontal diameter"
    );
    assert!(
        lines.iter().any(|line| {
            (near(line.start, 0.0, 0.0) && near(line.end, 0.0, -RADIUS))
                || (near(line.start, 0.0, -RADIUS) && near(line.end, 0.0, 0.0))
        }),
        "the vertical radius down from the centre"
    );
    assert!(lines.iter().all(|line| line.common.layer == "STR SLAB-MARK"));
    // The centroid of a half disc from its diameter, and of a quarter disc from each radius.
    let centroid = RADIUS * 4.0 / (3.0 * std::f64::consts::PI);
    let definitions: Vec<_> = doc
        .entities_in_block("SLAB-MARK-HOLLOW")
        .filter_map(|entity| match entity {
            EntityType::AttributeDefinition(definition) => Some(definition),
            _ => None,
        })
        .collect();
    assert_eq!(definitions.len(), 3);
    for (tag, x, y) in [
        ("SLAB", 0.0, centroid),
        ("TOPPING", centroid, -centroid),
        ("RIB", -centroid, -centroid),
    ] {
        let definition = definitions
            .iter()
            .find(|definition| definition.tag == tag)
            .unwrap_or_else(|| panic!("the {tag} ATTDEF"));
        assert!(near(definition.alignment_point, x, y), "{tag}: {:?}", definition.alignment_point);
        assert_eq!(definition.text_style, "Arial");
        assert_eq!(definition.common.layer, "STR SLAB-MARK");
        assert_eq!(definition.horizontal_alignment, HorizontalAlignment::Center);
        assert_eq!(definition.vertical_alignment, VerticalAlignment::Middle);
    }
}

#[test]
fn every_slab_kind_has_one_reference_block_mark_at_the_drawing_scale() {
    for insunits in [6, 4] {
        // INSUNITS 6 is metres, 4 is millimetres: 1 m = 1000 mm.
        let (edge, scale, height) = if insunits == 6 { ("6,4", 0.08505, 0.151875) }
            else { ("6000,4000", 85.05, 151.875) };
        for kind in ["X", "Y", "XY", "Solid", "Flat"] {
            let mut app = fresh_app(insunits);
            let _ = app.run_command_line("SLAB");
            for text in ["T", kind, "0,0"] { type_line(&mut app, text); }
            if insunits == 6 {
                type_line(&mut app, "6,0");
                type_line(&mut app, edge);
                type_line(&mut app, "0,4");
            } else {
                type_line(&mut app, "6000,0");
                type_line(&mut app, edge);
                type_line(&mut app, "0,4000");
            }
            type_line(&mut app, "");
            type_line(&mut app, "");
            let object = the_slab(&app).0;
            assert_eq!(pieces_of(&app, object).iter().filter(|(part, _)| *part == PieceKind::SlabMark).count(), 1);
            let Some(EntityType::Insert(insert)) = piece(&app, object, PieceKind::SlabMark) else { panic!("the mark"); };
            assert_eq!(insert.x_scale(), scale);
            assert_eq!(insert.y_scale(), scale);
            assert_eq!(insert.z_scale(), scale);
            let attribute = mark(&app, object);
            assert_eq!(attribute.value, "250");
            assert_eq!(attribute.height, height);
            assert_eq!(attribute.text_style, "Arial");
            assert_eq!(doc(&app).text_styles.get("Arial").expect("Arial").font_file, "arial.ttf");
            // A solid or flat slab keeps the one circle with its one text, as it always had; a
            // hollow slab's mark is the circle in three parts.
            if matches!(kind, "Solid" | "Flat") {
                assert_eq!(insert.block_name, "SLAB-MARK");
                assert_mark_definition(doc(&app));
                assert!(!doc(&app).block_records.contains("SLAB-MARK-HOLLOW"));
            } else {
                assert_eq!(insert.block_name, "SLAB-MARK-HOLLOW");
                assert_hollow_mark_definition(doc(&app));
                assert!(!doc(&app).block_records.contains("SLAB-MARK"));
            }
        }
    }
}

#[test]
fn a_hollow_slab_uses_an_existing_hollow_mark_block_without_replacing_it() {
    let mut app = fresh_app(6);
    let attdef = |tag: &str| {
        let mut definition = codec::entities::AttributeDefinition::new(tag.into(), tag.into(), "0".into());
        definition.center();
        EntityType::AttributeDefinition(definition)
    };
    scene_mut(&mut app).define_block_from_owned_entities(vec![
        attdef("SLAB"), attdef("TOPPING"), attdef("RIB"), EntityType::Circle(codec::entities::Circle::new()),
    ], "SLAB-MARK-HOLLOW", DVec3::ZERO).expect("the existing block");
    let handle = doc(&app).block_records.get("SLAB-MARK-HOLLOW").expect("the block").handle;
    let before: Vec<_> = doc(&app).entities_in_block("SLAB-MARK-HOLLOW").cloned().collect();
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    assert_eq!(doc(&app).block_records.get("SLAB-MARK-HOLLOW").expect("the same block").handle, handle);
    assert_eq!(doc(&app).entities_in_block("SLAB-MARK-HOLLOW").cloned().collect::<Vec<_>>(), before);
    let insert = hollow_mark(&app, the_slab(&app).0);
    let texts: Vec<_> = insert.attributes.iter().map(|a| (a.tag.as_str(), a.value.as_str())).collect();
    assert_eq!(texts, [("SLAB", "250"), ("TOPPING", "70"), ("RIB", "180")]);
}

#[test]
fn a_slab_uses_an_existing_mark_block_and_arial_style_without_replacing_them() {
    let mut app = fresh_app(6);
    let mut definition = codec::entities::AttributeDefinition::new("SLAB".into(), "S-NO".into(), "000".into());
    definition.center();
    scene_mut(&mut app).define_block_from_owned_entities(vec![
        EntityType::AttributeDefinition(definition), EntityType::Circle(codec::entities::Circle::new()),
    ], "SLAB-MARK", DVec3::ZERO).expect("the existing block");
    let mut style = codec::tables::TextStyle::new("Arial");
    style.handle = doc_mut(&mut app).allocate_handle();
    style.font_file = "arial.ttf".to_owned();
    doc_mut(&mut app).text_styles.add(style.clone()).expect("the existing style");
    let handle = doc(&app).block_records.get("SLAB-MARK").expect("the block").handle;
    let before: Vec<_> = doc(&app).entities_in_block("SLAB-MARK").cloned().collect();
    let _ = app.run_command_line("SLAB");
    for text in ["T", "Solid", "0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    assert_eq!(doc(&app).block_records.get("SLAB-MARK").expect("the same block").handle, handle);
    assert_eq!(doc(&app).entities_in_block("SLAB-MARK").cloned().collect::<Vec<_>>(), before);
    assert_eq!(doc(&app).text_styles.get("Arial"), Some(&style));
    assert_eq!(mark(&app, the_slab(&app).0).value, "250");
}

#[test]
fn convert_turns_a_closed_polyline_into_a_slab_and_keeps_its_handle() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let outline = add_polyline(
        &mut app,
        &[(0.0, 0.0), (6.0, 0.0), (6.0, 4.0), (0.0, 4.0)],
        true,
    );

    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "C");
    feed(&mut app, StepInput::SelectionComplete(vec![outline]));
    type_line(&mut app, "");
    type_line(&mut app, "");

    assert_eq!(
        slab_record(&app, outline),
        Some(StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::HollowX,
            thickness_cm: 25.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            // Convert reaches the same commit: the new hollow slab is named `R -1`.
            rib: Some(automatic(1)),
            level: None,
        })),
        "the polyline keeps its handle as the slab"
    );
    assert_eq!(layer_of(&app, outline), "STR X-DIR");
    assert_corners(&band_corners(&app, outline), &rect(0.45, 0.45, 5.55, 3.55));
}

#[test]
fn convert_takes_an_open_polyline_whose_last_corner_is_its_first() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let outline = add_polyline(
        &mut app,
        &[(0.0, 0.0), (6.0, 0.0), (6.0, 4.0), (0.0, 4.0), (0.0, 0.0)],
        false,
    );
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "C");
    feed(&mut app, StepInput::SelectionComplete(vec![outline]));
    type_line(&mut app, "");
    type_line(&mut app, "");
    assert!(slab_record(&app, outline).is_some(), "converted");
}

#[test]
fn convert_skips_a_polyline_with_arcs_and_says_why() {
    let mut app = fresh_app(6);
    let mut arcs = LwPolyline::new();
    arcs.vertices.push(LwVertex::new(Vector2::new(0.0, 0.0)));
    let mut bulged = LwVertex::new(Vector2::new(6.0, 0.0));
    bulged.bulge = 0.5;
    arcs.vertices.push(bulged);
    arcs.vertices.push(LwVertex::new(Vector2::new(6.0, 4.0)));
    arcs.is_closed = true;
    let handle = app.tabs[app.active_tab]
        .scene
        .add_entity(EntityType::LwPolyline(arcs));

    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "C");
    feed(&mut app, StepInput::SelectionComplete(vec![handle]));
    type_line(&mut app, "");

    assert!(slab_record(&app, handle).is_none(), "nothing converted");
    assert!(
        app.command_line
            .last_error
            .clone()
            .unwrap_or_default()
            .contains("arcs (bulges)")
            || history_texts(&app)
                .iter()
                .any(|text| text.contains("arcs (bulges)")),
        "{:?} / {:?}",
        app.command_line.last_error,
        history_texts(&app)
    );
}

/// A polyline of `corners` on the drawing, closed or not; returns its handle.
fn add_polyline(app: &mut OpenCADStudio, corners: &[(f64, f64)], closed: bool) -> Handle {
    let mut poly = LwPolyline::new();
    poly.vertices = corners
        .iter()
        .map(|&(x, y)| LwVertex::new(Vector2::new(x, y)))
        .collect();
    poly.is_closed = closed;
    let i = app.active_tab;
    app.tabs[i].scene.add_entity(EntityType::LwPolyline(poly))
}

#[test]
fn one_undo_after_a_convert_restores_the_polyline_without_its_record() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let outline = add_polyline(
        &mut app,
        &[(0.0, 0.0), (6.0, 0.0), (6.0, 4.0), (0.0, 4.0)],
        true,
    );
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "C");
    feed(&mut app, StepInput::SelectionComplete(vec![outline]));
    type_line(&mut app, "");
    type_line(&mut app, "");
    assert!(slab_record(&app, outline).is_some());
    undo(&mut app);
    assert!(slab_record(&app, outline).is_none(), "the record is undone");
    assert!(
        doc(&app).get_entity(outline).is_some(),
        "the polyline is back"
    );
}

/// A 40 x 40 cm column whose outline runs from `min` to `max` (metres).
fn add_column_at(app: &mut OpenCADStudio, min: (f64, f64), max: (f64, f64)) -> Handle {
    // These fixtures are in metres: dimensions in cm are (max-min)*100.
    crate::modules::structure::column::test_support::draw(
        app,
        (max.0 - min.0) * 100.0,
        (max.1 - min.1) * 100.0,
        ColumnState::Continuous,
        DVec3::new((min.0 + max.0) / 2.0, (min.1 + max.1) / 2.0, 0.0),
        0.0,
    )
}

/// The bay's four corner columns: 40 x 40 cm, centred on the corners.
fn add_corner_columns(app: &mut OpenCADStudio) {
    for (x, y) in [(0.0, 0.0), (6.0, 0.0), (6.0, 4.0), (0.0, 4.0)] {
        add_column_at(app, (x - 0.2, y - 0.2), (x + 0.2, y + 0.2));
    }
}

fn corner_column_band(band: f64) -> Vec<(f64, f64)> {
    // 30 cm dropped beams cut at .15+b. The four 40 cm corner columns sit ON those beams, so they
    // take no band of their own (the engineer, 2026-11-20): only their raw outline (.20 from the
    // corner, inside the .15+b cut for any b >= .05) is cut, and the band keeps its straight
    // width b from the beams' faces with no step around the columns.
    let a = 0.15 + band;
    rect(a, a, 6.0 - a, 4.0 - a)
}

#[test]
fn a_top_frame_clicked_on_column_faces_picks_the_same_slab_band_as_zero() {
    let mut results = Vec::new();
    for top in [false, true] {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("COLUMN");
        for text in ["30x30", "0,0", "6,0", "6,4", "0,4", ""] { type_line(&mut app, text); }
        if top {
            // A 30 cm column face is .15 m from its centre. Top offsets the
            // clicked inner face to the right by .15 m, back into each column.
            for points in [["0,0.15", "6,0.15"], ["5.85,0", "5.85,4"],
                ["6,3.85", "0,3.85"], ["0.15,4", "0.15,0"]] {
                let _ = app.run_command_line("BEAM");
                for text in ["J", "T", points[0], points[1], "", ""] { type_line(&mut app, text); }
            }
        } else {
            draw_bay(&mut app);
        }
        let runs: Vec<_> = doc(&app).entities().filter_map(|entity| match entity {
            EntityType::MLine(line) => Some(line.vertices.iter().map(|vertex| (vertex.position.x, vertex.position.y)).collect::<Vec<_>>()),
            _ => None,
        }).collect();
        assert_eq!(runs, vec![vec![(0.0, 0.0), (6.0, 0.0)], vec![(6.0, 0.0), (6.0, 4.0)],
            vec![(6.0, 4.0), (0.0, 4.0)], vec![(0.0, 4.0), (0.0, 0.0)]]);
        let _ = app.run_command_line("SLAB");
        for text in ["P", "3,2", "", ""] { type_line(&mut app, text); }
        let (object, poly) = the_slab(&app);
        results.push((corners(&poly), band_corners(&app, object)));
    }
    assert_eq!(results[0], results[1]);
    assert_corners(&results[1].1, &rect(0.45, 0.45, 5.55, 3.55));
}

#[test]
fn corner_columns_do_not_cut_the_band_of_a_picked_bay() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    add_corner_columns(&mut app);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    type_line(&mut app, "3,2");
    type_line(&mut app, "");
    type_line(&mut app, "");

    let (object, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
    // 30 cm beam: .15 + .30 = .45; the 40 cm corner columns sit on the beams and take no band of
    // their own (the engineer's rule, 2026-11-20), so the band is the straight rectangle.
    assert_corners(&band_corners(&app, object), &corner_column_band(0.30));
}

/// Six 40 cm columns, two 12 m beam runs and three 4 m cross beams; the
/// face-to-face version breaks the long runs at the middle columns too.
fn draw_pick_frame(app: &mut OpenCADStudio, at_faces: bool, flush: bool) {
    let _ = app.run_command_line("COLUMN");
    type_line(app, "40x40");
    for point in ["0,0", "6,0", "12,0", "12,4", "6,4", "0,4"] {
        type_line(app, point);
    }
    type_line(app, "");
    // Half a 40 cm column is 0.2 m. A 30 cm beam flush with its lower
    // face has its centreline at -0.2 + 0.15 = -0.05 m.
    if at_faces {
        let bottom = if flush {
            [["0.2,-0.05", "5.8,-0.05"], ["6.2,-0.05", "11.8,-0.05"]]
        } else {
            [["0.2,0", "5.8,0"], ["6.2,0", "11.8,0"]]
        };
        for points in bottom {
            draw_beam(app, "30x70", "D", &points);
        }
        draw_beam(app, "30x70", "D", &["11.8,4", "6.2,4"]);
        draw_beam(app, "30x70", "D", &["5.8,4", "0.2,4"]);
    } else {
        let bottom = if flush {
            ["0,-0.05", "12,-0.05"]
        } else {
            ["0,0", "12,0"]
        };
        draw_beam(app, "30x70", "D", &bottom);
        draw_beam(app, "30x70", "D", &["12,4", "0,4"]);
    }
    for points in if at_faces {
        [["0,0.2", "0,3.8"], ["6,0.2", "6,3.8"], ["12,0.2", "12,3.8"]]
    } else {
        [["0,0", "0,4"], ["6,0", "6,4"], ["12,0", "12,4"]]
    } {
        draw_beam(app, "30x70", "D", &points);
    }
}

fn pick_left_bay(app: &mut OpenCADStudio) {
    let _ = app.run_command_line("SLAB");
    type_line(app, "P");
    type_line(app, "3,2");
    type_line(app, "");
}

#[test]
fn pick_in_a_six_column_frame_matches_the_corners_band_and_ribs_drawn_by_hand() {
    let mut app = fresh_app(6);
    draw_pick_frame(&mut app, false, false);
    pick_left_bay(&mut app);
    let (picked, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
    let picked_band = band_corners(&app, picked);
    let picked_ribs = rib(&app, picked);
    // The 40 cm columns sit on the 30 cm beams: .15 + .30 = .45 from the centrelines, no step
    // around any column.
    assert_bands_are(&app, picked, &[corner_column_band(0.30)], "picked frame");

    undo(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (typed, _) = the_slab(&app);
    let typed_ribs = rib(&app, typed);
    assert_corners(&picked_band, &band_corners(&app, typed));
    assert_corners(&hatch_ring(&picked_ribs), &hatch_ring(&typed_ribs));
    assert_eq!(picked_ribs.pattern, typed_ribs.pattern);
    assert_eq!(picked_ribs.pattern_angle, typed_ribs.pattern_angle);
    assert_eq!(picked_ribs.pattern_scale, typed_ribs.pattern_scale);
    assert_bands_are(&app, typed, &[corner_column_band(0.30)], "typed frame");
}

#[test]
fn pick_carries_beams_from_the_column_faces_to_the_centreline_crossings() {
    let mut app = fresh_app(6);
    draw_pick_frame(&mut app, true, false);
    pick_left_bay(&mut app);
    let (_, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
}

#[test]
fn pick_uses_the_flush_beams_crossing_inside_the_column() {
    let mut app = fresh_app(6);
    draw_pick_frame(&mut app, true, true);
    pick_left_bay(&mut app);
    let (_, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, -0.05, 6.0, 4.0));
}

#[test]
fn pick_meets_a_continuous_flush_beam_through_the_middle_column_without_an_open_end_note() {
    let mut app = fresh_app(6);
    draw_pick_frame(&mut app, false, true);
    pick_left_bay(&mut app);
    let (_, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, -0.05, 6.0, 4.0));
    assert!(!said(&app, "open end"), "{:?}", history_texts(&app));
}

#[test]
fn pick_meets_beams_along_a_rotated_columns_axes_at_the_corner() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("COLUMN");
    type_line(&mut app, "40x40");
    type_line(&mut app, "ANGLE");
    type_line(&mut app, "30");
    type_line(&mut app, "0,0");
    type_line(&mut app, "");
    // Rotate the 6 x 4 m bay by the column's 30 degrees:
    // (x, y) -> (x cos 30 - y sin 30, x sin 30 + y cos 30).
    // A 40 cm column's faces on those axes are 0.2 m from the centre.
    let (s, c) = 30f64.to_radians().sin_cos();
    let rotate = |x: f64, y: f64| (x * c - y * s, x * s + y * c);
    for (from, to) in [
        ((0.2, 0.0), (6.0, 0.0)),
        ((6.0, 0.0), (6.0, 4.0)),
        ((6.0, 4.0), (0.0, 4.0)),
        ((0.0, 4.0), (0.0, 0.2)),
    ] {
        let (x, y) = rotate(from.0, from.1);
        let from = format!("{x},{y}");
        let (x, y) = rotate(to.0, to.1);
        let to = format!("{x},{y}");
        draw_beam(&mut app, "30x70", "D", &[from.as_str(), to.as_str()]);
    }
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    let (x, y) = rotate(3.0, 2.0);
    type_line(&mut app, &format!("{x},{y}"));
    type_line(&mut app, "");
    let (_, poly) = the_slab(&app);
    assert_corners(
        &corners(&poly),
        &[
            rotate(0.0, 0.0),
            rotate(6.0, 0.0),
            rotate(6.0, 4.0),
            rotate(0.0, 4.0),
        ],
    );
    assert!(!said(&app, "open end"), "{:?}", history_texts(&app));
}

#[test]
fn pick_carries_a_wall_end_through_a_column_to_the_boundary_beam() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    add_column_at(&mut app, (2.8, -0.2), (3.2, 0.2));
    add_column_at(&mut app, (2.8, 3.8), (3.2, 4.2));
    let _ = app.run_command_line("WALL");
    type_line(&mut app, "25");
    type_line(&mut app, "3,0.2");
    type_line(&mut app, "3,3.8");
    type_line(&mut app, "");
    type_line(&mut app, "");
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    type_line(&mut app, "1.5,2");
    type_line(&mut app, "");

    let (object, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 3.0, 4.0));
    // Wall face + band is .125 + .30 = .425: x=2.575. The 40 cm columns sit on the bottom and top
    // beams (and the wall ends in them), so they take no band of their own: no .075 m steps
    // beside the wall, only the straight rectangle.
    assert_corners(
        &band_corners(&app, object),
        &rect(0.45, 0.45, 2.575, 3.55),
    );
    assert!(!said(&app, "open end"), "{:?}", history_texts(&app));
}

#[test]
fn pick_joins_a_single_offset_end_to_the_column_centre_when_no_carried_lines_cross() {
    let mut app = fresh_app(6);
    add_column_at(&mut app, (-0.2, -0.2), (0.2, 0.2));
    // Only the bottom beam ends in the column, half of its 0.2 m half width
    // off centre: 0.2 / 2 = 0.1 m. Its centre foot is (0, 0.1), joined to
    // (0, 0). The diagonal y = -x/6 meets the end's line y = 0.1 at
    // x = -0.6, outside the column. At y = 4 its x is -6 * 4 = -24;
    // its other end has y = -2 * 0.2 = -0.4 and x = 6 * 0.4 = 2.4.
    // The perpendicular right beam, x = 6, misses the column. Only the
    // foot-to-centre connection meets the diagonal inside the column.
    draw_beam(&mut app, "30x70", "D", &["0.2,0.1", "6,0.1"]);
    draw_beam(&mut app, "30x70", "D", &["6,0.1", "6,4"]);
    draw_beam(&mut app, "30x70", "D", &["6,4", "-24,4"]);
    draw_beam(&mut app, "30x70", "D", &["-24,4", "2.4,-0.4"]);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "T");
    type_line(&mut app, "SOLID");
    type_line(&mut app, "P");
    type_line(&mut app, "3,2");
    type_line(&mut app, "");

    let (_, poly) = the_slab(&app);
    // (0, 0) and (0, 0.1) are in the column; all other vertices are on
    // the bottom, right, top or diagonal source centrelines.
    assert_corners(
        &corners(&poly),
        &[(0.0, 0.0), (0.0, 0.1), (6.0, 0.1), (6.0, 4.0), (-24.0, 4.0)],
    );
}

#[test]
fn structcheck_has_no_slab_vertex_warning_for_a_picked_regular_frame() {
    let mut app = fresh_app(6);
    draw_pick_frame(&mut app, false, false);
    // Ribs along the short span (Y), as the rib rule gives a 6 x 4 bay: no warning.
    let _ = app.run_command_line("SLAB");
    for text in ["T", "Y", "P", "3,2", ""] {
        type_line(&mut app, text);
    }
    let (_, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
    let _ = app.dispatch_command("STRUCTCHECK");
    let history = app.command_line.history_plain_text();
    assert!(history.contains("No structural warnings."), "{history}");
    assert!(
        !history_texts(&app)
            .iter()
            .any(|text| text.contains("Slab ") && text.contains(" vertex at ")),
        "{history}"
    );
}

#[test]
fn etabsout_keeps_the_picked_frames_four_slab_corners_and_original_beam_lines() {
    let mut app = fresh_app(6);
    draw_pick_frame(&mut app, false, false);
    let beams_before = beam_vertices(&app);
    // The two long runs stay whole at the middle cross beam's T ends;
    // the five source beams therefore remain these five LINEs.
    let source_lines: [([f64; 2], [f64; 2]); 5] = [
        ([0.0, 0.0], [12.0, 0.0]),
        ([12.0, 4.0], [0.0, 4.0]),
        ([0.0, 0.0], [0.0, 4.0]),
        ([6.0, 0.0], [6.0, 4.0]),
        ([12.0, 0.0], [12.0, 4.0]),
    ];
    let mut lines_before: Vec<_> = source_lines
        .into_iter()
        .map(|(from, to)| (from.map(f64::to_bits), to.map(f64::to_bits)))
        .collect();
    lines_before.sort();
    pick_left_bay(&mut app);
    assert_eq!(beam_vertices(&app), beams_before);

    let path = std::env::temp_dir()
        .join(format!("tyrex_slab_pick_export_{}.dxf", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let _ = app.dispatch_command(&format!("ETABSOUT {}", path.display()));
    let history = app.command_line.history_plain_text();
    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{error}: {history}"));
    let loaded = crate::io::load_bytes("slab-pick-export.dxf", bytes).expect("it reloads");
    let slabs: Vec<_> = loaded
        .entities()
        .filter_map(|entity| match entity {
            EntityType::LwPolyline(poly) if poly.common.layer == "DXF X-DIR" => Some(poly),
            _ => None,
        })
        .collect();
    assert_eq!(slabs.len(), 1);
    assert!(slabs[0].is_closed);
    assert_corners(&corners(slabs[0]), &rect(0.0, 0.0, 6.0, 4.0));
    let mut lines_after: Vec<_> = loaded
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Line(line) if line.common.layer == "DXF B 30x70" => Some((
                [line.start.x.to_bits(), line.start.y.to_bits()],
                [line.end.x.to_bits(), line.end.y.to_bits()],
            )),
            _ => None,
        })
        .collect();
    lines_after.sort();
    assert_eq!(lines_after, lines_before, "the beam LINEs are unchanged");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_dangling_beam_stub_is_left_out_of_the_boundary_and_its_open_end_reported() {
    for with_column in [false, true] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        draw_beam(&mut app, "30x70", "D", &["0,2", "3,2"]);
        if with_column {
            // Centre = ((2.9 + 3.3)/2, (1.9 + 2.3)/2) = (3.1, 2.1),
            // away from the source end (3, 2) that the note must name.
            add_column_at(&mut app, (2.9, 1.9), (3.3, 2.3));
        }
        let _ = app.run_command_line("SLAB");
        type_line(&mut app, "P");
        type_line(&mut app, "4,1");
        type_line(&mut app, "");
        type_line(&mut app, "");

        let (object, _) = the_slab(&app);
        // Free cap x=3+.30=3.30; beam sides y=2±.45.
        // The optional column (2.9,1.9)..(3.3,2.3) sits on the beam's end (its body reaches x=3), so
        // it takes no band of its own: no step around it. The beam's free end is inside the column,
        // so the beam still runs on through to the band past the column's far face, 3.3+.30=3.60.
        let notch = if with_column {
            vec![
                (0.45, 0.45),
                (5.55, 0.45),
                (5.55, 3.55),
                (0.45, 3.55),
                (0.45, 2.45),
                (3.60, 2.45),
                (3.60, 1.55),
                (0.45, 1.55),
            ]
        } else {
            vec![
                (0.45, 0.45),
                (5.55, 0.45),
                (5.55, 3.55),
                (0.45, 3.55),
                (0.45, 2.45),
                (3.30, 2.45),
                (3.30, 1.55),
                (0.45, 1.55),
            ]
        };
        assert_corners(&band_corners(&app, object), &notch);
        let history = history_texts(&app);
        assert!(
            history
                .iter()
                .any(|text| text.contains("open end at (3.00, 2.00) m")),
            "{history:?}"
        );
        assert!(
            history
                .iter()
                .filter(|text| text.contains("open end at "))
                .all(|text| text.contains("open end at (3.00, 2.00) m")),
            "{history:?}"
        );
    }
}

#[test]
fn a_pick_inside_a_column_says_so_and_draws_nothing() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    add_column_at(&mut app, (-0.2, -0.2), (0.2, 0.2));
    let entities = entity_count(&app);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    type_line(&mut app, "0.1,0.1");
    assert_eq!(entity_count(&app), entities, "nothing is drawn");
    assert!(
        prompt_of(&app).contains("inside a column"),
        "{}",
        prompt_of(&app)
    );
}

#[test]
fn a_typed_boundary_that_crosses_itself_is_refused_and_keeps_its_corners() {
    let mut app = fresh_app(6);
    let entities = entity_count(&app);
    let _ = app.run_command_line("SLAB");
    for point in ["0,0", "6,4", "6,0", "0,4"] {
        type_line(&mut app, point);
    }
    type_line(&mut app, "");
    assert_eq!(entity_count(&app), entities, "nothing is drawn");
    assert_eq!(active_name(&app), Some("SLAB"), "still at the prompt");
    assert!(
        prompt_of(&app).contains("crosses itself"),
        "{}",
        prompt_of(&app)
    );
}

#[test]
fn an_edge_within_a_centimetre_of_a_beam_it_is_not_inside_is_reported_and_treated_as_free() {
    let mut app = fresh_app(6);
    // A 1 cm wide beam whose centreline is 8 mm above the bottom edge: the edge is
    // outside its 5 mm half width, so it is not on the beam, and it is that close.
    draw_beam(&mut app, "1x70", "D", &["0,0.008", "6,0.008"]);
    draw_beam(&mut app, "30x70", "D", &["6,0", "6,4"]);
    draw_beam(&mut app, "30x70", "D", &["6,4", "0,4"]);
    draw_beam(&mut app, "30x70", "D", &["0,4", "0,0"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);

    let (object, _) = the_slab(&app);
    // The narrow beam cut reaches .008+.01/2+.30=.313.
    assert_corners(
        &band_corners(&app, object),
        &[(0.45, 0.313), (5.55, 0.313), (5.55, 3.55), (0.45, 3.55)],
    );
}

#[test]
fn an_edge_a_few_millimetres_off_a_wide_beam_takes_the_band_from_its_face() {
    let mut app = fresh_app(6);
    // The bottom beam's centreline is 4 mm above the bottom edge: the edge is inside
    // the 30 cm beam, so the band starts 30 cm from the beam's inner face.
    draw_beam(&mut app, "30x70", "D", &["0,0.004", "6,0.004"]);
    draw_beam(&mut app, "30x70", "D", &["6,0", "6,4"]);
    draw_beam(&mut app, "30x70", "D", &["6,4", "0,4"]);
    draw_beam(&mut app, "30x70", "D", &["0,4", "0,0"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);

    let (object, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
    assert_corners(&band_corners(&app, object), &rect(0.45, 0.454, 5.55, 3.55));
}

#[test]
fn a_slab_mark_is_centred_and_its_alignment_point_survives_dxf() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "T");
    type_line(&mut app, "SOLID");
    type_line(&mut app, "TH");
    type_line(&mut app, "15");
    for point in ["0,0", "6,0", "6,4", "0,4"] {
        type_line(&mut app, point);
    }
    type_line(&mut app, "");
    type_line(&mut app, "");

    let bytes = crate::io::save_to_bytes(doc(&app), "dxf", DxfVersion::AC1032)
        .expect("the drawing saves as DXF");
    let loaded = crate::io::load_bytes("slab-mark.dxf", bytes).expect("it reloads");
    let mark = loaded
        .entities()
        .find_map(|entity| match entity {
            EntityType::Insert(insert) if insert.block_name == "SLAB-MARK" => {
                assert_eq!(insert.attributes.len(), 1);
                assert_eq!(insert.attributes[0].value, "150");
                assert_eq!(insert.insert_point, insert.attributes[0].alignment_point);
                Some(insert.attributes[0].clone())
            }
            _ => None,
        })
        .expect("the mark survives the DXF round trip");
    let alignment = mark.alignment_point;
    assert!(
        (alignment.x - 3.0).abs() < 1e-9 && (alignment.y - 2.0).abs() < 1e-9,
        "the alignment point is the centroid: {alignment:?}"
    );
    let expected = crate::entities::text_start::attribute_text_start(&mark, "Arial")
        .expect("Arial metrics").expect("justified mark");
    assert!((mark.insertion_point.x - expected.x).abs() < 1e-6);
    assert!((mark.insertion_point.y - expected.y).abs() < 1e-6);
}

#[test]
fn a_type_edit_reports_the_ribs_it_removed_and_the_mark_it_added() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    let old_ribs = piece_handle(&app, object, PieceKind::Ribs).expect("the ribs");
    let old_band = piece_handle(&app, object, PieceKind::SolidBand).expect("the band");

    StructRecord::Object(StructKind::Slab {
        slab_type: SlabType::Solid,
        thickness_cm: 20.0,
        band_cm: 30.0,
        topping_cm: 7.0,
        rib: None,
        level: None,
    })
    .write(doc_mut(&mut app), object)
    .expect("the record is written");
    let report = crate::structural::on_record_changed_report(scene_mut(&mut app), object)
        .expect("the change applies");

    assert!(
        report.removed.contains(&old_ribs) && report.removed.contains(&old_band),
        "{report:?}"
    );
    assert!(report.notices.is_empty(), "{:?}", report.notices);
    assert!(
        doc(&app).get_entity(old_ribs).is_none(),
        "the old ribs are gone"
    );
    let mark_handle = piece_handle(&app, object, PieceKind::SlabMark).expect("the new mark");
    assert!(report.added.contains(&mark_handle), "{report:?}");
    assert!(
        report
            .changes()
            .iter()
            .any(|(handle, kind)| *handle == old_ribs
                && matches!(kind, crate::scene::ChangeKind::Removed)),
        "the scene is told the ribs are removed"
    );
    assert!(
        report
            .changes()
            .iter()
            .any(|(handle, kind)| *handle == mark_handle
                && matches!(kind, crate::scene::ChangeKind::Added)),
        "the scene is told the mark is new"
    );
    assert_eq!(mark(&app, object).value, "200");
}

#[test]
fn a_band_that_cannot_be_drawn_after_an_applied_edit_is_a_notice_not_an_error() {
    let mut app = fresh_app(6);
    // A 0.8 m bay: 45 cm from each side leaves nothing inside.
    draw_beam(&mut app, "30x70", "D", &["0,0", "0.8,0"]);
    draw_beam(&mut app, "30x70", "D", &["0.8,0", "0.8,0.8"]);
    draw_beam(&mut app, "30x70", "D", &["0.8,0.8", "0,0.8"]);
    draw_beam(&mut app, "30x70", "D", &["0,0.8", "0,0"]);
    draw_slab(&mut app, &["0,0", "0.8,0", "0.8,0.8", "0,0.8"]);
    let (object, _) = the_slab(&app);

    StructRecord::Object(StructKind::Slab {
        slab_type: SlabType::Solid,
        thickness_cm: 25.0,
        band_cm: 30.0,
        topping_cm: 7.0,
        rib: None,
        level: None,
    })
    .write(doc_mut(&mut app), object)
    .expect("the record is written");
    crate::structural::on_record_changed_report(scene_mut(&mut app), object)
        .expect("the solid edit applies");

    StructRecord::Object(StructKind::Slab {
        slab_type: SlabType::HollowX,
        thickness_cm: 25.0,
        band_cm: 30.0,
        topping_cm: 7.0,
        rib: None,
        level: None,
    })
    .write(doc_mut(&mut app), object)
    .expect("the record is written");
    let report = crate::structural::on_record_changed_report(scene_mut(&mut app), object)
        .expect("the edit is applied, so it is not refused");

    assert!(
        report.notices.iter().any(|text| text
            .contains("beams, walls and columns cover the whole slab; no ribs are drawn.")),
        "{report:?}"
    );
    assert!(piece(&app, object, PieceKind::Ribs).is_none());
    assert_eq!(layer_of(&app, object), "STR X-DIR", "the edit is applied");
}

#[test]
fn planning_a_regeneration_writes_nothing_until_it_is_applied() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    let before = entity_count(&app);
    let record = StructRecord::Object(StructKind::Slab {
        slab_type: SlabType::Flat,
        thickness_cm: 12.0,
        band_cm: 30.0,
        topping_cm: 7.0,
        rib: None,
        level: None,
    });
    let plan = crate::modules::structure::slab::plan_regenerate(doc(&app), object, &record)
        .expect("the plan is made")
        .expect("the entity is a slab");
    assert_eq!(entity_count(&app), before, "planning writes nothing");
    // Pick area, band, ribs, old mark (4) + the rib type's label and its Z line (2) = 6 to go.
    assert_eq!(
        plan.remove.len(),
        6,
        "the band, ribs, old mark and rib type marks are to go"
    );
    assert_eq!(plan.add.len(), 2, "the pick area and the mark are to come");
}

fn rib_named(name: &str) -> RibSpec {
    RibSpec {
        name: name.to_owned(),
        width_cm: 12.0,
        reinforcement: "2T12 + 1T10".to_owned(),
    }
}

/// The slab's record with its type and rib type set, applied the way a Properties edit
/// applies it: the pieces regenerate and the report says what changed.
fn set_slab_rib(
    app: &mut OpenCADStudio,
    object: Handle,
    slab_type: SlabType,
    rib: Option<RibSpec>,
) -> crate::structural::ChangeReport {
    StructRecord::Object(StructKind::Slab {
        slab_type,
        thickness_cm: 25.0,
        band_cm: 30.0,
        topping_cm: 7.0,
        rib,
        level: None,
    })
    .write(doc_mut(app), object)
    .expect("the record is written");
    crate::structural::on_record_changed_report(scene_mut(app), object)
        .expect("the change applies")
}

/// The rib type's label and Z lines of `object`, as they are in the drawing.
fn rib_marks(app: &OpenCADStudio, object: Handle) -> Vec<EntityType> {
    pieces_of(app, object)
        .into_iter()
        .filter(|(part, _)| *part == PieceKind::RibMark)
        .map(|(_, entity)| entity)
        .collect()
}

/// The rib marks split into the labels (texts) and the Z lines (polylines).
fn rib_label_and_lines(marks: &[EntityType]) -> (Vec<codec::entities::Text>, Vec<LwPolyline>) {
    let mut texts = Vec::new();
    let mut lines = Vec::new();
    for mark in marks {
        match mark {
            EntityType::Text(text) => texts.push(text.clone()),
            EntityType::LwPolyline(line) => lines.push(line.clone()),
            other => panic!("a rib mark is a text or a polyline: {other:?}"),
        }
    }
    (texts, lines)
}

/// A Z line's shaft direction: from its second vertex to its third (vertices 1 to 2),
/// the two ticks being the first and the last vertex.
fn shaft_direction(line: &LwPolyline) -> (f64, f64) {
    let start = line.vertices[1].location;
    let end = line.vertices[2].location;
    (end.x - start.x, end.y - start.y)
}

fn assert_point(actual: (f64, f64), want: (f64, f64), what: &str) {
    assert!(
        (actual.0 - want.0).abs() < 1e-7 && (actual.1 - want.1).abs() < 1e-7,
        "{what}: {actual:?}, expected {want:?}"
    );
}

// Hand calculation of a rib type's line on the 6 x 4 m slab, in metres (slab.rs, rib_mark):
//   the thickness circle's radius = 3.1676931331 x 0.08505 = 0.2694123010;
//   d = 0.2694123010 + 0.1 (clearance) + 0.03 (label gap) + 0.25 (label height) = 0.6494123010,
//     the distance of the shaft from the mark's centre, so that the label, which stands
//     on the line's left, is 0.1 clear of the circle on whichever side the line is;
//   a tick of 0.25 at 36 degrees to the shaft: 0.25 cos 36 = 0.25 x 0.8090169944 = 0.2022542486
//     along the shaft, 0.25 sin 36 = 0.25 x 0.5877852523 = 0.1469463131 across it.
const RIB_D: f64 = 0.649_412_301_0;
const TICK_ALONG: f64 = 0.202_254_248_6;
const TICK_ACROSS: f64 = 0.146_946_313_1;
const MARK_CLEAR: f64 = 0.369_412_301_0; // the circle's radius + 0.1

/// The Z line of an X rib line whose shaft runs from (`x0`, `y`) to (`x1`, `y`), with
/// its ticks: the first below and to the right of the start, the last above and to the
/// left of the end.
fn x_line(x0: f64, x1: f64, y: f64) -> Vec<(f64, f64)> {
    vec![
        (x0 + TICK_ALONG, y - TICK_ACROSS),
        (x0, y),
        (x1, y),
        (x1 - TICK_ALONG, y + TICK_ACROSS),
    ]
}

/// The Z line of a Y rib line whose shaft runs from (`x`, `y0`) to (`x`, `y1`): the
/// shaft's direction turned 90 degrees, so the first tick is to the right of the start
/// and above it, and the last tick to the left of the end and below it.
fn y_line(x: f64, y0: f64, y1: f64) -> Vec<(f64, f64)> {
    vec![
        (x + TICK_ACROSS, y0 + TICK_ALONG),
        (x, y0),
        (x, y1),
        (x - TICK_ACROSS, y1 - TICK_ALONG),
    ]
}

fn label_at(label: &codec::entities::Text) -> (f64, f64) {
    let at = label.alignment_point.expect("a justified label");
    (at.x, at.y)
}

/// The four dropped 30x70 beams of a 6 x 4 m bay whose lower-left corner is (`x0`, 0).
fn draw_bay_at(app: &mut OpenCADStudio, x0: f64) {
    let corner = |dx: f64, y: f64| format!("{},{}", x0 + dx, y);
    let (a, b, c, d) = (
        corner(0.0, 0.0),
        corner(6.0, 0.0),
        corner(6.0, 4.0),
        corner(0.0, 4.0),
    );
    draw_beam(app, "30x70", "D", &[&a, &b]);
    draw_beam(app, "30x70", "D", &[&b, &c]);
    draw_beam(app, "30x70", "D", &[&c, &d]);
    draw_beam(app, "30x70", "D", &[&d, &a]);
}

/// The slab whose outline's left edge is at x = `x0`: its handle, thickness (cm) and rib type.
fn slab_rib_at(app: &OpenCADStudio, x0: f64) -> (Handle, f64, Option<RibSpec>) {
    for (handle, poly, record) in slab_objects(app) {
        let left = poly
            .vertices
            .iter()
            .map(|vertex| vertex.location.x)
            .fold(f64::INFINITY, f64::min);
        if (left - x0).abs() < 1e-9 {
            let StructRecord::Object(StructKind::Slab {
                thickness_cm, rib, ..
            }) = record
            else {
                unreachable!("slab_objects keeps slabs only");
            };
            return (handle, thickness_cm, rib);
        }
    }
    panic!("no slab starts at x = {x0}");
}

#[test]
fn a_ribbed_hollow_slab_draws_its_rib_name_with_the_z_line_of_each_direction() {
    let name = "\u{639}1";
    for (slab_type, line_count) in [
        (SlabType::HollowX, 1),
        (SlabType::HollowY, 1),
        (SlabType::HollowXY, 2),
    ] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
        let (object, _) = the_slab(&app);
        assert_eq!(
            rib_marks(&app, object).len(),
            2,
            "a slab drawn plain is already a hollow slab with its rib type R -1: its name and one Z line"
        );

        set_slab_rib(&mut app, object, slab_type, Some(rib_named(name)));
        let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
        // One label per direction: a line and its label go together.
        assert_eq!(texts.len(), line_count, "{slab_type:?}: the name is drawn once per line");
        assert_eq!(lines.len(), line_count, "{slab_type:?}");
        for label in &texts {
            assert_eq!(label.value, name);
            assert_eq!(label.common.layer, "STR SLAB-MARK");
            assert_eq!(label.style, "Arial");
            assert!((label.height - 0.25).abs() < 1e-9, "the label is 0.25 m high");
            assert!((label.width_factor - 0.9).abs() < 1e-9);

            // Beside the thickness mark, not over it, and inside the slab.
            let at = mark_place(&app, object);
            let p = label_at(label);
            let apart = ((p.0 - at.x).powi(2) + (p.1 - at.y).powi(2)).sqrt();
            assert!(apart > 0.4, "{slab_type:?}: the label is {apart} m from the mark");
            assert!(p.0 > 0.0 && p.0 < 6.0 && p.1 > 0.0 && p.1 < 4.0, "{p:?}");
        }
        for line in &lines {
            assert_eq!(line.common.layer, "STR SLAB-MARK");
            assert!(!line.is_closed, "a Z line is an open polyline");
            assert_eq!(line.vertices.len(), 4, "a tick, the shaft and a tick");
            for vertex in &line.vertices {
                let (x, y) = (vertex.location.x, vertex.location.y);
                assert!(x > 0.0 && x < 6.0 && y > 0.0 && y < 4.0, "{line:?}");
            }
        }

        // The shaft runs along +X for a hollow X slab, +Y for a hollow Y slab, both for
        // a hollow XY slab. It is 0.6 of the slab's chord: 0.6 x 6 = 3.6 along X,
        // 0.6 x 4 = 2.4 along Y.
        let shafts: Vec<(f64, f64)> = lines.iter().map(shaft_direction).collect();
        let along_x = shafts
            .iter()
            .filter(|d| (d.0 - 3.6).abs() < 1e-9 && d.1.abs() < 1e-9)
            .count();
        let along_y = shafts
            .iter()
            .filter(|d| (d.1 - 2.4).abs() < 1e-9 && d.0.abs() < 1e-9)
            .count();
        match slab_type {
            SlabType::HollowX => assert_eq!((along_x, along_y), (1, 0), "{shafts:?}"),
            SlabType::HollowY => assert_eq!((along_x, along_y), (0, 1), "{shafts:?}"),
            _ => assert_eq!((along_x, along_y), (1, 1), "{shafts:?}"),
        }
    }
}

#[test]
fn a_solid_or_flat_slab_keeps_its_rib_type_and_draws_no_rib_mark() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    for slab_type in [SlabType::Solid, SlabType::Flat] {
        let report = set_slab_rib(&mut app, object, slab_type, Some(rib_named("R1")));
        assert!(rib_marks(&app, object).is_empty(), "{slab_type:?}");
        assert!(report.notices.is_empty(), "{report:?}");
        assert_eq!(
            slab_record(&app, object),
            Some(StructRecord::Object(StructKind::Slab {
                slab_type,
                thickness_cm: 25.0,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: Some(rib_named("R1")),
                level: None,
            })),
            "{slab_type:?} keeps the rib type as data"
        );
    }
    // Back to a hollow slab: the kept rib type is drawn again.
    set_slab_rib(&mut app, object, SlabType::HollowX, Some(rib_named("R1")));
    assert_eq!(rib_marks(&app, object).len(), 2, "the name and one Z line");
}

#[test]
fn a_rib_type_edit_replaces_its_marks_and_clearing_it_removes_them() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    let handles = |app: &OpenCADStudio| -> Vec<Handle> {
        rib_marks(app, object)
            .iter()
            .map(|mark| mark.common().handle)
            .collect()
    };

    set_slab_rib(&mut app, object, SlabType::HollowX, Some(rib_named("R1")));
    let first = handles(&app);
    assert_eq!(first.len(), 2, "the name and one Z line");

    let report = set_slab_rib(&mut app, object, SlabType::HollowX, Some(rib_named("R2")));
    for old in &first {
        assert!(report.removed.contains(old), "{report:?}");
        assert!(doc(&app).get_entity(*old).is_none(), "the old rib mark is gone");
    }
    let second = handles(&app);
    for new in &second {
        assert!(report.added.contains(new), "{report:?}");
    }
    let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
    assert_eq!((texts.len(), lines.len()), (1, 1));
    assert_eq!(texts[0].value, "R2");

    let report = set_slab_rib(&mut app, object, SlabType::HollowX, None);
    assert!(rib_marks(&app, object).is_empty());
    for old in &second {
        assert!(report.removed.contains(old), "{report:?}");
    }
    assert_eq!(
        pieces_of(&app, object)
            .iter()
            .filter(|(part, _)| *part == PieceKind::SlabMark)
            .count(),
        1,
        "the thickness mark stays, once"
    );
}

#[test]
fn the_rib_label_and_its_z_line_keep_clear_of_an_opening() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    // An opening at the slab centre, where the thickness mark stands.
    opening(&mut app, "2.5,1.5", "3.5,2.5");
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    let report = set_slab_rib(&mut app, object, SlabType::HollowX, Some(rib_named("R1")));

    let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
    assert_eq!((texts.len(), lines.len()), (1, 1));
    let in_opening = |x: f64, y: f64| x > 2.5 && x < 3.5 && y > 1.5 && y < 2.5;
    let p = label_at(&texts[0]);
    assert!(!in_opening(p.0, p.1), "the label is at {p:?}");
    for vertex in &lines[0].vertices {
        assert!(
            !in_opening(vertex.location.x, vertex.location.y),
            "a Z vertex is at {:?}",
            vertex.location
        );
    }
    // The shaft itself does not cross the opening: sample it every 0.05 m.
    let (start, end) = (lines[0].vertices[1].location, lines[0].vertices[2].location);
    for step in 0..=100 {
        let t = f64::from(step) / 100.0;
        let (x, y) = (start.x + t * (end.x - start.x), start.y + t * (end.y - start.y));
        assert!(!in_opening(x, y), "the shaft crosses the opening at ({x}, {y})");
    }
    assert!(
        !report.notices.iter().any(|notice| notice.contains("rib type")),
        "{report:?}"
    );
    // And it is still clear of the thickness mark, which the opening moved.
    let at = mark_place(&app, object);
    let apart = ((p.0 - at.x).powi(2) + (p.1 - at.y).powi(2)).sqrt();
    assert!(apart > 0.4, "the label is {apart} m from the mark");
}

#[test]
fn hollow_slabs_of_one_thickness_share_an_automatic_rib_type_in_one_slab_run() {
    let mut app = fresh_app(6);
    for x0 in [0.0, 8.0, 16.0, 24.0] {
        draw_bay_at(&mut app, x0);
    }
    // One SLAB run: two hollow 25 cm slabs, a hollow 30 cm slab, a solid 30 cm slab.
    let _ = app.run_command_line("SLAB");
    for text in [
        "0,0", "6,0", "6,4", "0,4", "", // hollow X, 25 cm (the default)
        "8,0", "14,0", "14,4", "8,4", "", // hollow X, 25 cm
        "TH", "30", "16,0", "22,0", "22,4", "16,4", "", // hollow X, 30 cm
        "T", "Solid", "24,0", "30,0", "30,4", "24,4", "", // solid, 30 cm
        "", // Enter at the prompt ends SLAB
    ] {
        type_line(&mut app, text);
    }
    assert_eq!(slab_objects(&app).len(), 4);

    // The first hollow slab has no rib type in the drawing yet: no name `R -k` exists,
    // so n = 1 and it is R -1 (25 cm, 10 cm wide, no reinforcement). The second has
    // the same identity (25 cm, 10 cm, none): the same type R -1. The third is 30 cm:
    // a new type, named one above the highest `R -k` of the run, 1 + 1 = R -2. The
    // solid slab has no ribs, so no rib type.
    let (first, thickness, rib) = slab_rib_at(&app, 0.0);
    assert_eq!((thickness, rib), (25.0, Some(automatic(1))));
    let (second, thickness, rib) = slab_rib_at(&app, 8.0);
    assert_eq!((thickness, rib), (25.0, Some(automatic(1))));
    let (third, thickness, rib) = slab_rib_at(&app, 16.0);
    assert_eq!((thickness, rib), (30.0, Some(automatic(2))));
    let (solid, thickness, rib) = slab_rib_at(&app, 24.0);
    assert_eq!((thickness, rib), (30.0, None));

    // The pieces carry the names: a label and a Z line each, none for the solid slab.
    for (slab, name) in [(first, "R -1"), (second, "R -1"), (third, "R -2")] {
        let (texts, lines) = rib_label_and_lines(&rib_marks(&app, slab));
        assert_eq!((texts.len(), lines.len()), (1, 1), "{name}");
        assert_eq!(texts[0].value, name);
    }
    assert!(rib_marks(&app, solid).is_empty(), "a solid slab has no rib marks");
}

#[test]
fn a_new_slab_takes_the_name_of_an_existing_rib_type_of_the_same_identity() {
    let mut app = fresh_app(6);
    draw_bay_at(&mut app, 0.0);
    draw_bay_at(&mut app, 8.0);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (first, _, rib) = slab_rib_at(&app, 0.0);
    assert_eq!(rib, Some(automatic(1)));

    // The engineer's own name for the same type: 25 cm, 10 cm wide, no reinforcement.
    let own = RibSpec {
        name: "R1".to_owned(),
        width_cm: 10.0,
        reinforcement: String::new(),
    };
    set_slab_rib(&mut app, first, SlabType::HollowX, Some(own.clone()));

    // A new 25 cm slab has that identity, so it takes the name R1, not a new R -k.
    draw_slab(&mut app, &["8,0", "14,0", "14,4", "8,4"]);
    let (second, thickness, rib) = slab_rib_at(&app, 8.0);
    assert_eq!((thickness, rib), (25.0, Some(own)));
    let (texts, _) = rib_label_and_lines(&rib_marks(&app, second));
    assert_eq!(texts[0].value, "R1");
}

#[test]
fn a_new_rib_type_is_numbered_one_above_the_highest_r_dash_number() {
    let mut app = fresh_app(6);
    for x0 in [0.0, 8.0, 16.0] {
        draw_bay_at(&mut app, x0);
    }
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]); // R -1
    draw_slab(&mut app, &["8,0", "14,0", "14,4", "8,4"]); // the same type, R -1
    let (second, _, rib) = slab_rib_at(&app, 8.0);
    assert_eq!(rib, Some(automatic(1)));
    // The engineer renames the second one R -4: the drawing now has R -1 and R -4.
    set_slab_rib(&mut app, second, SlabType::HollowX, Some(automatic(4)));

    // A 30 cm slab has no type of its own yet: n = 1 + max(1, 4) = 5, so R -5.
    let _ = app.run_command_line("SLAB");
    for text in ["TH", "30", "16,0", "22,0", "22,4", "16,4", "", ""] {
        type_line(&mut app, text);
    }
    let (_, thickness, rib) = slab_rib_at(&app, 16.0);
    assert_eq!((thickness, rib), (30.0, Some(automatic(5))));
}

#[test]
fn solid_to_hollow_y_in_properties_names_the_slab_and_draws_one_turned_label_and_one_z_line() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let _ = app.run_command_line("SLAB");
    for text in ["T", "Solid", "0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    let (object, _) = the_slab(&app);
    assert!(rib_marks(&app, object).is_empty(), "a solid slab has none");
    select(&mut app, object);

    choose(&mut app, "struct_slab_type", "Hollow Y");
    assert_eq!(
        slab_record(&app, object),
        Some(StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::HollowY,
            thickness_cm: 25.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: Some(automatic(1)),
            level: None,
        })),
        "the slab with no rib type is named R -1"
    );
    // The mark is at the centre (3, 2). The Y line stands to its left, at
    // x = 3 - d = 3 - 0.6494123010 = 2.3505876990. The chord along y is the slab's 4 m
    // (y 0 to 4, foot at y = 2): the shaft is 0.6 x 4 = 2.4, from y = 0.8 to y = 3.2.
    let x = 3.0 - RIB_D;
    let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
    assert_eq!((texts.len(), lines.len()), (1, 1));
    assert_eq!(texts[0].value, "R -1");
    assert!(
        (texts[0].rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-12,
        "a Y label is turned 90 degrees: {}",
        texts[0].rotation
    );
    // The label stands on the line's left (n = (-1, 0)): 0.03 m from the shaft.
    assert_point(label_at(&texts[0]), (x - 0.03, 2.0), "the label");
    assert_eq!(corners(&lines[0]).len(), 4);
    for (got, want) in corners(&lines[0]).into_iter().zip(y_line(x, 0.8, 3.2)) {
        assert_point(got, want, "a Y line vertex");
    }
}

#[test]
fn solid_slabs_turned_hollow_together_are_named_in_one_edit_by_thickness() {
    let mut app = fresh_app(6);
    for x0 in [0.0, 8.0, 16.0] {
        draw_bay_at(&mut app, x0);
    }
    let _ = app.run_command_line("SLAB");
    for text in [
        "T", "Solid", "0,0", "6,0", "6,4", "0,4", "", // 25 cm
        "8,0", "14,0", "14,4", "8,4", "", // 25 cm
        "TH", "30", "16,0", "22,0", "22,4", "16,4", "", // 30 cm
        "",
    ] {
        type_line(&mut app, text);
    }
    let (a, _, _) = slab_rib_at(&app, 0.0);
    let (b, _, _) = slab_rib_at(&app, 8.0);
    let (c, _, _) = slab_rib_at(&app, 16.0);
    let i = app.active_tab;
    for handle in [a, b, c] {
        app.tabs[i].scene.selected.insert(handle);
    }
    app.tabs[i].properties.source_handles = vec![a, b, c];

    choose(&mut app, "struct_slab_type", "Hollow X");
    // The first 25 cm slab is named R -1; the second has its identity, so the same
    // type, named earlier in the same edit; the 30 cm slab is new: 1 + 1 = R -2.
    assert_eq!(slab_rib_at(&app, 0.0).2, Some(automatic(1)));
    assert_eq!(slab_rib_at(&app, 8.0).2, Some(automatic(1)));
    assert_eq!(slab_rib_at(&app, 16.0).2, Some(automatic(2)));
}

#[test]
fn a_hollow_x_rectangle_draws_its_rib_line_below_the_mark_and_its_label_above_the_line() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    // The mark stands at the centroid of the 6 x 4 rectangle: (6/2, 4/2) = (3, 2).
    let at = mark_place(&app, object);
    assert_point((at.x, at.y), (3.0, 2.0), "the thickness mark");

    let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
    assert_eq!((texts.len(), lines.len()), (1, 1));
    // The shaft stands d = 0.6494123010 below the mark: y = 2 - d = 1.3505876990. There the
    // slab's chord is its 6 m, so the shaft is 0.6 x 6 = 3.6 m long, centred on x = 3: from
    // x = 3 - 1.8 = 1.2 to x = 3 + 1.8 = 4.8. P0 is S + (0.2022542486, -0.1469463131) and P3 is
    // E - (0.2022542486, -0.1469463131): (1.4022542486, 1.2036413859) and
    // (4.5977457514, 1.4975340121).
    let y = 2.0 - RIB_D;
    let line = &lines[0];
    assert!(!line.is_closed, "a Z line is open");
    assert_eq!(line.common.layer, "STR SLAB-MARK");
    assert!(line.vertices.iter().all(|vertex| vertex.bulge == 0.0));
    let z = corners(line);
    assert_eq!(z.len(), 4);
    for (got, want) in z.iter().zip(x_line(1.2, 4.8, y)) {
        assert_point(*got, want, "a Z vertex");
    }
    assert_point(z[0], (1.402_254_248_6, 1.203_641_385_9), "P0");
    assert_point(z[3], (4.597_745_751_4, 1.497_534_012_1), "P3");

    // The label: Arial, 0.25 high, width factor 0.9, centred on the baseline, 0.03 above
    // the shaft's middle (3, y): alignment point (3, 1.3505876990 + 0.03 = 1.3805876990).
    let label = &texts[0];
    assert_eq!(label.value, "R -1");
    assert_eq!(label.common.layer, "STR SLAB-MARK");
    assert_eq!(label.style, "Arial");
    assert!((label.height - 0.25).abs() < 1e-12);
    assert!((label.width_factor - 0.9).abs() < 1e-12);
    assert_eq!(
        label.horizontal_alignment,
        codec::entities::text::TextHorizontalAlignment::Center
    );
    assert_eq!(
        label.vertical_alignment,
        codec::entities::text::TextVerticalAlignment::Baseline
    );
    assert_eq!(label.rotation, 0.0);
    assert_point(label_at(label), (3.0, y + 0.03), "the label");
    // Its stored start is the one a centred baseline text has in AutoCAD.
    let p = label.alignment_point.expect("a justified label");
    let start = crate::entities::text_start::text_start(
        "Arial",
        &label.value,
        label.height,
        label.width_factor,
        label.oblique_angle,
        label.rotation,
        1,
        0,
        p,
    )
    .expect("Arial metrics")
    .expect("a centred baseline text");
    assert_eq!(label.insertion_point, start);

    // Nothing of it comes within the circle's 0.2694123010 + 0.1 = 0.3694123010 of the
    // mark's centre: the points are further than that, and the label's top edge, at
    // y + 0.03 + 0.25 = 1.6305876990, is at 2 - 0.3694123010 = 1.6305876990, no higher.
    for (x, y) in z.iter().copied().chain([label_at(label)]) {
        let apart = ((x - 3.0).powi(2) + (y - 2.0).powi(2)).sqrt();
        assert!(apart > MARK_CLEAR, "a rib point at ({x}, {y}) is {apart} from the mark");
    }
    // The label's four corners, from its drawn alignment point, its 0.25 height and the
    // half width of 4 glyphs, 0.5 x 4 x 0.7 x 0.25 x 0.9 = 0.315: x = 3 -+ 0.315, y from
    // 1.3805876990 to 1.6305876990. Each is further than the circle's clearance from the
    // mark's centre: the nearest, (3 -+ 0.315, 1.6305876990), is sqrt(0.315^2 + 0.3694123010^2)
    // = 0.4855 away, and the label's top edge is at 2 - 0.3694123010, no higher.
    let corners_of_label = label_corners(label);
    assert_eq!(corners_of_label.len(), 4);
    for (x, y) in &corners_of_label {
        let apart = ((x - 3.0).powi(2) + (y - 2.0).powi(2)).sqrt();
        assert!(apart > MARK_CLEAR, "a label corner ({x}, {y}) is {apart} from the mark");
    }
    let top = corners_of_label
        .iter()
        .map(|corner| corner.1)
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(top <= 2.0 - MARK_CLEAR + 1e-9, "the label's top edge is at y = {top}");
    assert_point(corners_of_label[0], (3.0 - 0.315, y + 0.03), "the label's lower left corner");
}

#[test]
fn a_hollow_xy_rectangle_draws_two_crossing_z_lines_with_a_label_each() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    set_slab_rib(&mut app, object, SlabType::HollowXY, Some(automatic(1)));

    let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
    assert_eq!((texts.len(), lines.len()), (2, 2), "a label and a Z line per direction");
    let x_shaft = lines
        .iter()
        .find(|line| shaft_direction(line).1.abs() < 1e-9)
        .expect("a line along X");
    let y_shaft = lines
        .iter()
        .find(|line| shaft_direction(line).0.abs() < 1e-9)
        .expect("a line along Y");
    // The X line is the one of a hollow X slab: y = 2 - d = 1.3505876990, shaft 1.2 to 4.8.
    // The Y line is at x = 3 - d = 2.3505876990, the chord along y being the 4 m of the
    // slab: shaft 0.6 x 4 = 2.4, from y = 2 - 1.2 = 0.8 to y = 2 + 1.2 = 3.2.
    let (x, y) = (3.0 - RIB_D, 2.0 - RIB_D);
    for (got, want) in corners(x_shaft).into_iter().zip(x_line(1.2, 4.8, y)) {
        assert_point(got, want, "an X line vertex");
    }
    for (got, want) in corners(y_shaft).into_iter().zip(y_line(x, 0.8, 3.2)) {
        assert_point(got, want, "a Y line vertex");
    }
    // They cross: the Y shaft's x lies within the X shaft's x range and the X shaft's y
    // within the Y shaft's, at (2.3505876990, 1.3505876990), to the left of the mark and
    // below it, a fraction (2.3505876990 - 1.2) / 3.6 = 0.3196 along the X line and
    // (1.3505876990 - 0.8) / 2.4 = 0.2294 along the Y line from their starts. All of it is
    // read from the drawn vertices.
    let (xs, xe) = (x_shaft.vertices[1].location, x_shaft.vertices[2].location);
    let (ys, ye) = (y_shaft.vertices[1].location, y_shaft.vertices[2].location);
    let cross = (ys.x, xs.y);
    assert!(
        xs.x <= cross.0 && cross.0 <= xe.x && ys.y <= cross.1 && cross.1 <= ye.y,
        "the shafts cross at {cross:?}"
    );
    assert_point(cross, (x, y), "the crossing");
    assert!(cross.0 < 3.0 && cross.1 < 2.0, "left of the mark and below it");
    assert!(((cross.0 - xs.x) / (xe.x - xs.x) - 0.3196).abs() < 1e-4);
    assert!(((cross.1 - ys.y) / (ye.y - ys.y) - 0.2294).abs() < 1e-4);

    // Each line has its label: X unturned above its line, Y turned 90 degrees on its left.
    let x_label = texts
        .iter()
        .find(|text| text.rotation == 0.0)
        .expect("the X label");
    let y_label = texts
        .iter()
        .find(|text| (text.rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-12)
        .expect("the Y label");
    assert_eq!((x_label.value.as_str(), y_label.value.as_str()), ("R -1", "R -1"));
    assert_point(label_at(x_label), (3.0, y + 0.03), "the X label");
    assert_point(label_at(y_label), (x - 0.03, 2.0), "the Y label");
    // Neither label's four corners come within the circle's clearance of the mark's centre
    // (3, 2): the X label's nearest corner is (3 -+ 0.315, 1.6305876990), 0.4855 away; the
    // Y label, turned 90 degrees, reaches from x = 2.3205876990 - 0.25 = 2.0705876990 to
    // 2.3205876990 and from y = 2 - 0.315 to 2 + 0.315, its nearest corner (2.3205876990,
    // 2 -+ 0.315) 0.7 away.
    for label in [x_label, y_label] {
        let found = label_corners(label);
        assert_eq!(found.len(), 4);
        for (cx, cy) in found {
            let apart = ((cx - 3.0).powi(2) + (cy - 2.0).powi(2)).sqrt();
            assert!(apart > MARK_CLEAR, "a corner ({cx}, {cy}) is {apart} from the mark");
        }
    }
}

#[test]
fn an_opening_below_the_mark_moves_the_x_line_above_it_and_openings_on_both_sides_give_a_notice() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    let notice = format!(
        "Slab {object}: no place outside the openings for the rib type's line; it is drawn below or beside the slab mark across them."
    );
    let notices = |app: &OpenCADStudio| {
        history_texts(app)
            .iter()
            .filter(|text| text.contains(&notice))
            .count()
    };
    let line_of = |app: &OpenCADStudio| {
        let (texts, lines) = rib_label_and_lines(&rib_marks(app, object));
        assert_eq!((texts.len(), lines.len()), (1, 1));
        (label_at(&texts[0]), corners(&lines[0]))
    };

    // No openings: the first place, below the mark, y = 2 - d = 1.3505876990.
    let (label, z) = line_of(&app);
    for (got, want) in z.iter().zip(x_line(1.2, 4.8, 2.0 - RIB_D)) {
        assert_point(*got, want, "the line below the mark");
    }
    assert_point(label, (3.0, 2.0 - RIB_D + 0.03), "the label below the mark");

    // An opening 2 to 4 m by 1 to 1.5 m, below the mark (3, 2), on the first place's shaft
    // (y = 1.3506) and its label (y = 1.3806 to 1.6306). The second place is free: its
    // shaft is at y = 2 + d = 2.6494123010, the label at 2.6794123010 up to 2.9294123010,
    // x = 3 +- 0.315 (half of 4 glyphs x 0.7 x 0.25 x 0.9), away from the opening.
    opening(&mut app, "2,1", "4,1.5");
    assert_eq!(notices(&app), 0, "a free place is no notice");
    let (label, z) = line_of(&app);
    for (got, want) in z.iter().zip(x_line(1.2, 4.8, 2.0 + RIB_D)) {
        assert_point(*got, want, "the line above the mark");
    }
    assert_point(label, (3.0, 2.0 + RIB_D + 0.03), "the label above the mark");

    // A second opening above the mark, 2 to 4 m by 2.5 to 3 m, takes the second place
    // (shaft y = 2.6494, label up to 2.9294) as well: the notice, and the line at the first
    // place across the opening below, over the slab's full 6 m chord (the outline alone).
    opening(&mut app, "2,2.5", "4,3");
    assert_eq!(notices(&app), 1, "{:?}", history_texts(&app));
    let (label, z) = line_of(&app);
    for (got, want) in z.iter().zip(x_line(1.2, 4.8, 2.0 - RIB_D)) {
        assert_point(*got, want, "the line at the first place");
    }
    assert_point(label, (3.0, 2.0 - RIB_D + 0.03), "the label at the first place");
}

/// The notice a rib type's line gives when openings take its places, as the history shows it.
fn rib_covered_notices(app: &OpenCADStudio, object: Handle) -> usize {
    let notice = format!(
        "Slab {object}: no place outside the openings for the rib type's line; it is drawn below or beside the slab mark across them."
    );
    history_texts(app)
        .iter()
        .filter(|text| text.contains(&notice))
        .count()
}

#[test]
fn a_hollow_x_slab_whose_first_foot_is_held_by_an_opening_takes_the_second_place() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    // A small opening 2.9 to 3.1 m by 1.3 to 1.4 m holds the first place's foot,
    // (3, 2 - d) = (3, 1.3505876990), so the region has no span of that line holding the
    // foot (the line is cut into x 0 to 2.9 and 3.1 to 6). The mark's centre (3, 2) is
    // clear of it.
    opening(&mut app, "2.9,1.3", "3.1,1.4");
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    set_slab_rib(&mut app, object, SlabType::HollowX, Some(automatic(1)));

    let at = mark_place(&app, object);
    assert_point((at.x, at.y), (3.0, 2.0), "the thickness mark");
    let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
    assert_eq!((texts.len(), lines.len()), (1, 1));
    // The second place: y = 2 + d = 2.6494123010. There the chord is the slab's full 6 m
    // (the opening is far below), the shaft 0.6 x 6 = 3.6 m from x = 1.2 to 4.8, and the
    // label's alignment point (3, 2.6494123010 + 0.03 = 2.6794123010). No openings notice.
    for (got, want) in corners(&lines[0]).iter().zip(x_line(1.2, 4.8, 2.0 + RIB_D)) {
        assert_point(*got, want, "the line above the mark");
    }
    assert_point(label_at(&texts[0]), (3.0, 2.0 + RIB_D + 0.03), "the label above the mark");
    assert_eq!(rib_covered_notices(&app, object), 0, "a free second place is no notice");
}

#[test]
fn a_place_whose_first_failing_point_is_outside_the_outline_is_still_taken_by_an_opening() {
    let mut app = fresh_app(6);
    // A 6 x 1.5 m slab: the mark at the centroid (3, 0.75). The first place's foot is
    // (3, 0.75 - d) = (3, 0.1005876990), inside the outline; its chord is the full 6 m, so
    // the shaft runs x = 1.2 to 4.8. Its first tick P0 = S + (0.2022542486, -0.1469463131) has
    // y = 0.1005876990 - 0.1469463131 = -0.0463586141 < 0: outside the outline, the first
    // point to fail. A later point, the label's corner (3 + 0.315, 0.1005876990 + 0.03 + 0.25)
    // = (3.315, 0.3805876990), lies in the opening 3.2 to 3.4 m by 0.3 to 0.45 m, which
    // touches no other point of the place and not the line itself.
    // The second place (foot y = 0.75 + d = 1.3994123010) fails on the outline alone (its
    // last tick, 1.3994123010 + 0.1469463131 = 1.5463586141, is above the 1.5 m edge), and no
    // opening is near it. So an opening takes the first place: the notice is given and the
    // line is drawn at the first place, not through the mark at y = 0.75.
    opening(&mut app, "3.2,0.3", "3.4,0.45");
    draw_slab(&mut app, &["0,0", "6,0", "6,1.5", "0,1.5"]);
    let (object, _) = the_slab(&app);
    set_slab_rib(&mut app, object, SlabType::HollowX, Some(automatic(1)));

    let at = mark_place(&app, object);
    assert_point((at.x, at.y), (3.0, 0.75), "the thickness mark");
    assert_eq!(rib_covered_notices(&app, object), 1, "{:?}", history_texts(&app));
    let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
    assert_eq!((texts.len(), lines.len()), (1, 1));
    let y = 0.75 - RIB_D;
    for (got, want) in corners(&lines[0]).iter().zip(x_line(1.2, 4.8, y)) {
        assert_point(*got, want, "the line at the first place");
    }
    assert_point(label_at(&texts[0]), (3.0, y + 0.03), "the label at the first place");
}

#[test]
fn with_one_place_outside_the_outline_and_the_other_taken_by_an_opening_the_line_goes_through_the_mark()
{
    let mut app = fresh_app(6);
    // A triangle (0,0), (6,0), (3,1.5): its centroid, the mark, is (3, 1.5 / 3) = (3, 0.5).
    // The first place's foot (3, 0.5 - d) = (3, -0.1494123010) is below the base: outside the
    // outline. The second place's foot (3, 0.5 + d) = (3, 1.1494123010) is inside it, where
    // the chord is 6 x (1 - 1.1494123010 / 1.5) = 1.4023 m, and an opening 2.9 to 3.1 m by 1.1
    // to 1.2 m holds that foot: the place is taken by an opening. So the notice is given, and
    // the first place having no span in the outline, the line goes through the mark: at
    // y = 0.5 the chord is 6 x (1 - 0.5 / 1.5) = 4 m, from x = 1 to 5, and the shaft is
    // 0.6 x 4 = 2.4 m, from x = 3 - 1.2 = 1.8 to x = 3 + 1.2 = 4.2. P0 = (1.8 + 0.2022542486,
    // 0.5 - 0.1469463131) and P3 = (4.2 - 0.2022542486, 0.5 + 0.1469463131); the label
    // stands 0.03 above the shaft's middle: (3, 0.53).
    opening(&mut app, "2.9,1.1", "3.1,1.2");
    draw_slab(&mut app, &["0,0", "6,0", "3,1.5"]);
    let (object, _) = the_slab(&app);
    set_slab_rib(&mut app, object, SlabType::HollowX, Some(automatic(1)));

    let at = mark_place(&app, object);
    assert_point((at.x, at.y), (3.0, 0.5), "the thickness mark");
    assert_eq!(rib_covered_notices(&app, object), 1, "{:?}", history_texts(&app));
    let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
    assert_eq!((texts.len(), lines.len()), (1, 1), "the line is still drawn");
    for (got, want) in corners(&lines[0]).iter().zip(x_line(1.8, 4.2, 0.5)) {
        assert_point(*got, want, "the line through the mark");
    }
    assert_point(label_at(&texts[0]), (3.0, 0.53), "the label through the mark");
}

#[test]
fn the_properties_rib_rows_show_the_automatic_rib_type_then_set_its_data_and_a_blank_name_names_it_again()
{
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    select(&mut app, object);
    let rib_of = |app: &OpenCADStudio| match slab_record(app, object) {
        Some(StructRecord::Object(StructKind::Slab { rib, .. })) => rib,
        other => panic!("not a slab record: {other:?}"),
    };
    // A fresh hollow slab is already named R -1, 10 cm wide, with no reinforcement.
    assert_eq!(rib_of(&app), Some(automatic(1)));

    // The width edit works on it.
    type_in(&mut app, "struct_rib_width", "15");
    assert_eq!(
        rib_of(&app),
        Some(RibSpec {
            name: "R -1".to_owned(),
            width_cm: 15.0,
            reinforcement: String::new(),
        })
    );

    // Renaming it keeps its data.
    type_in(&mut app, "struct_rib_name", "  \u{639}1 ");
    type_in(&mut app, "struct_rib_reinforcement", "2T12 + 1T10");
    assert_eq!(
        rib_of(&app),
        Some(RibSpec {
            name: "\u{639}1".to_owned(),
            width_cm: 15.0,
            reinforcement: "2T12 + 1T10".to_owned(),
        })
    );
    assert_eq!(
        rib_marks(&app, object).len(),
        2,
        "the width and the reinforcement are data, not drawn"
    );

    // A blank name on a hollow slab brings the automatic rib type back, with its default
    // data (10 cm, none): a hollow slab is never left without its name.
    type_in(&mut app, "struct_rib_name", "");
    assert_eq!(rib_of(&app), Some(automatic(1)));
    assert_eq!(rib_marks(&app, object).len(), 2, "the name R -1 and one Z line");

    // A hollow slab with no rib type at all (an old drawing): the width and the
    // reinforcement belong to a rib type, so they are refused until it is named.
    set_slab_rib(&mut app, object, SlabType::HollowX, None);
    type_in(&mut app, "struct_rib_width", "15");
    assert_eq!(rib_of(&app), None);
    assert!(
        history_texts(&app)
            .iter()
            .any(|text| text.contains("name the rib type")),
        "{:?}",
        history_texts(&app)
    );
    // Naming it gives the default width and no reinforcement.
    type_in(&mut app, "struct_rib_name", "  \u{639}1 ");
    assert_eq!(
        rib_of(&app),
        Some(RibSpec {
            name: "\u{639}1".to_owned(),
            width_cm: crate::structural::DEFAULT_RIB_WIDTH_CM,
            reinforcement: String::new(),
        })
    );
}

/// The slab's record written with its type, `thickness_cm` and rib type, and its
/// pieces regenerated, the way a Properties edit leaves it.
fn set_slab(
    app: &mut OpenCADStudio,
    object: Handle,
    slab_type: SlabType,
    thickness_cm: f64,
    rib: Option<RibSpec>,
) {
    StructRecord::Object(StructKind::Slab {
        slab_type,
        thickness_cm,
        band_cm: 30.0,
        topping_cm: 7.0,
        rib,
        level: None,
    })
    .write(doc_mut(app), object)
    .expect("the record is written");
    crate::structural::on_record_changed_report(scene_mut(app), object)
        .expect("the change applies");
}

/// `handles` selected together, as one Properties apply takes them, in this order.
fn select_all(app: &mut OpenCADStudio, handles: &[Handle]) {
    let i = app.active_tab;
    for handle in handles {
        app.tabs[i].scene.selected.insert(*handle);
    }
    app.tabs[i].properties.source_handles = handles.to_vec();
}

/// The four corners of a rib label the way `rib_mark` tests them for a free place: from
/// its alignment point (the middle of the baseline), `half` either side along the text
/// direction u and from the baseline up by the text height along the left normal n.
/// `half` is the estimate 0.5 x glyphs x 0.7 x height x 0.9.
fn label_corners(label: &codec::entities::Text) -> Vec<(f64, f64)> {
    let (x, y) = label_at(label);
    let half = 0.5 * label.value.chars().count() as f64 * 0.7 * label.height * 0.9;
    let (cos, sin) = (label.rotation.cos(), label.rotation.sin());
    let mut corners = Vec::new();
    for along in [-half, half] {
        for up in [0.0, label.height] {
            corners.push((x + along * cos - up * sin, y + along * sin + up * cos));
        }
    }
    corners
}

#[test]
fn a_thickness_edit_names_the_hollow_slabs_of_one_apply_from_their_edited_records() {
    let mut app = fresh_app(6);
    for x0 in [0.0, 8.0] {
        draw_bay_at(&mut app, x0);
    }
    // Hollow 20 cm slabs A and B drawn in one run: both R -1 (20 cm, 10 cm, none).
    let _ = app.run_command_line("SLAB");
    for text in [
        "TH", "20", "0,0", "6,0", "6,4", "0,4", "", "8,0", "14,0", "14,4", "8,4", "", "",
    ] {
        type_line(&mut app, text);
    }
    let (a, ..) = slab_rib_at(&app, 0.0);
    let (b, ..) = slab_rib_at(&app, 8.0);
    // B is an old hollow slab with no rib type.
    set_slab(&mut app, b, SlabType::HollowX, 20.0, None);
    assert_eq!(slab_rib_at(&app, 0.0).1, 20.0);
    assert_eq!(slab_rib_at(&app, 0.0).2, Some(automatic(1)));
    assert_eq!(slab_rib_at(&app, 8.0).2, None);

    // Thickness 25 on both: A keeps its R -1, now (25 cm, 10 cm, none). B is named from
    // the edited A, not from the old A (20 cm): the same triple (25, 10, none), so the
    // same type R -1. The old records would have given B R -2 (one above A's R -1).
    select_all(&mut app, &[a, b]);
    type_in(&mut app, "struct_thickness", "25");
    assert_eq!(slab_rib_at(&app, 0.0).1, 25.0);
    assert_eq!(slab_rib_at(&app, 0.0).2, Some(automatic(1)));
    assert_eq!(slab_rib_at(&app, 8.0).1, 25.0);
    assert_eq!(slab_rib_at(&app, 8.0).2, Some(automatic(1)), "B takes the name of the edited A");
    let (texts, _) = rib_label_and_lines(&rib_marks(&app, b));
    assert_eq!(texts[0].value, "R -1");
}

#[test]
fn a_blank_rib_name_on_two_hollow_slabs_numbers_them_from_the_released_names() {
    let mut app = fresh_app(6);
    for x0 in [0.0, 8.0] {
        draw_bay_at(&mut app, x0);
    }
    // A is hollow 20 cm, R -1; C is hollow 25 cm, a new type one above it, R -2.
    let _ = app.run_command_line("SLAB");
    for text in [
        "TH", "20", "0,0", "6,0", "6,4", "0,4", "", "TH", "25", "8,0", "14,0", "14,4", "8,4", "",
        "",
    ] {
        type_line(&mut app, text);
    }
    let (a, ..) = slab_rib_at(&app, 0.0);
    let (c, ..) = slab_rib_at(&app, 8.0);
    assert_eq!(slab_rib_at(&app, 0.0).2, Some(automatic(1)));
    assert_eq!(slab_rib_at(&app, 8.0).2, Some(automatic(2)));

    // A blank name on both releases both names (the edit gives each no rib type) and
    // names them again in target order from what is left: A, 20 cm, has no other name to
    // take and no `R -k` to count, so R -1; C, 25 cm, differs from the named A, and the
    // highest `R -k` is A's 1, so 1 + 1 = R -2. Naming from the old records (C's R -2
    // for A, then A's R -1 and the new R -3 for C) would have given R -3 and R -4.
    select_all(&mut app, &[a, c]);
    type_in(&mut app, "struct_rib_name", "");
    assert_eq!(slab_rib_at(&app, 0.0).2, Some(automatic(1)));
    assert_eq!(slab_rib_at(&app, 8.0).2, Some(automatic(2)));
}

/// Hand calculation of the short-shaft rule, a 3 m high rectangle `width` wide with no
/// openings, its mark at (width / 2, 1.5) and the X line below it at y = 1.5 - d
/// (d = 0.6494123010), where the chord is the slab's whole `width`:
///   chord 1.5: 0.6 x 1.5 = 0.9 is under 1.0, so min(1.0, 0.9 x 1.5 = 1.35) = 1.0 long,
///     centred on x = 0.75: from 0.25 to 1.25;
///   chord 1.0: 0.6 x 1.0 = 0.6 is under 1.0, so min(1.0, 0.9 x 1.0 = 0.9) = 0.9 long,
///     centred on x = 0.5: from 0.05 to 0.95.
/// The ticks lean 0.2022542486 inward and 0.1469463131 across, so the first stays at
/// y = 0.8505876990 - 0.1469463131 = 0.7036413859 above the slab's lower edge; the
/// label's 0.315 half width (4 glyphs) keeps it inside the 1.0 m width too.
#[test]
fn a_short_chord_gives_a_shaft_of_one_metre_or_nine_tenths_of_the_chord() {
    for (width, shaft) in [(1.5_f64, 1.0_f64), (1.0, 0.9)] {
        let mut app = fresh_app(6);
        let right = format!("{width},0");
        let top = format!("{width},3");
        draw_slab(&mut app, &["0,0", &right, &top, "0,3"]);
        let (object, _) = the_slab(&app);
        let at = mark_place(&app, object);
        assert_point((at.x, at.y), (width / 2.0, 1.5), "the thickness mark");
        let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
        assert_eq!((texts.len(), lines.len()), (1, 1), "width {width}");
        let y = 1.5 - RIB_D;
        let (x0, x1) = (width / 2.0 - shaft / 2.0, width / 2.0 + shaft / 2.0);
        for (got, want) in corners(&lines[0]).into_iter().zip(x_line(x0, x1, y)) {
            assert_point(got, want, &format!("a Z vertex, chord {width}"));
        }
        let (start, end) = (lines[0].vertices[1].location, lines[0].vertices[2].location);
        assert!(
            ((end.x - start.x) - shaft).abs() < 1e-9 && (end.y - start.y).abs() < 1e-12,
            "the shaft is {shaft} long: {start:?} to {end:?}"
        );
        assert_point(label_at(&texts[0]), (width / 2.0, y + 0.03), "the label");
    }
}

#[test]
fn a_y_line_goes_right_of_the_mark_when_an_opening_is_left_of_it() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    set_slab_rib(&mut app, object, SlabType::HollowY, Some(automatic(1)));
    let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
    let first = 3.0 - RIB_D;
    for (got, want) in corners(&lines[0]).into_iter().zip(y_line(first, 0.8, 3.2)) {
        assert_point(got, want, "the Y line left of the mark");
    }
    assert_point(label_at(&texts[0]), (first - 0.03, 2.0), "the label left of its line");

    // An opening 2.0 to 2.6 by 1 to 3 m, left of the mark (3, 2), holds the first place's
    // shaft (x = 3 - d = 2.3505876990, y 0.8 to 3.2). The second place is free: its shaft is
    // at x = 3 + d = 3.6494123010, and the chord along y is still the slab's 4 m (0.8 to
    // 3.2). The label stands on the line's left (n = (-1, 0)), so between the line and the
    // mark: 3.6494123010 - 0.03 = 3.6194123010, its glyph side reaching x = 3.3694123010
    // (the circle ends at 3.2694123010), 0.315 either side of y = 2.
    opening(&mut app, "2,1", "2.6,3");
    let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
    assert_eq!((texts.len(), lines.len()), (1, 1));
    let x = 3.0 + RIB_D;
    for (got, want) in corners(&lines[0]).into_iter().zip(y_line(x, 0.8, 3.2)) {
        assert_point(got, want, "the Y line right of the mark");
    }
    assert!(
        (texts[0].rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-12,
        "a Y label is turned 90 degrees"
    );
    assert_point(label_at(&texts[0]), (x - 0.03, 2.0), "the label between the line and the mark");
    assert!(
        !history_texts(&app)
            .iter()
            .any(|text| text.contains("no place outside the openings")),
        "a free place is no notice: {:?}",
        history_texts(&app)
    );
}

#[test]
fn in_a_hollow_xy_slab_an_opening_on_the_x_first_place_moves_only_the_x_line() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    set_slab_rib(&mut app, object, SlabType::HollowXY, Some(automatic(1)));
    // An opening 2.6 to 3.6 by 1 to 1.5 m holds the foot of the X first place (3, y = 2 - d =
    // 1.3505876990), so that place has no span and fails. It does not touch the Y first
    // place (the line x = 3 - d = 2.3505876990 is left of the opening, and so is its label,
    // x 2.0705876990 to 2.3205876990), nor the X second place (y = 2 + d = 2.6494123010,
    // above the opening, the chord the slab's 6 m).
    opening(&mut app, "2.6,1", "3.6,1.5");
    let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
    assert_eq!((texts.len(), lines.len()), (2, 2));
    let x_shaft = lines
        .iter()
        .find(|line| shaft_direction(line).1.abs() < 1e-9)
        .expect("a line along X");
    let y_shaft = lines
        .iter()
        .find(|line| shaft_direction(line).0.abs() < 1e-9)
        .expect("a line along Y");
    for (got, want) in corners(x_shaft).into_iter().zip(x_line(1.2, 4.8, 2.0 + RIB_D)) {
        assert_point(got, want, "the X line moved above the mark");
    }
    for (got, want) in corners(y_shaft).into_iter().zip(y_line(3.0 - RIB_D, 0.8, 3.2)) {
        assert_point(got, want, "the Y line stays left of the mark");
    }
    let x_label = texts.iter().find(|text| text.rotation == 0.0).expect("the X label");
    let y_label = texts
        .iter()
        .find(|text| (text.rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-12)
        .expect("the Y label");
    assert_point(label_at(x_label), (3.0, 2.0 + RIB_D + 0.03), "the X label");
    assert_point(label_at(y_label), (3.0 - RIB_D - 0.03, 2.0), "the Y label");
    assert!(
        !history_texts(&app)
            .iter()
            .any(|text| text.contains("no place outside the openings")),
        "{:?}",
        history_texts(&app)
    );
}

/// A hollow slab too narrow for the line beside the mark has the line through the mark
/// and no notice about openings. Hand calculation (d = 0.6494123010, ticks 0.1469463131
/// across, label 0.25 + 0.03 high):
///   6 x 1.4 m, mark (3, 0.7): the first place y = 0.7 - d = 0.0505876990 has a span
///     (the full 6 m) but its first tick is at 0.0505876990 - 0.1469463131 = -0.0963586141,
///     outside; the second y = 0.7 + d = 1.3494123010 has its last tick at 1.4963586141, over
///     the top edge 1.4;
///   6 x 1.2 m, mark (3, 0.6): the first place y = -0.0494123010 and the second
///     y = 1.2494123010 are outside the outline, so no span at either foot;
///   no opening: the line goes through the mark, y = 0.7 (or 0.6), the chord 6 m, shaft
///   0.6 x 6 = 3.6 from 1.2 to 4.8, its label at the shaft's middle + 0.03.
///   1.4 x 6 m turned: the Y line through the mark (0.7, 3), the chord 6 m, shaft 3.6 from
///   y = 1.2 to 4.8, its label at x = 0.7 - 0.03.
#[test]
fn a_hollow_slab_too_narrow_for_the_line_draws_it_through_the_mark_with_no_notice() {
    for (slab_type, width, height) in [
        (SlabType::HollowX, 6.0_f64, 1.4_f64),
        (SlabType::HollowX, 6.0, 1.2),
        (SlabType::HollowY, 1.4, 6.0),
    ] {
        let mut app = fresh_app(6);
        let right = format!("{width},0");
        let top = format!("{width},{height}");
        let up = format!("0,{height}");
        draw_slab(&mut app, &["0,0", &right, &top, &up]);
        let (object, _) = the_slab(&app);
        if slab_type != SlabType::HollowX {
            set_slab_rib(&mut app, object, slab_type, Some(automatic(1)));
        }
        let at = mark_place(&app, object);
        assert_point((at.x, at.y), (width / 2.0, height / 2.0), "the thickness mark");
        let (texts, lines) = rib_label_and_lines(&rib_marks(&app, object));
        let what = format!("{slab_type:?} {width} x {height}");
        assert_eq!((texts.len(), lines.len()), (1, 1), "{what}");
        let (z, label) = if slab_type == SlabType::HollowX {
            (x_line(1.2, 4.8, height / 2.0), (3.0, height / 2.0 + 0.03))
        } else {
            (y_line(width / 2.0, 1.2, 4.8), (width / 2.0 - 0.03, 3.0))
        };
        for (got, want) in corners(&lines[0]).into_iter().zip(z) {
            assert_point(got, want, &format!("a Z vertex, {what}"));
        }
        assert_point(label_at(&texts[0]), label, &format!("the label, {what}"));
        assert!(
            !history_texts(&app)
                .iter()
                .any(|text| text.contains("no place outside the openings")),
            "{what}: no opening is to blame: {:?}",
            history_texts(&app)
        );
    }
}

fn rib_identity(thickness_cm: f64, name: &str, width_cm: f64, reinforcement: &str) -> (f64, RibSpec) {
    (
        thickness_cm,
        RibSpec {
            name: name.to_owned(),
            width_cm,
            reinforcement: reinforcement.to_owned(),
        },
    )
}

fn automatic_rib_of(thickness_cm: f64, existing: &[(f64, RibSpec)]) -> RibSpec {
    crate::modules::structure::slab::automatic_rib(
        thickness_cm,
        existing.iter().map(|(thickness_cm, rib)| (*thickness_cm, rib)),
    )
}

#[test]
fn a_rib_type_of_another_width_or_reinforcement_is_a_new_automatic_type() {
    // The identity is (thickness, width, trimmed reinforcement); the new type is 10 cm
    // wide with none. Same thickness 25, but 12 cm wide: not the same, R -1 + 1 = R -2.
    let wide = [rib_identity(25.0, "R -1", 12.0, "")];
    assert_eq!(automatic_rib_of(25.0, &wide), automatic(2));
    // Same thickness and width, reinforcement "2T12": not the same, R -2.
    let steel = [rib_identity(25.0, "R -1", 10.0, "2T12")];
    assert_eq!(automatic_rib_of(25.0, &steel), automatic(2));
    // Another thickness (30 cm): not the same, R -2.
    let thick = [rib_identity(30.0, "R -1", 10.0, "")];
    assert_eq!(automatic_rib_of(25.0, &thick), automatic(2));
    // All three equal: the name of the existing one, here R -1.
    let same = [rib_identity(25.0, "R -1", 10.0, "")];
    assert_eq!(automatic_rib_of(25.0, &same), automatic(1));
}

#[test]
fn a_reinforcement_equal_after_trimming_spaces_is_the_same_rib_type() {
    // "  " trims to "", the new type's reinforcement: the same identity, so the
    // engineer's name B1 (not a number) is taken, with the new type's own data.
    let spaced = [rib_identity(25.0, "B1", 10.0, "  ")];
    assert_eq!(
        automatic_rib_of(25.0, &spaced),
        RibSpec {
            name: "B1".to_owned(),
            width_cm: 10.0,
            reinforcement: String::new(),
        }
    );
    // The first entry of the same identity gives the name.
    let two = [
        rib_identity(25.0, "B2", 10.0, " "),
        rib_identity(25.0, "B3", 10.0, ""),
    ];
    assert_eq!(automatic_rib_of(25.0, &two).name, "B2");
}

#[test]
fn only_names_of_the_exact_form_r_space_dash_and_a_positive_number_count_for_numbering() {
    // R-3 (no space), R -3a (a letter), R -0 (not positive), R -03 (not written plainly: a
    // leading zero): none counts, 30 cm so no identity either: n = 1.
    let odd = [
        rib_identity(30.0, "R-3", 10.0, ""),
        rib_identity(30.0, "R -3a", 10.0, ""),
        rib_identity(30.0, "R -0", 10.0, ""),
        rib_identity(30.0, "R -03", 10.0, ""),
    ];
    assert_eq!(automatic_rib_of(25.0, &odd), automatic(1));
    // With R -2 beside them the highest counted is 2: 2 + 1 = R -3 (counting R -03 as 3
    // would give R -4).
    let with_two = [
        rib_identity(30.0, "R-3", 10.0, ""),
        rib_identity(30.0, "R -2", 10.0, ""),
        rib_identity(30.0, "R -3a", 10.0, ""),
        rib_identity(30.0, "R -0", 10.0, ""),
        rib_identity(30.0, "R -03", 10.0, ""),
    ];
    assert_eq!(automatic_rib_of(25.0, &with_two), automatic(3));
}

#[test]
fn a_solid_slab_carrying_a_rib_type_feeds_the_matching_and_the_numbering() {
    let mut app = fresh_app(6);
    for x0 in [0.0, 8.0, 16.0] {
        draw_bay_at(&mut app, x0);
    }
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]); // R -1
    let (first, ..) = slab_rib_at(&app, 0.0);
    // The slab becomes solid and keeps a rib type R -4 (25 cm, 10 cm, none).
    set_slab_rib(&mut app, first, SlabType::Solid, Some(automatic(4)));
    assert!(rib_marks(&app, first).is_empty());

    // Numbering: a 30 cm hollow slab is a new type, one above the solid slab's 4: R -5.
    let _ = app.run_command_line("SLAB");
    for text in ["TH", "30", "16,0", "22,0", "22,4", "16,4", "", ""] {
        type_line(&mut app, text);
    }
    assert_eq!(slab_rib_at(&app, 16.0).2, Some(automatic(5)));

    // Matching: a 25 cm hollow slab has the solid slab's identity, so its name, R -4.
    let _ = app.run_command_line("SLAB");
    for text in ["TH", "25", "8,0", "14,0", "14,4", "8,4", "", ""] {
        type_line(&mut app, text);
    }
    assert_eq!(slab_rib_at(&app, 8.0).2, Some(automatic(4)));
}

#[test]
fn two_closed_polylines_of_different_thickness_converted_in_one_run_are_r_1_and_r_2() {
    let mut app = fresh_app(6);
    for x0 in [0.0, 8.0] {
        draw_bay_at(&mut app, x0);
    }
    let first = add_polyline(&mut app, &rect(0.0, 0.0, 6.0, 4.0), true);
    let second = add_polyline(&mut app, &rect(8.0, 0.0, 14.0, 4.0), true);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "C");
    feed(&mut app, StepInput::SelectionComplete(vec![first]));
    type_line(&mut app, ""); // converts the first, 25 cm
    type_line(&mut app, "TH");
    type_line(&mut app, "30");
    type_line(&mut app, "C");
    feed(&mut app, StepInput::SelectionComplete(vec![second]));
    type_line(&mut app, ""); // converts the second, 30 cm
    type_line(&mut app, ""); // ends SLAB
    let rib_and_thickness = |object: Handle| match slab_record(&app, object) {
        Some(StructRecord::Object(StructKind::Slab {
            thickness_cm, rib, ..
        })) => (thickness_cm, rib),
        other => panic!("not a slab: {other:?}"),
    };
    // The first is the drawing's first type, R -1; the second differs in thickness and is
    // numbered one above the first one converted in the same run: 1 + 1 = R -2.
    assert_eq!(rib_and_thickness(first), (25.0, Some(automatic(1))));
    assert_eq!(rib_and_thickness(second), (30.0, Some(automatic(2))));
}

#[test]
fn a_ribbed_slab_and_its_rib_marks_survive_a_dxf_and_a_dwg_save() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    set_slab_rib(&mut app, object, SlabType::HollowX, Some(rib_named("\u{639}1")));

    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(doc(&app), ext, DxfVersion::AC1032)
            .unwrap_or_else(|e| panic!("save {ext}: {e}"));
        let loaded = crate::io::load_bytes(&format!("ribbed.{ext}"), bytes)
            .unwrap_or_else(|e| panic!("reload {ext}: {e}"));
        let records: Vec<StructRecord> = loaded
            .entities()
            .filter_map(|entity| {
                StructRecord::from_xdata(&entity.common().extended_data)
                    .ok()
                    .flatten()
            })
            .collect();
        assert!(
            records.contains(&StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::HollowX,
                thickness_cm: 25.0,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: Some(rib_named("\u{639}1")),
                level: None,
            })),
            "{ext} keeps the slab record with its rib type"
        );
        let rib_marks = records
            .iter()
            .filter(|record| {
                matches!(
                    record,
                    StructRecord::Piece { part: PieceKind::RibMark, parent } if *parent == object
                )
            })
            .count();
        assert_eq!(rib_marks, 2, "{ext} keeps the rib name and its Z line");
        assert!(
            loaded.entities().any(
                |entity| matches!(entity, EntityType::Text(text) if text.value == "\u{639}1")
            ),
            "{ext} keeps the rib name text"
        );
    }
}

#[test]
fn a_slab_drawn_with_slab_exports_through_etabsout_as_a_closed_polyline_on_its_layer() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "T");
    type_line(&mut app, "SOLID");
    type_line(&mut app, "TH");
    type_line(&mut app, "15");
    for point in ["10,0", "12,0", "12,2", "10,2"] {
        type_line(&mut app, point);
    }
    type_line(&mut app, "");
    type_line(&mut app, "");

    let path = std::env::temp_dir().join(format!("tyrex_slab_export_{}.dxf", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let _ = app.dispatch_command(&format!("ETABSOUT {}", path.display()));
    let history = app.command_line.history_plain_text();
    assert!(path.exists(), "{history}");
    let bytes = std::fs::read(&path).expect("the export is readable");
    let loaded = crate::io::load_bytes("slab-export.dxf", bytes).expect("it reloads");
    let closed_on = |layer: &str| {
        loaded
            .entities()
            .filter(|entity| {
                matches!(entity, EntityType::LwPolyline(poly) if poly.is_closed)
                    && entity.common().layer == layer
            })
            .count()
    };
    assert_eq!(closed_on("DXF X-DIR"), 1, "the hollow slab: {history}");
    assert_eq!(closed_on("DXF Solid 15"), 1, "the solid slab: {history}");
    let _ = std::fs::remove_file(&path);
}

/// Every entity of the drawing, in handle order: the whole state of the objects,
/// their pieces and their records.
fn all_entities(app: &OpenCADStudio) -> Vec<EntityType> {
    let mut all: Vec<EntityType> = doc(app)
        .entities()
        .cloned()
        .map(crate::structural::without_path_ids)
        .collect();
    all.sort_by_key(|entity| entity.common().handle.value());
    all
}

/// Leaves the drawing room for `left` more handles: the next one after those is
/// refused ("no free handle"), so the entity that needs it is not added.
fn leave_handles(app: &mut OpenCADStudio, left: u64) {
    let document = doc_mut(app);
    let next = u64::MAX - left;
    document.set_next_handle(next);
    document.header.handle_seed = next;
}

fn lock_layer(app: &mut OpenCADStudio, name: &str) {
    doc_mut(app)
        .layers
        .get_mut(name)
        .unwrap_or_else(|| panic!("the layer {name} exists"))
        .lock();
}

fn last_error(app: &OpenCADStudio) -> String {
    app.command_line.last_error.clone().unwrap_or_default()
}

#[test]
fn a_regeneration_replaces_the_pieces_of_a_hollow_slab_on_a_locked_piece_layer() {
    for locked in ["STR SOLID BAND", "STR RIBS"] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
        let (object, _) = the_slab(&app);
        let old: Vec<Handle> = pieces_of(&app, object)
            .iter()
            .map(|(_, entity)| entity.common().handle)
            .collect();
        // The pick area, a band, ribs and mark (4), and the rib type's label and its Z line (2).
        assert_eq!(old.len(), 6, "a band, ribs, mark and rib type marks");
        lock_layer(&mut app, locked);

        select(&mut app, object);
        type_in(&mut app, "struct_thickness", "30");

        assert_eq!(
            slab_record(&app, object),
            Some(StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::HollowX,
                thickness_cm: 30.0,
                band_cm: 30.0,
                topping_cm: 7.0,
                // The name R -1 stays: a thickness edit never renames.
                rib: Some(automatic(1)),
                level: None,
            })),
            "{locked} locked: the edit is applied"
        );
        assert_eq!(
            pieces_of(&app, object).len(),
            6,
            "{locked} locked: the pick area, one band, rib hatch, mark and the rib type's two marks, replacing the old pieces"
        );
        for handle in &old {
            assert!(
                doc(&app).get_entity(*handle).is_none(),
                "{locked} locked: the old piece {handle:?} is erased"
            );
        }

        undo(&mut app);
        for handle in &old {
            assert!(
                doc(&app).get_entity(*handle).is_some(),
                "{locked} locked: undo brings the old piece {handle:?} back"
            );
        }
        assert_eq!(
            pieces_of(&app, object).len(),
            6,
            "{locked} locked: and only them"
        );
    }
}

#[test]
fn a_regeneration_replaces_the_mark_of_a_solid_slab_on_a_locked_mark_layer() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "T");
    type_line(&mut app, "SOLID");
    for point in ["0,0", "6,0", "6,4", "0,4"] {
        type_line(&mut app, point);
    }
    type_line(&mut app, "");
    type_line(&mut app, "");
    let (object, _) = the_slab(&app);
    let old = piece_handle(&app, object, PieceKind::SlabMark).expect("the mark");
    lock_layer(&mut app, "STR SLAB-MARK");

    select(&mut app, object);
    type_in(&mut app, "struct_thickness", "20");

    assert!(
        doc(&app).get_entity(old).is_none(),
        "the old mark is erased"
    );
    // The mark, and the pick-area hatch.
    assert_eq!(pieces_of(&app, object).len(), 2, "one mark");
    assert_eq!(mark(&app, object).value, "200");
}

#[test]
fn the_report_of_a_regeneration_lists_only_the_pieces_really_removed() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    let mut old: Vec<Handle> = pieces_of(&app, object)
        .iter()
        .map(|(_, entity)| entity.common().handle)
        .collect();
    old.sort_by_key(|handle| handle.value());
    lock_layer(&mut app, "STR SOLID BAND");
    lock_layer(&mut app, "STR RIBS");

    StructRecord::Object(StructKind::Slab {
        slab_type: SlabType::HollowX,
        thickness_cm: 30.0,
        band_cm: 30.0,
        topping_cm: 7.0,
        // The slab keeps its rib type, so its two rib marks are regenerated too.
        rib: Some(automatic(1)),
        level: None,
    })
    .write(doc_mut(&mut app), object)
    .expect("the record is written");
    let report = crate::structural::on_record_changed_report(scene_mut(&mut app), object)
        .expect("the change applies");

    let mut removed = report.removed.clone();
    removed.sort_by_key(|handle| handle.value());
    assert_eq!(
        removed, old,
        "the old band, ribs, mark and rib type marks, with both band/rib layers locked"
    );
    for handle in &report.removed {
        assert!(
            doc(&app).get_entity(*handle).is_none(),
            "{handle:?} is listed as removed but is still in the drawing"
        );
    }
    // Pick area, band, ribs and mark (4) + the rib type's label and its Z line (2) = 6.
    assert_eq!(report.added.len(), 6);
    assert_eq!(pieces_of(&app, object).len(), 6);
}

#[test]
fn a_slab_boundary_that_gained_an_arc_is_refused_not_regenerated_from_its_chords() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    // PEDIT or a grip bulges one side of the boundary after the slab was drawn.
    if let Some(EntityType::LwPolyline(poly)) = doc_mut(&mut app).get_entity_mut(object) {
        poly.vertices[0].bulge = 0.4;
    }
    let with_arc = all_entities(&app);
    let undo_before = app.tabs[i].history.undo_stack.len();
    let revision_before = app.tabs[i].scene.entity_revision;
    let dirty_before = app.tabs[i].dirty;
    select(&mut app, object);

    for (field, typed) in [("struct_thickness", "30")] {
        let errors = app.command_line.error_revision;
        type_in(&mut app, field, typed);
        assert_ne!(app.command_line.error_revision, errors, "{field}: reported");
        assert!(last_error(&app).contains("arcs"), "{}", last_error(&app));
    }
    let errors = app.command_line.error_revision;
    choose(&mut app, "struct_slab_type", "Solid");
    assert_ne!(
        app.command_line.error_revision, errors,
        "the type is refused"
    );
    assert!(last_error(&app).contains("arcs"), "{}", last_error(&app));

    assert_eq!(
        all_entities(&app),
        with_arc,
        "no piece is regenerated or changed"
    );
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    assert_eq!(app.tabs[i].scene.entity_revision, revision_before);
    assert_eq!(app.tabs[i].dirty, dirty_before);
    assert_eq!(
        regenerate_slab(scene_mut(&mut app), object).map(|_| ()),
        Err(crate::structural::StructError::CurvedBoundary)
    );
    assert_eq!(
        all_entities(&app),
        with_arc,
        "a direct regeneration refuses too"
    );
}

#[test]
fn a_typed_thickness_outside_the_range_or_finer_than_a_tenth_is_refused() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("SLAB");
    for (typed, reason) in [
        ("0.5", "from 1 to 1000"),
        ("1e-7", "from 1 to 1000"),
        ("1001", "from 1 to 1000"),
        ("1e300", "from 1 to 1000"),
        ("15.25", "multiple of 0.1"),
        ("33.3333", "multiple of 0.1"),
    ] {
        type_line(&mut app, "TH");
        type_line(&mut app, typed);
        assert!(
            prompt_of(&app).contains(reason),
            "{typed}: {}",
            prompt_of(&app)
        );
        type_line(&mut app, ""); // back to the start prompt
        assert!(
            prompt_of(&app).starts_with("Slab X-DIR 25."),
            "{typed} is not taken: {}",
            prompt_of(&app)
        );
    }
    type_line(&mut app, "TH");
    type_line(&mut app, "12.5");
    assert!(
        prompt_of(&app).starts_with("Slab X-DIR 12.5."),
        "{}",
        prompt_of(&app)
    );
}

#[test]
fn a_ribbed_slab_keeps_its_rib_direction_and_spacing_through_a_dxf_and_a_dwg_save() {
    // The stored lines are what the renderer and the files read: X ribs run along
    // X, Y ribs along Y, and neighbouring lines are 0.5625 m apart in a metre
    // drawing, after the file is read back.
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    select(&mut app, object);

    let spacing = |line: &codec::entities::HatchPatternLine| {
        let (sin, cos) = line.angle.sin_cos();
        (line.offset.x * -sin + line.offset.y * cos).abs()
    };
    for (slab_type, axis) in [("Hollow X", 0.0), ("Hollow Y", std::f64::consts::FRAC_PI_2)] {
        choose(&mut app, "struct_slab_type", slab_type);
        for ext in ["dxf", "dwg"] {
            let bytes = crate::io::save_to_bytes(doc(&app), ext, DxfVersion::AC1032)
                .unwrap_or_else(|e| panic!("save {ext}: {e}"));
            let loaded = crate::io::load_bytes(&format!("ribs.{ext}"), bytes)
                .unwrap_or_else(|e| panic!("reload {ext}: {e}"));
            let ribs = loaded
                .entities()
                .find_map(|entity| match entity {
                    EntityType::Hatch(hatch)
                        if matches!(
                            StructRecord::from_xdata(&hatch.common.extended_data),
                            Ok(Some(StructRecord::Piece {
                                part: PieceKind::Ribs,
                                parent,
                            })) if parent == object
                        ) =>
                    {
                        Some(hatch.clone())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{slab_type} {ext}: the rib hatch comes back"));
            assert_eq!(ribs.pattern.name, "ANSI32", "{slab_type} {ext}");
            assert!(!ribs.pattern.lines.is_empty(), "{slab_type} {ext}");
            for line in &ribs.pattern.lines {
                assert!(
                    parallel(line.angle, axis),
                    "{slab_type} {ext}: rib line stored at {}°",
                    line.angle.to_degrees()
                );
                assert!(
                    (spacing(line) - 0.5625).abs() < 1.0e-6,
                    "{slab_type} {ext}: spacing {} m, not 0.5625 m",
                    spacing(line)
                );
            }
        }
    }
}

#[test]
fn off_centre_corner_columns_do_not_cut_the_band_of_a_picked_bay() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    // 40 x 40 cm columns that hold each corner but are not centred on it: two reach
    // out of the bay, two into it.
    add_column_at(&mut app, (-0.3, -0.1), (0.1, 0.3));
    add_column_at(&mut app, (5.9, -0.3), (6.3, 0.1));
    add_column_at(&mut app, (5.7, 3.7), (6.1, 4.1));
    add_column_at(&mut app, (-0.1, 3.9), (0.3, 4.3));
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    type_line(&mut app, "3,2");
    type_line(&mut app, "");
    type_line(&mut app, "");

    let (object, _) = the_slab(&app);
    // Every column sits on the 30 cm beams, so none takes a band of its own (the engineer's rule,
    // 2026-11-20): only the raw outlines are cut. The nearest raw corner, the upper-right
    // column's (5.7,3.7), is outside the hollow corner (5.55,3.55), so the band is the straight
    // rectangle .15 + .30 = .45 from the centrelines. (Before the rule the grown column reached
    // (5.4,3.4) and stepped the band.)
    assert_corners(&band_corners(&app, object), &rect(0.45, 0.45, 5.55, 3.55));
}

#[test]
fn a_column_at_a_t_junction_does_not_cut_the_band_of_either_bay() {
    for (label, min, max) in [
        ("centred", (2.8, -0.2), (3.2, 0.2)),
        ("off centre", (2.9, -0.1), (3.3, 0.3)),
        ("on the other side", (2.7, -0.3), (3.1, 0.1)),
    ] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        // The interior beam T-joins the bottom beam at (3, 0), where the column is.
        draw_beam(&mut app, "30x70", "D", &["3,0", "3,4"]);
        add_column_at(&mut app, min, max);
        // The column sits on the bottom beam and the interior beam ends in it, so it takes no band of
        // its own (the engineer's rule, 2026-11-20): its raw outline reaches y = .20 / .30 / .30,
        // short of the .15 + .30 = .45 cut, so each bay is the plain rectangle beside the .45 m
        // cut of the beams.
        for (pick, want) in [
            ("1.5,2", rect(0.45, 0.45, 2.55, 3.55)),
            ("4.5,2", rect(3.45, 0.45, 5.55, 3.55)),
        ] {
            let _ = app.run_command_line("SLAB");
            type_line(&mut app, "P");
            type_line(&mut app, pick);
            type_line(&mut app, ""); // Enter at the start prompt ends SLAB
            assert_eq!(active_name(&app), None, "{label} {pick}: SLAB ended");
            let object = slab_objects(&app)
                .into_iter()
                .max_by_key(|(handle, _, _)| handle.value())
                .map(|(handle, _, _)| handle)
                .expect("the slab is drawn");
            assert_corners(&band_corners(&app, object), &want);
            assert!(
                !said(&app, "open end"),
                "{label} {pick}: {:?}",
                history_texts(&app)
            );
        }
    }
}

#[test]
fn a_properties_edit_that_regenerates_a_slab_undoes_and_redoes_exactly() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    select(&mut app, object);
    let before = all_entities(&app);

    type_in(&mut app, "struct_thickness", "30");
    let after = all_entities(&app);
    assert_ne!(after, before, "the edit regenerated the pieces");

    undo(&mut app);
    assert_eq!(
        all_entities(&app),
        before,
        "one undo restores the object and its band and ribs exactly"
    );
    let _ = app.update(Message::Redo);
    assert_eq!(
        all_entities(&app),
        after,
        "redo regenerates them again, exactly"
    );

    choose(&mut app, "struct_slab_type", "Solid");
    let solid = all_entities(&app);
    undo(&mut app);
    assert_eq!(
        all_entities(&app),
        after,
        "the type change undoes exactly too"
    );
    let _ = app.update(Message::Redo);
    assert_eq!(all_entities(&app), solid);
}

#[test]
fn a_piece_the_drawing_refuses_leaves_every_selected_slab_as_it_was() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 2);
    for (handle, _, _) in &slabs {
        app.tabs[i].scene.selected.insert(*handle);
    }
    app.tabs[i].properties.source_handles = slabs.iter().map(|(handle, _, _)| *handle).collect();
    let before = all_entities(&app);
    let undo_before = app.tabs[i].history.undo_stack.len();
    let dirty_before = app.tabs[i].dirty;
    let selection_before = app.tabs[i].properties.source_handles.clone();

    // First slab: band, ribs, mark (3); second slab: band (1). Its ribs are
    // refused after those 3+1 additions, and both slabs must roll back.
    leave_handles(&mut app, 4);
    type_in(&mut app, "struct_thickness", "30");

    assert!(
        last_error(&app).contains("could not be added"),
        "{}",
        last_error(&app)
    );
    assert_eq!(
        all_entities(&app),
        before,
        "neither slab is edited and no piece is left over"
    );
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        undo_before,
        "no undo step"
    );
    assert_eq!(app.tabs[i].dirty, dirty_before);
    assert_eq!(app.tabs[i].properties.source_handles, selection_before);
}

#[test]
fn a_first_piece_the_drawing_refuses_leaves_the_slab_and_the_history_as_they_were() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    select(&mut app, object);
    let before = all_entities(&app);
    let undo_before = app.tabs[i].history.undo_stack.len();
    let dirty_before = app.tabs[i].dirty;

    leave_handles(&mut app, 0);
    type_in(&mut app, "struct_thickness", "30");

    assert!(
        last_error(&app).contains("could not be added"),
        "{}",
        last_error(&app)
    );
    assert_eq!(all_entities(&app), before);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    assert_eq!(app.tabs[i].dirty, dirty_before);
    assert!(
        app.tabs[i].history.redo_stack.is_empty(),
        "a refused edit leaves nothing to redo"
    );
}

// ---- One slab over several bays (S1-D2) -------------------------------------

/// The lowest-left corner of a set of corners.
fn min_corner(points: &[(f64, f64)]) -> (f64, f64) {
    let x = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let y = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    (x, y)
}

/// The solid bands of `object`, each with its handle and corners, left to right.
fn bands(app: &OpenCADStudio, object: Handle) -> Vec<(Handle, Vec<(f64, f64)>)> {
    let mut found: Vec<(Handle, Vec<(f64, f64)>)> = pieces_of(app, object)
        .into_iter()
        .filter_map(|(part, entity)| match (part, entity) {
            (PieceKind::SolidBand, EntityType::LwPolyline(band)) => {
                assert!(band.is_closed, "a band is a closed ring");
                Some((band.common.handle, corners(&band)))
            }
            _ => None,
        })
        .collect();
    found.sort_by(|a, b| {
        let (a, b) = (min_corner(&a.1), min_corner(&b.1));
        a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    found
}

/// The ring a hatch fills, from its first boundary path.
fn hatch_ring(hatch: &Hatch) -> Vec<(f64, f64)> {
    match &hatch.paths[0].edges[0] {
        codec::entities::BoundaryEdge::Polyline(edge) => {
            edge.vertices.iter().map(|v| (v.x, v.y)).collect()
        }
        _ => panic!("a rib hatch has a polyline boundary"),
    }
}

/// The rib hatches of `object`, each with the objects its boundary names and the
/// ring it fills.
fn rib_hatches(app: &OpenCADStudio, object: Handle) -> Vec<(Handle, Vec<Handle>, Vec<(f64, f64)>)> {
    pieces_of(app, object)
        .into_iter()
        .filter_map(|(part, entity)| match (part, entity) {
            (PieceKind::Ribs, EntityType::Hatch(hatch)) => Some((
                hatch.common.handle,
                hatch.paths[0].boundary_handles.clone(),
                hatch_ring(&hatch),
            )),
            _ => None,
        })
        .collect()
}

/// Every rib hatch fills the ring of the band it names, and no two name one band.
fn assert_each_ribs_bound_to_its_band(
    bands: &[(Handle, Vec<(f64, f64)>)],
    ribs: &[(Handle, Vec<Handle>, Vec<(f64, f64)>)],
    context: &str,
) {
    // A clockwise island is a path of its enclosing outer hatch, rather than
    // another hatch. Each positive outer still has exactly one hatch.
    let outer_bands: Vec<_> = bands
        .iter()
        .filter(|(_, ring)| {
            kernel::geom2d::signed_area(&ring.iter().map(|p| [p.0, p.1]).collect::<Vec<_>>()) > 0.0
        })
        .collect();
    assert_eq!(
        ribs.len(),
        outer_bands.len(),
        "{context}: one rib hatch per outer band"
    );
    let mut named: Vec<Handle> = Vec::new();
    for (hatch, bound, ring) in ribs {
        assert_eq!(
            bound.len(),
            1,
            "{context}: hatch {hatch:?} names one boundary"
        );
        let band = outer_bands
            .iter()
            .copied()
            .find(|(handle, _)| *handle == bound[0])
            .unwrap_or_else(|| {
                panic!(
                    "{context}: hatch {hatch:?} names {:?}, not a band",
                    bound[0]
                )
            });
        assert_corners(ring, &band.1);
        assert!(
            !named.contains(&bound[0]),
            "{context}: one band, two hatches"
        );
        named.push(bound[0]);
    }
}

fn wall_on(app: &mut OpenCADStudio, points: &[(f64, f64)], thickness_cm: f64) -> Handle {
    let wall = add_polyline(app, points, false);
    StructRecord::Object(StructKind::Wall {
        thickness_cm,
        state: ColumnState::Continuous,
    })
    .write(doc_mut(app), wall)
    .expect("the wall record is written");
    wall
}

#[test]
fn an_interior_dropped_beam_gives_each_bay_its_own_band_and_ribs() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,4"]);
    let before = entity_count(&app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);

    // The slab is one panel, whole; only its drawing pieces are per bay.
    let (object, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
    let found = bands(&app, object);
    assert_eq!(found.len(), 2, "one band per bay");
    // 15 cm to the beam's face plus 30 cm, on both sides of the interior beam.
    assert_corners(&found[0].1, &rect(0.45, 0.45, 2.55, 3.55));
    assert_corners(&found[1].1, &rect(3.45, 0.45, 5.55, 3.55));
    assert_each_ribs_bound_to_its_band(&found, &rib_hatches(&app, object), "interior beam");
    // Slab + two bands + two ribs + mark (6), and the hollow block's three ATTDEFs, circle
    // and two lines (6), plus the rib type's label and its Z line (2) and the pick-area hatches (2:
    // the interior beam's faces split the area in two) = 16.
    assert_eq!(entity_count(&app), before + 16, "slab, pieces and mark definition");
    for (band, _) in &found {
        assert_eq!(layer_of(&app, *band), "STR SOLID BAND");
    }

    undo(&mut app);
    assert_eq!(
        entity_count(&app),
        before,
        "one undo removes the slab and all its pieces"
    );
}

#[test]
fn an_interior_hidden_beam_and_an_interior_wall_take_their_own_insets() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "80x50", "H", &["3,0", "3,4"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    let found = bands(&app, object);
    assert_eq!(found.len(), 2);
    // A hidden beam: the hollow zone starts at its face, 40 cm from the centreline.
    assert_corners(&found[0].1, &rect(0.45, 0.45, 2.6, 3.55));
    assert_corners(&found[1].1, &rect(3.4, 0.45, 5.55, 3.55));

    let mut app = fresh_app(6);
    draw_bay(&mut app);
    wall_on(&mut app, &[(3.0, 0.0), (3.0, 4.0)], 25.0);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    let found = bands(&app, object);
    assert_eq!(found.len(), 2);
    // A wall: 12.5 cm to its face plus the 30 cm band.
    assert_corners(&found[0].1, &rect(0.45, 0.45, 2.575, 3.55));
    assert_corners(&found[1].1, &rect(3.425, 0.45, 5.55, 3.55));
    assert_each_ribs_bound_to_its_band(&found, &rib_hatches(&app, object), "interior wall");
}

#[test]
fn crossing_interior_beams_make_four_bays() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    for run in [
        ["3,0", "3,2"],
        ["3,2", "3,4"],
        ["0,2", "3,2"],
        ["3,2", "6,2"],
    ] {
        draw_beam(&mut app, "30x70", "D", &run);
    }
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    let found = bands(&app, object);
    assert_eq!(found.len(), 4);
    for want in [
        rect(0.45, 0.45, 2.55, 1.55),
        rect(0.45, 2.45, 2.55, 3.55),
        rect(3.45, 0.45, 5.55, 1.55),
        rect(3.45, 2.45, 5.55, 3.55),
    ] {
        assert!(
            found.iter().any(|(_, got)| {
                got.len() == want.len()
                    && want.iter().all(|w| {
                        got.iter()
                            .any(|g| (g.0 - w.0).abs() < 1e-9 && (g.1 - w.1).abs() < 1e-9)
                    })
            }),
            "{want:?} missing from {:?}",
            found.iter().map(|f| f.1.clone()).collect::<Vec<_>>()
        );
    }
    assert_each_ribs_bound_to_its_band(&found, &rib_hatches(&app, object), "four bays");
}

#[test]
fn the_bays_and_bands_are_the_same_in_centimetre_and_millimetre_drawings() {
    for (insunits, scale) in [(5_i16, 100.0), (4_i16, 1000.0)] {
        let mut app = fresh_app(insunits);
        let at = |x: f64, y: f64| format!("{},{}", x * scale, y * scale);
        for (a, b) in [
            ((0.0, 0.0), (6.0, 0.0)),
            ((6.0, 0.0), (6.0, 4.0)),
            ((6.0, 4.0), (0.0, 4.0)),
            ((0.0, 4.0), (0.0, 0.0)),
            ((3.0, 0.0), (3.0, 4.0)),
        ] {
            let (from, to) = (at(a.0, a.1), at(b.0, b.1));
            draw_beam(&mut app, "30x70", "D", &[from.as_str(), to.as_str()]);
        }
        let corners_typed: Vec<String> = [(0.0, 0.0), (6.0, 0.0), (6.0, 4.0), (0.0, 4.0)]
            .iter()
            .map(|p| at(p.0, p.1))
            .collect();
        let typed: Vec<&str> = corners_typed.iter().map(String::as_str).collect();
        draw_slab(&mut app, &typed);

        let (object, _) = the_slab(&app);
        let found = bands(&app, object);
        assert_eq!(found.len(), 2, "units {insunits}");
        let scaled = |want: Vec<(f64, f64)>| -> Vec<(f64, f64)> {
            want.into_iter()
                .map(|p| (p.0 * scale, p.1 * scale))
                .collect()
        };
        assert_corners(&found[0].1, &scaled(rect(0.45, 0.45, 2.55, 3.55)));
        assert_corners(&found[1].1, &scaled(rect(3.45, 0.45, 5.55, 3.55)));
        assert_each_ribs_bound_to_its_band(&found, &rib_hatches(&app, object), "scaled");
    }
}

#[test]
fn an_l_shaped_slab_is_divided_by_a_beam_that_meets_its_edges() {
    let mut app = fresh_app(6);
    for run in [
        ["0,0", "6,0"],
        ["6,0", "6,2"],
        ["6,2", "3,2"],
        ["3,2", "3,4"],
        ["3,4", "0,4"],
        ["0,4", "0,0"],
        ["0,2", "3,2"],
    ] {
        draw_beam(&mut app, "30x70", "D", &run);
    }
    draw_slab(&mut app, &["0,0", "6,0", "6,2", "3,2", "3,4", "0,4"]);
    let (object, poly) = the_slab(&app);
    assert_eq!(corners(&poly).len(), 6, "the slab is the whole L");
    let found = bands(&app, object);
    assert_eq!(found.len(), 2, "the L is two bays");
    assert_corners(&found[0].1, &rect(0.45, 0.45, 5.55, 1.55));
    assert_corners(&found[1].1, &rect(0.45, 2.45, 2.55, 3.55));
    assert_each_ribs_bound_to_its_band(&found, &rib_hatches(&app, object), "L");
}

#[test]
fn a_diagonal_beam_across_the_slab_makes_two_triangular_bays() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["0,0", "6,4"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    let found = bands(&app, object);
    assert_eq!(found.len(), 2, "{:?}", history_texts(&app));
    for (_, ring) in &found {
        assert_eq!(ring.len(), 3, "a band follows its triangle: {ring:?}");
    }
    assert_each_ribs_bound_to_its_band(&found, &rib_hatches(&app, object), "diagonal");
}

#[test]
fn a_solid_slab_over_several_bays_is_still_one_mark() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,4"]);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "T");
    type_line(&mut app, "SOLID");
    for point in ["0,0", "6,0", "6,4", "0,4"] {
        type_line(&mut app, point);
    }
    type_line(&mut app, "");
    type_line(&mut app, "");
    let (object, _) = the_slab(&app);
    // The mark, and the pick-area hatches under the slab: one for each side of the interior beam,
    // which the area stops at the faces of.
    assert_eq!(pieces_of(&app, object).len(), 3, "one mark, no bands, two pick areas");
    assert_eq!(mark(&app, object).value, "250");
}

#[test]
fn a_beam_that_stops_inside_the_slab_does_not_divide_it_and_its_free_end_is_reported() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,2"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);

    let (object, _) = the_slab(&app);
    // One region, notched at x=3±.45=2.55/3.45, up to y=2+.30=2.30.
    let found = bands(&app, object);
    assert_eq!(found.len(), 1);
    assert_corners(
        &found[0].1,
        &vec![
            (0.45, 0.45),
            (2.55, 0.45),
            (2.55, 2.30),
            (3.45, 2.30),
            (3.45, 0.45),
            (5.55, 0.45),
            (5.55, 3.55),
            (0.45, 3.55),
        ],
    );
    assert_each_ribs_bound_to_its_band(&found, &rib_hatches(&app, object), "stub");
}

#[test]
fn a_beam_floating_in_the_slab_and_a_ring_of_beams_not_touching_it_close_no_bay() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["1,1", "2,1"]);
    for run in [
        ["3,1", "5,1"],
        ["5,1", "5,3"],
        ["5,3", "3,3"],
        ["3,3", "3,1"],
    ] {
        draw_beam(&mut app, "30x70", "D", &run);
    }
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);

    let (object, _) = the_slab(&app);
    let found = bands(&app, object);
    // Outer slab, floating beam island, beam-loop island, inner hollow:
    // four rings, of which two are outer regions. The floating beam grows
    // to (.70,.55)..(2.30,1.45); loop inner faces bound (3.45,1.45)..(4.55,2.55).
    assert_eq!(found.len(), 4, "two outer rings and two islands");
    assert_corners(&found[0].1, &rect(0.45, 0.45, 5.55, 3.55));
    assert_corners(&found[1].1, &rect(0.70, 0.55, 2.30, 1.45));
    // Each meeting end exits its neighbour's .45 m base rectangle, so the
    // loop's outer corners reach 3-.45/5+.45 and 1-.45/3+.45 without steps.
    assert_corners(&found[2].1, &rect(2.55, 0.55, 5.45, 3.45));
    assert_corners(&found[3].1, &rect(3.45, 1.45, 4.55, 2.55));
    assert_band_follows_sources(&app, object, "floating supports");
}

#[test]
fn a_beam_that_only_touches_the_outline_or_lies_beyond_it_makes_no_bay() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,4"]);
    // The slab covers the left half: its right edge runs along the interior beam,
    // the bottom and top beams run on past it, and nothing is inside.
    draw_slab(&mut app, &["0,0", "3,0", "3,4", "0,4"]);
    let (object, _) = the_slab(&app);
    let found = bands(&app, object);
    assert_eq!(found.len(), 1);
    assert_corners(&found[0].1, &rect(0.45, 0.45, 2.55, 3.55));
}

#[test]
fn a_bay_whose_band_collapses_is_named_and_the_other_bays_are_still_drawn() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    // A 60 cm wide bay between two dropped beams: 45 cm from each side leaves nothing.
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,4"]);
    draw_beam(&mut app, "30x70", "D", &["3.6,0", "3.6,4"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);

    let (object, _) = the_slab(&app);
    let found = bands(&app, object);
    assert_eq!(found.len(), 2, "the narrow bay has no band");
    assert_corners(&found[0].1, &rect(0.45, 0.45, 2.55, 3.55));
    assert_corners(&found[1].1, &rect(4.05, 0.45, 5.55, 3.55));
    assert_each_ribs_bound_to_its_band(&found, &rib_hatches(&app, object), "collapsed bay");
    // The .60 m gap between .45 m cuts vanishes without a per-bay notice.
}

#[test]
fn a_boundary_drawn_on_the_outer_beam_faces_gets_the_band_from_the_inner_faces() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(
        &mut app,
        &["-0.15,-0.15", "6.15,-0.15", "6.15,4.15", "-0.15,4.15"],
    );

    let (object, poly) = the_slab(&app);
    // The slab is as drawn; the band is where it is for a boundary on the centrelines:
    // the inner face of each 30 cm beam, plus 30 cm.
    assert_corners(&corners(&poly), &rect(-0.15, -0.15, 6.15, 4.15));
    assert_corners(&band_corners(&app, object), &rect(0.45, 0.45, 5.55, 3.55));
}

#[test]
fn a_boundary_on_the_outer_faces_is_split_by_an_interior_beam_too() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,4"]);
    draw_slab(
        &mut app,
        &["-0.15,-0.15", "6.15,-0.15", "6.15,4.15", "-0.15,4.15"],
    );
    let (object, _) = the_slab(&app);
    let found = bands(&app, object);
    assert_eq!(found.len(), 2, "the perimeter beams are not dividers");
    assert_corners(&found[0].1, &rect(0.45, 0.45, 2.55, 3.55));
    assert_corners(&found[1].1, &rect(3.45, 0.45, 5.55, 3.55));
    assert_each_ribs_bound_to_its_band(&found, &rib_hatches(&app, object), "outer faces");
}

#[test]
fn wide_beams_at_columns_keep_the_picked_centreline_corners_and_face_based_band() {
    let mut app = fresh_app(6);
    // 50 cm beams are wider than the 40 cm columns at the corners; Pick
    // still follows their centreline crossings inside the columns.
    for run in [
        ["0,0", "6,0"],
        ["6,0", "6,4"],
        ["6,4", "0,4"],
        ["0,4", "0,0"],
    ] {
        draw_beam(&mut app, "50x70", "D", &run);
    }
    add_corner_columns(&mut app);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    type_line(&mut app, "3,2");
    type_line(&mut app, "");
    type_line(&mut app, "");

    let (object, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
    // 25 cm to the beam's face plus the 30 cm band.
    assert_corners(&band_corners(&app, object), &rect(0.55, 0.55, 5.45, 3.45));
}

#[test]
fn an_edge_between_the_centreline_and_the_face_takes_the_band_from_the_inner_face() {
    for bottom in ["0.08", "0.15", "-0.08"] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        let low = format!("0,{bottom}");
        let right = format!("6,{bottom}");
        draw_slab(&mut app, &[low.as_str(), right.as_str(), "6,4", "0,4"]);
        let (object, _) = the_slab(&app);
        assert_corners(&band_corners(&app, object), &rect(0.45, 0.45, 5.55, 3.55));
    }
}

#[test]
fn edges_on_faces_of_beams_of_different_widths_meet_at_their_centrelines() {
    let mut app = fresh_app(6);
    // A 80 cm hidden beam along the bottom, 30 cm dropped beams elsewhere; the
    // boundary runs on the outer face of each.
    draw_beam(&mut app, "80x50", "H", &["0,0", "6,0"]);
    draw_beam(&mut app, "30x70", "D", &["6,0", "6,4"]);
    draw_beam(&mut app, "30x70", "D", &["6,4", "0,4"]);
    draw_beam(&mut app, "30x70", "D", &["0,4", "0,0"]);
    draw_slab(
        &mut app,
        &["-0.15,-0.4", "6.15,-0.4", "6.15,4.15", "-0.15,4.15"],
    );
    let (object, _) = the_slab(&app);
    // Hidden bottom: its face is y=.40. Its ends exit the side cuts at
    // x=-.45/6.45; side ends exit the hidden cut at y=-.40. No corner pockets
    // remain, leaving x=.45..5.55 and y=.40..3.55, with one ribs hatch.
    assert_bands_are(
        &app,
        object,
        &[rect(0.45, 0.40, 5.55, 3.55)],
        "hidden outer faces",
    );
    assert_eq!(rib_hatches(&app, object).len(), 1);
    assert_band_follows_sources(&app, object, "hidden outer faces");
}

#[test]
fn a_bottom_edge_beside_two_beams_with_a_gap_steps_its_band_at_their_free_ends() {
    let mut app = fresh_app(6);
    // The bottom beam runs under the left half and for the last half metre only; the
    // boundary is drawn on its outer face along the whole bottom. The end of a beam
    // that meets nothing does not carry the face line past it: the right beam's
    // lower end meets the short beam, so its face line reaches the corner.
    draw_beam(&mut app, "30x70", "D", &["0,0", "3,0"]);
    draw_beam(&mut app, "30x70", "D", &["5.5,0", "6,0"]);
    draw_beam(&mut app, "30x70", "D", &["6,0", "6,4"]);
    draw_beam(&mut app, "30x70", "D", &["6,4", "0,4"]);
    draw_beam(&mut app, "30x70", "D", &["0,4", "0,0"]);
    draw_slab(
        &mut app,
        &["-0.15,-0.15", "6.15,-0.15", "6.15,4.15", "-0.15,4.15"],
    );
    let (object, _) = the_slab(&app);
    // The 5.5-3=2.5 m gap is more than twice the 30 cm width, so it is not
    // closed: the band is .15+.30=.45 m off y=0 beside each beam and steps
    // to the drawn edge y=-.15 between their free ends grown by .30: x=3+.30=3.30 and x=5.5-.30=5.20.
    assert_corners(
        &band_corners(&app, object),
        &[
            (0.45, 0.45),
            (3.3, 0.45),
            (3.3, -0.15),
            (5.2, -0.15),
            (5.2, 0.45),
            (5.55, 0.45),
            (5.55, 3.55),
            (0.45, 3.55),
        ],
    );
}

#[test]
fn a_properties_edit_rebuilds_every_bay_and_undoes_and_redoes_exactly() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,4"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    let old: Vec<Handle> = pieces_of(&app, object)
        .iter()
        .map(|(_, entity)| entity.common().handle)
        .collect();
    // Two bays: 2 pick areas (the interior beam's faces split the area) + 2 bands + 2 ribs + mark (7),
    // plus the rib type's label and its Z line (2) = 9.
    assert_eq!(old.len(), 9);
    select(&mut app, object);
    let before = all_entities(&app);

    choose(&mut app, "struct_slab_type", "Hollow XY");
    let after = all_entities(&app);
    assert_ne!(after, before);
    for handle in &old {
        assert!(
            doc(&app).get_entity(*handle).is_none(),
            "{handle:?} is replaced"
        );
    }
    let found = bands(&app, object);
    assert_eq!(found.len(), 2, "both bays are rebuilt");
    assert_corners(&found[0].1, &rect(0.45, 0.45, 2.55, 3.55));
    assert_corners(&found[1].1, &rect(3.45, 0.45, 5.55, 3.55));
    assert_each_ribs_bound_to_its_band(&found, &rib_hatches(&app, object), "rebuilt");
    assert_eq!(rib(&app, object).pattern.name, "SQUARE");

    undo(&mut app);
    assert_eq!(
        all_entities(&app),
        before,
        "undo restores every bay exactly"
    );
    let _ = app.update(Message::Redo);
    assert_eq!(all_entities(&app), after, "redo brings them back exactly");
}

#[test]
fn regenerating_a_slab_after_a_beam_is_added_splits_its_band_into_bays() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    assert_eq!(bands(&app, object).len(), 1);

    draw_beam(&mut app, "30x70", "D", &["3,0", "3,4"]);
    regenerate_slab(scene_mut(&mut app), object).expect("the slab regenerates");
    let found = bands(&app, object);
    assert_eq!(found.len(), 2);
    assert_each_ribs_bound_to_its_band(&found, &rib_hatches(&app, object), "regenerated");
    assert_eq!(
        pieces_of(&app, object).len(),
        9,
        "the old band, ribs, mark and rib type marks are replaced (2 areas + 2 bands + 2 ribs + mark + label + Z line)"
    );
}

#[test]
fn a_regeneration_the_drawing_refuses_leaves_a_multi_bay_slab_as_it_was() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,4"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    select(&mut app, object);
    let before = all_entities(&app);
    let layers_before: Vec<String> = doc(&app).layers.names().map(str::to_owned).collect();
    let undo_before = app.tabs[i].history.undo_stack.len();
    let selected_before = app.tabs[i].scene.selected.clone();

    // Room for the first bay's band and ribs and the second band: the second bay's
    // ribs are refused, after the others were added.
    leave_handles(&mut app, 3);
    type_in(&mut app, "struct_thickness", "30");

    assert!(
        last_error(&app).contains("could not be added"),
        "{}",
        last_error(&app)
    );
    assert_eq!(
        all_entities(&app),
        before,
        "no bay is rebuilt and no piece is left"
    );
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    assert_eq!(app.tabs[i].scene.selected, selected_before);
    let layers_after: Vec<String> = doc(&app).layers.names().map(str::to_owned).collect();
    assert_eq!(layers_after, layers_before);
}

#[test]
fn every_rib_hatch_stays_bound_to_its_band_through_a_dxf_and_a_dwg_save() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,4"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(doc(&app), ext, DxfVersion::AC1032)
            .unwrap_or_else(|e| panic!("save {ext}: {e}"));
        let loaded = crate::io::load_bytes(&format!("bays.{ext}"), bytes)
            .unwrap_or_else(|e| panic!("reload {ext}: {e}"));
        let mut found: Vec<(Handle, Vec<(f64, f64)>)> = Vec::new();
        let mut hatches: Vec<(Handle, Vec<Handle>, Vec<(f64, f64)>)> = Vec::new();
        for entity in loaded.entities() {
            match (
                StructRecord::from_xdata(&entity.common().extended_data)
                    .ok()
                    .flatten(),
                entity,
            ) {
                (
                    Some(StructRecord::Piece {
                        part: PieceKind::SolidBand,
                        parent,
                    }),
                    EntityType::LwPolyline(band),
                ) if parent == object => found.push((band.common.handle, corners(band))),
                (
                    Some(StructRecord::Piece {
                        part: PieceKind::Ribs,
                        parent,
                    }),
                    EntityType::Hatch(hatch),
                ) if parent == object => hatches.push((
                    hatch.common.handle,
                    hatch.paths[0].boundary_handles.clone(),
                    hatch_ring(hatch),
                )),
                _ => {}
            }
        }
        assert_each_ribs_bound_to_its_band(&found, &hatches, ext);
    }
}

// ---- Slab Convert onto the centrelines (S1-D2) -------------------------------

/// The outer faces of the bay's 30 cm beams, as a closed polyline.
fn outer_face_outline(app: &mut OpenCADStudio) -> Handle {
    add_polyline(
        app,
        &[(-0.15, -0.15), (6.15, -0.15), (6.15, 4.15), (-0.15, 4.15)],
        true,
    )
}

#[test]
fn convert_leaves_the_edges_where_they_are_unless_asked_to_move_them() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let outline = outer_face_outline(&mut app);
    let before = match doc(&app).get_entity(outline) {
        Some(EntityType::LwPolyline(poly)) => corners(poly),
        _ => panic!("the outline is a polyline"),
    };

    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "C");
    assert!(
        prompt_of(&app).contains("[Centrelines: off]"),
        "{}",
        prompt_of(&app)
    );
    feed(&mut app, StepInput::SelectionComplete(vec![outline]));
    type_line(&mut app, "");
    type_line(&mut app, "");

    let poly = match doc(&app).get_entity(outline) {
        Some(EntityType::LwPolyline(poly)) => poly.clone(),
        _ => panic!("the outline is a polyline"),
    };
    assert_eq!(corners(&poly), before, "nothing moved");
    assert!(
        slab_record(&app, outline).is_some(),
        "converted all the same"
    );
    assert_corners(&band_corners(&app, outline), &rect(0.45, 0.45, 5.55, 3.55));
    assert!(
        !history_texts(&app)
            .iter()
            .any(|text| text.contains("moved onto")),
        "{:?}",
        history_texts(&app)
    );
}

#[test]
fn convert_with_centrelines_moves_the_edges_onto_them_and_says_how_many() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let outline = outer_face_outline(&mut app);
    let before = match doc(&app).get_entity(outline) {
        Some(EntityType::LwPolyline(poly)) => corners(poly),
        _ => panic!("the outline is a polyline"),
    };

    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "C");
    type_line(&mut app, "CL");
    assert!(
        prompt_of(&app).contains("[Centrelines: on]"),
        "{}",
        prompt_of(&app)
    );
    feed(&mut app, StepInput::SelectionComplete(vec![outline]));
    type_line(&mut app, "");

    assert!(
        history_texts(&app)
            .iter()
            .any(|text| text.contains("4 edges moved onto beam/wall centrelines")),
        "{:?}",
        history_texts(&app)
    );
    type_line(&mut app, "");
    let poly = match doc(&app).get_entity(outline) {
        Some(EntityType::LwPolyline(poly)) => poly.clone(),
        _ => panic!("the outline is a polyline"),
    };
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
    assert!(slab_record(&app, outline).is_some());
    assert_corners(&band_corners(&app, outline), &rect(0.45, 0.45, 5.55, 3.55));

    undo(&mut app);
    let restored = match doc(&app).get_entity(outline) {
        Some(EntityType::LwPolyline(poly)) => poly.clone(),
        _ => panic!("the outline is a polyline"),
    };
    assert_eq!(corners(&restored), before, "one undo puts every edge back");
    assert!(slab_record(&app, outline).is_none());

    // The option is off again when Convert starts anew.
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "C");
    assert!(
        prompt_of(&app).contains("[Centrelines: off]"),
        "{}",
        prompt_of(&app)
    );
}

#[test]
fn convert_refuses_a_polyline_whose_moved_edge_would_leave_a_parallel_neighbour_behind() {
    let mut app = fresh_app(6);
    draw_beam(&mut app, "30x70", "D", &["0,0", "3,0"]);
    // A short beam up the left side: it meets the bottom beam's start, so the bottom
    // beam's face line reaches the corner (the end of a beam that meets nothing does
    // not carry the face line past it).
    draw_beam(&mut app, "30x70", "D", &["0,1", "0,0"]);
    // The bottom is two collinear edges; only the first lies on a beam's outer face.
    let split = add_polyline(
        &mut app,
        &[
            (-0.15, -0.15),
            (3.0, -0.15),
            (6.15, -0.15),
            (6.15, 4.15),
            (-0.15, 4.15),
        ],
        true,
    );
    let fine = add_polyline(
        &mut app,
        &[(20.0, 0.0), (22.0, 0.0), (22.0, 2.0), (20.0, 2.0)],
        true,
    );
    let split_before = match doc(&app).get_entity(split) {
        Some(EntityType::LwPolyline(poly)) => corners(poly),
        _ => panic!("a polyline"),
    };

    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "C");
    type_line(&mut app, "CL");
    feed(&mut app, StepInput::SelectionComplete(vec![split, fine]));
    type_line(&mut app, "");

    assert!(
        slab_record(&app, split).is_none(),
        "the refused polyline is untouched"
    );
    let after = match doc(&app).get_entity(split) {
        Some(EntityType::LwPolyline(poly)) => corners(poly),
        _ => panic!("a polyline"),
    };
    assert_eq!(after, split_before);
    assert!(
        slab_record(&app, fine).is_some(),
        "the other polyline converts"
    );
    let history = history_texts(&app);
    assert!(
        history
            .iter()
            .any(|text| text.contains("Skipped 1 of the selected objects")
                && text.contains("run parallel but would no longer meet")),
        "{history:?}"
    );
    assert!(
        history
            .iter()
            .any(|text| text.contains("0 edges moved onto beam/wall centrelines")),
        "{history:?}"
    );
}

#[test]
fn a_typed_boundary_with_partial_supports_steps_between_the_supported_and_free_stretches() {
    let mut app = fresh_app(6);
    draw_beam(&mut app, "30x70", "D", &["0,0", "3,0"]);
    draw_beam(&mut app, "30x70", "D", &["0,1", "0,0"]);
    draw_slab(
        &mut app,
        &[
            "-0.15,-0.15",
            "3,-0.15",
            "6.15,-0.15",
            "6.15,4.15",
            "-0.15,4.15",
        ],
    );
    let (object, poly) = the_slab(&app);
    assert_eq!(corners(&poly).len(), 5, "the slab is as drawn");
    assert!(piece(&app, object, PieceKind::SolidBand).is_some());
    // Free ends grow .30: x=3.30 and y=1.30. Their .15+.30=.45 m band lines
    // meet the remaining free edges at perpendicular steps.
    assert_corners(
        &band_corners(&app, object),
        &[
            (0.45, 0.45),
            (3.3, 0.45),
            (3.3, -0.15),
            (6.15, -0.15),
            (6.15, 4.15),
            (-0.15, 4.15),
            (-0.15, 1.3),
            (0.45, 1.3),
        ],
    );
}

// ---- Slab boundary layers: no plot; rollback leaves no layer (S1-D2) --------

fn plottable(app: &OpenCADStudio, name: &str) -> bool {
    doc(app)
        .layers
        .get(name)
        .unwrap_or_else(|| panic!("the layer {name} exists"))
        .is_plottable
}

fn layer_names(app: &OpenCADStudio) -> Vec<String> {
    doc(app).layers.names().map(str::to_owned).collect()
}

#[test]
fn slab_boundary_layers_are_created_no_plot_and_a_layer_that_exists_is_never_changed() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    assert!(!plottable(&app, "STR X-DIR"), "visible, not printed");
    for other in ["STR SOLID BAND", "STR RIBS", "STR B 30x70"] {
        assert!(plottable(&app, other), "{other} plots as it always did");
    }

    for (typed, layer) in [("Y", "STR Y-DIR"), ("XY", "STR XY-DIR"), ("SOLID", "STR SOLID 25")] {
        let _ = app.run_command_line("SLAB");
        type_line(&mut app, "T");
        type_line(&mut app, typed);
        for point in ["10,0", "12,0", "12,2", "10,2"] {
            type_line(&mut app, point);
        }
        type_line(&mut app, "");
        type_line(&mut app, "");
        assert!(!plottable(&app, layer), "{layer} is created no-plot");
    }

    // The engineer switches plotting on for X-DIR; a later slab leaves it so.
    doc_mut(&mut app)
        .layers
        .get_mut("STR X-DIR")
        .expect("the layer exists")
        .is_plottable = true;
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "T");
    type_line(&mut app, "X");
    for point in ["20,0", "22,0", "22,2", "20,2"] {
        type_line(&mut app, point);
    }
    type_line(&mut app, "");
    type_line(&mut app, "");
    assert!(plottable(&app, "STR X-DIR"), "an existing layer is not changed");

    // The no-plot setting is in the file.
    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(doc(&app), ext, DxfVersion::AC1032)
            .unwrap_or_else(|e| panic!("save {ext}: {e}"));
        let loaded = crate::io::load_bytes(&format!("layers.{ext}"), bytes)
            .unwrap_or_else(|e| panic!("reload {ext}: {e}"));
        assert!(
            !loaded.layers.get("STR Y-DIR").expect("STR Y-DIR").is_plottable,
            "{ext}"
        );
        assert!(
            loaded.layers.get("STR X-DIR").expect("STR X-DIR").is_plottable,
            "{ext}"
        );
    }
}

#[test]
fn undo_takes_a_new_slab_layer_away_and_redo_brings_it_back_no_plot() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    assert!(!doc(&app).layers.contains("STR X-DIR"));
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    assert!(doc(&app).layers.contains("STR X-DIR"));

    undo(&mut app);
    assert!(
        !doc(&app).layers.contains("STR X-DIR"),
        "undo removes the new layer"
    );
    assert!(!doc(&app).layers.contains("STR SOLID BAND"));
    assert!(!doc(&app).layers.contains("STR RIBS"));
    let _ = app.update(Message::Redo);
    assert!(doc(&app).layers.contains("STR X-DIR"));
    assert!(!plottable(&app, "STR X-DIR"), "redo brings it back no-plot");
}

#[test]
fn a_type_edit_that_moves_a_slab_to_a_new_layer_creates_it_no_plot() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    select(&mut app, object);
    choose(&mut app, "struct_slab_type", "Solid");
    assert_eq!(layer_of(&app, object), "STR SOLID 25");
    assert!(!plottable(&app, "STR SOLID 25"));
    assert!(plottable(&app, "STR SLAB-MARK"), "the mark's layer plots");
}

#[test]
fn a_piece_layer_created_by_a_commit_goes_with_its_undo_step_and_a_failed_commit_leaves_none() {
    // The object's layer exists, the pieces' layers do not: they are created inside
    // the commit and must go with it.
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    scene_mut(&mut app).ensure_layer("STR X-DIR");
    let layers_before = layer_names(&app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    assert!(doc(&app).layers.contains("STR SOLID BAND"));
    assert!(doc(&app).layers.contains("STR RIBS"));
    undo(&mut app);
    assert_eq!(
        layer_names(&app),
        layers_before,
        "undo leaves no empty layer"
    );
    let _ = app.update(Message::Redo);
    assert!(doc(&app).layers.contains("STR SOLID BAND"));
    assert!(doc(&app).layers.contains("STR RIBS"));

    // A commit the drawing cannot finish takes its new layers back too.
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_bay(&mut app);
    scene_mut(&mut app).ensure_layer("STR X-DIR");
    let selected_before = app.tabs[i].scene.selected.clone();
    let layers_before = layer_names(&app);
    let before = all_entities(&app);
    let _ = app.run_command_line("SLAB");
    for point in ["0,0", "6,0", "6,4"] {
        type_line(&mut app, point);
    }
    leave_handles(&mut app, 1);
    type_line(&mut app, "0,4");
    type_line(&mut app, "");
    assert!(
        last_error(&app).contains("could not be added") || last_error(&app).contains("handle"),
        "{}",
        last_error(&app)
    );
    assert_eq!(all_entities(&app), before);
    assert_eq!(layer_names(&app), layers_before, "no layer is left behind");
    assert_eq!(app.tabs[i].scene.selected, selected_before);
}

// ---- Columns carry a beam's end, near misses, keyholes, reach (S1-D2 repair) --

/// Whether two rings have the same corners, in any order.
fn same_corners(actual: &[(f64, f64)], expected: &[(f64, f64)]) -> bool {
    actual.len() == expected.len()
        && expected.iter().all(|want| {
            actual
                .iter()
                .any(|got| (got.0 - want.0).abs() < 1e-9 && (got.1 - want.1).abs() < 1e-9)
        })
}

/// The slab typed on the centrelines of the 6 x 4 m frame, and its handle.
fn typed_frame_slab(app: &mut OpenCADStudio) -> Handle {
    draw_slab(app, &["0,0", "6,0", "6,4", "0,4"]);
    the_slab(app).0
}

/// The slab's bands are exactly `wanted`, each with its own ribs.
fn assert_bands_are(
    app: &OpenCADStudio,
    object: Handle,
    wanted: &[Vec<(f64, f64)>],
    context: &str,
) {
    let found = bands(app, object);
    assert_eq!(
        found.len(),
        wanted.len(),
        "{context}: {:?}",
        history_texts(app)
    );
    for want in wanted {
        assert!(
            found.iter().any(|(_, got)| same_corners(got, want)),
            "{context}: {want:?} missing from {:?}",
            found.iter().map(|f| f.1.clone()).collect::<Vec<_>>()
        );
    }
    assert_each_ribs_bound_to_its_band(&found, &rib_hatches(app, object), context);
}

/// The frame cut in two by a beam at x = 3: a band on both sides of it.
fn left_and_right_bays() -> Vec<Vec<(f64, f64)>> {
    vec![rect(0.45, 0.45, 2.55, 3.55), rect(3.45, 0.45, 5.55, 3.55)]
}

fn said(app: &OpenCADStudio, part: &str) -> bool {
    history_texts(app).iter().any(|text| text.contains(part))
}

#[test]
fn an_interior_beam_that_ends_on_boundary_columns_still_divides_the_slab() {
    // (what the case is, column half size, y of the lower end, y of the upper end)
    for (label, half, low, high) in [
        ("ends on the column faces", 0.2, 0.2, 3.8),
        ("ends 20 cm off the centre of 60 cm columns", 0.3, 0.2, 3.8),
        (
            "ends 5 cm inside the face of 40 cm columns",
            0.2,
            0.15,
            3.85,
        ),
    ] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        add_column_at(&mut app, (3.0 - half, -half), (3.0 + half, half));
        add_column_at(&mut app, (3.0 - half, 4.0 - half), (3.0 + half, 4.0 + half));
        let (from, to) = (format!("3,{low}"), format!("3,{high}"));
        draw_beam(&mut app, "30x70", "D", &[from.as_str(), to.as_str()]);
        let object = typed_frame_slab(&mut app);

        // The boundary columns sit on the 30 cm boundary beams (their raw outlines reach y = half,
        // .20 or .30, short of the .45 cut) so they take no band of their own: the divider's cut
        // x = 3 +/- (.15+.30) runs straight from the bottom to the top beam cut.
        assert_bands_are(&app, object, &left_and_right_bays(), label);
    }
}

#[test]
fn a_facade_column_flush_with_the_beam_face_takes_the_beam_that_ends_at_its_centre() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    // 40 cm columns flush with the outer face of the 30 cm boundary beams: their
    // centres are 5 cm inside the centreline, off the slab outline.
    add_column_at(&mut app, (2.8, -0.15), (3.2, 0.25));
    add_column_at(&mut app, (2.8, 3.75), (3.2, 4.15));
    draw_beam(&mut app, "30x70", "D", &["3,0.05", "3,3.95"]);
    let object = typed_frame_slab(&mut app);

    // The columns sit on the boundary beams (raw tops at y=.25 and 3.75, short of the .45 / 3.55
    // cuts) so they take no band of their own; the divider's cut x = 3 +/- .45 runs straight
    // through.
    assert_bands_are(&app, object, &left_and_right_bays(), "facade columns");
}

#[test]
fn two_beams_that_meet_an_interior_column_at_its_faces_divide_the_slab_through_it() {
    for (label, gap) in [("at the faces", 0.2), ("5 cm inside the faces", 0.15)] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        add_column_at(&mut app, (2.8, 1.8), (3.2, 2.2));
        let (lower_end, upper_start) = (format!("3,{}", 2.0 - gap), format!("3,{}", 2.0 + gap));
        draw_beam(&mut app, "30x70", "D", &["3,0", lower_end.as_str()]);
        draw_beam(&mut app, "30x70", "D", &[upper_start.as_str(), "3,4"]);
        let object = typed_frame_slab(&mut app);

        // The two beams end at the column, so it takes no band of its own: the beams' .45 m cut
        // (.15+.30) runs straight through, and the free ends fill the column's grown ring.
        assert_bands_are(&app, object, &left_and_right_bays(), label);
    }
}

#[test]
fn grid_lines_that_cross_at_an_interior_column_make_four_bays() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    add_column_at(&mut app, (2.8, 1.8), (3.2, 2.2));
    for run in [
        ["3,0", "3,1.8"],
        ["3,2.2", "3,4"],
        ["0,2", "2.8,2"],
        ["3.2,2", "6,2"],
    ] {
        draw_beam(&mut app, "30x70", "D", &run);
    }
    let object = typed_frame_slab(&mut app);
    // All four beams end at the column, so it takes no band of its own and clips no .05 m corners
    // off the bays: each bay is the plain rectangle .45 m (.15+.30) from the beam centrelines.
    assert_bands_are(
        &app,
        object,
        &[
            rect(0.45, 0.45, 2.55, 1.55),
            rect(0.45, 2.45, 2.55, 3.55),
            rect(3.45, 0.45, 5.55, 1.55),
            rect(3.45, 2.45, 5.55, 3.55),
        ],
        "crossing grid lines",
    );
}

#[test]
fn a_beam_that_ends_at_an_interior_column_joins_the_grid_line_that_runs_through_it() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    add_column_at(&mut app, (2.8, 1.8), (3.2, 2.2));
    // The grid line at x = 3 stops at the column's faces; the beam from the left
    // stops at its left face, and meets the line only through the column.
    for run in [["3,0", "3,1.8"], ["3,2.2", "3,4"], ["0,2", "2.8,2"]] {
        draw_beam(&mut app, "30x70", "D", &run);
    }
    let object = typed_frame_slab(&mut app);
    // All three beams end at the column, so it takes no band of its own: the left bays are the
    // plain rectangles .45 m (.15+.30) from the beams. The left beam's free end still fills
    // through to the band past the column's far face (3.2+.30 = 3.50), a .05 m notch into the
    // right region for y=1.55..2.45.
    assert_bands_are(
        &app,
        object,
        &[
            rect(0.45, 0.45, 2.55, 1.55),
            rect(0.45, 2.45, 2.55, 3.55),
            vec![
                (3.45, 0.45),
                (5.55, 0.45),
                (5.55, 3.55),
                (3.45, 3.55),
                (3.45, 2.45),
                (3.50, 2.45),
                (3.50, 1.55),
                (3.45, 1.55),
            ],
        ],
        "a T at a column",
    );
}

#[test]
fn a_beam_that_ends_in_a_column_with_nothing_to_meet_there_stays_free_and_says_how_far_it_is() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    // A column in the middle of the slab: the beam ends inside it, and nothing is
    // on its line inside the column.
    add_column_at(&mut app, (2.8, 1.8), (3.2, 2.2));
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,1.9"]);
    let object = typed_frame_slab(&mut app);

    // Beam cut x=2.55..3.45. The column sits on the beam's end, so it takes no band of its own
    // (no steps at y=1.50). The beam's free end is inside the column, so it still fills through
    // to the band past the column's far face: y = 2.2+.30 = 2.50.
    assert_bands_are(
        &app,
        object,
        &[vec![
            (0.45, 0.45),
            (2.55, 0.45),
            (2.55, 2.50),
            (3.45, 2.50),
            (3.45, 0.45),
            (5.55, 0.45),
            (5.55, 3.55),
            (0.45, 3.55),
        ]],
        "free end in a column",
    );
}

#[test]
fn a_free_end_reaches_the_column_ahead_and_an_inside_end_keeps_the_column_carry_limit() {
    // A beam that stops 10 cm short of a column's face is not in it; and one that
    // ends in a column which the boundary lies beyond is carried to nothing.
    for (label, columns, ends, connected) in [
        (
            "10 cm outside the column faces",
            [((2.8, -0.2), (3.2, 0.2)), ((2.8, 3.8), (3.2, 4.2))],
            ("3,0.3", "3,3.7"),
            true,
        ),
        (
            "in columns that the boundary lies beyond",
            [((2.8, 0.1), (3.2, 0.5)), ((2.8, 3.5), (3.2, 3.9))],
            ("3,0.4", "3,3.6"),
            false,
        ),
    ] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        for (min, max) in columns {
            add_column_at(&mut app, min, max);
        }
        draw_beam(&mut app, "30x70", "D", &[ends.0, ends.1]);
        let object = typed_frame_slab(&mut app);
        // Both column pairs sit on the boundary beams, so they take no band of their own. The
        // beam's x = 3 +/- (.15+.30) cut runs straight to the boundary cuts: in the first case its
        // free ends reach the columns ahead and fill through them; in the second (raw column tops
        // at y=.50 / 3.50, inside that cut's x range 2.55..3.45) the beam ends inside the columns
        // and fills through them too.
        assert_bands_are(&app, object, &left_and_right_bays(), label);
        if connected {
            assert!(
                !said(&app, "its end is extended 10.0 cm to column"),
                "{label}: {:?}",
                history_texts(&app)
            );
        }
    }
}

/// The vertices of every beam, as bit patterns: what a beam is, exactly.
fn beam_vertices(app: &OpenCADStudio) -> Vec<(Handle, Vec<[u64; 3]>)> {
    let mut found: Vec<(Handle, Vec<[u64; 3]>)> = doc(app)
        .entities()
        .filter_map(|entity| {
            let EntityType::MLine(mline) = entity else {
                return None;
            };
            matches!(
                StructRecord::from_xdata(&mline.common.extended_data)
                    .ok()
                    .flatten(),
                Some(StructRecord::Object(StructKind::Beam { .. }))
            )
            .then(|| {
                (
                    mline.common.handle,
                    mline
                        .vertices
                        .iter()
                        .map(|v| {
                            [
                                v.position.x.to_bits(),
                                v.position.y.to_bits(),
                                v.position.z.to_bits(),
                            ]
                        })
                        .collect(),
                )
            })
        })
        .collect();
    found.sort_by_key(|(handle, _)| handle.value());
    found
}

/// The lines the ETABS export writes for the drawing, as bit patterns.
fn etabs_lines(app: &OpenCADStudio) -> Vec<([u64; 2], [u64; 2])> {
    let model = Model::read(doc(app)).expect("the model is read");
    let export = etabs::export(&model).unwrap_or_else(|reasons| panic!("{reasons:?}"));
    let bits = |x: f64, y: f64| [x.to_bits(), y.to_bits()];
    export
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Line(line) => Some((
                bits(line.start.x, line.start.y),
                bits(line.end.x, line.end.y),
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn the_end_a_column_carries_exists_for_the_bays_only_never_in_the_beam_or_the_etabs_export() {
    // (what the case is, column half size, y of the beam's two ends)
    for (label, half, low, high) in [
        ("ends at the column faces", 0.2, 0.2, 3.8),
        (
            "ends 20 cm short of the centre of 60 cm columns",
            0.3,
            0.2,
            3.8,
        ),
    ] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        add_column_at(&mut app, (3.0 - half, -half), (3.0 + half, half));
        add_column_at(&mut app, (3.0 - half, 4.0 - half), (3.0 + half, 4.0 + half));
        let (from, to) = (format!("3,{low}"), format!("3,{high}"));
        draw_beam(&mut app, "30x70", "D", &[from.as_str(), to.as_str()]);
        let beams_before = beam_vertices(&app);
        let lines_before = etabs_lines(&app);
        let drawn_ends = (
            [3.0_f64.to_bits(), f64::to_bits(low)],
            [3.0_f64.to_bits(), f64::to_bits(high)],
        );
        assert!(
            lines_before.contains(&drawn_ends),
            "{label}: the export starts with the beam as drawn"
        );

        let object = typed_frame_slab(&mut app);
        // The columns sit on the boundary beams (raw tops at y = half, short of the .45 cut) and
        // take no band of their own: the divider's x = 3 +/- .45 cut runs straight through.
        assert_bands_are(&app, object, &left_and_right_bays(), label);
        assert_eq!(beam_vertices(&app), beams_before, "{label}: slab commit");
        assert_eq!(
            etabs_lines(&app),
            lines_before,
            "{label}: the export after the slab commit"
        );

        regenerate_slab(scene_mut(&mut app), object).expect("the slab regenerates");
        assert_bands_are(&app, object, &left_and_right_bays(), label);
        assert_eq!(beam_vertices(&app), beams_before, "{label}: regeneration");
        let lines_after = etabs_lines(&app);
        assert_eq!(
            lines_after, lines_before,
            "{label}: the export after regeneration"
        );
        assert!(
            lines_after.contains(&drawn_ends),
            "{label}: the beam's line ends where it was drawn"
        );
        // No line runs through the column to the boundary or to another beam.
        for (a, b) in &lines_after {
            let (ax, bx) = (f64::from_bits(a[0]), f64::from_bits(b[0]));
            if ax == 3.0 && bx == 3.0 {
                assert_eq!(
                    (*a, *b),
                    drawn_ends,
                    "{label}: only the beam's own line is at x = 3"
                );
            }
        }
    }
}

#[test]
fn ends_half_a_centimetre_and_two_centimetres_short_of_a_support_both_connect() {
    for (low, high, tip, gap) in [
        ("3,0.005", "3,3.995", "3,1.995", "0.50 cm"),
        ("3,0.02", "3,3.98", "3,1.98", "2.0 cm"),
    ] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        draw_beam(&mut app, "30x70", "D", &[low, high]);
        let before = beam_vertices(&app);
        let object = typed_frame_slab(&mut app);
        // .005/.02 m lie inside .30/2=.15 m; ends reach y=0/4.
        // Both bays have .15+.30=.45 m insets.
        assert_bands_are(&app, object, &left_and_right_bays(), gap);
        // Subtraction uses the source body, whose .30 m caps overlap the boundary
        // cuts; it does not emit Pick's extension notice.
        assert!(!said(&app, &format!("its end is extended {gap} to beam")));
        assert_eq!(beam_vertices(&app), before);

        let mut app = fresh_app(6);
        draw_bay(&mut app);
        draw_beam(&mut app, "30x70", "D", &["0,2", "6,2"]);
        draw_beam(&mut app, "30x70", "D", &["3,0", tip]);
        let object = typed_frame_slab(&mut app);
        // Reaching y=2 splits the lower half at x=3, with .45 m insets.
        assert_bands_are(
            &app,
            object,
            &[
                rect(0.45, 0.45, 2.55, 1.55),
                rect(3.45, 0.45, 5.55, 1.55),
                rect(0.45, 2.45, 5.55, 3.55),
            ],
            gap,
        );
        // Subtraction uses the source body, whose .30 m caps overlap the boundary
        // cuts; it does not emit Pick's extension notice.
        assert!(!said(&app, &format!("its end is extended {gap} to beam")));
    }
}

#[test]
fn a_beam_loop_joined_to_the_boundary_by_one_beam_or_one_point_costs_the_big_bay_no_band() {
    // A loop hung on a stem beam, and a diamond touching the boundary at a corner.
    for (label, runs) in [
        (
            "a loop on a stem",
            vec![vec!["3,0", "3,1"], vec!["2,1", "4,1", "4,3", "2,3", "2,1"]],
        ),
        (
            "a diamond touching the boundary",
            vec![vec!["3,0", "4,1.5", "3,3", "2,1.5", "3,0"]],
        ),
    ] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        for run in &runs {
            draw_beam(&mut app, "30x70", "D", run);
        }
        let object = typed_frame_slab(&mut app);

        // The .45 m loop body joins the boundary cut at its stem/tip, and its
        // interior remains a hollow region of its own. The square's top cut ends
        // at y=3.45, .10 below the top band (3.55), so the zone round it stays one
        // region: two in all. The diamond's mitred top reaches
        // 3 + .45/sin(atan(1/1.5)) = 3 + .45*sqrt(13)/2 = 3.81 > 3.55, so it
        // meets the top band and parts the zone round it left and right: three.
        let regions = if label == "a loop on a stem" { 2 } else { 3 };
        assert_eq!(bands(&app, object).len(), regions, "{label}");
        assert_eq!(rib_hatches(&app, object).len(), regions, "{label}");
        // The square's inner faces are .45 from x=2/4 and y=1/3.
        // The diamond's lines have normals (1.5,+/-1), length sqrt(13)/2;
        // offset .45 reduces its vertical half-diagonal by .45*sqrt(13)/2
        // and its horizontal half-diagonal by .45*sqrt(13)/3.
        let inner = if label == "a loop on a stem" {
            rect(2.45, 1.45, 3.55, 2.55)
        } else {
            let dy = 1.50 - 0.45 * 13f64.sqrt() / 2.0;
            let dx = 1.0 - 0.45 * 13f64.sqrt() / 3.0;
            vec![(3.0, 1.50-dy), (3.0+dx, 1.50), (3.0, 1.50+dy), (3.0-dx, 1.50)]
        };
        assert!(
            bands(&app, object).iter().any(|(_, ring)| same_corners(ring, &inner)),
            "{label}"
        );
        assert_band_follows_sources(&app, object, label);
        assert!(
            !said(&app, "is drawn without its solid band"),
            "{label}: {:?}",
            history_texts(&app)
        );
    }
}

#[test]
fn a_beam_that_ended_on_a_beam_dropped_with_it_is_reported_too() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    // The stub from the bottom stops inside the slab. The beam from the left
    // boundary ends on the stub's middle: it closes no bay once the stub is gone.
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,2"]);
    draw_beam(&mut app, "30x70", "D", &["0,1", "3,1"]);
    let object = typed_frame_slab(&mut app);

    // The horizontal cut y=1±.45 joins x=3±.45. The vertical
    // free cap reaches y=2+.30=2.30, leaving the two regions below.
    assert_bands_are(
        &app,
        object,
        &[
            rect(0.45, 0.45, 2.55, 0.55),
            vec![
                (0.45, 1.45),
                (2.55, 1.45),
                (2.55, 2.30),
                (3.45, 2.30),
                (3.45, 0.45),
                (5.55, 0.45),
                (5.55, 3.55),
                (0.45, 3.55),
            ],
        ],
        "cascade",
    );
}

#[test]
fn an_edge_on_the_face_of_a_beam_is_not_covered_past_the_beams_free_end() {
    let mut app = fresh_app(6);
    // The bottom beam starts at x = 1 and meets nothing there. The boundary starts
    // at x = 0.9 on its outer face: the 10 cm before the beam are not along it.
    draw_beam(&mut app, "30x70", "D", &["1,0", "6,0"]);
    draw_beam(&mut app, "30x70", "D", &["6,0", "6,4"]);
    draw_beam(&mut app, "30x70", "D", &["6,4", "1,4"]);
    draw_slab(
        &mut app,
        &["0.9,-0.15", "6.15,-0.15", "6.15,4.15", "0.9,4.15"],
    );
    let (object, _) = the_slab(&app);

    // The free beam end grows back to x=1-.30=.70, covering x=.90.
    // Its face plus band gives the hollow bottom y=.15+.30=.45.
    let (min_x, min_y) = min_corner(&band_corners(&app, object));
    assert!((min_x - 0.9).abs() < 1e-9, "{min_x}");
    assert!((min_y - 0.45).abs() < 1e-9, "{min_y}");
}

#[test]
fn bay_corners_are_put_in_a_total_order_even_when_they_are_a_tolerance_apart_in_x() {
    let tolerance = 1.0e-4;
    // a and b are level in x within the tolerance, so are b and c, but a and c are
    // not: comparing x with a tolerance and then y would run in a circle.
    let points = [
        DVec2::new(1.2e-4, 1.0),
        DVec2::new(0.6e-4, 2.0),
        DVec2::new(0.0, 3.0),
    ];
    for a in points {
        assert_eq!(
            left_to_right(a, a, tolerance),
            std::cmp::Ordering::Equal,
            "{a:?} against itself"
        );
        for b in points {
            assert_eq!(
                left_to_right(a, b, tolerance),
                left_to_right(b, a, tolerance).reverse(),
                "{a:?} {b:?}"
            );
            for c in points {
                if left_to_right(a, b, tolerance).is_le() && left_to_right(b, c, tolerance).is_le()
                {
                    assert!(
                        left_to_right(a, c, tolerance).is_le(),
                        "{a:?} {b:?} {c:?} are not ordered consistently"
                    );
                }
            }
        }
    }
    let mut sorted = points;
    sorted.sort_by(|a, b| left_to_right(*a, *b, tolerance));
    let mut shuffled = [points[1], points[2], points[0]];
    shuffled.sort_by(|a, b| left_to_right(*a, *b, tolerance));
    assert_eq!(
        sorted, shuffled,
        "the order does not depend on where it starts"
    );
}

#[test]
fn convert_says_why_a_selected_polylines_record_cannot_be_read() {
    let mut app = fresh_app(6);
    let damaged = add_polyline(
        &mut app,
        &[(0.0, 0.0), (2.0, 0.0), (2.0, 2.0), (0.0, 2.0)],
        true,
    );
    let fine = add_polyline(
        &mut app,
        &[(20.0, 0.0), (22.0, 0.0), (22.0, 2.0), (20.0, 2.0)],
        true,
    );
    // A record from a newer format than this build reads.
    let mut record = ExtendedDataRecord::new(crate::structural::record::APP_NAME);
    record.values = vec![
        XDataValue::String("STRUCTURAL_RECORD".to_owned()),
        XDataValue::Integer16(99),
        XDataValue::Integer16(3),
    ];
    doc_mut(&mut app)
        .get_entity_mut(damaged)
        .expect("the polyline exists")
        .common_mut()
        .extended_data
        .upsert_record(record);
    assert!(StructRecord::read(doc(&app), damaged).is_err());

    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "C");
    feed(&mut app, StepInput::SelectionComplete(vec![damaged, fine]));
    type_line(&mut app, "");

    assert!(
        slab_record(&app, fine).is_some(),
        "the other polyline converts"
    );
    let history = history_texts(&app);
    assert!(
        history.iter().any(|text| text
            .contains("Skipped 1 of the selected objects")
            && text.contains(
                "whose structural record cannot be read: Structural record format 99 is newer than this version reads (15)"
            )),
        "{history:?}"
    );
}

fn opening(app: &mut OpenCADStudio, from: &str, to: &str) {
    let _ = app.run_command_line("OPENING");
    for text in [from, to, ""] {
        type_line(app, text);
    }
}

fn picked_opening_bay(app: &mut OpenCADStudio) -> Handle {
    draw_bay(app);
    add_corner_columns(app);
    let _ = app.run_command_line("SLAB");
    for text in ["P", "3,2", "", ""] {
        type_line(app, text);
    }
    the_slab(app).0
}

fn rib_loops(app: &OpenCADStudio, object: Handle) -> Vec<Vec<(f64, f64)>> {
    use codec::entities::hatch::BoundaryEdge;
    pieces_of(app, object).into_iter().filter_map(|(part, entity)| match (part, entity) {
        (PieceKind::Ribs, EntityType::Hatch(hatch)) => Some(hatch),
        _ => None,
    }).flat_map(|hatch| hatch.paths)
        .map(|path| {
            assert_eq!(path.boundary_handles.len(), 1);
            let Some(EntityType::LwPolyline(band)) = doc(app).get_entity(path.boundary_handles[0])
            else {
                panic!("each rib loop names its band polyline");
            };
            assert!(band.is_closed);
            let points: Vec<_> = path
                .edges
                .iter()
                .flat_map(|edge| match edge {
                    BoundaryEdge::Polyline(edge) => {
                        assert!(edge.is_closed);
                        edge.vertices.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>()
                    }
                    _ => panic!("straight rib boundary"),
                })
                .collect();
            assert_corners(&points, &corners(band));
            points
        })
        .collect()
}

fn assert_rib_loops(app: &OpenCADStudio, object: Handle, expected: &[Vec<(f64, f64)>]) {
    let loops = rib_loops(app, object);
    assert_eq!(loops.len(), expected.len());
    for want in expected {
        let actual = loops
            .iter()
            .find(|ring| {
                ring.len() == want.len()
                    && want.iter().all(|p| {
                        ring.iter()
                            .any(|q| (p.0 - q.0).abs() < 1e-9 && (p.1 - q.1).abs() < 1e-9)
                    })
            })
            .expect("expected hollow-zone boundary");
        assert_corners(actual, want);
    }
}

#[test]
fn a_middle_opening_has_a_thirty_centimetre_band_and_an_island_in_the_ribs() {
    let mut app = fresh_app(6);
    opening(&mut app, "2.5,1.5", "3.5,2.5");
    let object = picked_opening_bay(&mut app);
    assert_eq!(mark(&app, object).value, "250");
    let point = mark_place(&app, object);
    assert!(point.x > 0.0 && point.x < 6.0 && point.y > 0.0 && point.y < 4.0);
    assert!(point.x < 2.5 || point.x > 3.5 || point.y < 1.5 || point.y > 2.5);
    // Beam-face inset = .30/2 + .30 = .45 m (the corner columns, if any, sit on the beams and take
    // no band of their own). The 1x1 m opening grows .30 m on every side: (2.2,1.2)..(3.8,2.8).
    assert_rib_loops(
        &app,
        object,
        &[corner_column_band(0.30), rect(2.2, 1.2, 3.8, 2.8)],
    );
    let loops = rib_loops(&app, object);
    let curves: Vec<_> = loops
        .iter()
        .map(|ring| {
            kernel::geom2d::Curve::Polyline(kernel::geom2d::Polyline {
                vertices: ring
                    .iter()
                    .map(|p| kernel::geom2d::PolylineVertex::straight([p.0, p.1]))
                    .collect(),
                closed: true,
            })
        })
        .collect();
    // At y=2 the X ribs can occupy only x=.45..2.2 and 3.8..5.55.
    let spans = kernel::geom2d::inside_pieces(
        &curves,
        &kernel::geom2d::Curve::Line(kernel::geom2d::Line {
            start: [0.0, 2.0],
            end: [6.0, 2.0],
        }),
        kernel::geom2d::Tolerance::new(1e-9),
    );
    assert_eq!(spans.len(), 2);
    for (span, (from, to)) in spans.iter().zip([(0.45, 2.2), (3.8, 5.55)]) {
        assert!((span[0][0] - from).abs() < 1e-9);
        assert!((span[1][0] - to).abs() < 1e-9);
    }
}

#[test]
fn an_opening_band_that_reaches_the_beam_band_has_one_merged_boundary() {
    let mut app = fresh_app(6);
    opening(&mut app, "0.5,1.5", "1.5,2.5");
    let object = picked_opening_bay(&mut app);
    // The grown opening starts at x=.2, beyond the beam band x=.45.
    assert_rib_loops(
        &app,
        object,
        &[vec![
            // The 40 cm corner columns sit on the 30 cm beams (.15+.30 = .45 m cut) and take no
            // band of their own: no .05 m steps, the hollow zone is the straight (.45,.45)..(5.55,3.55)
            // less the grown opening (.2,1.2)..(1.8,2.8).
            (0.45, 0.45),
            (5.55, 0.45),
            (5.55, 3.55),
            (0.45, 3.55),
            (0.45, 2.8),
            (1.8, 2.8),
            (1.8, 1.2),
            (0.45, 1.2),
        ]],
    );
    let bands: Vec<_> = pieces_of(&app, object)
        .into_iter()
        .filter(|(part, _)| *part == PieceKind::SolidBand)
        .collect();
    assert_eq!(bands.len(), 1);
    let ring = &rib_loops(&app, object)[0];
    let lines: Vec<_> = ring
        .iter()
        .zip(ring.iter().cycle().skip(1))
        .map(|(a, b)| kernel::geom2d::Line {
            start: [a.0, a.1],
            end: [b.0, b.1],
        })
        .collect();
    for a in 0..lines.len() {
        for b in a + 1..lines.len() {
            if b == a + 1 || (a == 0 && b == lines.len() - 1) {
                continue;
            }
            assert_eq!(
                kernel::geom2d::segment_crossing(
                    lines[a],
                    lines[b],
                    kernel::geom2d::Tolerance::new(1e-9),
                ),
                kernel::geom2d::SegmentCrossing::None
            );
        }
    }
}

#[test]
fn partial_outside_and_overlapping_openings_cut_only_their_union() {
    let mut app = fresh_app(6);
    let object = picked_opening_bay(&mut app);
    let before = pieces_of(&app, object);
    opening(&mut app, "7,1.5", "8,2.5");
    assert_eq!(
        pieces_of(&app, object),
        before,
        "fully outside changes nothing"
    );
    opening(&mut app, "-0.5,1.5", "0.5,2.5");
    // Partly outside: only x=.45...8 of the grown cut lies in the hollow zone.
    assert_rib_loops(
        &app,
        object,
        &[vec![
            // The 40 cm corner columns sit on the 30 cm beams and take no band of their own: no
            // steps, the straight (.45,.45)..(5.55,3.55) less the grown opening (-.8,1.2)..(.8,2.8).
            (0.45, 0.45),
            (5.55, 0.45),
            (5.55, 3.55),
            (0.45, 3.55),
            (0.45, 2.8),
            (0.8, 2.8),
            (0.8, 1.2),
            (0.45, 1.2),
        ]],
    );

    let mut app = fresh_app(6);
    opening(&mut app, "2,1.5", "3,2.5");
    opening(&mut app, "2.5,1.5", "3.5,2.5");
    let object = picked_opening_bay(&mut app);
    // The two grown rectangles unite to (1.7,1.2)..(3.8,2.8).
    assert_rib_loops(
        &app,
        object,
        &[corner_column_band(0.30), rect(1.7, 1.2, 3.8, 2.8)],
    );
}

#[test]
fn openings_covering_the_hollow_zone_succeed_with_no_ribs_and_one_notice() {
    let mut app = fresh_app(6);
    let object = picked_opening_bay(&mut app);
    let history_before = history_texts(&app).len();
    opening(&mut app, "0,0", "6,4");
    assert!(doc(&app).get_entity(object).is_some());
    assert!(piece(&app, object, PieceKind::Ribs).is_none());
    assert!(piece(&app, object, PieceKind::SolidBand).is_none());
    let notice = format!("Slab {object}: the openings cover the hollow-block zone of a bay; no ribs are drawn there.");
    assert_eq!(
        history_texts(&app)[history_before..]
            .iter()
            .filter(|text| text.contains(&notice))
            .count(),
        1
    );
}

#[test]
fn a_sub_tolerance_hollow_sliver_uses_the_vanished_zone_notice() {
    let mut app = fresh_app(6);
    let object = picked_opening_bay(&mut app);
    let before = history_texts(&app).len();
    // Hollow right edge = 6-.45=5.55. Opening growth is .30 m; leaving half
    // the 1e-6 m tolerance gives source right edge 5.55-.30-.0000005=5.2499995.
    opening(&mut app, "0,0", "5.2499995,4");
    assert!(piece(&app, object, PieceKind::Ribs).is_none());
    assert!(piece(&app, object, PieceKind::SolidBand).is_none());
    let notice = format!("Slab {object}: the openings cover the hollow-block zone of a bay; no ribs are drawn there.");
    assert_eq!(history_texts(&app)[before..].iter().filter(|text| text.contains(&notice)).count(), 1);
}

#[test]
fn a_solid_slabs_mark_avoids_openings_and_reports_when_they_cover_it_all() {
    let mut app = fresh_app(6);
    opening(&mut app, "2.5,1.5", "3.5,2.5");
    let _ = app.run_command_line("SLAB");
    for text in ["T", "Solid", "0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    let object = the_slab(&app).0;
    let text = mark(&app, object);
    let p = text.alignment_point;
    assert!(p.x >= 0.0 && p.x <= 6.0 && p.y >= 0.0 && p.y <= 4.0);
    assert!(p.x < 2.5 || p.x > 3.5 || p.y < 1.5 || p.y > 2.5);
    // The mark and the pick area.
    assert_eq!(pieces_of(&app, object).len(), 2);
    let history_before = history_texts(&app).len();
    opening(&mut app, "-1,-1", "7,5");
    let text = mark(&app, object);
    assert!((text.alignment_point.x - 3.0).abs() < 1e-9);
    assert!((text.alignment_point.y - 2.0).abs() < 1e-9);
    let notice = format!("Slab {object}: no place outside the openings for the slab mark; it is kept at its usual place.");
    assert_eq!(
        history_texts(&app)[history_before..]
            .iter()
            .filter(|text| text.contains(&notice))
            .count(),
        1
    );
}

#[test]
fn an_opening_in_one_bay_leaves_the_other_bay_and_one_slab_mark() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,4"]);
    opening(&mut app, "1,1.5", "2,2.5");
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let object = the_slab(&app).0;
    // Left bay inset (.45,.45)..(2.55,3.55); a .30 m band grows the
    // opening to (.7,1.2)..(2.3,2.8). The right bay remains unchanged.
    assert_rib_loops(&app, object, &[
        rect(0.45, 0.45, 2.55, 3.55), rect(0.7, 1.2, 2.3, 2.8), rect(3.45, 0.45, 5.55, 3.55),
    ]);
    assert_eq!(pieces_of(&app, object).iter().filter(|(part, _)| *part == PieceKind::SlabMark).count(), 1);
    let before = history_texts(&app).len();
    opening(&mut app, "-1,-1", "7,5");
    let notice = format!("Slab {object}: the openings cover the hollow-block zone of a bay; no ribs are drawn there.");
    assert_eq!(history_texts(&app)[before..].iter().filter(|text| text.contains(&notice)).count(), 1);
    // The full-coverage exception keeps the mark at the slab centre (6/2,4/2).
    assert_eq!(mark_place(&app, object), codec::types::Vector3::new(3.0, 2.0, 0.0));
    let before = history_texts(&app).len();
    select(&mut app, object);
    type_in(&mut app, "struct_thickness", "30");
    assert_eq!(mark(&app, object).value, "300");
    assert!(!history_texts(&app)[before..].iter().any(|text| text.contains(&notice)), "unchanged hollow coverage is not reported again");
}

#[test]
fn etabsout_with_an_opening_keeps_the_whole_picked_panel_and_opening_layer() {
    let mut app = fresh_app(6);
    opening(&mut app, "2.5,1.5", "3.5,2.5");
    picked_opening_bay(&mut app);
    let path = std::env::temp_dir()
        .join(format!("s1h1_opening_export_{}.dxf", std::process::id()));
    let _ = app.dispatch_command(&format!("ETABSOUT {}", path.display()));
    let bytes = std::fs::read(&path).expect("ETABSOUT writes the DXF");
    let loaded = crate::io::load_bytes("opening-export.dxf", bytes).expect("it reloads");
    std::fs::remove_file(&path).expect("remove the owned export");
    let panels: Vec<_> = loaded
        .entities()
        .filter_map(|entity| match entity {
            EntityType::LwPolyline(poly) if poly.common.layer == "DXF X-DIR" => Some(poly),
            _ => None,
        })
        .collect();
    assert_eq!(panels.len(), 1);
    assert!(panels[0].is_closed);
    assert_corners(&corners(panels[0]), &rect(0.0, 0.0, 6.0, 4.0));
    let openings: Vec<_> = loaded
        .entities()
        .filter(|entity| entity.common().layer == "DXF Opening")
        .collect();
    assert_eq!(openings.len(), 3, "rectangle and both diagonals");
    let rectangle = openings
        .iter()
        .find_map(|entity| match entity {
            EntityType::LwPolyline(poly) => Some(poly),
            _ => None,
        })
        .expect("opening rectangle");
    assert_corners(&corners(rectangle), &rect(2.5, 1.5, 3.5, 2.5));
}

// ---- Clicked bays and carried boundary supports (S1-I1) ----------------------

const CLICK_VP: (f32, f32) = (1700.0, 900.0);

fn column_centres(oblique: bool) -> [(f64, f64); 4] {
    [
        (0.0, 0.0),
        (10.5, 0.0),
        (10.5, 6.0),
        (if oblique { 0.5 } else { 0.0 }, 6.0),
    ]
}

fn clicked_frame(oblique: bool) -> OpenCADStudio {
    let mut app = fresh_app(6);
    app.tabs[app.active_tab]
        .scene
        .selection
        .borrow_mut()
        .view
        .vp_size = CLICK_VP;
    app.snapper.snap_enabled = true;
    app.snapper.osnap_radius_px = crate::snap::Snapper::default().osnap_radius_px;
    app.snapper.enabled = [
        crate::snap::SnapType::Endpoint,
        crate::snap::SnapType::Intersection,
        crate::snap::SnapType::GeometricCenter,
    ]
    .into_iter()
    .collect();
    let _ = app.run_command_line("COLUMN");
    type_line(&mut app, "30x60");
    for (x, y) in column_centres(oblique) {
        type_line(&mut app, &format!("{x},{y}"));
    }
    type_line(&mut app, "");
    let _ = app.run_command_line("ZOOM EXTENTS");
    app
}

fn click_at(app: &mut OpenCADStudio, point: (f64, f64)) {
    let pixel = app.tabs[app.active_tab]
        .scene
        .camera
        .borrow()
        .project(
            DVec3::new(point.0, point.1, 0.0),
            Rectangle::with_size(Size::new(CLICK_VP.0, CLICK_VP.1)),
        )
        .expect("the point is in view");
    let _ = app.update(Message::ViewportMove(Point::new(pixel.x, pixel.y)));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
}

fn draw_clicked_beam(app: &mut OpenCADStudio, points: &[(f64, f64)], closed: bool) {
    let _ = app.run_command_line("BEAM");
    type_line(app, "30x70");
    for point in points {
        click_at(app, *point);
    }
    type_line(app, if closed { "C" } else { "" });
    type_line(app, "");
}

fn pick_clicked_frame(app: &mut OpenCADStudio) {
    let _ = app.run_command_line("SLAB");
    type_line(app, "T");
    type_line(app, "XY");
    type_line(app, "P");
    click_at(app, (5.0, 3.0));
    type_line(app, "");
    type_line(app, "");
}

fn draw_clicked_slab(app: &mut OpenCADStudio, points: &[(f64, f64)]) {
    app.snapper.enabled = [
        crate::snap::SnapType::Endpoint,
        crate::snap::SnapType::Intersection,
        crate::snap::SnapType::GeometricCenter,
    ]
    .into_iter()
    .collect();
    let _ = app.run_command_line("SLAB");
    type_line(app, "T");
    type_line(app, "XY");
    for point in points {
        click_at(app, *point);
    }
    type_line(app, "");
    type_line(app, "");
}

fn committed_beam_runs(app: &OpenCADStudio) -> Vec<Vec<DVec2>> {
    doc(app)
        .entities()
        .filter_map(|entity| {
            let EntityType::MLine(beam) = entity else {
                return None;
            };
            matches!(
                StructRecord::from_xdata(&beam.common.extended_data)
                    .ok()
                    .flatten(),
                Some(StructRecord::Object(StructKind::Beam { .. }))
            )
            .then(|| {
                beam.vertices
                    .iter()
                    .map(|v| DVec2::new(v.position.x, v.position.y))
                    .collect()
            })
        })
        .collect()
}

/// Checks source boundary equations and hollow coverage without subtracting
/// polygons in the test. Joint wedges occupy only the outside of each turn.
fn assert_band_follows_sources(app: &OpenCADStudio, object: Handle, context: &str) {
    use crate::structural::units::cm_to_drawing_for;

    fn inside(point: DVec2, ring: &[DVec2]) -> bool {
        let mut inside = false;
        for i in 0..ring.len() {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            if (a.y > point.y) != (b.y > point.y)
                && point.x < a.x + (point.y - a.y) * (b.x - a.x) / (b.y - a.y)
            {
                inside = !inside;
            }
        }
        inside
    }
    fn distance(point: DVec2, a: DVec2, b: DVec2) -> f64 {
        let span = b - a;
        if span.length_squared() == 0.0 {
            return (point - a).length();
        }
        (point - (a + span * ((point - a).dot(span) / span.length_squared()).clamp(0.0, 1.0)))
            .length()
    }
    fn ring_edges(ring: &[DVec2]) -> impl Iterator<Item = (DVec2, DVec2)> + '_ {
        (0..ring.len()).map(move |i| (ring[i], ring[(i + 1) % ring.len()]))
    }
    /// Two convex rings overlap or touch (a gap up to `tolerance` still counts as touching).
    fn convex_touch(a: &[DVec2], b: &[DVec2], tolerance: f64) -> bool {
        let separated = |p: &[DVec2], q: &[DVec2]| {
            ring_edges(p).any(|(from, to)| {
                let normal = (to - from).perp().normalize_or_zero();
                if normal == DVec2::ZERO {
                    return false;
                }
                let span = |ring: &[DVec2]| {
                    ring.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), v| {
                        let along = normal.dot(*v);
                        (low.min(along), high.max(along))
                    })
                };
                let (p_span, q_span) = (span(p), span(q));
                p_span.1 < q_span.0 - tolerance || q_span.1 < p_span.0 - tolerance
            })
        };
        !separated(a, b) && !separated(b, a)
    }

    let insunits = doc(app).header.insertion_units;
    let cm = |value| cm_to_drawing_for(insunits, value).expect("drawing units");
    let tolerance = cm(crate::modules::structure::slab::TOLERANCE_CM);
    let Some(StructRecord::Object(StructKind::Slab { band_cm, .. })) = slab_record(app, object)
    else {
        panic!("the slab record");
    };
    let Some(EntityType::LwPolyline(slab)) = doc(app).get_entity(object) else {
        panic!("the slab outline");
    };
    let outline: Vec<_> = corners(slab).into_iter().map(DVec2::from).collect();
    let (low, high) = outline.iter().fold(
        (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
        |(low, high), p| (low.min(*p), high.max(*p)),
    );
    let mut cut_rings = Vec::new();
    let mut end_columns = Vec::new();
    // Each column's own outline, and the ring grown by the band around it when that could be built.
    let mut columns: Vec<(Vec<DVec2>, Option<Vec<DVec2>>)> = Vec::new();
    let mut runs = Vec::new();
    let band = cm(band_cm);
    for entity in doc(app).entities() {
        let Some(StructRecord::Object(kind)) =
            StructRecord::read(doc(app), entity.common().handle).unwrap()
        else {
            continue;
        };
        let column_geometry = matches!(kind, StructKind::Column { .. }).then(|| {
            EntityType::LwPolyline(crate::modules::structure::column::test_support::outline(
                doc(app),
                entity.common().handle,
            ))
        });
        let entity = column_geometry.as_ref().unwrap_or(entity);
        let (paths, half, solid) = match (&kind, entity) {
            (StructKind::Beam { width_cm, kind, .. }, EntityType::MLine(beam)) => (
                vec![beam
                    .vertices
                    .iter()
                    .map(|v| DVec2::new(v.position.x, v.position.y))
                    .collect::<Vec<_>>()],
                cm(*width_cm / 2.0),
                matches!(
                    kind,
                    crate::structural::BeamKind::Dropped | crate::structural::BeamKind::Inverted
                ),
            ),
            (StructKind::Wall { thickness_cm, .. }, EntityType::LwPolyline(wall)) => (
                crate::modules::structure::attach::wall_centrelines(wall)
                    .into_iter()
                    .map(|(points, closed)| {
                        let mut points: Vec<_> =
                            points.into_iter().map(|p| DVec2::new(p.x, p.y)).collect();
                        if closed && !points.is_empty() {
                            points.push(points[0]);
                        }
                        points
                    })
                    .collect(),
                cm(*thickness_cm / 2.0),
                true,
            ),
            (StructKind::Wall { thickness_cm, .. }, EntityType::Line(wall)) => (
                vec![vec![
                    DVec2::new(wall.start.x, wall.start.y),
                    DVec2::new(wall.end.x, wall.end.y),
                ]],
                cm(*thickness_cm / 2.0),
                true,
            ),
            (StructKind::Column { .. } | StructKind::Opening, EntityType::LwPolyline(poly)) => {
                let opening = matches!(kind, StructKind::Opening);
                if !poly.is_closed
                    || (opening && poly.common.owner_handle != slab.common.owner_handle)
                {
                    continue;
                }
                let bounds = entity.as_entity().bounding_box();
                if bounds.max.x < low.x - tolerance
                    || bounds.min.x > high.x + tolerance
                    || bounds.max.y < low.y - tolerance
                    || bounds.min.y > high.y + tolerance
                {
                    continue;
                }
                let mut ring: Vec<_> = poly
                    .vertices
                    .iter()
                    .map(|v| DVec2::new(v.location.x, v.location.y))
                    .collect();
                ring.dedup();
                if ring.len() > 1 && ring.first() == ring.last() {
                    ring.pop();
                }
                if opening {
                    let rectangle = crate::modules::structure::column::read_rectangle(poly)
                        .expect("source opening rectangle");
                    if bounds.max.x < low.x
                        || bounds.min.x > high.x
                        || bounds.max.y < low.y
                        || bounds.min.y > high.y
                        || !crate::modules::structure::slab::overlaps_opening(
                            &outline,
                            &rectangle.corners,
                            tolerance,
                        )
                        .expect("valid opening tolerance")
                    {
                        continue;
                    }
                    ring = rectangle.corners.to_vec();
                }
                let area = kernel::geom2d::signed_area(
                    &ring.iter().map(|p| p.to_array()).collect::<Vec<_>>(),
                );
                let perimeter: f64 = ring_edges(&ring).map(|(a, b)| (b - a).length()).sum();
                let mut distinct = ring.clone();
                distinct.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
                distinct.dedup();
                if distinct.len() < 3 || area.abs() <= perimeter * tolerance {
                    continue;
                }
                let grown: Option<Vec<_>> = (0..ring.len())
                    .map(|i| {
                        let p = ring[i];
                        let incoming = (p - ring[(i + ring.len() - 1) % ring.len()]).normalize();
                        let outgoing = (ring[(i + 1) % ring.len()] - p).normalize();
                        if incoming.perp_dot(outgoing) * area.signum() < -tolerance {
                            return None;
                        }
                        let (n1, n2) = (
                            -area.signum() * incoming.perp(),
                            -area.signum() * outgoing.perp(),
                        );
                        let denominator = 1.0 + n1.dot(n2);
                        let p = p + band * (n1 + n2) / denominator;
                        (denominator > 0.0 && p.is_finite()).then_some(p)
                    })
                    .collect();
                if opening {
                    cut_rings.push(grown.unwrap_or(ring));
                } else {
                    // A free end that reaches the column still fills through to the band past its
                    // far face, whether or not the column takes a band of its own.
                    if let Some(grown) = &grown {
                        end_columns.push(grown.clone());
                    }
                    columns.push((ring, grown));
                }
                continue;
            }
            _ => continue,
        };
        for points in paths {
            // Drop duplicate/short consecutive vertices before normalising, as
            // collect's support cuts do. Closed runs also bend at vertex zero.
            let mut clean: Vec<DVec2> = Vec::new();
            for p in points {
                if clean.last().is_none_or(|q| (p - *q).length() >= tolerance) {
                    clean.push(p);
                }
            }
            if clean.len() >= 2 {
                runs.push((entity.common().handle, clean, half, solid));
            }
        }
    }

    // A column that a support carrying a solid band (a dropped or inverted beam, a wall) runs on
    // takes no band of its own: only its own outline is cut (the engineer's rule, 2026-11-20). A
    // column no banded support touches (e.g. one on hidden beams alone) keeps the grown ring. A
    // body is taken a hair inside its faces, so a beam that only lies beside a column's face does
    // not run on it.
    let hair = 3.0 * tolerance;
    let banded_bodies: Vec<Vec<DVec2>> = runs
        .iter()
        .filter(|(_, _, _, solid)| *solid)
        .flat_map(|(_, points, half, _)| {
            points.windows(2).filter_map(move |pair| {
                let span = pair[1] - pair[0];
                let length = span.length();
                if length < tolerance {
                    return None;
                }
                let n = span.perp() * ((half - hair).max(0.0) / length);
                Some(vec![pair[0] + n, pair[1] + n, pair[1] - n, pair[0] - n])
            })
        })
        .collect();
    for (ring, grown) in columns {
        let on_band = banded_bodies
            .iter()
            .any(|body| convex_touch(body, &ring, tolerance));
        cut_rings.push(if on_band { ring } else { grown.unwrap_or(ring) });
    }

    let support_rings = |points: &[DVec2], width: f64, ends: [f64; 2]| {
        let mut points = points.to_vec();
        let closed =
            points.len() > 3 && (points[points.len() - 1] - points[0]).length() < tolerance * 2.0;
        if closed {
            points.pop();
        }
        let segments = if closed {
            points.len()
        } else {
            points.len() - 1
        };
        let dirs: Vec<_> = (0..segments)
            .map(|i| (points[(i + 1) % points.len()] - points[i]).normalize())
            .collect();
        let mut rings = Vec::new();
        for i in 0..segments {
            let start = if !closed && i == 0 {
                ends[0]
            } else if 1.0 + dirs[(i + segments - 1) % segments].dot(dirs[i]) < 0.125 {
                width
            } else {
                0.0
            };
            let finish = if !closed && i + 1 == segments {
                ends[1]
            } else if 1.0 + dirs[i].dot(dirs[(i + 1) % segments]) < 0.125 {
                width
            } else {
                0.0
            };
            let a = points[i] - dirs[i] * start;
            let b = points[(i + 1) % points.len()] + dirs[i] * finish;
            let n = dirs[i].perp() * width;
            rings.push(vec![a - n, b - n, b + n, a + n]);
        }
        // Ordinary joints add only the convex outside wedge. Thus a short
        // segment never gets a crossed quad from its two inner mitre corners.
        for i in (if closed { 0 } else { 1 })..segments {
            let (incoming, outgoing) = (dirs[(i + segments - 1) % segments], dirs[i]);
            let denominator = 1.0 + incoming.dot(outgoing);
            if denominator < 0.125 {
                continue;
            }
            let turn = incoming.perp_dot(outgoing);
            let n1 = -turn.signum() * width * incoming.perp();
            let n2 = -turn.signum() * width * outgoing.perp();
            let mitre = (n1 + n2) / denominator;
            if (mitre - n1).length() <= tolerance && (mitre - n2).length() <= tolerance {
                continue;
            }
            rings.push(vec![
                points[i],
                points[i] + n1,
                points[i] + mitre,
                points[i] + n2,
            ]);
        }
        let free = (!closed).then(|| {
            [
                (points[0], -dirs[0]),
                (points[segments], dirs[segments - 1]),
            ]
        });
        (rings, segments, free, points, dirs)
    };
    let bases: Vec<_> = runs
        .iter()
        .map(|(handle, points, half, solid)| {
            let end = if *solid { band } else { 0.0 };
            let (rings, rectangles, free, _, _) = support_rings(points, half + end, [end; 2]);
            (
                *handle,
                rings.into_iter().take(rectangles).collect::<Vec<_>>(),
                free,
            )
        })
        .collect();
    let mut required = Vec::new();
    for ((handle, points, half, solid), (_, _, free)) in runs.iter().zip(&bases) {
        let end = if *solid { band } else { 0.0 };
        let width = half + end;
        // A free end inside a support it crosses at 30 degrees or more (or a
        // grown column) carries its strip on to the face its centreline
        // leaves that cut by (the strip clipped to the cut's side of that
        // face) and loses its own cap.
        let mut ends = [end; 2];
        for (index, (point, dir)) in free.iter().flatten().enumerate() {
            for ring in bases
                .iter()
                .filter(|(other, _, _)| other != handle)
                .flat_map(|(_, rings, _)| rings)
                .filter(|ring| dir.perp_dot((ring[1] - ring[0]).normalize()).abs() >= 0.5)
                .chain(&end_columns)
            {
                let sign = kernel::geom2d::signed_area(
                    &ring.iter().map(|p| p.to_array()).collect::<Vec<_>>(),
                )
                .signum();
                let inside = |p: DVec2, a: DVec2, b: DVec2| sign * (b - a).perp_dot(p - a);
                if ring_edges(ring)
                    .any(|(a, b)| inside(*point, a, b) / (b - a).length() < -tolerance)
                {
                    continue;
                }
                // The exit face: the first edge the ray reaches.
                let Some((_, (fa, fb))) = ring_edges(ring)
                    .filter(|(a, b)| inside(*point + *dir, *a, *b) < inside(*point, *a, *b))
                    .map(|(a, b)| {
                        let at = inside(*point, a, b)
                            / (inside(*point, a, b) - inside(*point + *dir, a, b));
                        (at, (a, b))
                    })
                    .min_by(|x, y| x.0.total_cmp(&y.0))
                else {
                    continue;
                };
                let reach = ring
                    .iter()
                    .map(|v| (*v - *point).dot(*dir))
                    .fold(0.0, f64::max);
                let n = dir.perp() * width;
                let strip = [
                    *point - n,
                    *point - n + *dir * reach,
                    *point + n + *dir * reach,
                    *point + n,
                ];
                let mut piece = Vec::new();
                for (p, q) in ring_edges(&strip) {
                    let (sp, sq) = (inside(p, fa, fb), inside(q, fa, fb));
                    if sp >= 0.0 {
                        piece.push(p);
                    }
                    if (sp > 0.0 && sq < 0.0) || (sp < 0.0 && sq > 0.0) {
                        piece.push(p + (q - p) * (sp / (sp - sq)));
                    }
                }
                if piece.len() >= 3 {
                    cut_rings.push(piece);
                    ends[index] = 0.0;
                }
            }
        }
        let (rings, segments, _, points, dirs) = support_rings(points, width, ends);
        cut_rings.extend(rings);
        for i in 0..segments {
            let (a, b) = (points[i], points[(i + 1) % points.len()]);
            let dir = dirs[i];
            let along_boundary = ring_edges(&outline).any(|(p, q)| {
                dir.perp_dot(q - p).abs() <= 1e-6 * (q - p).length()
                    && dir.perp_dot(p - a).abs() <= half + 1e-6
                    && (q - a).dot(dir).max((p - a).dot(dir)) > 0.0
                    && (q - b).dot(dir).min((p - b).dot(dir)) < 0.0
            });
            if along_boundary && *solid {
                let n = dir.perp() * width;
                required.push([(a - n, b - n), (a + n, b + n)]);
            }
        }
    }
    let source_edges: Vec<_> = ring_edges(&outline)
        .chain(cut_rings.iter().flat_map(|ring| ring_edges(ring)))
        .collect();
    let found = bands(app, object);
    let edges: Vec<_> = found
        .iter()
        .flat_map(|(_, ring)| {
            let ring: Vec<_> = ring.iter().copied().map(DVec2::from).collect();
            ring_edges(&ring).collect::<Vec<_>>()
        })
        .collect();
    let overlap = |a: DVec2, b: DVec2, p: DVec2, q: DVec2| {
        let length = (b - a).length();
        let dir = (b - a) / length;
        if dir.perp_dot(p - a).abs() > 1e-6 || dir.perp_dot(q - a).abs() > 1e-6 {
            return None;
        }
        let (p, q) = ((p - a).dot(dir), (q - a).dot(dir));
        Some((p.min(q).max(0.0), p.max(q).min(length)))
    };
    for &(a, b) in &edges {
        // The kernel may merge collinear faces of a rectangle and its wedge.
        // Their finite projected intervals must cover the whole actual edge.
        let mut intervals: Vec<_> = source_edges
            .iter()
            .filter_map(|&(p, q)| overlap(a, b, p, q))
            .filter(|(low, high)| high >= low)
            .collect();
        intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut reached: f64 = 0.0;
        for (low, high) in intervals {
            if low > reached + 1e-6 {
                break;
            }
            reached = reached.max(high);
        }
        assert!(
            reached >= (b - a).length() - 1e-6,
            "{context}: unexplained band edge {a:?}..{b:?}"
        );
        for point in [a, (a + b) * 0.5, b] {
            for cut in &cut_rings {
                let on_edge = ring_edges(cut).any(|(p, q)| distance(point, p, q) <= 1e-6);
                assert!(
                    on_edge || !inside(point, cut),
                    "{context}: hollow boundary inside a source cut at {point:?}"
                );
            }
        }
    }
    for sides in required {
        assert!(
            edges.iter().any(|&(a, b)| sides.iter().any(|&(p, q)| {
                overlap(a, b, p, q).is_some_and(|(low, high)| high - low > 1e-6)
            })),
            "{context}: no band edge along {sides:?}"
        );
    }
    let regions: Vec<Vec<Vec<DVec2>>> = pieces_of(app, object)
        .into_iter()
        .filter_map(|(part, entity)| match (part, entity) {
            (PieceKind::Ribs, EntityType::Hatch(hatch)) => Some(
                hatch
                    .paths
                    .iter()
                    .map(|path| {
                        let codec::entities::BoundaryEdge::Polyline(edge) = &path.edges[0] else {
                            panic!("a rib path is a polyline");
                        };
                        edge.vertices.iter().map(|v| DVec2::new(v.x, v.y)).collect()
                    })
                    .collect(),
            ),
            _ => None,
        })
        .collect();
    // Forty equal intervals give the requested 41 x 41 samples. Exclude a
    // 1e-3 neighbourhood of every boundary so point-in-polygon is unambiguous.
    let (mut compared, mut hollow) = (0, 0);
    for x in 0..=40 {
        for y in 0..=40 {
            let point = low + (high - low) * DVec2::new(x as f64 / 40.0, y as f64 / 40.0);
            if source_edges
                .iter()
                .chain(&edges)
                .any(|&(a, b)| distance(point, a, b) <= 1e-3)
            {
                continue;
            }
            let expected =
                inside(point, &outline) && !cut_rings.iter().any(|ring| inside(point, ring));
            let actual = regions.iter().any(|paths| {
                inside(point, &paths[0]) && !paths[1..].iter().any(|ring| inside(point, ring))
            });
            assert_eq!(actual, expected, "{context}: hollow coverage at {point:?}");
            compared += 1;
            hollow += usize::from(expected);
        }
    }
    // The grid really compared samples, and found the hollow regions it checks.
    assert!(compared > 0, "{context}: no grid sample was compared");
    assert_eq!(
        hollow > 0,
        !found.is_empty(),
        "{context}: {hollow} hollow samples"
    );
    assert_each_ribs_bound_to_its_band(&found, &rib_hatches(app, object), context);
    assert_eq!(rib_loops(app, object).len(), found.len(), "{context}");
}
fn assert_band_faces_committed_beams(app: &OpenCADStudio, object: Handle, context: &str) {
    let runs: Vec<_> = committed_beam_runs(app)
        .into_iter()
        .filter(|run| run.iter().all(|point| point.x < 30.0))
        .collect();
    assert_eq!(
        runs.iter().map(|run| run.len() - 1).sum::<usize>(),
        4,
        "{context}: {runs:?}"
    );
    assert_eq!(
        bands(app, object).len(),
        1,
        "{context}: {:?}",
        history_texts(app)
    );
    // The four source beams remain; a column that no banded support runs on may add corners to
    // their hollow region (one on a banded support takes no band of its own), so each actual edge
    // is checked against its exact source equation.
    assert_band_follows_sources(app, object, context);
}
#[test]
fn the_engineers_clicked_beam_run_closes_and_pick_insets_every_beam() {
    let mut app = clicked_frame(true);
    // Each click is the known column centre plus the existing 0.001 m
    // near-node cursor offset; Close returns to the first accepted f64 point.
    let clicks = column_centres(true).map(|(x, y)| (x + 0.001, y + 0.001));
    draw_clicked_beam(&mut app, &clicks, true);
    let runs = committed_beam_runs(&app);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].len(), 5);
    assert_eq!(runs[0].first(), runs[0].last(), "{runs:?}");
    pick_clicked_frame(&mut app);
    let (object, _) = the_slab(&app);
    assert_band_faces_committed_beams(&app, object, "engineer's clicks");
}

#[test]
fn face_to_face_frames_have_the_same_picked_and_clicked_corner_slab() {
    for oblique in [false, true] {
        let mut app = clicked_frame(oblique);
        for points in [
            ["0.15,0", "10.35,0"],
            ["10.5,0.3", "10.5,5.7"],
            if oblique {
                ["10.35,6", "0.65,6"]
            } else {
                ["10.35,6", "0.15,6"]
            },
            if oblique {
                ["0.475,5.7", "0.025,0.3"]
            } else {
                ["0,5.7", "0,0.3"]
            },
        ] {
            draw_beam(&mut app, "30x70", "D", &points);
        }
        pick_clicked_frame(&mut app);
        let (picked, outline) = the_slab(&app);
        assert_corners(&corners(&outline), &column_centres(oblique));
        // Left oblique line: x = y/12. Its inward offset is
        // x = y/12 + 0.45*sqrt(145)/12; bottom/top are y=.45/5.55.
        let left = |y| {
            if oblique {
                y / 12.0 + 0.45 * 145f64.sqrt() / 12.0
            } else {
                0.45
            }
        };
        // The upper-left column (x .35..0.65, y 5.70..6.30) sits on the top beam's end and the left
        // beam's start, so it takes no band of its own (the engineer's rule, 2026-11-20): its raw
        // lower face y=5.70 is above the beams' band line y=5.55, and no step is cut at x=.95,
        // y=5.40. The corner stays where the two beam band lines cross.
        let expected = vec![
            (left(0.45), 0.45),
            (10.05, 0.45),
            (10.05, 5.55),
            (left(5.55), 5.55),
        ];
        assert_bands_are(&app, picked, &[expected.clone()], "face-to-face Pick");
        undo(&mut app);
        draw_clicked_slab(&mut app, &column_centres(oblique));
        let (corner, poly) = the_slab(&app);
        assert_corners(&corners(&poly), &corners(&outline));
        assert_bands_are(&app, corner, &[expected], "face-to-face corners");
    }
}

#[test]
fn clicked_offset_beam_vertices_take_the_same_column_nodes_as_pick() {
    let mut app = clicked_frame(true);
    draw_beam(
        &mut app,
        "30x70",
        "D",
        &["0,0", "10.38,-0.27", "10.62,6.27", "0.5,6", "0,0"],
    );
    pick_clicked_frame(&mut app);
    let (picked, outline) = the_slab(&app);
    assert_corners(
        &corners(&outline),
        &[(0.0, 0.0), (10.38, -0.27), (10.62, 6.27), (0.5, 6.0)],
    );
    // Offset line equations cross(edge, p-start)=.45*|edge|:
    // bottom: .27x+10.38y=b; right: -6.54x+.24y=r;
    // top: .27x-10.12y=t; left: 6x-.5y=l. Intersections use Cramer's rule.
    let b = 0.45 * 10.38f64.hypot(0.27);
    let r = 0.45 * 0.24f64.hypot(6.54) - 6.54 * 10.38 - 0.24 * 0.27;
    let t = 0.45 * 10.12f64.hypot(0.27) + 0.27 * 10.62 - 10.12 * 6.27;
    let l = 0.45 * 6f64.hypot(0.5);
    let bl = 0.27 * 0.5 + 10.38 * 6.0;
    let br = 0.27 * 0.24 + 10.38 * 6.54;
    // All four columns sit on the dropped beams that end in them, so none takes a band of its own
    // (the engineer's rule, 2026-11-20): the ring is the four source offset lines' intersections,
    // with no column faces (x=10.05, x=.95, y=5.40) replacing the upper corners.
    // Right with top: -6.54x+.24y=r, .27x-10.12y=t gives y = (6.54t+.27r)/-(6.54*10.12-.27*.24).
    let tr_y = (6.54 * t + 0.27 * r) / -(6.54 * 10.12 - 0.27 * 0.24);
    // Top with left: .27x-10.12y=t, 6x-.5y=l gives y = (.045l-t)/(10.12-.27*.5/6).
    let tl_y = (0.045 * l - t) / (10.12 - 0.27 * 0.5 / 6.0);
    let expected = vec![
        ((b * 0.5 + 10.38 * l) / bl, (6.0 * b - 0.27 * l) / bl),
        ((b * 0.24 - 10.38 * r) / br, (0.27 * r + 6.54 * b) / br),
        ((0.24 * tr_y - r) / 6.54, tr_y),
        ((l + 0.5 * tl_y) / 6.0, tl_y),
    ];
    assert_bands_are(&app, picked, &[expected.clone()], "offset vertices Pick");
    undo(&mut app);
    // END, INT and GCEN resolve the source nodes through the shared stage.
    draw_clicked_slab(&mut app, &corners(&outline));
    let (corner, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &corners(&outline));
    assert_bands_are(&app, corner, &[expected], "offset vertices corners");
}

#[test]
fn pick_extends_an_end_thirty_five_centimetres_short_of_a_column_face() {
    let mut app = clicked_frame(true);
    for points in [
        ["0,0", "10.5,0"],
        ["10.5,0", "10.5,5.35"],
        ["10.5,6", "0.5,6"],
        ["0.5,6", "0,0"],
    ] {
        draw_beam(&mut app, "30x70", "D", &points);
    }
    let beam = doc(&app)
        .entities()
        .find_map(|entity| match entity {
            EntityType::MLine(line)
                if line.vertices.last().is_some_and(|v| v.position.y == 5.35) =>
            {
                Some(line.common.handle)
            }
            _ => None,
        })
        .expect("the short beam");
    // The column centred at (10.5,6): its lower face is y=6-.30=5.70.
    let column = doc(&app)
        .entities()
        .find_map(|entity| {
            let corners =
                crate::modules::structure::column::column_outline(doc(&app), entity).ok()??;
            let [min_x, min_y, _, _] = crate::modules::structure::column::outline_bounds(&corners);
            ((min_x - 10.35).abs() < 1e-9 && (min_y - 5.7).abs() < 1e-9)
                .then_some(entity.common().handle)
        })
        .expect("the column ahead");
    let before = beam_vertices(&app);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    click_at(&mut app, (5.0, 3.0));
    let (_, outline) = the_slab(&app);
    assert_corners(&corners(&outline), &column_centres(true));
    // Face y=6-.60/2=5.70; gap=5.70-5.35=.35 m=35.0 cm.
    let notice = format!("Beam {beam}: its end is extended 35.0 cm to column {column}.");
    assert_eq!(
        history_texts(&app)
            .iter()
            .map(|text| text.matches(&notice).count())
            .sum::<usize>(),
        1
    );
    assert_eq!(beam_vertices(&app), before);
}

#[test]
fn fifty_seeded_clicked_frames_keep_pick_and_corner_bands_on_the_beams() {
    clicked_frames_agree(false);
}

#[test]
fn a_wide_beam_elsewhere_does_not_move_the_corner_nodes_of_the_frame() {
    // A 1 m wide beam far from the frame must not widen the zone in which the
    // frame's columns look for junctions.
    clicked_frames_agree(true);
}

fn clicked_frames_agree(wide_beam_elsewhere: bool) {
    for separate in [false, true] {
        // Keep the reference seeds and LCG, varying the cursor within the
        // existing 0.001 m near-node offset so the default aperture finds GCEN.
        let seed = if separate { 2u64 } else { 1u64 };
        let mut state = seed.wrapping_mul(0x9E3779B97F4A7C15) ^ 0xD1B54A32D192ED03;
        let mut random = |half: f64| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            -half + 2.0 * half * ((state >> 11) as f64 / (1u64 << 53) as f64)
        };
        for trial in 0..50 {
            let mut app = clicked_frame(true);
            if wide_beam_elsewhere {
                draw_beam(&mut app, "100x70", "D", &["40,0", "40,6"]);
            }
            let centres = column_centres(true);
            let mut runs = Vec::new();
            if separate {
                for index in 0..4 {
                    let a = centres[index];
                    let b = centres[(index + 1) % 4];
                    runs.push(vec![
                        (a.0 + random(0.001), a.1 + random(0.001)),
                        (b.0 + random(0.001), b.1 + random(0.001)),
                    ]);
                }
            } else {
                runs.push(
                    (0..4)
                        .map(|index| {
                            let c = centres[index % 4];
                            (c.0 + random(0.001), c.1 + random(0.001))
                        })
                        .collect(),
                );
            }
            for run in &runs {
                draw_clicked_beam(&mut app, run, !separate);
            }
            let context = format!("trial {trial}, separate={separate}, beam clicks={runs:?}");
            pick_clicked_frame(&mut app);
            assert_eq!(
                slab_objects(&app).len(),
                1,
                "{context}: {:?}",
                history_texts(&app)
            );
            let (picked, outline) = the_slab(&app);
            assert_band_faces_committed_beams(&app, picked, &context);
            let picked_band = band_corners(&app, picked);
            undo(&mut app);
            // The same exact source nodes are available to END, INT and GCEN.
            let clicks = corners(&outline);
            draw_clicked_slab(&mut app, &clicks);
            let context = format!("{context}, corner clicks={clicks:?}");
            assert_eq!(
                slab_objects(&app).len(),
                1,
                "{context}: {:?}",
                history_texts(&app)
            );
            let (corner, poly) = the_slab(&app);
            assert!(
                same_corners(&corners(&poly), &corners(&outline)),
                "{context}: {:?} vs {:?}",
                corners(&poly),
                corners(&outline)
            );
            assert_band_faces_committed_beams(&app, corner, &context);
            assert!(
                same_corners(&band_corners(&app, corner), &picked_band),
                "{context}: {:?} vs {picked_band:?}",
                band_corners(&app, corner)
            );
        }
    }
}

/// Beam ends clicked anywhere in their columns with object snap off (as an
/// engineer clicking quickly): SLAB/Pick still frames the ends into the columns
/// and closes the bay, with the band on the committed beams.
#[test]
fn unsnapped_beam_ends_anywhere_in_their_columns_still_pick_one_slab() {
    for separate in [false, true] {
        let mut state = (if separate { 4u64 } else { 3u64 }).wrapping_mul(0x9E3779B97F4A7C15);
        let mut random = |half: f64| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            -half + 2.0 * half * ((state >> 11) as f64 / (1u64 << 53) as f64)
        };
        for trial in 0..20 {
            let mut app = clicked_frame(true);
            app.snapper.snap_enabled = false;
            let centres = column_centres(true);
            // Inside a 30x60 column: centre +/- (0.12, 0.27) m.
            let mut jitter = |c: (f64, f64)| (c.0 + random(0.12), c.1 + random(0.27));
            let runs: Vec<Vec<(f64, f64)>> = if separate {
                (0..4).map(|index| vec![jitter(centres[index]), jitter(centres[(index + 1) % 4])]).collect()
            } else {
                vec![(0..4).map(|index| jitter(centres[index])).collect()]
            };
            for run in &runs {
                draw_clicked_beam(&mut app, run, !separate);
            }
            let context = format!("trial {trial}, separate={separate}, beam clicks={runs:?}");
            pick_clicked_frame(&mut app);
            assert_eq!(slab_objects(&app).len(), 1, "{context}: {:?}", history_texts(&app));
            let (picked, _) = the_slab(&app);
            assert_band_faces_committed_beams(&app, picked, &context);
        }
    }
}

#[test]
fn free_slab_corners_keep_endpoint_snaps_f3_and_ortho() {
    let mut app = fresh_app(6);
    app.tabs[app.active_tab]
        .scene
        .selection
        .borrow_mut()
        .view
        .vp_size = CLICK_VP;
    let _ = app.run_command_line("COLUMN");
    type_line(&mut app, "30x60");
    type_line(&mut app, "0,0");
    type_line(&mut app, "6,0");
    type_line(&mut app, "");
    draw_beam(&mut app, "30x70", "D", &["0,0", "6,0"]);
    let _ = app.run_command_line("LINE");
    type_line(&mut app, "0.05,0.10");
    type_line(&mut app, "0.05,1");
    type_line(&mut app, "");
    let _ = app.run_command_line("ZOOM EXTENTS");
    app.snapper.snap_enabled = true;
    app.snapper.enabled = [crate::snap::SnapType::Endpoint].into_iter().collect();
    app.snapper.osnap_radius_px = 15.0;
    let _ = app.run_command_line("SLAB");
    click_at(&mut app, (0.051, 0.101));
    assert_eq!(app.last_point, Some(DVec3::new(0.05, 0.10, 0.0)));
    let _ = app.update(Message::ToggleSnapEnabled);
    click_at(&mut app, (2.0, 0.40));
    let unsnapped = app.last_point.expect("the second corner");
    // The f32 view resolves the pointer; the source endpoint remains bit-exact.
    assert!((unsnapped - DVec3::new(2.0, 0.40, 0.0)).length() < 1e-6);
    type_line(&mut app, "2,2");
    type_line(&mut app, "0,2");
    type_line(&mut app, "");
    type_line(&mut app, "");
    let (_, outline) = the_slab(&app);
    assert_eq!(outline.vertices[0].location, Vector2::new(0.05, 0.10));
    assert_eq!(
        outline.vertices[1].location,
        Vector2::new(unsnapped.x, unsnapped.y)
    );
    undo(&mut app);
    let _ = app.update(Message::ToggleSnapEnabled);
    app.snapper.enabled = [crate::snap::SnapType::GeometricCenter]
        .into_iter()
        .collect();
    let _ = app.run_command_line("SLAB");
    click_at(&mut app, (0.001, 0.001));
    assert_eq!(app.last_point, Some(DVec3::ZERO));
    let _ = app.update(Message::ToggleOrtho);
    click_at(&mut app, (2.0, 0.40));
    let second = app.last_point.expect("the ortho corner");
    assert!(second.y.abs() < 1e-9);
    assert!((second.x - 2.0).abs() < 1e-6);
}

#[test]
fn pick_carries_a_corner_only_column_touch_through_its_node_once() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("COLUMN");
    type_line(&mut app, "30x60");
    for (x, y) in [(0.0, 0.0), (6.0, 0.0), (6.0, 4.39), (-2.73, 4.39)] {
        type_line(&mut app, &format!("{x},{y}"));
    }
    type_line(&mut app, "");
    for run in [
        ["0,0", "6,0"],
        ["6,0", "6,4.39"],
        ["6,4.39", "-2.73,4.39"],
        ["-2.73,4.39", "0.27,0.39"],
    ] {
        draw_beam(&mut app, "30x70", "D", &run);
    }
    // Last direction=(3,-4)/5, half-width normal=(.12,.09). Its cap
    // corner (.27,.39)-(.12,.09)=(.15,.30) touches the column corner.
    let before = beam_vertices(&app);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    type_line(&mut app, "3,2");
    let (_, outline) = the_slab(&app);
    assert!(corners(&outline).contains(&(0.0, 0.0)));
    assert_eq!(
        history_texts(&app)
            .iter()
            .map(|text| text.matches("its end is extended").count())
            .sum::<usize>(),
        1
    );
    assert_eq!(beam_vertices(&app), before);
}

#[test]
fn pick_joins_an_end_ten_centimetres_inside_a_beams_body() {
    let mut app = fresh_app(6);
    for run in [
        ["0,0", "6,0"],
        ["6,0", "6,4"],
        ["6,4", "0,4"],
        ["0,4", "0,0.1"],
    ] {
        draw_beam(&mut app, "30x70", "D", &run);
    }
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    type_line(&mut app, "3,2");
    let (_, outline) = the_slab(&app);
    // .10 m is inside .30/2=.15 m; the support centreline is y=0.
    assert_corners(&corners(&outline), &rect(0.0, 0.0, 6.0, 4.0));
}

#[test]
fn pick_names_a_beam_that_points_into_empty_space() {
    let mut app = fresh_app(6);
    draw_beam(&mut app, "30x70", "D", &["0,0", "1,0"]);
    let handle = beam_vertices(&app)[0].0;
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    type_line(&mut app, "0.5,1");
    assert!(slab_objects(&app).is_empty());
    let prompt = prompt_of(&app);
    assert!(
        prompt.contains(&format!(
            "Beam {handle} (1.00, 0.00): does not reach a column or another beam"
        )),
        "{prompt}"
    );
}

#[test]
fn a_slab_over_a_beam_one_centimetre_short_of_the_far_beam_has_two_bays() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,3.99"]);
    let object = typed_frame_slab(&mut app);
    // The divider reaches y=4; both sides are .15+.30=.45 m off x=3.
    assert_bands_are(&app, object, &left_and_right_bays(), "one centimetre short");
}

#[test]
fn inner_faces_and_one_degree_edges_take_the_face_based_band_but_three_degrees_are_free() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_slab(
        &mut app,
        &["0.15,0.15", "5.85,0.15", "5.85,3.85", "0.15,3.85"],
    );
    let (object, _) = the_slab(&app);
    // Half-width .30/2 plus band .30 gives .45 m from each centreline.
    assert_corners(&band_corners(&app, object), &rect(0.45, 0.45, 5.55, 3.55));
    for (degrees, kind, inset) in [(1.0_f64, "D", 0.45), (3.0, "D", 0.45), (1.0, "H", 0.15)] {
        let mut app = fresh_app(6);
        draw_beam(&mut app, "30x70", kind, &["0,0", "6,0"]);
        // Rise over 2 m = 2*tan(angle): .03491 m / .10482 m at 1 / 3
        // degrees. From .01 both edges stay inside the ±.15 m width and on one
        // side of the centreline (an edge crossing it would cut off a bay).
        let end_y = 0.01 + 2.0 * degrees.to_radians().tan();
        let right = format!("3,{end_y}");
        draw_slab(&mut app, &["1,0.01", &right, "3,4", "1,4"]);
        let (object, _) = the_slab(&app);
        // Both slopes stay below the horizontal body cut; there is no
        // 2-degree threshold in subtraction. The face/band line is y=inset.
        assert_corners(&band_corners(&app, object), &rect(1.0, inset, 3.0, 4.0));
    }
}

#[test]
fn a_kink_with_parallel_inset_neighbours_keeps_the_band_and_ribs() {
    let mut app = fresh_app(6);
    // Two bottom beams 5 cm apart, joined by a short 45° edge of the boundary.
    draw_beam(&mut app, "30x70", "D", &["0,0", "3,0"]);
    draw_beam(&mut app, "30x70", "D", &["3,0.05", "6,0.05"]);
    draw_beam(&mut app, "30x70", "D", &["6,0.05", "6,4"]);
    draw_beam(&mut app, "30x70", "D", &["6,4", "0,4"]);
    draw_beam(&mut app, "30x70", "D", &["0,4", "0,0"]);
    draw_slab(
        &mut app,
        &["0,0", "3,0", "3.05,0.05", "6,0.05", "6,4", "0,4"],
    );
    let (object, _) = the_slab(&app);
    // Bottom insets .15+.30=.45: y=.45 left, y=.05+.45=.50 right. The free 45°
    // edge between them collapses; the band steps where the higher right cut starts: x=3-.30=2.70.
    assert_corners(
        &band_corners(&app, object),
        &[
            (0.45, 0.45),
            (2.7, 0.45),
            (2.7, 0.5),
            (5.55, 0.5),
            (5.55, 3.55),
            (0.45, 3.55),
        ],
    );
    assert!(piece(&app, object, PieceKind::Ribs).is_some());
    assert!(!history_texts(&app)
        .iter()
        .any(|text| text.contains("not defined")));
}

// ---- S1-K1: hollow regions from source bodies, columns and openings --------

fn k1_ibrahim_frame(app: &mut OpenCADStudio) {
    for text in ["COLUMN", "30x30", "0,0", "6,0", "6,4", "0,4", ""] {
        type_line(app, text);
    }
    for text in ["COLUMN", "30x70", "3,0", ""] {
        type_line(app, text);
    }
    draw_bay(app);
}

fn assert_k1_rings(app: &OpenCADStudio, object: Handle, expected: &[Vec<(f64, f64)>]) {
    let found = bands(app, object);
    assert_eq!(found.len(), expected.len());
    for want in expected {
        assert!(
            found.iter().any(|(_, ring)| ring.len() == want.len()
                && want.iter().all(|p| ring
                    .iter()
                    .any(|q| (p.0 - q.0).abs() <= 1e-6 && (p.1 - q.1).abs() <= 1e-6))),
            "{want:?} missing from {found:?}"
        );
    }
    assert_eq!(rib_loops(app, object).len(), expected.len());
}

#[test]
fn subtraction_band_takes_no_band_around_ibrahims_thirty_by_seventy_column_on_a_dropped_beam() {
    let mut app = fresh_app(6);
    k1_ibrahim_frame(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    // Beam faces + band: .15+.30=.45. The middle 30x70 column sits on the dropped bottom beam,
    // so it takes no band of its own (the engineer's rule, 2026-11-20): only its raw outline,
    // up to y=.35, is cut, and that is inside the beam's .45 cut. No notch at x=2.55..3.45.
    assert_k1_rings(&app, object, &[rect(0.45, 0.45, 5.55, 3.55)]);
    assert_eq!(rib_hatches(&app, object).len(), 1);
    assert_eq!(rib(&app, object).paths.len(), 1);
}

#[test]
fn subtraction_band_wraps_ibrahims_thirty_by_seventy_column_on_a_hidden_beam() {
    let mut app = fresh_app(6);
    for text in ["COLUMN", "30x70", "3,0", ""] {
        type_line(&mut app, text);
    }
    // Hidden beams carry no solid band: the hollow zone reaches their faces, y = .15 and so on.
    draw_beam(&mut app, "30x70", "H", &["0,0", "6,0"]);
    draw_beam(&mut app, "30x70", "H", &["6,0", "6,4"]);
    draw_beam(&mut app, "30x70", "H", &["6,4", "0,4"]);
    draw_beam(&mut app, "30x70", "H", &["0,4", "0,0"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    // No banded support runs on the column, so it keeps the band grown around it: x = 3 +/- (.15+.30)
    // = 2.55/3.45 and y = .35+.30 = .65, a notch into the hollow zone above the hidden beam's face.
    assert_k1_rings(
        &app,
        object,
        &[vec![
            (0.15, 0.15),
            (2.55, 0.15),
            (2.55, 0.65),
            (3.45, 0.65),
            (3.45, 0.15),
            (5.85, 0.15),
            (5.85, 3.85),
            (0.15, 3.85),
        ]],
    );
    assert_eq!(rib_hatches(&app, object).len(), 1);
}

#[test]
fn subtraction_band_properties_width_regenerates_the_band_in_one_undo_step() {
    let mut app = fresh_app(6);
    k1_ibrahim_frame(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    assert_k1_rings(&app, object, &[rect(0.45, 0.45, 5.55, 3.55)]);
    select(&mut app, object);
    let before = all_entities(&app);
    let i = app.active_tab;
    let steps = app.tabs[i].history.undo_stack.len();
    type_in(&mut app, "struct_band", "45");
    // .15+.45=.60 from each beam. The middle 30x70 column sits on the dropped bottom beam and takes
    // no band of its own (the engineer's rule, 2026-11-20): its raw upper face y=.35 is inside the
    // .60 cut, so the band is the straight rectangle with no notch at x=2.40/3.60.
    assert_k1_rings(&app, object, &[rect(0.60, 0.60, 5.40, 3.40)]);
    assert_eq!(rib_hatches(&app, object).len(), 1);
    assert_eq!(app.tabs[i].history.undo_stack.len(), steps + 1);
    undo(&mut app);
    assert_eq!(all_entities(&app), before);
}

#[test]
fn subtraction_band_survives_a_seven_sided_oblique_frame_and_a_corner_only_touch() {
    let mut app = fresh_app(6);
    let outline = [
        (0.0, 0.0),
        (6.0, 0.0),
        (10.0, 4.0),
        (10.0, 8.0),
        (6.0, 12.0),
        (0.0, 10.0),
        (-4.0, 6.0),
    ];
    type_line(&mut app, "COLUMN");
    type_line(&mut app, "30x60");
    for (x, y) in outline {
        type_line(&mut app, &format!("{x},{y}"));
    }
    type_line(&mut app, "");
    // The 45 degrees beam's upper-left body corner touches C's lower-left
    // corner (9.85,3.70): end=(9.85,3.70)+(.15/sqrt(2),-.15/sqrt(2)).
    // Its line is x-y=6.15+.15*sqrt(2), and its start (6.15,-.15*sqrt(2))
    // lies inside B's column. The other oblique edges include two 45 degrees
    // edges and G->A, atan(6/4)=56.31 degrees, 33.69 degrees off the vertical.
    let s = 2f64.sqrt();
    let special = [
        DVec2::new(6.15, -0.15 * s),
        DVec2::new(9.85 + 0.15 / s, 3.70 - 0.15 / s),
    ];
    for index in 0..outline.len() {
        let pair = if index == 1 {
            special
        } else {
            [
                DVec2::from(outline[index]),
                DVec2::from(outline[(index + 1) % outline.len()]),
            ]
        };
        let a = format!("{},{}", pair[0].x, pair[0].y);
        let b = format!("{},{}", pair[1].x, pair[1].y);
        draw_beam(&mut app, "30x70", "D", &[&a, &b]);
    }
    let typed: Vec<_> = outline.iter().map(|p| format!("{},{}", p.0, p.1)).collect();
    draw_slab(
        &mut app,
        &typed.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let (object, _) = the_slab(&app);
    // Offset lines: bottom y=.45; special x-y=6.15-.30*sqrt(2);
    // right x=9.55; D->E x+y=18-.45 degrees2;
    // E->F 2x-6y=-60+.45 degrees40; F->G x-y=-10+.45 degrees2;
    // G->A 6x+4y=.45 degrees52. Every column sits on the dropped beams that end in it, so none
    // takes a band of its own (the engineer's rule, 2026-11-20): the ring is just the seven
    // intersections of the seven offset lines, 7 vertices, with no column steps.
    let special_line = 6.15 - 0.30 * s;
    let diagonal = 18.0 - 0.45 * s;
    let f_to_g = -10.0 + 0.45 * s; // F->G line: x - y = f_to_g
    // E: D->E (x+y=diagonal) with E->F (2x-6y=-60+.45*sqrt(40)).
    let e_y = (2.0 * diagonal + 60.0 - 0.45 * 40f64.sqrt()) / 8.0;
    // F: E->F with F->G.
    let f_y = (60.0 - 0.45 * 40f64.sqrt() + 2.0 * f_to_g) / 4.0;
    // G: F->G with G->A (6x+4y=.45*sqrt(52)).
    let g_y = (0.45 * 52f64.sqrt() - 6.0 * f_to_g) / 10.0;
    let expected = vec![
        // A: bottom (y=.45) with G->A.
        ((0.45 * 52f64.sqrt() - 1.8) / 6.0, 0.45),
        // B: bottom with the special beam's line.
        (special_line + 0.45, 0.45),
        // C: the special beam's line with the right line x=9.55.
        (9.55, 9.55 - special_line),
        // D: right with D->E.
        (9.55, diagonal - 9.55),
        (diagonal - e_y, e_y),
        (f_y + f_to_g, f_y),
        (g_y + f_to_g, g_y),
    ];
    assert_k1_rings(&app, object, &[expected]);
    assert_eq!(rib_hatches(&app, object).len(), 1);
    let distance = |point: DVec2, a: DVec2, b: DVec2| {
        let span = b - a;
        (point - (a + span * ((point - a).dot(span) / span.length_squared()).clamp(0.0, 1.0)))
            .length()
    };
    for (_, ring) in bands(&app, object) {
        assert_eq!(ring.len(), 7);
        for vertex in ring {
            let p = DVec2::from(vertex);
            for run in committed_beam_runs(&app) {
                for pair in run.windows(2) {
                    assert!(distance(p, pair[0], pair[1]) >= 0.45 - 1e-6);
                }
            }
            for (x, y) in outline {
                // The columns take no band of their own, but no vertex lies inside a raw
                // axis-aligned .30x.60 rectangle: some |p-centre| component passes (.15,.30).
                let gap = (p - DVec2::new(x, y)).abs() - DVec2::new(0.15, 0.30);
                assert!(gap.max_element() >= -1e-6);
            }
        }
    }
    assert!(regenerate_slab(scene_mut(&mut app), object)
        .unwrap()
        .notices
        .is_empty());
}

#[test]
fn subtraction_band_orders_the_two_regions_of_an_interior_dropped_beam() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["0,2", "6,2"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    // Exterior .15+.30=.45; interior y=2+/-.45=1.55/2.45.
    let expected = [rect(0.45, 0.45, 5.55, 1.55), rect(0.45, 2.45, 5.55, 3.55)];
    assert_k1_rings(&app, object, &expected);
    let pieces = pieces_of(&app, object);
    assert_eq!(
        pieces.iter().map(|p| p.0).collect::<Vec<_>>(),
        vec![
            // The pick areas come first: they are drawn behind everything, one for each side of
            // the interior beam, whose faces they stop at.
            PieceKind::SlabArea,
            PieceKind::SlabArea,
            PieceKind::SolidBand,
            PieceKind::Ribs,
            PieceKind::SolidBand,
            PieceKind::Ribs,
            PieceKind::SlabMark,
            // The rib type: its label and its Z line.
            PieceKind::RibMark,
            PieceKind::RibMark,
        ]
    );
    // Both lowest-left vertices have x=.45; y=.45 precedes y=2.45.
    for ((_, entity), want) in pieces
        .iter()
        .filter(|p| p.0 == PieceKind::SolidBand)
        .zip(expected)
    {
        let EntityType::LwPolyline(poly) = entity else {
            panic!("band");
        };
        assert_corners(&corners(poly), &want);
        assert!((poly.vertices[0].location.x - want[0].0).abs() <= 1e-6);
        assert!((poly.vertices[0].location.y - want[0].1).abs() <= 1e-6);
    }
}

#[test]
fn subtraction_band_wraps_a_free_dropped_beam_end_without_a_notice() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["0,2", "3,2"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    // The beam cuts y=2+/-(.15+.30)=1.55/2.45, up to its
    // free end x=3+.30=3.30. The exterior inset remains .45.
    assert_k1_rings(
        &app,
        object,
        &[vec![
            (0.45, 0.45),
            (5.55, 0.45),
            (5.55, 3.55),
            (0.45, 3.55),
            (0.45, 2.45),
            (3.30, 2.45),
            (3.30, 1.55),
            (0.45, 1.55),
        ]],
    );
    assert_eq!(rib_hatches(&app, object).len(), 1);
    assert!(regenerate_slab(scene_mut(&mut app), object)
        .unwrap()
        .notices
        .is_empty());
}

#[test]
fn subtraction_hidden_beam_uses_its_faces_and_has_no_end_band() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "60x40", "H", &["0,2", "6,2"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    // A .60 m hidden body cuts y=2+/-.30=1.70/2.30, from x=0 to
    // x=6 exactly. Its end caps are swallowed by the exterior .45 cuts.
    assert_k1_rings(
        &app,
        object,
        &[rect(0.45, 0.45, 5.55, 1.70), rect(0.45, 2.30, 5.55, 3.55)],
    );
    assert_eq!(rib_hatches(&app, object).len(), 2);
}

#[test]
fn subtraction_wall_band_is_thirty_centimetres_from_its_face() {
    let mut app = fresh_app(6);
    for text in ["WALL", "25", "0,0", "6,0", "", ""] {
        type_line(&mut app, text);
    }
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    // Only the bottom wall cuts the region: .25/2+.30=.425.
    assert_k1_rings(&app, object, &[rect(0.0, 0.425, 6.0, 4.0)]);
    assert_eq!(rib_hatches(&app, object).len(), 1);
}

#[test]
fn subtraction_leaves_a_free_top_slab_edge_reachable_by_the_hollow_zone() {
    let mut app = fresh_app(6);
    for run in [["0,0", "6,0"], ["6,0", "6,4"], ["0,4", "0,0"]] {
        draw_beam(&mut app, "30x70", "D", &run);
    }
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    // Side/bottom cuts are .15+.30=.45; no top support means y=4.
    assert_k1_rings(&app, object, &[rect(0.45, 0.45, 5.55, 4.0)]);
    assert_eq!(rib_hatches(&app, object).len(), 1);
}

#[test]
fn subtraction_opening_makes_one_grown_island_in_one_rib_hatch() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    opening(&mut app, "2.5,1.5", "3.5,2.5");
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    // Beam cuts are .45; the 1x1 opening grows .30 on each face,
    // giving (2.20,1.20)..(3.80,2.80).
    assert_k1_rings(
        &app,
        object,
        &[rect(0.45, 0.45, 5.55, 3.55), rect(2.20, 1.20, 3.80, 2.80)],
    );
    let hatch = rib(&app, object);
    assert_eq!(rib_hatches(&app, object).len(), 1);
    assert_eq!(hatch.paths.len(), 2);
    for (depth, path) in hatch.paths.iter().enumerate() {
        assert_eq!(
            path.flags.bits(),
            crate::scene::loop_path_bits(depth, false)
                | codec::entities::BoundaryPathFlags::POLYLINE.bits(),
        );
    }
    assert_eq!(
        pieces_of(&app, object)
            .iter()
            .map(|p| p.0)
            .collect::<Vec<_>>(),
        vec![
            PieceKind::SlabArea,
            PieceKind::SolidBand,
            PieceKind::SolidBand,
            PieceKind::Ribs,
            PieceKind::SlabMark,
            // The rib type: its label and its Z line.
            PieceKind::RibMark,
            PieceKind::RibMark,
        ]
    );
}

#[test]
fn subtraction_grows_an_isolated_column_into_a_hollow_zone_island() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    for text in ["COLUMN", "30x70", "3,2", ""] {
        type_line(&mut app, text);
    }
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    // The column grows by .30 to half-sizes (.15+.30,.35+.30)
    // =(.45,.65), centred at (3,2); exterior beam cuts are .45.
    assert_k1_rings(
        &app,
        object,
        &[rect(0.45, 0.45, 5.55, 3.55), rect(2.55, 1.35, 3.45, 2.65)],
    );
    assert_eq!(rib_hatches(&app, object).len(), 1);
    assert_eq!(rib(&app, object).paths.len(), 2);
}

#[test]
fn subtraction_grows_a_thirty_degree_column_at_hand_computed_world_corners() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    crate::modules::structure::column::test_support::draw(
        &mut app,
        30.0,
        60.0,
        ColumnState::Continuous,
        DVec3::new(3.0, 2.0, 0.0),
        30.0,
    );
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    // Half-sizes + .30 m band = (.15+.30,.30+.30)=(.45,.60).
    // Rotate each (+/-.45,+/-.60) by 30 degrees: x'=x*sqrt(3)/2-y/2,
    // y'=x/2+y*sqrt(3)/2, then add centre (3,2). Beam cuts are .15+.30=.45.
    assert_k1_rings(
        &app,
        object,
        &[
            rect(0.45, 0.45, 5.55, 3.55),
            vec![
                (2.9102885682970027, 1.2553847577293368),
                (3.6897114317029973, 1.7053847577293369),
                (3.0897114317029976, 2.744615242270663),
                (2.3102885682970027, 2.294615242270663),
            ],
        ],
    );
}

#[test]
fn slab_pick_refuses_a_column_with_a_triangle_definition_without_adding_anything() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let column = crate::modules::structure::column::test_support::draw(
        &mut app,
        30.0,
        60.0,
        ColumnState::Continuous,
        DVec3::new(3.0, 2.0, 0.0),
        0.0,
    );
    let outline =
        crate::modules::structure::column::test_support::outline_handle(doc(&app), column);
    let Some(EntityType::LwPolyline(poly)) = doc_mut(&mut app).get_entity_mut(outline) else {
        panic!("definition outline")
    };
    // Removing one of the four rectangle corners leaves a triangle.
    poly.vertices.pop();
    let before = all_entities(&app);
    let i = app.active_tab;
    let steps = app.tabs[i].history.undo_stack.len();
    let revision = app.tabs[i].scene.entity_revision;
    let selection = app.tabs[i].scene.selected.clone();
    let start = app.command_line.history.len();
    for text in ["SLAB", "P", "3,2"] {
        type_line(&mut app, text);
    }
    assert!(app.command_line.history[start..].iter().any(|line| line
        .text
        .contains(&format!("Column {}", crate::structural::model::tag(column)))
        && line.text.contains("STR COL 30x60 CONTINUOUS")));
    assert_eq!(all_entities(&app), before);
    assert_eq!(app.tabs[i].scene.selected, selection);
    assert_eq!(app.tabs[i].history.undo_stack.len(), steps);
    assert_eq!(app.tabs[i].scene.entity_revision, revision);
}

#[test]
fn subtraction_an_oblique_beam_ending_on_a_beam_stops_at_its_far_face() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    draw_beam(&mut app, "30x70", "D", &["3,0", "3,4"]);
    // A 45 degree beam from the bottom beam to the middle one's centreline.
    draw_beam(&mut app, "30x70", "D", &["1,0", "3,2"]);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (object, _) = the_slab(&app);
    // The middle beam's cut is x=3+-(.15+.30), so its far face is x=3.45.
    // The oblique end (3,2) carries its .45 strip only up to that face; left
    // unclipped, its square end would reach x=3+.45*(cos45+sin45)=3.64.
    // The right bay keeps the plain band x=3.45..5.55, y=.45..3.55.
    let found = bands(&app, object);
    let right: Vec<_> = found.iter().filter(|(_, ring)| ring.iter().all(|p| p.0 > 3.0)).collect();
    assert_eq!(right.len(), 1, "{found:?}");
    assert_corners(&right[0].1, &rect(3.45, 0.45, 5.55, 3.55));
    assert!(found.iter().flat_map(|(_, ring)| ring).all(|p| p.0 <= 2.55 + 1e-9 || p.0 >= 3.45 - 1e-9));
    assert_band_follows_sources(&app, object, "oblique T");
}

#[test]
fn subtraction_short_u_run_keeps_its_band_and_ribs() {
    let mut app = fresh_app(6);
    draw_beam(&mut app, "30x70", "D", &["0,3", "0,0", "0.6,0", "0.6,3"]);
    // A two-metre margin around the run leaves its cut wholly inside the slab.
    draw_slab(&mut app, &["-2,-2", "3,-2", "3,5", "-2,5"]);
    let (object, _) = the_slab(&app);
    // Width=.15+.30=.45: the two arms overlap because .60<2*.45.
    // Outer mitres fill the bottom corners at x=-.45/1.05, y=-.45;
    // the free caps end at y=3+.30=3.30. Their union is this rectangle.
    assert_k1_rings(
        &app,
        object,
        &[rect(-2.0, -2.0, 3.0, 5.0), rect(-0.45, -0.45, 1.05, 3.30)],
    );
    assert_eq!(rib_hatches(&app, object).len(), 1);
    assert_eq!(rib(&app, object).paths.len(), 2);
    assert!(!said(
        &app,
        "The slab is drawn without its solid band and ribs"
    ));
    assert_band_follows_sources(&app, object, "short U");
}

#[test]
fn subtraction_closed_wall_with_a_short_side_keeps_its_band_and_ribs() {
    let mut app = fresh_app(6);
    for text in ["WALL", "30", "0,0", "0.6,0", "0.6,3", "0,3", "C"] {
        type_line(&mut app, text);
    }
    draw_slab(&mut app, &["-2,-2", "3,-2", "3,5", "-2,5"]);
    let (object, _) = the_slab(&app);
    // Width=.15+.30=.45 exceeds half the .60 m side, filling the core.
    // All four outside mitres, including the closing vertex, bound
    // x=-.45..(.60+.45)=1.05 and y=-.45..(3+.45)=3.45.
    assert_k1_rings(
        &app,
        object,
        &[rect(-2.0, -2.0, 3.0, 5.0), rect(-0.45, -0.45, 1.05, 3.45)],
    );
    assert_eq!(rib_hatches(&app, object).len(), 1);
    assert_eq!(rib(&app, object).paths.len(), 2);
    assert!(!said(
        &app,
        "The slab is drawn without its solid band and ribs"
    ));
    assert_band_follows_sources(&app, object, "short closed wall");
}

#[test]
fn subtraction_sharp_v_squares_the_joint_beyond_the_mitre_limit() {
    let mut app = fresh_app(6);
    let angle = 20.0_f64.to_radians();
    let end = format!("{},{}", 3.0 * angle.sin(), 3.0 * angle.cos());
    draw_beam(&mut app, "30x70", "D", &["0,3", "0,0", &end]);
    draw_slab(&mut app, &["-2,-2", "3,-2", "3,5", "-2,5"]);
    let (object, _) = the_slab(&app);
    // The incoming/down and outgoing/up directions give denominator
    // 1-cos(20 degrees)=.060307...<.125. Both rectangles extend .45
    // past the joint and overlap there; their connected union is one island.
    // It is wholly inside the slab, so there is one outer, one island, one hatch.
    assert_eq!(bands(&app, object).len(), 2);
    assert_eq!(rib_hatches(&app, object).len(), 1);
    assert_eq!(rib(&app, object).paths.len(), 2);
    assert!(!said(
        &app,
        "The slab is drawn without its solid band and ribs"
    ));
    assert_band_follows_sources(&app, object, "sharp V");
}

#[test]
fn nonconvex_column_convert_is_refused_and_does_not_cut_the_slab() {
    for offset in [0.0, 10.0] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        // A square missing its upper-right quarter has six corners, not a rectangle.
        let ring = [
            (2.0, 1.0),
            (3.0, 1.0),
            (3.0, 1.5),
            (2.5, 1.5),
            (2.5, 2.0),
            (2.0, 2.0),
        ]
        .map(|(x, y)| (x + offset, y));
        let source = add_polyline(&mut app, &ring, true);
        let before = doc(&app).get_entity(source).unwrap().clone();
        type_line(&mut app, "COLUMN");
        type_line(&mut app, "CONVERT");
        feed(&mut app, StepInput::SelectionComplete(vec![source]));
        type_line(&mut app, "");
        type_line(&mut app, "");
        assert_eq!(doc(&app).get_entity(source), Some(&before));
        assert!(said(&app, "not a rectangle"));
        assert!(!doc(&app).entities().any(|e| matches!(
            StructRecord::from_xdata(&e.common().extended_data),
            Ok(Some(StructRecord::Object(StructKind::Column { .. })))
        )));
        draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
        let (object, _) = the_slab(&app);
        // Only the beam face (.15) plus band (.30) offsets remain.
        assert_k1_rings(&app, object, &[rect(0.45, 0.45, 5.55, 3.55)]);
        assert_eq!(rib_hatches(&app, object).len(), 1);
        assert_band_follows_sources(&app, object, "unconverted nonconvex outline");
    }
}

#[test]
fn degenerate_column_convert_is_refused_and_does_not_cut_the_slab() {
    for ring in [
        vec![(2.0, 2.0), (3.0, 2.0)],
        vec![(2.0, 2.0), (3.0, 2.0), (4.0, 2.0)],
    ] {
        let mut app = fresh_app(6);
        draw_bay(&mut app);
        let source = add_polyline(&mut app, &ring, true);
        let before = doc(&app).get_entity(source).unwrap().clone();
        type_line(&mut app, "COLUMN");
        type_line(&mut app, "CONVERT");
        feed(&mut app, StepInput::SelectionComplete(vec![source]));
        type_line(&mut app, "");
        type_line(&mut app, "");
        assert_eq!(doc(&app).get_entity(source), Some(&before));
        assert!(said(&app, "not a rectangle"));
        assert!(!doc(&app).entities().any(|e| matches!(
            StructRecord::from_xdata(&e.common().extended_data),
            Ok(Some(StructRecord::Object(StructKind::Column { .. })))
        )));
        draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
        let (object, _) = the_slab(&app);
        assert_k1_rings(&app, object, &[rect(0.45, 0.45, 5.55, 3.55)]);
        assert_eq!(rib_hatches(&app, object).len(), 1);
        assert_eq!(rib(&app, object).paths.len(), 1);
    }
}

// ---------------------------------------------------------------------------
// SLAB All: a slab in every closed bay in one command (F1).
// ---------------------------------------------------------------------------

/// Four dropped 30x70 beams on the centrelines of a `w` by `h` bay with its corner at the
/// origin; `w` and `h` are typed in the drawing's units.
fn draw_rect_bay(app: &mut OpenCADStudio, w: &str, h: &str) {
    let corners = [
        "0,0".to_owned(),
        format!("{w},0"),
        format!("{w},{h}"),
        format!("0,{h}"),
    ];
    for index in 0..4 {
        draw_beam(
            app,
            "30x70",
            "D",
            &[
                corners[index].as_str(),
                corners[(index + 1) % 4].as_str(),
            ],
        );
    }
}

/// `SLAB`, then the `All` keyword; the command waits at the type question.
fn begin_slab_all(app: &mut OpenCADStudio) {
    let _ = app.run_command_line("SLAB");
    type_line(app, "A");
}

/// SLAB All answered with `answer` (`""` is Auto), then Enter at the start prompt ends SLAB.
fn slab_all(app: &mut OpenCADStudio, answer: &str) {
    begin_slab_all(app);
    type_line(app, answer);
    type_line(app, "");
}

fn slab_type_of(record: &StructRecord) -> SlabType {
    match record {
        StructRecord::Object(StructKind::Slab { slab_type, .. }) => *slab_type,
        other => panic!("not a slab record: {other:?}"),
    }
}

fn slab_thickness_of(record: &StructRecord) -> f64 {
    match record {
        StructRecord::Object(StructKind::Slab { thickness_cm, .. }) => *thickness_cm,
        other => panic!("not a slab record: {other:?}"),
    }
}

fn option_pairs(app: &OpenCADStudio) -> Vec<(String, String)> {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|command| {
            command
                .options()
                .into_iter()
                .map(|option| (option.label, option.keyword))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn slab_all_runs_ribs_along_the_short_span_of_a_7_2_by_4_bay() {
    let mut app = fresh_app(6);
    draw_rect_bay(&mut app, "7.2", "4");
    slab_all(&mut app, "");
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 1);
    let (handle, poly, record) = &slabs[0];
    assert_corners(&corners(poly), &rect(0.0, 0.0, 7.2, 4.0));
    // 7.20 along X by 4.00 along Y: the short span is Y, so the ribs run along Y.
    assert_eq!(slab_type_of(record), SlabType::HollowY);
    assert_eq!(layer_of(&app, *handle), "STR Y-DIR");
    assert!(
        said(
            &app,
            "SLAB: 1 slabs created, 0 bays skipped (already have a slab)"
        ),
        "{:?}",
        history_texts(&app)
    );
    // The one-way ribs of this slab are a hollow block like any other: a rib hatch and a band.
    assert!(piece(&app, *handle, PieceKind::SolidBand).is_some());
}

#[test]
fn slab_all_turns_a_short_span_over_five_metres_two_way_and_five_exactly_stays_one_way() {
    // (width, height, the direction the rule gives)
    let cases = [
        ("6", "5", SlabType::HollowY),
        ("6", "5.01", SlabType::HollowXY),
        ("5", "6", SlabType::HollowX),
        ("5.01", "6", SlabType::HollowXY),
        ("5", "5", SlabType::HollowX),
        ("6", "6", SlabType::HollowXY),
        ("4", "7.2", SlabType::HollowX),
    ];
    for (w, h, expected) in cases {
        let mut app = fresh_app(6);
        draw_rect_bay(&mut app, w, h);
        slab_all(&mut app, "");
        let slabs = slab_objects(&app);
        assert_eq!(slabs.len(), 1, "{w} x {h}");
        assert_eq!(slab_type_of(&slabs[0].2), expected, "{w} x {h}");
    }
}

#[test]
fn slab_all_reads_a_millimetre_drawing_in_metres_for_the_rule() {
    // 7200 x 4000 mm is 7.20 x 4.00 m: one-way along Y. A 5010 mm short span is two-way.
    for (w, h, expected) in [
        ("7200", "4000", SlabType::HollowY),
        ("6000", "5010", SlabType::HollowXY),
        ("6000", "5000", SlabType::HollowY),
    ] {
        let mut app = fresh_app(4);
        draw_rect_bay(&mut app, w, h);
        slab_all(&mut app, "");
        let slabs = slab_objects(&app);
        assert_eq!(slabs.len(), 1, "{w} x {h}");
        assert_eq!(slab_type_of(&slabs[0].2), expected, "{w} x {h}");
    }
}

#[test]
fn slab_all_takes_an_l_shaped_bay_whole_and_gives_it_the_direction_of_its_box() {
    let mut app = fresh_app(6);
    let ring = ["0,0", "8,0", "8,2", "4,2", "4,4", "0,4", "0,0"];
    for pair in ring.windows(2) {
        draw_beam(&mut app, "30x70", "D", pair);
    }
    slab_all(&mut app, "");
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 1, "one slab for the L-shaped face");
    assert_corners(
        &corners(&slabs[0].1),
        &[
            (0.0, 0.0),
            (8.0, 0.0),
            (8.0, 2.0),
            (4.0, 2.0),
            (4.0, 4.0),
            (0.0, 4.0),
        ],
    );
    // The box is 8 x 4 m: the short span is Y, the ribs run along it.
    assert_eq!(slab_type_of(&slabs[0].2), SlabType::HollowY);
}

#[test]
fn slab_all_leaves_a_shaft_loop_alone_and_still_slabs_the_bay_around_it() {
    let mut app = fresh_app(6);
    draw_rect_bay(&mut app, "7.2", "4");
    // A closed loop of beams inside the bay, joined to nothing: a shaft.
    for pair in [
        ["3,1.5", "4,1.5"],
        ["4,1.5", "4,2.5"],
        ["4,2.5", "3,2.5"],
        ["3,2.5", "3,1.5"],
    ] {
        draw_beam(&mut app, "30x70", "D", &pair);
    }
    slab_all(&mut app, "");
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 1, "the shaft gets no slab of its own");
    assert_corners(&corners(&slabs[0].1), &rect(0.0, 0.0, 7.2, 4.0));
    assert!(
        said(
            &app,
            "SLAB: 1 slabs created, 0 bays skipped (already have a slab)"
        ),
        "{:?}",
        history_texts(&app)
    );
    assert!(
        said(
            &app,
            "1 closed loop of walls or beams joined to nothing (a shaft) got no slab of its own."
        ),
        "{:?}",
        history_texts(&app)
    );
}

#[test]
fn slab_all_skips_a_bay_that_already_holds_a_slab_and_says_how_many() {
    let mut app = fresh_app(6);
    draw_pick_frame(&mut app, false, false);
    pick_left_bay(&mut app);
    assert_eq!(slab_objects(&app).len(), 1);
    let left = slab_objects(&app)[0].0;

    slab_all(&mut app, "");
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 2, "the right bay got its slab");
    let right = slabs
        .iter()
        .find(|(handle, _, _)| *handle != left)
        .expect("a new slab");
    assert_corners(&corners(&right.1), &rect(6.0, 0.0, 12.0, 4.0));
    assert!(
        said(
            &app,
            "SLAB: 1 slabs created, 1 bays skipped (already have a slab)"
        ),
        "{:?}",
        history_texts(&app)
    );

    // Again: every bay holds a slab, so nothing is made and both are counted.
    let before = entity_count(&app);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "A");
    assert!(
        said(
            &app,
            "SLAB: 0 slabs created, 2 bays skipped (already have a slab)"
        ),
        "{:?}",
        history_texts(&app)
    );
    type_line(&mut app, "");
    assert_eq!(slab_objects(&app).len(), 2);
    assert_eq!(entity_count(&app), before);
}

#[test]
fn slab_all_makes_no_slab_inside_a_column_and_one_in_each_real_bay() {
    // A 6 x 4 bay with a "#" of four beams across it, the four crossings 40 cm apart: the
    // middle of the "#" is 40 x 40 cm, the footprint of a column drawn over it. The "#" cuts
    // the bay into nine cells.
    let draw_grid = |app: &mut OpenCADStudio| {
        draw_rect_bay(app, "6", "4");
        draw_beam(app, "30x70", "D", &["0,1.8", "6,1.8"]);
        draw_beam(app, "30x70", "D", &["0,2.2", "6,2.2"]);
        draw_beam(app, "30x70", "D", &["2.8,0", "2.8,4"]);
        draw_beam(app, "30x70", "D", &["3.2,0", "3.2,4"]);
    };
    // Whether a slab outline lies wholly within the column's footprint.
    let in_column = |poly: &LwPolyline| {
        corners(poly).iter().all(|&(x, y)| {
            (2.8 - 1e-9..=3.2 + 1e-9).contains(&x) && (1.8 - 1e-9..=2.2 + 1e-9).contains(&y)
        })
    };
    // Without a column the middle cell is a bay like the other eight (solid: the narrow
    // cells have no room for a band).
    let mut app = fresh_app(6);
    draw_grid(&mut app);
    slab_all(&mut app, "S");
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 9, "nine cells, no column");
    assert_eq!(slabs.iter().filter(|(_, poly, _)| in_column(poly)).count(), 1);

    // With the column over the middle, that cell is the column's interior: no slab there.
    let mut app = fresh_app(6);
    draw_grid(&mut app);
    add_column_at(&mut app, (2.8, 1.8), (3.2, 2.2));
    slab_all(&mut app, "S");
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 8, "the other eight cells");
    assert!(
        slabs.iter().all(|(_, poly, _)| !in_column(poly)),
        "no slab inside the column"
    );
}

#[test]
fn slab_all_solid_makes_solid_slabs_at_the_thickness_of_the_tool_and_leaves_the_tool_alone() {
    let mut app = fresh_app(6);
    draw_pick_frame(&mut app, false, false);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "TH");
    type_line(&mut app, "30");
    type_line(&mut app, "A");
    type_line(&mut app, "S");
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 2, "both bays");
    for (handle, _, record) in &slabs {
        assert_eq!(slab_type_of(record), SlabType::Solid);
        assert_eq!(slab_thickness_of(record), 30.0);
        assert_eq!(layer_of(&app, *handle), "STR SOLID 30");
    }
    // The type of the tool is as it was: its prompt still says X-DIR, and a boundary typed
    // next is a hollow X slab of the same thickness.
    assert!(prompt_of(&app).contains("X-DIR"), "{}", prompt_of(&app));
    for point in ["0,10", "6,10", "6,14", "0,14", ""] {
        type_line(&mut app, point);
    }
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 3);
    assert_eq!(slab_type_of(&slabs[2].2), SlabType::HollowX);
    assert_eq!(slab_thickness_of(&slabs[2].2), 30.0);
}

#[test]
fn slab_all_auto_gives_each_bay_its_own_direction_in_the_same_command() {
    // A 4 x 7.2 bay (X-DIR), a 7.2 x 4 bay (Y-DIR) and a 6 x 6 bay (XY-DIR) side by side.
    let mut app = fresh_app(6);
    let rects = [
        ((0.0, 0.0), (4.0, 7.2)),
        ((10.0, 0.0), (17.2, 4.0)),
        ((20.0, 0.0), (26.0, 6.0)),
    ];
    for ((x0, y0), (x1, y1)) in rects {
        let corners = [
            format!("{x0},{y0}"),
            format!("{x1},{y0}"),
            format!("{x1},{y1}"),
            format!("{x0},{y1}"),
        ];
        for index in 0..4 {
            draw_beam(
                &mut app,
                "30x70",
                "D",
                &[
                    corners[index].as_str(),
                    corners[(index + 1) % 4].as_str(),
                ],
            );
        }
    }
    slab_all(&mut app, "");
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 3);
    let type_at = |x: f64| {
        let (_, _, record) = slabs
            .iter()
            .find(|(_, poly, _)| {
                corners(poly)
                    .iter()
                    .map(|c| c.0)
                    .fold(f64::INFINITY, f64::min)
                    == x
            })
            .expect("a slab at that bay");
        slab_type_of(record)
    };
    assert_eq!(type_at(0.0), SlabType::HollowX);
    assert_eq!(type_at(10.0), SlabType::HollowY);
    assert_eq!(type_at(20.0), SlabType::HollowXY);
    assert!(
        said(
            &app,
            "SLAB: 3 slabs created, 0 bays skipped (already have a slab)"
        ),
        "{:?}",
        history_texts(&app)
    );
}

#[test]
fn slab_all_is_one_undo_step_and_one_redo_step() {
    let mut app = fresh_app(6);
    draw_pick_frame(&mut app, false, false);
    let before = entity_count(&app);
    slab_all(&mut app, "");
    assert_eq!(slab_objects(&app).len(), 2);
    assert!(entity_count(&app) > before);

    undo(&mut app);
    assert!(
        slab_objects(&app).is_empty(),
        "one undo takes every slab away"
    );
    assert_eq!(entity_count(&app), before, "and every piece of them");

    let _ = app.update(Message::Redo);
    assert_eq!(slab_objects(&app).len(), 2, "one redo brings them all back");
}

#[test]
fn slab_all_asks_auto_or_solid_and_shows_the_keyword() {
    let mut app = fresh_app(6);
    draw_rect_bay(&mut app, "7.2", "4");
    let _ = app.run_command_line("SLAB");
    assert!(
        prompt_of(&app).contains("[Type/Thickness/Topping/Band/Pick/All/Convert]"),
        "{}",
        prompt_of(&app)
    );
    assert!(
        option_pairs(&app).contains(&("All".to_owned(), "A".to_owned())),
        "{:?}",
        option_pairs(&app)
    );
    type_line(&mut app, "ALL");
    assert_eq!(prompt_of(&app), "Type [Auto/Solid] <Auto>:");
    assert_eq!(
        option_pairs(&app),
        vec![
            ("Auto".to_owned(), "A".to_owned()),
            ("Solid".to_owned(), "S".to_owned()),
        ]
    );
    // An answer that is neither is refused and the question stays.
    type_line(&mut app, "Q");
    assert!(
        prompt_of(&app).contains("Enter Auto or Solid."),
        "{}",
        prompt_of(&app)
    );
    assert!(
        prompt_of(&app).ends_with("Type [Auto/Solid] <Auto>:"),
        "{}",
        prompt_of(&app)
    );
    assert!(slab_objects(&app).is_empty());
    // Escape drops the question and makes nothing; the command is still at its start.
    let _ = app.feed_command(StepInput::Escape);
    assert!(slab_objects(&app).is_empty());
    assert!(
        prompt_of(&app).contains("Specify boundary point"),
        "{}",
        prompt_of(&app)
    );
    // The word AUTO answers it too.
    type_line(&mut app, "A");
    type_line(&mut app, "AUTO");
    assert_eq!(slab_objects(&app).len(), 1);
}

#[test]
fn slab_all_with_no_closed_bay_says_so_and_asks_nothing() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "A");
    assert!(
        prompt_of(&app)
            .contains("No closed region of beams, walls and columns is waiting for a slab."),
        "{}",
        prompt_of(&app)
    );
    assert!(
        prompt_of(&app).contains("Specify boundary point"),
        "{}",
        prompt_of(&app)
    );
    assert!(slab_objects(&app).is_empty());
}

#[test]
fn the_other_slab_keywords_and_the_boundary_path_are_as_they_were() {
    // Pick and a typed boundary still make the one slab they made.
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    pick_left_bay(&mut app);
    let (picked, poly) = the_slab(&app);
    assert_corners(&corners(&poly), &rect(0.0, 0.0, 6.0, 4.0));
    assert_eq!(
        slab_type_of(&slab_record(&app, picked).expect("the picked slab has a record")),
        SlabType::HollowX
    );
    undo(&mut app);
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let (_, typed) = the_slab(&app);
    assert_corners(&corners(&typed), &rect(0.0, 0.0, 6.0, 4.0));
}

#[test]
fn slab_all_after_pick_in_one_command_skips_the_picked_bay() {
    let mut app = fresh_app(6);
    draw_pick_frame(&mut app, false, false);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    type_line(&mut app, "3,2");
    assert_eq!(slab_objects(&app).len(), 1, "the picked bay got its slab");
    // Without leaving SLAB: All must see the slab just made.
    type_line(&mut app, "A");
    type_line(&mut app, "");
    type_line(&mut app, "");
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 2, "only the right bay is new, no slab twice");
    assert!(
        said(
            &app,
            "SLAB: 1 slabs created, 1 bays skipped (already have a slab)"
        ),
        "{:?}",
        history_texts(&app)
    );

    // Pick stays in Pick: one pick in each bay, then Enter, makes both slabs and ends SLAB.
    let mut app = fresh_app(6);
    draw_pick_frame(&mut app, false, false);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "P");
    type_line(&mut app, "3,2");
    type_line(&mut app, "9,2");
    type_line(&mut app, "");
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 2, "one slab in each picked bay");
    assert_corners(&corners(&slabs[0].1), &rect(0.0, 0.0, 6.0, 4.0));
    assert_corners(&corners(&slabs[1].1), &rect(6.0, 0.0, 12.0, 4.0));
    assert_eq!(active_name(&app), None, "Enter ends SLAB");
}

#[test]
fn slab_all_twice_in_one_command_makes_each_bay_once() {
    let mut app = fresh_app(6);
    draw_pick_frame(&mut app, false, false);
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "A");
    type_line(&mut app, "");
    assert_eq!(slab_objects(&app).len(), 2);
    let before = entity_count(&app);
    type_line(&mut app, "A");
    assert!(
        said(
            &app,
            "SLAB: 0 slabs created, 2 bays skipped (already have a slab)"
        ),
        "{:?}",
        history_texts(&app)
    );
    type_line(&mut app, "");
    assert_eq!(slab_objects(&app).len(), 2, "no bay is doubled");
    assert_eq!(entity_count(&app), before);
}

#[test]
fn slab_all_slabs_a_bay_with_a_free_column_at_its_centre() {
    let mut app = fresh_app(6);
    draw_rect_bay(&mut app, "6", "4");
    // No beam ends in this column, so the bay stays one whole face with the column at its middle.
    add_column_at(&mut app, (2.8, 1.8), (3.2, 2.2));
    slab_all(&mut app, "S");
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 1, "{:?}", history_texts(&app));
    assert_corners(&corners(&slabs[0].1), &rect(0.0, 0.0, 6.0, 4.0));
}

#[test]
fn slab_all_holds_its_summary_until_the_commit_has_gone_through() {
    use crate::command::{CadCommand, CmdResult};
    use crate::modules::structure::slab::{SlabCommand, SlabSettings};
    let mut app = fresh_app(6);
    draw_rect_bay(&mut app, "6", "4");
    let document = doc(&app).clone();
    let mut command = SlabCommand::begin(&document, SlabSettings::default()).expect("SLAB starts");
    assert!(matches!(
        command.on_text_input("A"),
        Some(CmdResult::NeedPoint)
    ));
    // The result carries the commit with no "created" line in front of it: the commit can
    // still be refused, and the command line must not claim slabs it did not make.
    match command.on_enter() {
        CmdResult::CommitStructural(commits) => assert_eq!(commits.len(), 1),
        CmdResult::Noted { note, .. } => panic!("said before the commit: {note}"),
        _ => panic!("expected the commit of the one slab"),
    }
    // A refused commit drops the line; it is never said.
    command.on_structural_refused(&document);
    assert_eq!(command.take_commit_note(), None);

    // A commit that goes through: the driver takes the line once it has.
    let mut command = SlabCommand::begin(&document, SlabSettings::default()).expect("SLAB starts");
    let _ = command.on_text_input("A");
    let _ = command.on_enter();
    assert_eq!(
        command.take_commit_note().as_deref(),
        Some("SLAB: 1 slabs created, 0 bays skipped (already have a slab)")
    );
    assert_eq!(command.take_commit_note(), None, "said once");
}

/// One text of a hollow mark as it stands in the drawing: its tag and value, its height and the
/// box its ink covers (corners, in drawing units).
struct MarkPart {
    tag: String,
    value: String,
    height: f64,
    min: DVec2,
    max: DVec2,
}

/// The centre and radius (drawing units) of the hollow mark of `object` and its three texts in the
/// order the block holds them.
fn hollow_parts(app: &OpenCADStudio, object: Handle) -> (DVec2, f64, Vec<MarkPart>) {
    let insert = hollow_mark(app, object);
    let radius = doc(app)
        .entities_in_block("SLAB-MARK-HOLLOW")
        .find_map(|entity| match entity {
            EntityType::Circle(circle) => Some(circle.radius),
            _ => None,
        })
        .expect("the circle")
        * insert.x_scale();
    let centre = DVec2::new(insert.insert_point.x, insert.insert_point.y);
    let parts = insert
        .attributes
        .iter()
        .map(|attribute| {
            let bounds = crate::entities::text_support::text_local_bounds(
                "Arial",
                &attribute.value,
                attribute.height as f32,
                attribute.width_factor as f32,
                0.0,
            )
            .expect("Arial metrics");
            let origin = DVec2::new(attribute.insertion_point.x, attribute.insertion_point.y);
            MarkPart {
                tag: attribute.tag.clone(),
                value: attribute.value.clone(),
                height: attribute.height,
                min: origin + DVec2::new(f64::from(bounds.ink_min[0]), f64::from(bounds.ink_min[1])),
                max: origin + DVec2::new(f64::from(bounds.ink_max[0]), f64::from(bounds.ink_max[1])),
            }
        })
        .collect();
    (centre, radius, parts)
}

/// The three texts of a hollow mark, each inside its own part of the circle: the total above the
/// horizontal diameter, the topping lower right and the rib depth lower left of the vertical radius,
/// each centred on the centroid of its part, clear of the lines and of the circle, the lower two of
/// one height and smaller than the upper one. `per_metre` is the drawing's units to a metre.
fn assert_three_parts(centre: DVec2, radius: f64, parts: &[MarkPart], per_metre: f64, what: &str) {
    assert_eq!(parts.len(), 3, "{what}");
    assert_eq!(
        parts.iter().map(|part| part.tag.as_str()).collect::<Vec<_>>(),
        ["SLAB", "TOPPING", "RIB"],
        "{what}"
    );
    let clearance = 0.02 * radius;
    let centroid = radius * 4.0 / (3.0 * std::f64::consts::PI);
    let centroids = [
        DVec2::new(0.0, centroid),
        DVec2::new(centroid, -centroid),
        DVec2::new(-centroid, -centroid),
    ];
    for (part, want) in parts.iter().zip(centroids) {
        let (low, high) = (part.min - centre, part.max - centre);
        let middle = (low + high) / 2.0;
        assert!(
            (middle - want).length() <= 0.05 * radius,
            "{what}: {} {} is centred at {middle:?}, the centroid of its part is {want:?}",
            part.tag,
            part.value
        );
        for corner in [low, DVec2::new(high.x, low.y), DVec2::new(low.x, high.y), high] {
            assert!(
                corner.length() <= 0.98 * radius,
                "{what}: {} {} reaches the circle at {corner:?} (radius {radius})",
                part.tag,
                part.value
            );
        }
        let inside = match part.tag.as_str() {
            "SLAB" => low.y >= clearance,
            "TOPPING" => low.x >= clearance && high.y <= -clearance,
            "RIB" => high.x <= -clearance && high.y <= -clearance,
            other => panic!("{other}"),
        };
        assert!(inside, "{what}: {} {} is not inside its part: {low:?} {high:?}", part.tag, part.value);
    }
    let (upper, right, left) = (parts[0].height, parts[1].height, parts[2].height);
    assert_eq!(right, left, "{what}: the lower texts are of one height");
    assert!(right > 0.0 && upper <= 0.151875 * per_metre * (1.0 + 1e-9), "{what}: {upper} {right}");
    assert!(
        right <= 0.7 * upper * (1.0 + 1e-9) && right >= 0.4 * upper,
        "{what}: the lower texts are the smaller ones: {right} against {upper}"
    );
}

/// A slab of `points` (in metres, scaled to the drawing's units) after the typed `options`.
fn draw_hollow_slab(app: &mut OpenCADStudio, per_metre: f64, options: &[&str]) {
    let _ = app.run_command_line("SLAB");
    for text in options {
        type_line(app, text);
    }
    for (x, y) in [(0.0, 0.0), (6.0, 0.0), (6.0, 4.0), (0.0, 4.0)] {
        type_line(app, &format!("{},{}", x * per_metre, y * per_metre));
    }
    type_line(app, ""); // Enter closes the boundary
    type_line(app, ""); // Enter at the prompt ends SLAB
}

#[test]
fn a_hollow_mark_is_the_circle_in_three_parts_for_x_y_and_xy_in_metres_centimetres_and_millimetres() {
    // A 32 cm slab with the default topping of 7 cm: 320 on top, 70 lower right, 250 lower left.
    for (insunits, per_metre) in [(6_i16, 1.0), (5, 100.0), (4, 1000.0)] {
        for slab_type in ["X", "Y", "XY"] {
            let what = format!("{slab_type} in units {insunits}");
            let mut app = fresh_app(insunits);
            draw_hollow_slab(&mut app, per_metre, &["T", slab_type, "TH", "32"]);
            let (object, _) = the_slab(&app);
            let insert = hollow_mark(&app, object);
            assert_eq!(insert.common.layer, "STR SLAB-MARK", "{what}");
            let tolerance = 1e-6 * per_metre;
            assert!((insert.insert_point.x - 3.0 * per_metre).abs() < tolerance, "{what}");
            assert!((insert.insert_point.y - 2.0 * per_metre).abs() < tolerance, "{what}");
            assert!((insert.x_scale() - 0.08505 * per_metre).abs() < 1e-9 * per_metre, "{what}");
            let (centre, radius, parts) = hollow_parts(&app, object);
            assert!((radius - 3.1676931331219946 * 0.08505 * per_metre).abs() < 1e-9 * per_metre);
            let texts: Vec<_> = parts.iter().map(|part| part.value.as_str()).collect();
            assert_eq!(texts, ["320", "70", "250"], "{what}");
            assert_three_parts(centre, radius, &parts, per_metre, &what);
            assert_eq!(
                mark(&app, object).value,
                "320",
                "the total thickness is the slab's own text"
            );
            // The record carries the topping and the mark is the same as the one regenerated from it.
            assert!(
                matches!(
                    slab_record(&app, object),
                    Some(StructRecord::Object(StructKind::Slab { topping_cm, thickness_cm, .. }))
                        if topping_cm == 7.0 && thickness_cm == 32.0
                ),
                "{what}"
            );
            assert_hollow_mark_definition(doc(&app));
        }
    }
}

#[test]
fn the_three_texts_of_a_hollow_mark_stay_in_their_parts_for_any_thickness_and_topping() {
    // (thickness cm, topping cm, total mm, topping mm, rib depth mm): two, three and four digits.
    for (thickness, topping, total, top, rib) in [
        ("12", "7", "120", "70", "50"),
        ("25", "7", "250", "70", "180"),
        ("20", "12", "200", "120", "80"),
        ("40", "10", "400", "100", "300"),
        ("30", "29.9", "300", "299", "1"),
        ("100", "7", "1000", "70", "930"),
        ("24.5", "0.1", "245", "1", "244"),
    ] {
        let what = format!("{thickness}/{topping}");
        let mut app = fresh_app(6);
        draw_hollow_slab(&mut app, 1.0, &["TH", thickness, "TO", topping]);
        let (object, _) = the_slab(&app);
        let (centre, radius, parts) = hollow_parts(&app, object);
        let texts: Vec<_> = parts.iter().map(|part| part.value.as_str()).collect();
        assert_eq!(texts, [total, top, rib], "{what}");
        assert_three_parts(centre, radius, &parts, 1.0, &what);
        // The rib depth is not stored: the record has the thickness and the topping only.
        assert!(
            matches!(
                slab_record(&app, object),
                Some(StructRecord::Object(StructKind::Slab { thickness_cm, topping_cm, .. }))
                    if thickness_cm == thickness.parse::<f64>().unwrap()
                        && topping_cm == topping.parse::<f64>().unwrap()
            ),
            "{what}"
        );
    }
}

#[test]
fn a_solid_or_flat_mark_stays_the_one_circle_with_one_text_and_the_total_thickness() {
    for (slab_type, thickness, text) in [("SOLID", "15", "150"), ("FLAT", "22", "220")] {
        let mut app = fresh_app(6);
        draw_hollow_slab(&mut app, 1.0, &["T", slab_type, "TH", thickness]);
        let (object, _) = the_slab(&app);
        assert_eq!(mark(&app, object).value, text);
        match piece(&app, object, PieceKind::SlabMark) {
            Some(EntityType::Insert(insert)) => {
                assert_eq!(insert.block_name, "SLAB-MARK", "{slab_type}");
                assert_eq!(insert.attributes.len(), 1, "{slab_type}");
            }
            other => panic!("{slab_type}: {other:?}"),
        }
        assert!(!doc(&app).block_records.contains("SLAB-MARK-HOLLOW"), "{slab_type}");
        assert_mark_definition(doc(&app));
    }
}

#[test]
fn the_topping_option_is_the_hollow_slabs_and_is_held_under_the_thickness() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("SLAB");
    assert!(prompt_of(&app).starts_with("Slab X-DIR 25."), "{}", prompt_of(&app));
    assert!(
        prompt_of(&app).contains("[Type/Thickness/Topping/Band/Pick/All/Convert]"),
        "{}",
        prompt_of(&app)
    );
    assert!(option_pairs(&app).contains(&("Topping".to_owned(), "TO".to_owned())));
    type_line(&mut app, "TO");
    assert_eq!(prompt_of(&app), "Enter topping thickness in cm <7>:");
    type_line(&mut app, "10");
    assert!(prompt_of(&app).starts_with("Slab X-DIR 25."), "{}", prompt_of(&app));
    // A topping not under the thickness, not over 0 or not a number is refused with its reason, in
    // the error line the palette footer reads, and the prompt keeps asking for it.
    type_line(&mut app, "TO");
    assert_eq!(prompt_of(&app), "Enter topping thickness in cm <10>:");
    for (text, reason) in [
        ("25", "must be less than the slab thickness 25 cm"),
        ("30", "must be less than the slab thickness 25 cm"),
        ("0", "more than 0"),
        ("-4", "more than 0"),
        ("abc", "must be a number"),
    ] {
        type_line(&mut app, text);
        assert!(
            history_texts(&app).iter().rev().take(3).any(|line| line.contains(reason)),
            "{text}: {:?}",
            history_texts(&app)
        );
        assert_eq!(prompt_of(&app), "Enter topping thickness in cm <10>:", "{text}");
    }
    type_line(&mut app, "24.9");
    type_line(&mut app, "TO");
    assert_eq!(prompt_of(&app), "Enter topping thickness in cm <24.9>:");
    type_line(&mut app, "10");
    // A thickness not over the topping is refused and the thickness stays.
    type_line(&mut app, "TH");
    type_line(&mut app, "10");
    assert!(
        history_texts(&app).iter().rev().take(3).any(|line| line.contains("must be less than the slab thickness 10 cm")),
        "{:?}",
        history_texts(&app)
    );
    assert_eq!(prompt_of(&app), "Enter thickness in cm <25>:");
    type_line(&mut app, "12");
    assert!(prompt_of(&app).starts_with("Slab X-DIR 12."), "{}", prompt_of(&app));
    // A solid slab has no topping: no option, and the keyword is refused with the reason.
    type_line(&mut app, "T");
    type_line(&mut app, "SOLID");
    assert!(
        prompt_of(&app).contains("[Type/Thickness/Band/Pick/All/Convert]"),
        "{}",
        prompt_of(&app)
    );
    assert!(!option_pairs(&app).iter().any(|(label, _)| label == "Topping"));
    type_line(&mut app, "TO");
    assert!(
        history_texts(&app).iter().rev().take(3).any(|line| line.contains("Topping applies to hollow slabs")),
        "{:?}",
        history_texts(&app)
    );
    // The topping the tool kept (10 cm) is not under a thinner solid slab: back to a hollow type is
    // refused with the reason and the type stays.
    type_line(&mut app, "TH");
    type_line(&mut app, "8");
    type_line(&mut app, "T");
    type_line(&mut app, "XY");
    assert!(
        history_texts(&app).iter().rev().take(3).any(|line| line.contains("must be less than the slab thickness 8 cm")),
        "{:?}",
        history_texts(&app)
    );
    type_line(&mut app, "SOLID");
    assert!(prompt_of(&app).starts_with("Slab Solid 8."), "{}", prompt_of(&app));
    type_line(&mut app, "TH");
    type_line(&mut app, "30");
    type_line(&mut app, "T");
    type_line(&mut app, "XY");
    assert!(prompt_of(&app).starts_with("Slab XY-DIR 30."), "{}", prompt_of(&app));
    type_line(&mut app, "TO");
    assert_eq!(prompt_of(&app), "Enter topping thickness in cm <10>:");
}

#[test]
fn the_topping_is_stored_with_the_slab_and_the_one_last_used_stays_for_the_next() {
    let mut app = fresh_app(6);
    draw_hollow_slab(&mut app, 1.0, &["TH", "32", "TO", "12"]);
    let (object, _) = the_slab(&app);
    assert!(matches!(
        slab_record(&app, object),
        Some(StructRecord::Object(StructKind::Slab { thickness_cm, topping_cm, .. }))
            if thickness_cm == 32.0 && topping_cm == 12.0
    ));
    let texts: Vec<_> = hollow_parts(&app, object).2.into_iter().map(|part| part.value).collect();
    assert_eq!(texts, ["320", "120", "200"]);
    // The next SLAB starts with it, and the slab it draws has it.
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "TO");
    assert_eq!(prompt_of(&app), "Enter topping thickness in cm <12>:");
    type_line(&mut app, "12");
    for point in ["8,0", "12,0", "12,4", "8,4"] {
        type_line(&mut app, point);
    }
    type_line(&mut app, "");
    type_line(&mut app, "");
    let slabs = slab_objects(&app);
    assert_eq!(slabs.len(), 2);
    for (object, _, record) in slabs {
        assert!(
            matches!(
                record,
                StructRecord::Object(StructKind::Slab { topping_cm, .. }) if topping_cm == 12.0
            ),
            "{record:?}"
        );
        let texts: Vec<_> = hollow_parts(&app, object).2.into_iter().map(|part| part.value).collect();
        assert_eq!(texts, ["320", "120", "200"]);
    }
}

/// A slab's pick area (PieceKind::SlabArea): a solid, unassociated hatch under the whole outline with the
/// openings as islands, on its own layer that does not plot, drawn about 90 percent transparent.
#[test]
fn a_slab_has_a_faint_pick_area_over_its_outline_with_the_openings_as_islands() {
    let mut app = fresh_app(6);
    opening(&mut app, "2.5,1.5", "3.5,2.5");
    draw_slab(&mut app, &["0,0", "6,0", "6,4", "0,4"]);
    let object = the_slab(&app).0;
    let areas: Vec<_> = pieces_of(&app, object)
        .into_iter()
        .filter(|(part, _)| *part == PieceKind::SlabArea)
        .collect();
    assert_eq!(areas.len(), 1, "one pick area for the slab");
    let EntityType::Hatch(area) = &areas[0].1 else {
        panic!("the pick area is a hatch");
    };
    assert_eq!(area.common.layer, "STR SLAB AREA");
    assert!(area.is_solid);
    assert!(!area.is_associative, "it is bound to no outline: moving the slab regenerates it");
    assert_eq!(
        area.common.transparency,
        codec::types::Transparency::from_percent(crate::structural::SLAB_AREA_TRANSPARENCY)
    );
    // The outline and the opening as its island.
    assert_eq!(area.paths.len(), 2);
    let layer = doc(&app).layers.get("STR SLAB AREA").expect("the area layer");
    assert!(!layer.is_plottable, "the pick area never plots");
}

/// Selecting only the pick area acts as selecting the slab: an edit in the properties changes the slab.
#[test]
fn an_edit_with_only_the_pick_area_selected_changes_its_slab() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("SLAB");
    for text in ["T", "Solid", "0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    let object = the_slab(&app).0;
    let area = piece_handle(&app, object, PieceKind::SlabArea).expect("the pick area");
    select(&mut app, area);
    type_in(&mut app, "struct_thickness", "20");
    let Some(StructRecord::Object(StructKind::Slab { thickness_cm, .. })) = slab_record(&app, object) else {
        panic!("the slab keeps its record");
    };
    assert_eq!(thickness_cm, 20.0);
    assert_eq!(mark(&app, object).value, "200");
    assert!(
        piece_handle(&app, object, PieceKind::SlabArea).is_some(),
        "the slab has its pick area again after the edit"
    );
}
