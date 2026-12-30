//! Plotting repeated INSERTs through their records (PF1-015 E, F1).
//!
//! Each test runs the real plot owner (`plot_scene_content`) and the real writers
//! (`plot_pdf_bytes`, `render_plot_preview`) on a Model or a paper layout of one block placed
//! at survey coordinates, with rotated, mirrored and scaled INSERTs. The copy path is the same
//! owner with the records switched off, which gives every wire as an owned copy.

use std::sync::Arc;

use super::file::{plot_model_items, plot_scene_content, plot_scene_content_with};
use super::plot_preview::render_plot_preview;
use crate::io::pdf_export::{
    plot_pdf_bytes, PdfPageInput, PdfPlotOptions, PlotContent, PlotWireItem,
};
use crate::scene::model::instance_record::{
    reset_wires_live_peak, wires_live_peak, wires_materialised,
};
use crate::scene::record_candidate_tests::{
    add_slab_block, grid_placements, insert_at, Placement, SURVEY,
};
use crate::scene::Scene;
use codec::entities::{Text, Viewport};
use codec::types::Vector3;
use codec::EntityType;

/// A Model holding one INSERT of block `block` per placement.
fn repeated_scene(block: &str, placements: &[Placement]) -> Scene {
    repeated_scene_with(block, placements, false)
}

/// As `repeated_scene`; with `poisoned`, every INSERT member's flat slot holds a NaN wire, so the
/// plot can read the members only through their records (PF1-015 b4.8).
fn repeated_scene_with(block: &str, placements: &[Placement], poisoned: bool) -> Scene {
    let mut scene = Scene::new();
    scene.keep_record_copies_for_test(!poisoned);
    let block_handle = add_slab_block(&mut scene, block);
    if block == "TAGGED" {
        // A text entity inside the block, so the copies carry text runs and glyphs.
        let mut text = EntityType::Text(
            Text::with_value("TAG-07", Vector3::new(0.3, 0.9, 0.0)).with_height(0.25),
        );
        text.common_mut().owner_handle = block_handle;
        scene
            .document
            .add_entity(text)
            .expect("the text joins the block");
    }
    let inserts = placements
        .iter()
        .map(|&placement| insert_at(block, placement))
        .collect();
    scene.add_entities(inserts);
    scene
}

/// A paper layout (`Layout1` of the bundled fixture) that shows the INSERTs of `block`, which
/// stand on the Model at survey coordinates. Two viewports show them: one twisted and one
/// zoomed in, so each projects the copies with its own view.
fn paper_scene(block: &str, placements: &[Placement]) -> Scene {
    let mut scene = Scene::new();
    scene.document = crate::io::load_bytes(
        "embedded-image-print.dxf",
        include_bytes!("../../../tests/fixtures/embedded-image-print.dxf").to_vec(),
    )
    .expect("fixture DXF with a Layout1");
    scene.set_current_layout("Model".into());
    add_slab_block(&mut scene, block);
    let inserts = placements
        .iter()
        .map(|&placement| insert_at(block, placement))
        .collect();
    scene.add_entities(inserts);

    scene.set_current_layout("Layout1".into());
    let view_center = Vector3::new(SURVEY[0] + 35.0, SURVEY[1] + 1.0, SURVEY[2]);
    let mut twisted = Viewport::new();
    twisted.center = Vector3::new(100.0, 120.0, 0.0);
    twisted.width = 150.0;
    twisted.height = 100.0;
    twisted.view_height = 120.0;
    twisted.view_center = view_center;
    twisted.twist_angle = 0.5;
    twisted.id = 2;
    twisted.status.is_on = true;
    scene.add_entity(EntityType::Viewport(twisted));

    let mut zoomed = Viewport::new();
    zoomed.center = Vector3::new(230.0, 120.0, 0.0);
    zoomed.width = 100.0;
    zoomed.height = 60.0;
    zoomed.view_height = 40.0;
    zoomed.view_center = view_center;
    zoomed.id = 3;
    zoomed.status.is_on = true;
    scene.add_entity(EntityType::Viewport(zoomed));
    scene
}

/// The sheet the Plot dialog writes for `content`: a landscape A4 page with the survey
/// origin moved to the sheet's corner.
fn model_page(content: PlotContent) -> PdfPageInput {
    PdfPageInput {
        content,
        paper_w: 297.0,
        paper_h: 210.0,
        offset_x: -SURVEY[0] + 5.0,
        offset_y: -SURVEY[1] + 5.0,
        rotation_deg: 0,
        scale: 1.0,
        clip: None,
        options: PdfPlotOptions::default(),
        plot_style: None,
        stamp: Default::default(),
    }
}

/// The sheet of a paper layout: its content is already in paper units, so it is not moved.
fn paper_page(content: PlotContent) -> PdfPageInput {
    PdfPageInput {
        offset_x: 0.0,
        offset_y: 0.0,
        ..model_page(content)
    }
}

/// The same Model plot content with every wire owned: the copy path the records replace.
fn copy_path_content(scene: &Scene, records: &PlotContent) -> PlotContent {
    let mut copy = records.clone();
    copy.wires = Arc::new(plot_model_items(scene, None, true, false));
    copy
}

fn instance_count(content: &PlotContent) -> usize {
    content
        .wires
        .iter()
        .filter(|wire| matches!(wire, PlotWireItem::Instance(_)))
        .count()
}

/// The PDF with the document stamps masked: the trailer's `/ID` pair and `D:` date strings
/// (`D:YYYYMMDDhhmmss`). Nothing else is changed, so content streams are compared as written.
fn mask_document_stamps(pdf: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pdf.len());
    let mut i = 0;
    while i < pdf.len() {
        if pdf[i..].starts_with(b"/ID[") {
            if let Some(close) = pdf[i..].iter().position(|&byte| byte == b']') {
                out.extend_from_slice(b"/ID[]");
                i += close + 1;
                continue;
            }
        }
        let is_date = pdf[i..].starts_with(b"D:")
            && pdf.len() >= i + 16
            && pdf[i + 2..i + 16].iter().all(u8::is_ascii_digit);
        if is_date {
            out.extend_from_slice(b"D:#");
            i += 16;
            continue;
        }
        out.push(pdf[i]);
        i += 1;
    }
    out
}

/// Checks that the page built from `records` writes the same PDF and raster as the page built
/// from `copy`, the copy path's content.
fn assert_same_plot(
    records: PlotContent,
    copy: PlotContent,
    page: fn(PlotContent) -> PdfPageInput,
) {
    assert_eq!(copy.wires.len(), records.wires.len());
    let page_records = page(records);
    let page_copy = page(copy);

    let (pdf_records, _) = plot_pdf_bytes(std::slice::from_ref(&page_records), None)
        .expect("the record plot writes a PDF");
    let (pdf_copy, _) =
        plot_pdf_bytes(std::slice::from_ref(&page_copy), None).expect("the copy plot writes a PDF");
    // The writer draws the trailer's /ID at random and stamps dates, per document, so two
    // plots of the same page differ in those fields alone. Everything else is compared as written.
    let (pdf_again, _) = plot_pdf_bytes(std::slice::from_ref(&page_records), None)
        .expect("the record plot writes a PDF again");
    let masked_records = mask_document_stamps(&pdf_records);
    assert!(
        masked_records == mask_document_stamps(&pdf_again),
        "the writer is deterministic apart from the document stamps"
    );
    assert!(
        masked_records == mask_document_stamps(&pdf_copy),
        "the PDF from records is byte-identical to the copy path's PDF apart from the document stamps"
    );

    let raster_records = render_plot_preview(&page_records, None).expect("raster of records");
    let raster_copy = render_plot_preview(&page_copy, None).expect("raster of copies");
    assert_eq!(raster_records.width_px, raster_copy.width_px);
    assert_eq!(raster_records.height_px, raster_copy.height_px);
    let inked = raster_records
        .rgba
        .chunks_exact(4)
        .filter(|pixel| pixel[..3] != [255, 255, 255])
        .count();
    assert!(inked > 0, "the raster shows the block's ink");
    assert!(
        raster_records.rgba == raster_copy.rgba,
        "the raster from records has the same pixels as the copy path's raster"
    );
}

/// Plots the Model of `scene` through its records and through the copy path, and checks the
/// PDF bytes and the raster pixels are the same.
fn assert_records_plot_like_the_copy_path(scene: &Scene, inserts: usize) {
    let records = plot_scene_content(scene, false, None);
    assert!(!records.wires.is_empty(), "the block draws wires");
    assert_eq!(
        instance_count(&records),
        inserts,
        "every copy of the repeated block is read from its record"
    );
    assert!(
        records
            .wires
            .iter()
            .filter(|wire| matches!(wire, PlotWireItem::Owned(_)))
            .all(|wire| wire.wire().render_instance.is_none()),
        "the owned wires are the INSERTs' own extras, not copies of the block"
    );
    let copy = copy_path_content(scene, &records);
    assert_same_plot(records, copy, model_page);
}

/// A poisoned Model plots the same PDF bytes and pixels as the plain Model's copy path: each
/// INSERT copy is read through its record, and no flat member slot is read (PF1-015 b4.8).
#[test]
fn a_poisoned_model_plots_like_the_plain_model_copy_path() {
    let placements = grid_placements(24);
    let plain = repeated_scene("SLAB", &placements);
    let poisoned = repeated_scene_with("SLAB", &placements, true);
    let plain_records = plot_scene_content(&plain, false, None);
    let plain_copy = copy_path_content(&plain, &plain_records);
    let poisoned_records = plot_scene_content(&poisoned, false, None);
    assert_eq!(instance_count(&poisoned_records), placements.len());
    assert_same_plot(poisoned_records, plain_copy, model_page);
}

#[test]
fn repeated_blocks_plot_the_same_pdf_bytes_and_pixels_as_the_copy_path() {
    let placements = grid_placements(24);
    let scene = repeated_scene("SLAB", &placements);
    // One outline wire per INSERT.
    assert_records_plot_like_the_copy_path(&scene, placements.len());
}

#[test]
fn repeated_blocks_with_text_plot_the_same_pdf_bytes_and_pixels_as_the_copy_path() {
    let placements = grid_placements(24);
    let scene = repeated_scene("TAGGED", &placements);
    // The outline and the text wire of each INSERT: two record copies per INSERT.
    assert_records_plot_like_the_copy_path(&scene, 2 * placements.len());
}

#[test]
fn plotting_repeated_blocks_holds_one_copy_at_a_time() {
    let placements = grid_placements(24);
    let scene = repeated_scene("TAGGED", &placements);
    let records = plot_scene_content(&scene, false, None);
    let instances = instance_count(&records);
    assert!(instances > 0, "the repeated block plots through records");
    let page = model_page(records);

    let before = wires_materialised();
    reset_wires_live_peak();
    let (bytes, _) =
        plot_pdf_bytes(std::slice::from_ref(&page), None).expect("the record plot writes a PDF");
    let built = wires_materialised() - before;
    let peak = wires_live_peak();

    assert!(!bytes.is_empty());
    assert!(
        built >= instances,
        "each instance is built when the writer reaches it: {built} built for {instances}"
    );
    assert_eq!(
        peak, 1,
        "the writer holds one built copy at a time, not the whole block"
    );
}

/// The paper viewports of a layout show repeated INSERTs by projecting their records (PF1-015
/// F1): the plot writes the same PDF and raster as the copy path, one copy alive at a time.
#[test]
fn paper_viewports_plot_the_same_pdf_bytes_and_pixels_as_the_copy_path() {
    let placements = grid_placements(24);
    let scene = paper_scene("SLAB", &placements);

    reset_wires_live_peak();
    let records = plot_scene_content(&scene, false, None);
    assert!(
        wires_live_peak() <= 1,
        "the plot items are built one copy at a time, not all at once"
    );
    let copy = plot_scene_content_with(&scene, false, None, false);
    assert_eq!(
        instance_count(&copy),
        0,
        "the copy path holds no record items"
    );
    let instances = instance_count(&records);
    assert!(
        instances > placements.len(),
        "both viewports read the INSERTs from their records, {instances} instances"
    );
    assert_same_plot(records, copy, paper_page);
}

/// The paper display reads the same records as the paper plot: its projected wires are the
/// plot's wires, geometry for geometry, and a window of them is built one copy at a time.
#[test]
fn paper_display_reads_the_records_the_plot_reads() {
    let placements = grid_placements(24);
    let scene = paper_scene("SLAB", &placements);

    let plotted: Vec<_> = scene
        .plot_wire_groups(None)
        .1
        .into_iter()
        .filter(|wire| wire.plot_visible)
        .collect();
    assert!(!plotted.is_empty(), "the viewports show the INSERTs");

    let before = wires_materialised();
    reset_wires_live_peak();
    let display = scene.entity_wires();
    let displayed: Vec<&crate::scene::model::wire_model::WireModel> = display
        .ordinary()
        .iter()
        .filter(|wire| wire.plot_viewport.is_some() && wire.plot_visible)
        .collect();
    assert!(
        wires_materialised() > before,
        "the display builds the copies from their records"
    );
    assert_eq!(wires_live_peak(), 1, "one copy alive at a time on the display");
    assert_eq!(displayed.len(), plotted.len());
    // Bit patterns, so a NaN break between two strokes compares equal to itself.
    let bits = |points: &[[f32; 3]]| -> Vec<[u32; 3]> {
        points
            .iter()
            .map(|p| p.map(f32::to_bits))
            .collect()
    };
    for (shown, plot) in displayed.iter().zip(&plotted) {
        assert_eq!(shown.name, plot.name);
        assert_eq!(
            bits(&shown.points),
            bits(&plot.points),
            "{} projects to the same points",
            shown.name
        );
        assert_eq!(shown.aabb, plot.aabb, "{} has the same paper extents", shown.name);
    }
}

/// An R14 drawing's layers read back plottable (PF1-015 R14), so the Model plot keeps every
/// wire of the drawing: none is dropped by the plot's own filters.
#[test]
fn every_wire_of_an_r14_drawing_stays_plottable() {
    let bytes = crate::io::pre_r2000_layer_plot_tests::r14_bytes_with_layer_lines();
    let mut scene = Scene::new();
    scene.document = crate::io::load_bytes("r14.dwg", bytes).expect("load R14 DWG");
    let wires = scene.entity_wires();
    assert!(!wires.is_empty(), "the R14 drawing tessellated to no wires");
    let dropped = wires.iter().filter(|wire| !wire.metadata().plot_visible).count();
    assert_eq!(
        dropped,
        0,
        "{dropped} of {} wires would be dropped from the plot",
        wires.len()
    );
    let plot = plot_scene_content(&scene, false, None);
    assert_eq!(
        plot.wires.len(),
        wires.len(),
        "the Model plot keeps every wire of the R14 drawing"
    );
}

/// The handles of the INSERTs of `scene`, in drawing order.
fn insert_handles(scene: &Scene) -> Vec<codec::Handle> {
    scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Insert(insert) => Some(insert.common.handle),
            _ => None,
        })
        .collect()
}

/// Moves the fourth INSERT of `scene` and erases the tenth, through the scene's own owners.
fn move_and_erase_inserts(scene: &mut Scene) {
    let handles = insert_handles(scene);
    scene.transform_entities(
        &[handles[3]],
        &crate::command::EntityTransform::Translate(glam::DVec3::new(5.0, -7.0, 0.0)),
    );
    scene.erase_entities(&[handles[9]]);
}

/// The drawing workflow at survey coordinates (PF1-015 c): an INSERT array is placed, one
/// INSERT is moved and another erased. The Model and the paper plot then write the copy
/// path's PDF bytes and pixels, and the paper viewports still read their INSERTs from records.
#[test]
fn an_insert_array_moved_and_erased_at_survey_coordinates_plots_like_the_copy_path() {
    let placements = grid_placements(24);
    let mut model = repeated_scene("SLAB", &placements);
    move_and_erase_inserts(&mut model);
    assert_records_plot_like_the_copy_path(&model, placements.len() - 1);

    let mut paper = paper_scene("SLAB", &placements);
    move_and_erase_inserts(&mut paper);
    let records = plot_scene_content(&paper, false, None);
    assert!(
        instance_count(&records) > 0,
        "the paper viewports read their INSERTs from records"
    );
    let copy = plot_scene_content_with(&paper, false, None, false);
    assert_same_plot(records, copy, paper_page);
}
