//! AutoCAD's persisted MLINE breaks and single-line text starts (AC2-FX).

use codec::entities::attribute_definition::{HorizontalAlignment as AHA, VerticalAlignment as AVA};
use codec::entities::text::{TextHorizontalAlignment as HA, TextVerticalAlignment as VA};
use codec::entities::{AttributeDefinition, AttributeEntity, Insert, MLine, Text};
use codec::tables::{BlockRecord, TextStyle};
use codec::types::Vector3;
use codec::xdata::XDataValue;
use codec::{CadDocument, DxfVersion, EntityType, Handle};

use crate::app::{Message, OpenCADStudio};
use crate::entities::text_start::{store_text_starts_for_save, text_start};
use crate::entities::text_support::resolve_text_style;
use crate::scene::text::font_face::Face;
use crate::structural::{BeamKind, StructKind, StructRecord, APP_NAME};

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = 6;
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app
}

fn type_line(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_owned()));
    let _ = app.update(Message::CommandSubmit);
}

fn frame() -> OpenCADStudio {
    let mut app = fresh_app();
    for centre in ["0,0", "6,0", "6,4", "0,4", "12,0", "12,4"] {
        let _ = app.run_command_line("COLUMN");
        for text in ["30x50", "S", "Continuous", "A", "0", centre, ""] {
            type_line(&mut app, text);
        }
    }
    for (a, b) in [
        ("0,0", "6,0"),
        ("6,0", "12,0"),
        ("0,4", "6,4"),
        ("6,4", "12,4"),
        ("0,0", "0,4"),
        ("6,0", "6,4"),
        ("12,0", "12,4"),
    ] {
        let _ = app.run_command_line("BEAM");
        for text in ["30x70", "K", "D", "J", "Zero", a, b, "", ""] {
            type_line(&mut app, text);
        }
    }
    let _ = app.run_command_line("SLAB");
    for text in ["T", "X", "TH", "25", "0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(&mut app, text);
    }
    app
}

fn assert_point(actual: Vector3, expected: Vector3, tolerance: f64) {
    for (actual, expected) in [actual.x, actual.y, actual.z]
        .into_iter()
        .zip([expected.x, expected.y, expected.z])
    {
        assert!(
            (actual - expected).abs() <= tolerance,
            "{actual} != {expected}"
        );
    }
}

fn assert_beam_faces(doc: &CadDocument) {
    let beams: Vec<_> = doc
        .entities()
        .filter_map(|entity| match entity {
            EntityType::MLine(mline) => Some(mline),
            _ => None,
        })
        .collect();
    assert_eq!(beams.len(), 7);
    for beam in beams {
        assert_eq!(beam.vertices.len(), 2);
        let a = beam.vertices[0].position;
        let b = beam.vertices[1].position;
        let lines = crate::entities::mline::mline_lines(beam, doc);
        assert_eq!(lines.len(), 2);
        // Column half width = 0.30/2 = 0.15 m, half depth = 0.50/2 = 0.25 m.
        // Beam edges are 0.30/2 = 0.15 m either side of the centreline.
        for line in lines {
            assert_eq!(line.points.len(), 2);
            let start = Vector3::new(line.points[0][0], line.points[0][1], line.points[0][2]);
            let end = Vector3::new(line.points[1][0], line.points[1][1], line.points[1][2]);
            if a.y == b.y {
                assert!(((start.y - a.y).abs() - 0.15).abs() <= 1e-9);
                assert_point(start, Vector3::new(a.x + 0.15, start.y, a.z), 1e-9);
                assert_point(end, Vector3::new(b.x - 0.15, start.y, b.z), 1e-9);
            } else {
                assert!(((start.x - a.x).abs() - 0.15).abs() <= 1e-9);
                assert_point(start, Vector3::new(start.x, a.y + 0.25, a.z), 1e-9);
                assert_point(end, Vector3::new(start.x, b.y - 0.25, b.z), 1e-9);
            }
        }
        if a == Vector3::new(6.0, 4.0, 0.0) && b == Vector3::new(12.0, 4.0, 0.0) {
            for element in &beam.vertices[0].segments {
                assert_eq!(element.parameters.len(), 3);
                assert!((element.parameters[1] - 0.15).abs() <= 1e-9);
                // Segment length 12 - 6 = 6; far column face is 6 - 0.15 = 5.85.
                assert!((element.parameters[2] - 5.85).abs() <= 1e-9);
            }
        }
    }
}

#[test]
fn beam_ends_meet_the_column_face_frame() {
    let app = frame();
    assert_beam_faces(&app.tabs[app.active_tab].scene.document);
}

#[test]
fn beam_ends_meet_the_column_face_after_dwg_and_dxf() {
    let app = frame();
    let doc = &app.tabs[app.active_tab].scene.document;
    for ext in ["dwg", "dxf"] {
        let bytes = crate::io::save_to_bytes(doc, ext, DxfVersion::AC1032).expect("save frame");
        let loaded = crate::io::load_bytes(&format!("frame.{ext}"), bytes).expect("load frame");
        assert_beam_faces(&loaded);
    }
}

#[test]
fn slab_mark_is_saved_where_autocad_puts_it() {
    let app = frame();
    let doc = &app.tabs[app.active_tab].scene.document;
    // The frame's slab is hollow X of 25 cm under the 7 cm topping: its mark is the circle in three
    // parts, each text centred on the centroid of its part, `c` from the circle's centre either way.
    let c = 3.1676931331219946 * 0.08505 * 4.0 / (3.0 * std::f64::consts::PI);
    let check = |doc: &CadDocument| {
        let mark = doc
            .entities()
            .find_map(|entity| match entity {
                EntityType::Insert(insert) if insert.block_name == "SLAB-MARK-HOLLOW" => Some(insert),
                _ => None,
            })
            .expect("the frame slab mark");
        assert_eq!(mark.attributes.len(), 3);
        for (attribute, (tag, value, x, y)) in mark.attributes.iter().zip([
            ("SLAB", "250", 3.0, 2.0 + c),
            ("TOPPING", "70", 3.0 + c, 2.0 - c),
            ("RIB", "180", 3.0 - c, 2.0 - c),
        ]) {
            assert_eq!(attribute.tag, tag);
            assert_eq!(attribute.value, value, "{tag}");
            assert_point(attribute.alignment_point, Vector3::new(x, y, 0.0), 1e-6);
            // Where AutoCAD starts a text justified at the alignment point.
            let start = crate::entities::text_start::attribute_text_start(attribute, "Arial")
                .expect("Arial metrics")
                .expect("justified mark");
            assert_point(attribute.insertion_point, start, 1e-6);
        }
        // The upper text is the one the solid mark has (0.151875 m high), moved up by `c`.
        assert_point(
            mark.attributes[0].insertion_point,
            Vector3::new(2.840702187074, 1.9240625 + c, 0.0),
            1e-6,
        );
    };
    check(doc);
    for ext in ["dwg", "dxf"] {
        let bytes = crate::io::save_to_bytes(doc, ext, DxfVersion::AC1032).expect("save slab");
        let loaded = crate::io::load_bytes(&format!("slab.{ext}"), bytes).expect("load slab");
        check(&loaded);
    }
}

fn legacy_beam() -> (CadDocument, Handle, Handle) {
    let mut doc = CadDocument::new();
    doc.header.insertion_units = 6;
    let mut mline = MLine::from_points(&[Vector3::ZERO, Vector3::new(0.0, 4.0, 0.0)]);
    for vertex in &mut mline.vertices {
        for element in &mut vertex.segments {
            element.parameters = vec![0.15, 0.25, 3.5];
        }
    }
    let plain = doc
        .add_entity(EntityType::MLine(mline.clone()))
        .expect("plain multiline");
    let handle = doc
        .add_entity(EntityType::MLine(mline))
        .expect("legacy beam");
    let record = StructRecord::Object(StructKind::Beam {
        width_cm: 30.0,
        depth_cm: 70.0,
        kind: BeamKind::Dropped,
        upper_cm: 0.0,
        rebar: None,
    });
    let mut values = record.encode().expect("beam record");
    values[1] = XDataValue::Integer16(1);
    crate::scene::view::dispatch::set_entity_xdata(&mut doc, handle, APP_NAME, Some(values));
    (doc, handle, plain)
}

fn assert_legacy_conversion(doc: &CadDocument, beam: Handle, plain: Handle) {
    for (handle, expected, version) in [
        (beam, vec![0.15, 0.25, 3.75], Some(2)),
        (plain, vec![0.15, 0.25, 3.5], None),
    ] {
        let EntityType::MLine(mline) = doc.get_entity(handle).expect("multiline") else {
            panic!("multiline");
        };
        for vertex in &mline.vertices {
            for element in &vertex.segments {
                assert_eq!(element.parameters, expected);
            }
        }
        let record = mline.common.extended_data.get_record(APP_NAME);
        assert_eq!(
            record.map(|record| record.values[1].clone()),
            version.map(XDataValue::Integer16)
        );
    }
}

#[test]
fn old_beam_record_converts_extremecad_load_bytes() {
    let (doc, beam, plain) = legacy_beam();
    // Codec writers deliberately produce the old fixture without save-time passes.
    for ext in ["dxf", "dwg"] {
        let bytes = if ext == "dxf" {
            codec::DxfWriter::new(&doc)
                .write_to_vec()
                .expect("legacy DXF")
        } else {
            codec::DwgWriter::write_to_vec(&doc).expect("legacy DWG")
        };
        let loaded =
            crate::io::load_bytes(&format!("legacy.{ext}"), bytes).expect("load legacy beam");
        assert_legacy_conversion(&loaded, beam, plain);
    }
}

struct Folder(std::path::PathBuf);

impl Folder {
    fn new() -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let folder =
            Self(std::env::temp_dir().join(format!("tyrex-ac2fx-{}-{stamp}", std::process::id())));
        std::fs::create_dir(&folder.0).expect("test folder");
        folder
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn old_beam_record_converts_extremecad_open() {
    let (doc, beam, plain) = legacy_beam();
    let folder = Folder::new();
    for ext in ["dxf", "dwg"] {
        let path = folder.0.join(format!("legacy.{ext}"));
        let bytes = if ext == "dxf" {
            codec::DxfWriter::new(&doc)
                .write_to_vec()
                .expect("legacy DXF")
        } else {
            codec::DwgWriter::write_to_vec(&doc).expect("legacy DWG")
        };
        std::fs::write(&path, bytes).expect("write legacy drawing");
        let mut app = fresh_app();
        let request = serde_json::json!({"op":"open","path":path,"discard":true});
        assert_eq!(app.automation_op(&request.to_string())["ok"], true);
        assert_legacy_conversion(&app.tabs[app.active_tab].scene.document, beam, plain);
    }
}

fn oracle_rows() -> impl Iterator<Item = Vec<&'static str>> {
    ORACLE
        .lines()
        .filter(|line| line.starts_with("(\""))
        .map(|line| {
            line.split([' ', '(', ')', '"'])
                .filter(|word| !word.is_empty())
                .collect()
        })
}

fn number(row: &[&str], index: usize) -> f64 {
    row[index].parse().expect("oracle number")
}

fn font(style: &str) -> &str {
    if style == "DIN" {
        concat!(env!("CARGO_MANIFEST_DIR"), "/assets/fonts/shx/din.shx")
    } else {
        "Arial"
    }
}

fn horizontal(value: i16) -> HA {
    match value {
        0 => HA::Left,
        1 => HA::Center,
        2 => HA::Right,
        3 => HA::Aligned,
        4 => HA::Middle,
        5 => HA::Fit,
        _ => panic!("oracle justification"),
    }
}

fn vertical(value: i16) -> VA {
    match value {
        0 => VA::Baseline,
        1 => VA::Bottom,
        2 => VA::Middle,
        3 => VA::Top,
        _ => panic!("oracle justification"),
    }
}

#[test]
fn text_start_matches_autocad_all_104_rows() {
    assert_eq!(oracle_rows().count(), 104);
    for (index, row) in oracle_rows().enumerate() {
        let start = text_start(
            font(row[1]),
            row[0],
            number(&row, 2),
            number(&row, 3),
            number(&row, 4),
            number(&row, 5),
            row[6].parse().unwrap(),
            row[7].parse().unwrap(),
            Vector3::new(10.0, 20.0, 0.0),
        )
        .expect("font metrics")
        .expect("justified text");
        let expected = Vector3::new(number(&row, 8), number(&row, 9), number(&row, 10));
        for (actual, expected) in [start.x, start.y, start.z]
            .into_iter()
            .zip([expected.x, expected.y, expected.z])
        {
            assert!(
                (actual - expected).abs() <= 1e-6,
                "oracle row {} ({row:?}): {actual} != {expected}; deviation {}",
                index + 1,
                (actual - expected).abs()
            );
        }
    }
}

#[test]
fn text_start_matches_autocad_saved_text_attdef_and_insert_attrib_all_104_rows() {
    let mut doc = CadDocument::new();
    for (name, file) in [("Arial", "arial.ttf"), ("DIN", "din.shx")] {
        let mut style = TextStyle::new(name);
        style.handle = doc.allocate_handle();
        style.font_file = file.to_owned();
        doc.text_styles.add(style).expect("font style");
    }
    let mut expected = Vec::new();
    for (index, row) in oracle_rows().enumerate() {
        let h: i16 = row[6].parse().unwrap();
        let v: i16 = row[7].parse().unwrap();
        let alignment = Vector3::new(10.0, 20.0, 0.0);
        let point = Vector3::new(number(&row, 8), number(&row, 9), number(&row, 10));
        let mut text = Text::with_value(row[0], alignment).with_height(number(&row, 2));
        text.style = row[1].to_owned();
        text.width_factor = number(&row, 3);
        text.oblique_angle = number(&row, 4);
        text.rotation = number(&row, 5);
        text.alignment_point = Some(alignment);
        text.horizontal_alignment = horizontal(h);
        text.vertical_alignment = vertical(v);
        let model = doc
            .add_entity(EntityType::Text(text.clone()))
            .expect("model TEXT");
        let name = format!("AC2FX_TEXT_{index}");
        let mut block = BlockRecord::new(&name);
        block.handle = doc.allocate_handle();
        block.flags.has_attributes = true;
        let owner = block.handle;
        doc.block_records.add(block).expect("block");
        text.common.owner_handle = owner;
        let block_text = doc.add_entity(EntityType::Text(text)).expect("block TEXT");
        let mut definition = AttributeDefinition::simple(row[0]);
        definition.common.owner_handle = owner;
        definition.text_style = row[1].to_owned();
        definition.insertion_point = alignment;
        definition.alignment_point = alignment;
        definition.height = number(&row, 2);
        definition.width_factor = number(&row, 3);
        definition.oblique_angle = number(&row, 4);
        definition.rotation = number(&row, 5);
        definition.horizontal_alignment = AHA::from_value(h);
        definition.vertical_alignment = AVA::from_value(v);
        let attdef = doc
            .add_entity(EntityType::AttributeDefinition(definition))
            .expect("ATTDEF");
        let mut attribute = AttributeEntity::simple(row[0], row[0]);
        attribute.text_style = row[1].to_owned();
        attribute.insertion_point = alignment;
        attribute.alignment_point = alignment;
        attribute.height = number(&row, 2);
        attribute.width_factor = number(&row, 3);
        attribute.oblique_angle = number(&row, 4);
        attribute.rotation = number(&row, 5);
        attribute.horizontal_alignment = AHA::from_value(h);
        attribute.vertical_alignment = AVA::from_value(v);
        attribute.attdef_handle = attdef;
        let mut insert = Insert::new(&name, Vector3::ZERO);
        insert.attributes.push(attribute);
        let insert = doc.add_entity(EntityType::Insert(insert)).expect("INSERT");
        expected.push(([model, block_text, attdef, insert], point));
    }
    let folder = Folder::new();
    for ext in ["dwg", "dxf"] {
        let path = folder.0.join(format!("text-start.{ext}"));
        // Exercise both path-save preparation and the byte-save preparation.
        crate::io::save_as_version(&doc, &path, DxfVersion::AC1032).expect("path save");
        let path_doc = crate::io::load_file(&path).expect("path load");
        let bytes = crate::io::save_to_bytes(&doc, ext, DxfVersion::AC1032).expect("byte save");
        let byte_doc =
            crate::io::load_bytes(&format!("text-start.{ext}"), bytes).expect("byte load");
        for loaded in [&path_doc, &byte_doc] {
            for (handles, point) in &expected {
                for handle in handles {
                    let actual = match loaded.get_entity(*handle).expect("saved entity") {
                        EntityType::Text(text) => text.insertion_point,
                        EntityType::AttributeDefinition(definition) => definition.insertion_point,
                        EntityType::Insert(insert) => insert.attributes[0].insertion_point,
                        _ => panic!("single-line text owner"),
                    };
                    assert_point(actual, *point, 1e-6);
                }
            }
        }
    }
    for (handles, _) in expected {
        let EntityType::Text(text) = doc.get_entity(handles[0]).unwrap() else {
            panic!("TEXT");
        };
        assert_eq!(
            text.insertion_point,
            Vector3::new(10.0, 20.0, 0.0),
            "saving keeps the live document unchanged"
        );
    }
}

#[test]
fn text_start_matches_autocad_text_command_and_keeps_left_aligned_fit() {
    for justification in ["C", "L", "A", "F"] {
        let mut app = fresh_app();
        let i = app.active_tab;
        let style = app.tabs[i]
            .scene
            .document
            .text_styles
            .get_mut("Standard")
            .expect("Standard");
        style.font_file = "arial.ttf".to_owned();
        style.width_factor = 0.9;
        let _ = app.run_command_line("TEXT");
        for text in ["S", "Standard", "J", justification, "10,20"] {
            type_line(&mut app, text);
        }
        if matches!(justification, "A" | "F") {
            type_line(&mut app, "12,20");
            if justification == "F" {
                type_line(&mut app, "0.151875");
            }
        } else {
            type_line(&mut app, "0.151875");
            type_line(&mut app, "0");
        }
        assert!(app.text_inline.is_some(), "TEXT editor for {justification}");
        let _ = app.update(Message::TextInlineInput("250".to_owned()));
        let _ = app.update(Message::TextInlineOk);
        let doc = &app.tabs[i].scene.document;
        let text = doc
            .entities()
            .find_map(|entity| match entity {
                EntityType::Text(text) => Some(text),
                _ => None,
            })
            .expect("TEXT committed through update");
        let expected = if justification == "C" {
            text_start(
                "Arial",
                &text.value,
                text.height,
                text.width_factor,
                text.oblique_angle,
                text.rotation,
                1,
                0,
                text.alignment_point.unwrap(),
            )
            .expect("metrics")
            .expect("centre")
        } else {
            text.insertion_point
        };
        for ext in ["dwg", "dxf"] {
            let bytes = crate::io::save_to_bytes(doc, ext, DxfVersion::AC1032).expect("save TEXT");
            let loaded = crate::io::load_bytes(&format!("text.{ext}"), bytes).expect("load TEXT");
            let EntityType::Text(saved) = loaded.get_entity(text.common.handle).expect("TEXT")
            else {
                panic!("TEXT");
            };
            assert_point(saved.insertion_point, expected, 1e-6);
        }
    }
}

// The review fixes to the save-time text start (ACI does not cover text; the
// reference is AutoCAD 2027's own group 10, see ORACLE). A save never fails over
// a group 10, and an entity whose start is not modelled keeps the stored one.

/// Where a `Case` centres its text; the stored start is left here, which is not
/// where AutoCAD keeps a justified text's group 10.
fn alignment() -> Vector3 {
    Vector3::new(10.0, 20.0, 0.0)
}

/// Arial's start for "250" at 0.151875 x 0.9, centred, from the AutoCAD oracle.
fn arial_centre() -> Vector3 {
    Vector3::new(9.840702187074, 20.0, 0.0)
}

/// A drawing with Arial, a style that is mirrored in each direction, DIN (a bundled
/// SHX), `Stroke`, whose `romans.shx` no search finds here, and `Missing`, an SHX
/// that exists nowhere and is drawn with another font.
fn start_doc() -> CadDocument {
    let mut doc = CadDocument::new();
    for (name, file, backward, upside_down) in [
        ("Arial", "arial.ttf", false, false),
        ("ArialBackward", "arial.ttf", true, false),
        ("ArialUpsideDown", "arial.ttf", false, true),
        ("DIN", "din.shx", false, false),
        ("Stroke", "romans.shx", false, false),
        ("Missing", "tyrex-no-such-font.shx", false, false),
    ] {
        let mut style = TextStyle::new(name);
        style.handle = doc.allocate_handle();
        style.font_file = file.to_owned();
        style.set_backward(backward);
        style.set_upside_down(upside_down);
        doc.text_styles.add(style).expect("font style");
    }
    doc
}

/// One justified single-line text, added as a TEXT, an ATTDEF and an INSERT's ATTRIB.
#[derive(Clone)]
struct Case {
    style: &'static str,
    value: &'static str,
    height: f64,
    width_factor: f64,
    horizontal: i16,
    vertical: i16,
    generation_flags: i16,
    stored: Vector3,
}

impl Case {
    /// "250" in `style`, centred on the baseline, at the oracle's height and width.
    fn new(style: &'static str) -> Self {
        Self {
            style,
            value: "250",
            height: 0.151875,
            width_factor: 0.9,
            horizontal: 1,
            vertical: 0,
            generation_flags: 0,
            stored: alignment(),
        }
    }
}

fn add_case(doc: &mut CadDocument, index: usize, case: &Case) -> [Handle; 3] {
    let (h, v) = (case.horizontal, case.vertical);
    let mut text = Text::with_value(case.value, case.stored).with_height(case.height);
    text.style = case.style.to_owned();
    text.width_factor = case.width_factor;
    text.alignment_point = Some(alignment());
    text.horizontal_alignment = horizontal(h);
    text.vertical_alignment = vertical(v);
    text.generation_flags = case.generation_flags;
    let model = doc.add_entity(EntityType::Text(text)).expect("TEXT");
    let name = format!("START_CASE_{index}");
    let mut block = BlockRecord::new(&name);
    block.handle = doc.allocate_handle();
    block.flags.has_attributes = true;
    let owner = block.handle;
    doc.block_records.add(block).expect("block");
    let mut definition = AttributeDefinition::simple(case.value);
    definition.common.owner_handle = owner;
    definition.text_style = case.style.to_owned();
    definition.insertion_point = case.stored;
    definition.alignment_point = alignment();
    definition.height = case.height;
    definition.width_factor = case.width_factor;
    definition.horizontal_alignment = AHA::from_value(h);
    definition.vertical_alignment = AVA::from_value(v);
    definition.text_generation_flags = case.generation_flags;
    let attdef = doc
        .add_entity(EntityType::AttributeDefinition(definition))
        .expect("ATTDEF");
    let mut attribute = AttributeEntity::simple(case.value, case.value);
    attribute.text_style = case.style.to_owned();
    attribute.insertion_point = case.stored;
    attribute.alignment_point = alignment();
    attribute.height = case.height;
    attribute.width_factor = case.width_factor;
    attribute.horizontal_alignment = AHA::from_value(h);
    attribute.vertical_alignment = AVA::from_value(v);
    attribute.text_generation_flags = case.generation_flags;
    attribute.attdef_handle = attdef;
    let mut insert = Insert::new(&name, Vector3::ZERO);
    insert.attributes.push(attribute);
    let insert = doc.add_entity(EntityType::Insert(insert)).expect("INSERT");
    [model, attdef, insert]
}

fn start_of(doc: &CadDocument, handle: Handle) -> Vector3 {
    match doc.get_entity(handle).expect("saved entity") {
        EntityType::Text(text) => text.insertion_point,
        EntityType::AttributeDefinition(definition) => definition.insertion_point,
        EntityType::Insert(insert) => insert.attributes[0].insertion_point,
        _ => panic!("single-line text owner"),
    }
}

/// The drawing saved as DWG and as DXF through the real save path and read back.
/// A save that fails over a text start is a failed test, not a skipped one.
fn saved_copies(doc: &CadDocument) -> [(&'static str, CadDocument); 2] {
    ["dwg", "dxf"].map(|ext| {
        let bytes = crate::io::save_to_bytes(doc, ext, DxfVersion::AC1032)
            .unwrap_or_else(|error| panic!("a {ext} save must not fail over a text start: {error}"));
        let loaded = crate::io::load_bytes(&format!("start.{ext}"), bytes).expect("reload");
        (ext, loaded)
    })
}

/// Every one of `handles` is stored at AutoCAD's start, within 1e-6.
fn assert_moved(doc: &CadDocument, handles: &[Handle; 3], expected: Vector3, what: &str) {
    for handle in handles {
        let actual = start_of(doc, *handle);
        assert!(
            (actual.x - expected.x).abs() <= 1e-6
                && (actual.y - expected.y).abs() <= 1e-6
                && (actual.z - expected.z).abs() <= 1e-6,
            "{what}: {actual:?} should be AutoCAD's {expected:?}"
        );
    }
}

/// Every one of `handles` keeps exactly the start it was saved with.
fn assert_kept(doc: &CadDocument, handles: &[Handle; 3], stored: Vector3, what: &str) {
    for handle in handles {
        assert_eq!(start_of(doc, *handle), stored, "{what}: stored start kept");
    }
}

#[test]
fn save_keeps_the_start_of_text_that_cannot_be_measured() {
    // AC2-FX fix 1: `corrected_start` keeps the stored start when the text cannot
    // be measured. Each of these used to make `text_start` fail, and with it the save.
    let mut doc = start_doc();
    let measured = add_case(&mut doc, 0, &Case::new("Arial"));
    let unmeasurable = [
        ("empty value", Case { value: "", ..Case::new("Arial") }),
        // A stroke font draws a blank with no ink, so there is nothing to centre.
        ("blank value in a stroke font", Case { value: "   ", ..Case::new("DIN") }),
        ("zero width factor", Case { width_factor: 0.0, ..Case::new("Arial") }),
        ("negative width factor", Case { width_factor: -0.9, ..Case::new("Arial") }),
        ("zero height", Case { height: 0.0, ..Case::new("Arial") }),
    ];
    let kept: Vec<_> = unmeasurable
        .iter()
        .enumerate()
        .map(|(index, (what, case))| {
            let font = resolve_text_style(case.style, &doc).font_name;
            let measure = text_start(
                &font,
                case.value,
                case.height,
                case.width_factor,
                0.0,
                0.0,
                case.horizontal,
                case.vertical,
                alignment(),
            );
            assert!(measure.is_err(), "premise: {what} cannot be measured, got {measure:?}");
            (*what, add_case(&mut doc, index + 1, case))
        })
        .collect();
    for (ext, loaded) in saved_copies(&doc) {
        assert_moved(&loaded, &measured, arial_centre(), &format!("{ext} measurable Arial"));
        for (what, handles) in &kept {
            assert_kept(&loaded, handles, alignment(), &format!("{ext} {what}"));
        }
    }
}

#[test]
fn save_keeps_the_start_when_bottom_justification_has_no_descent() {
    // AC2-FX fix 1: Bottom needs the face's descent; a symbol face has none to give.
    let candidates = ["Wingdings", "Webdings", "Marlett"]
        .into_iter()
        .map(str::to_owned)
        .chain(crate::scene::text::sysfont::families().iter().cloned());
    let measure = |family: &str, vertical: i16| {
        let mut doc = CadDocument::new();
        let mut style = TextStyle::with_truetype("NoDescent", family);
        style.handle = doc.allocate_handle();
        doc.text_styles.add(style).expect("font style");
        let font = resolve_text_style("NoDescent", &doc).font_name;
        text_start(&font, "250", 0.151875, 0.9, 0.0, 0.0, 1, vertical, alignment())
    };
    let Some(family) = candidates
        .into_iter()
        .find(|family| measure(family, 1).is_err() && matches!(measure(family, 0), Ok(Some(_))))
    else {
        eprintln!("no installed face without a descent on this host; skipping");
        return;
    };
    let mut doc = start_doc();
    let mut style = TextStyle::with_truetype("NoDescent", &family);
    style.handle = doc.allocate_handle();
    doc.text_styles.add(style).expect("font style");
    let measured = add_case(&mut doc, 0, &Case::new("Arial"));
    let bottom = add_case(&mut doc, 1, &Case { vertical: 1, ..Case::new("NoDescent") });
    for (ext, loaded) in saved_copies(&doc) {
        assert_moved(&loaded, &measured, arial_centre(), &format!("{ext} measurable Arial"));
        assert_kept(&loaded, &bottom, alignment(), &format!("{ext} Bottom in {family}"));
    }
}

#[test]
fn save_keeps_the_start_of_backward_and_upside_down_text() {
    // AC2-FX fix 2: mirrored text is not modelled, so it keeps its stored start. The
    // mirroring is the entity's generation flags (0x2 backward, 0x4 upside down) or
    // its style's.
    let mut doc = start_doc();
    for (name, backward, upside_down) in [
        ("ArialBackward", true, false),
        ("ArialUpsideDown", false, true),
    ] {
        let style = resolve_text_style(name, &doc);
        assert_eq!(
            (style.is_backward, style.is_upside_down),
            (backward, upside_down),
            "premise: style {name}"
        );
    }
    let measured = add_case(&mut doc, 0, &Case::new("Arial"));
    let mirrored = [
        ("backward flag", Case { generation_flags: 0x2, ..Case::new("Arial") }),
        ("upside-down flag", Case { generation_flags: 0x4, ..Case::new("Arial") }),
        ("both flags", Case { generation_flags: 0x6, ..Case::new("Arial") }),
        ("backward style", Case::new("ArialBackward")),
        ("upside-down style", Case::new("ArialUpsideDown")),
    ];
    let kept: Vec<_> = mirrored
        .iter()
        .enumerate()
        .map(|(index, (what, case))| (*what, add_case(&mut doc, index + 1, case)))
        .collect();
    for (ext, loaded) in saved_copies(&doc) {
        assert_moved(&loaded, &measured, arial_centre(), &format!("{ext} unmirrored Arial"));
        for (what, handles) in &kept {
            assert_kept(&loaded, handles, alignment(), &format!("{ext} {what}"));
        }
    }
}

#[test]
fn save_keeps_the_start_when_the_font_is_a_stroke_stand_in() {
    // AC2-FX fix 3: a font no search finds is drawn with a stroke stand-in whose
    // widths are not the real font's, so `text_start` answers `Ok(None)`.
    let mut doc = start_doc();
    let font = resolve_text_style("Stroke", &doc).font_name;
    if !matches!(Face::resolve(&font), Face::Lff(_)) {
        eprintln!("skipped: romans.shx is found on this host ({font:?}), so there is no stand-in to test");
        return;
    }
    for (horizontal, vertical) in [(1, 0), (2, 2), (1, 1)] {
        let start = text_start(&font, "250", 0.151875, 0.9, 0.0, 0.0, horizontal, vertical, alignment());
        assert_eq!(start, Ok(None), "stand-in font, justification {horizontal}/{vertical}");
    }
    let measured = add_case(&mut doc, 0, &Case::new("Arial"));
    let stand_in: Vec<_> = [(1, 0), (2, 2), (1, 1)]
        .into_iter()
        .enumerate()
        .map(|(index, (horizontal, vertical))| {
            let case = Case { horizontal, vertical, ..Case::new("Stroke") };
            (format!("{horizontal}/{vertical}"), add_case(&mut doc, index + 1, &case))
        })
        .collect();
    for (ext, loaded) in saved_copies(&doc) {
        assert_moved(&loaded, &measured, arial_centre(), &format!("{ext} measurable Arial"));
        for (what, handles) in &stand_in {
            assert_kept(&loaded, handles, alignment(), &format!("{ext} stand-in {what}"));
        }
    }
}

#[test]
fn save_leaves_a_start_within_rounding_noise_alone() {
    // AC2-FX fix 4: a start within 1e-6 * max(height, 1) of AutoCAD's is left alone,
    // so the entity is not detached from its record bytes for rounding noise. The
    // measurement itself is f32 (an AutoCAD-written slab mark differed by 2e-9).
    let mut doc = start_doc();
    let font = resolve_text_style("Arial", &doc).font_name;
    let case = Case::new("Arial");
    let exact = text_start(&font, "250", case.height, case.width_factor, 0.0, 0.0, 1, 0, alignment())
        .expect("measured")
        .expect("centred");
    let noisy = Vector3::new(exact.x + 5.0e-7, exact.y - 5.0e-7, exact.z + 5.0e-7);
    let off = Vector3::new(exact.x + 1.0e-4, exact.y, exact.z);
    let near = add_case(&mut doc, 0, &Case { stored: noisy, ..case.clone() });
    let far = add_case(&mut doc, 1, &Case { stored: off, ..case });

    // The store pass itself: a noisy entity is never taken for writing, which would
    // clear its raw record; one that is really off is.
    let before: Vec<_> = near
        .iter()
        .chain(&far)
        .map(|handle| doc.get_entity_arc(*handle).expect("entity"))
        .collect();
    store_text_starts_for_save(&mut doc).expect("store starts");
    for (index, handle) in near.iter().chain(&far).enumerate() {
        let untouched = std::sync::Arc::ptr_eq(&before[index], &doc.get_entity_arc(*handle).expect("entity"));
        if index < 3 {
            assert!(untouched, "entity {index} within rounding noise was rewritten");
            assert_eq!(start_of(&doc, *handle), noisy, "entity {index} keeps its noisy start");
        } else {
            assert!(!untouched, "entity {index} that is 1e-4 off must be rewritten");
            assert_moved(&doc, &[*handle; 3], exact, &format!("entity {index}"));
        }
    }

    // Through the DWG save: the noisy start is written as it was, and the reloaded
    // TEXT and ATTDEF (an INSERT with attributes is never copied verbatim) keep their
    // record bytes through a second pass.
    let mut doc = start_doc();
    let near = add_case(&mut doc, 0, &Case { stored: noisy, ..Case::new("Arial") });
    let bytes = crate::io::save_to_bytes(&doc, "dwg", DxfVersion::AC1032).expect("save");
    let mut loaded = crate::io::load_bytes("noise.dwg", bytes).expect("reload");
    for handle in &near[..2] {
        assert_eq!(start_of(&loaded, *handle), noisy, "saved start is the noisy one");
        let record = loaded.get_entity(*handle).expect("entity").common().raw_record.clone();
        assert!(record.is_some(), "premise: a reloaded DWG entity carries its record bytes");
    }
    store_text_starts_for_save(&mut loaded).expect("store starts");
    for handle in &near[..2] {
        let record = loaded.get_entity(*handle).expect("entity").common().raw_record.clone();
        assert!(record.is_some(), "a start within rounding noise kept the record bytes");
    }
}

fn add_legacy_beam(doc: &mut CadDocument, parameters: &[f64]) -> Handle {
    let mut mline = MLine::from_points(&[Vector3::ZERO, Vector3::new(0.0, 4.0, 0.0)]);
    for vertex in &mut mline.vertices {
        for element in &mut vertex.segments {
            element.parameters = parameters.to_vec();
        }
    }
    let handle = doc
        .add_entity(EntityType::MLine(mline))
        .expect("legacy beam");
    let record = StructRecord::Object(StructKind::Beam {
        width_cm: 30.0,
        depth_cm: 70.0,
        kind: BeamKind::Dropped,
        upper_cm: 0.0,
        rebar: None,
    });
    let mut values = record.encode().expect("beam record");
    values[1] = XDataValue::Integer16(1);
    crate::scene::view::dispatch::set_entity_xdata(doc, handle, APP_NAME, Some(values));
    handle
}

#[test]
fn old_beam_record_with_a_non_finite_break_stays_old_and_does_not_fail_the_open() {
    // AC2-FX fix 5: `convert_v1_mline_breaks` skips a version 1 beam MLINE whose
    // parameter is not finite. It stays version 1 and unchanged, the other beams
    // still convert, and the pass does not fail.
    let (mut doc, good, plain) = legacy_beam();
    let bad: Vec<_> = [
        [0.15, f64::INFINITY, 3.5],
        [0.15, 0.25, f64::NAN],
        [f64::NAN, 0.25, 3.5],
    ]
    .into_iter()
    .map(|parameters| (add_legacy_beam(&mut doc, &parameters), parameters))
    .collect();
    let check = |doc: &CadDocument, how: &str| {
        // The finite beam and the plain MLINE come out as they do without the bad ones.
        assert_legacy_conversion(doc, good, plain);
        for (handle, original) in &bad {
            let EntityType::MLine(mline) = doc.get_entity(*handle).expect("multiline") else {
                panic!("multiline");
            };
            for vertex in &mline.vertices {
                for element in &vertex.segments {
                    let same = element.parameters.len() == original.len()
                        && element.parameters.iter().zip(original).all(|(a, b)| {
                            a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
                        });
                    assert!(same, "{how}: {original:?} left as {:?}", element.parameters);
                }
            }
            let record = mline.common.extended_data.get_record(APP_NAME);
            assert_eq!(
                record.map(|record| record.values[1].clone()),
                Some(XDataValue::Integer16(1)),
                "{how}: {original:?} stays version 1"
            );
        }
    };

    let mut converted = doc.clone();
    crate::structural::record::convert_v1_mline_breaks(&mut converted)
        .expect("a non-finite break must not fail the pass");
    check(&converted, "converted in place");

    let bytes = codec::DwgWriter::write_to_vec(&doc).expect("legacy DWG");
    let loaded = crate::io::load_bytes("legacy.dwg", bytes)
        .expect("a non-finite break must not fail the open");
    check(&loaded, "opened from DWG bytes");
}

// AutoCAD 2027 reference rows, copied verbatim from logs/ac2/mlprobe/oracle-text.txt.
const ORACLE: &str = r#"
;; AutoCAD 2027 (accoreconsole) reference: TEXT made by entmake with 11 = (10,20,0); AutoCAD computed 10.
;; Columns: string style height width-factor oblique(rad) rotation(rad) 72 73 computed-10. Style fonts: Arial = arial.ttf (Windows), DIN = assets/fonts/shx/din.shx.
("250" "Arial" 0.151875 0.9 0.0 0.0 1 0 ("9.840702187074" "20.000000000000" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.151875 0.9 0.0 0.0 2 0 ("9.681404374147" "20.000000000000" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.151875 0.9 0.0 0.0 4 0 ("9.840702187074" "19.925046683151" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.151875 0.9 0.0 0.0 0 1 ("10.000000000000" "20.044961630287" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.151875 0.9 0.0 0.0 1 1 ("9.840702187074" "20.044961630287" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.151875 0.9 0.0 0.0 2 1 ("9.681404374147" "20.044961630287" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.151875 0.9 0.0 0.0 0 2 ("10.000000000000" "19.924062500000" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.151875 0.9 0.0 0.0 1 2 ("9.840702187074" "19.924062500000" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.151875 0.9 0.0 0.0 2 2 ("9.681404374147" "19.924062500000" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.151875 0.9 0.0 0.0 0 3 ("10.000000000000" "19.848125000000" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.151875 0.9 0.0 0.0 1 3 ("9.840702187074" "19.848125000000" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.151875 0.9 0.0 0.0 2 3 ("9.681404374147" "19.848125000000" "0.000000000000") (10.0 20.0 0.0))
("gyp" "Arial" 0.151875 0.9 0.0 0.0 1 0 ("9.846063395293" "20.000000000000" "0.000000000000") (10.0 20.0 0.0))
("gyp" "Arial" 0.151875 0.9 0.0 0.0 2 0 ("9.692126790587" "20.000000000000" "0.000000000000") (10.0 20.0 0.0))
("gyp" "Arial" 0.151875 0.9 0.0 0.0 4 0 ("9.846063395293" "19.966071580832" "0.000000000000") (10.0 20.0 0.0))
("gyp" "Arial" 0.151875 0.9 0.0 0.0 0 1 ("10.000000000000" "20.044961630287" "0.000000000000") (10.0 20.0 0.0))
("gyp" "Arial" 0.151875 0.9 0.0 0.0 1 1 ("9.846063395293" "20.044961630287" "0.000000000000") (10.0 20.0 0.0))
("gyp" "Arial" 0.151875 0.9 0.0 0.0 2 1 ("9.692126790587" "20.044961630287" "0.000000000000") (10.0 20.0 0.0))
("gyp" "Arial" 0.151875 0.9 0.0 0.0 0 2 ("10.000000000000" "19.924062500000" "0.000000000000") (10.0 20.0 0.0))
("gyp" "Arial" 0.151875 0.9 0.0 0.0 1 2 ("9.846063395293" "19.924062500000" "0.000000000000") (10.0 20.0 0.0))
("gyp" "Arial" 0.151875 0.9 0.0 0.0 2 2 ("9.692126790587" "19.924062500000" "0.000000000000") (10.0 20.0 0.0))
("gyp" "Arial" 0.151875 0.9 0.0 0.0 0 3 ("10.000000000000" "19.848125000000" "0.000000000000") (10.0 20.0 0.0))
("gyp" "Arial" 0.151875 0.9 0.0 0.0 1 3 ("9.846063395293" "19.848125000000" "0.000000000000") (10.0 20.0 0.0))
("gyp" "Arial" 0.151875 0.9 0.0 0.0 2 3 ("9.692126790587" "19.848125000000" "0.000000000000") (10.0 20.0 0.0))
("AB-12" "Arial" 0.151875 0.9 0.0 0.0 1 0 ("9.734783360334" "20.000000000000" "0.000000000000") (10.0 20.0 0.0))
("AB-12" "Arial" 0.151875 0.9 0.0 0.0 2 0 ("9.469287005457" "20.000000000000" "0.000000000000") (10.0 20.0 0.0))
("AB-12" "Arial" 0.151875 0.9 0.0 0.0 4 0 ("9.734783360334" "19.923751705321" "0.000000000000") (10.0 20.0 0.0))
("AB-12" "Arial" 0.151875 0.9 0.0 0.0 0 1 ("10.000000000000" "20.044961630287" "0.000000000000") (10.0 20.0 0.0))
("AB-12" "Arial" 0.151875 0.9 0.0 0.0 1 1 ("9.734783360334" "20.044961630287" "0.000000000000") (10.0 20.0 0.0))
("AB-12" "Arial" 0.151875 0.9 0.0 0.0 2 1 ("9.469287005457" "20.044961630287" "0.000000000000") (10.0 20.0 0.0))
("AB-12" "Arial" 0.151875 0.9 0.0 0.0 0 2 ("10.000000000000" "19.924062500000" "0.000000000000") (10.0 20.0 0.0))
("AB-12" "Arial" 0.151875 0.9 0.0 0.0 1 2 ("9.734783360334" "19.924062500000" "0.000000000000") (10.0 20.0 0.0))
("AB-12" "Arial" 0.151875 0.9 0.0 0.0 2 2 ("9.469287005457" "19.924062500000" "0.000000000000") (10.0 20.0 0.0))
("AB-12" "Arial" 0.151875 0.9 0.0 0.0 0 3 ("10.000000000000" "19.848125000000" "0.000000000000") (10.0 20.0 0.0))
("AB-12" "Arial" 0.151875 0.9 0.0 0.0 1 3 ("9.734783360334" "19.848125000000" "0.000000000000") (10.0 20.0 0.0))
("AB-12" "Arial" 0.151875 0.9 0.0 0.0 2 3 ("9.469287005457" "19.848125000000" "0.000000000000") (10.0 20.0 0.0))
("Wi" "Arial" 0.151875 0.9 0.0 0.0 1 0 ("9.888673345839" "20.000000000000" "0.000000000000") (10.0 20.0 0.0))
("Wi" "Arial" 0.151875 0.9 0.0 0.0 2 0 ("9.777346691678" "20.000000000000" "0.000000000000") (10.0 20.0 0.0))
("Wi" "Arial" 0.151875 0.9 0.0 0.0 4 0 ("9.888673345839" "19.924062500000" "0.000000000000") (10.0 20.0 0.0))
("Wi" "Arial" 0.151875 0.9 0.0 0.0 0 1 ("10.000000000000" "20.044961630287" "0.000000000000") (10.0 20.0 0.0))
("Wi" "Arial" 0.151875 0.9 0.0 0.0 1 1 ("9.888673345839" "20.044961630287" "0.000000000000") (10.0 20.0 0.0))
("Wi" "Arial" 0.151875 0.9 0.0 0.0 2 1 ("9.777346691678" "20.044961630287" "0.000000000000") (10.0 20.0 0.0))
("Wi" "Arial" 0.151875 0.9 0.0 0.0 0 2 ("10.000000000000" "19.924062500000" "0.000000000000") (10.0 20.0 0.0))
("Wi" "Arial" 0.151875 0.9 0.0 0.0 1 2 ("9.888673345839" "19.924062500000" "0.000000000000") (10.0 20.0 0.0))
("Wi" "Arial" 0.151875 0.9 0.0 0.0 2 2 ("9.777346691678" "19.924062500000" "0.000000000000") (10.0 20.0 0.0))
("Wi" "Arial" 0.151875 0.9 0.0 0.0 0 3 ("10.000000000000" "19.848125000000" "0.000000000000") (10.0 20.0 0.0))
("Wi" "Arial" 0.151875 0.9 0.0 0.0 1 3 ("9.888673345839" "19.848125000000" "0.000000000000") (10.0 20.0 0.0))
("Wi" "Arial" 0.151875 0.9 0.0 0.0 2 3 ("9.777346691678" "19.848125000000" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.25 1.0 0.2618 0.5236 4 0 ("9.809370295149" "19.747472587254" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.25 1.0 0.2618 0.5236 1 2 ("9.810180324152" "19.746069579833" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.25 1.0 0.2618 0.5236 2 3 ("9.620360648304" "19.492139159666" "0.000000000000") (10.0 20.0 0.0))
("250" "Arial" 0.25 1.0 0.2618 0.5236 0 1 ("9.962994464496" "20.064095286417" "0.000000000000") (10.0 20.0 0.0))
("250" "DIN" 0.151875 0.9 0.0 0.0 1 0 ("9.842809375000" "20.000000000000" "0.000000000000"))
("250" "DIN" 0.151875 0.9 0.0 0.0 2 0 ("9.692453125000" "20.000000000000" "0.000000000000"))
("250" "DIN" 0.151875 0.9 0.0 0.0 4 0 ("9.842809375000" "19.924062500000" "0.000000000000"))
("250" "DIN" 0.151875 0.9 0.0 0.0 0 1 ("10.000000000000" "20.037968750000" "0.000000000000"))
("250" "DIN" 0.151875 0.9 0.0 0.0 1 1 ("9.842809375000" "20.037968750000" "0.000000000000"))
("250" "DIN" 0.151875 0.9 0.0 0.0 2 1 ("9.692453125000" "20.037968750000" "0.000000000000"))
("250" "DIN" 0.151875 0.9 0.0 0.0 0 2 ("10.000000000000" "19.924062500000" "0.000000000000"))
("250" "DIN" 0.151875 0.9 0.0 0.0 1 2 ("9.842809375000" "19.924062500000" "0.000000000000"))
("250" "DIN" 0.151875 0.9 0.0 0.0 2 2 ("9.692453125000" "19.924062500000" "0.000000000000"))
("250" "DIN" 0.151875 0.9 0.0 0.0 0 3 ("10.000000000000" "19.848125000000" "0.000000000000"))
("250" "DIN" 0.151875 0.9 0.0 0.0 1 3 ("9.842809375000" "19.848125000000" "0.000000000000"))
("250" "DIN" 0.151875 0.9 0.0 0.0 2 3 ("9.692453125000" "19.848125000000" "0.000000000000"))
("gyp" "DIN" 0.151875 0.9 0.0 0.0 1 0 ("9.842809375000" "20.000000000000" "0.000000000000"))
("gyp" "DIN" 0.151875 0.9 0.0 0.0 2 0 ("9.692453125000" "20.000000000000" "0.000000000000"))
("gyp" "DIN" 0.151875 0.9 0.0 0.0 4 0 ("9.842809375000" "19.969625000000" "0.000000000000"))
("gyp" "DIN" 0.151875 0.9 0.0 0.0 0 1 ("10.000000000000" "20.037968750000" "0.000000000000"))
("gyp" "DIN" 0.151875 0.9 0.0 0.0 1 1 ("9.842809375000" "20.037968750000" "0.000000000000"))
("gyp" "DIN" 0.151875 0.9 0.0 0.0 2 1 ("9.692453125000" "20.037968750000" "0.000000000000"))
("gyp" "DIN" 0.151875 0.9 0.0 0.0 0 2 ("10.000000000000" "19.924062500000" "0.000000000000"))
("gyp" "DIN" 0.151875 0.9 0.0 0.0 1 2 ("9.842809375000" "19.924062500000" "0.000000000000"))
("gyp" "DIN" 0.151875 0.9 0.0 0.0 2 2 ("9.692453125000" "19.924062500000" "0.000000000000"))
("gyp" "DIN" 0.151875 0.9 0.0 0.0 0 3 ("10.000000000000" "19.848125000000" "0.000000000000"))
("gyp" "DIN" 0.151875 0.9 0.0 0.0 1 3 ("9.842809375000" "19.848125000000" "0.000000000000"))
("gyp" "DIN" 0.151875 0.9 0.0 0.0 2 3 ("9.692453125000" "19.848125000000" "0.000000000000"))
("AB-12" "DIN" 0.151875 0.9 0.0 0.0 1 0 ("9.733459375000" "20.000000000000" "0.000000000000"))
("AB-12" "DIN" 0.151875 0.9 0.0 0.0 2 0 ("9.473753125000" "20.000000000000" "0.000000000000"))
("AB-12" "DIN" 0.151875 0.9 0.0 0.0 4 0 ("9.733459375000" "19.924062500000" "0.000000000000"))
("AB-12" "DIN" 0.151875 0.9 0.0 0.0 0 1 ("10.000000000000" "20.037968750000" "0.000000000000"))
("AB-12" "DIN" 0.151875 0.9 0.0 0.0 1 1 ("9.733459375000" "20.037968750000" "0.000000000000"))
("AB-12" "DIN" 0.151875 0.9 0.0 0.0 2 1 ("9.473753125000" "20.037968750000" "0.000000000000"))
("AB-12" "DIN" 0.151875 0.9 0.0 0.0 0 2 ("10.000000000000" "19.924062500000" "0.000000000000"))
("AB-12" "DIN" 0.151875 0.9 0.0 0.0 1 2 ("9.733459375000" "19.924062500000" "0.000000000000"))
("AB-12" "DIN" 0.151875 0.9 0.0 0.0 2 2 ("9.473753125000" "19.924062500000" "0.000000000000"))
("AB-12" "DIN" 0.151875 0.9 0.0 0.0 0 3 ("10.000000000000" "19.848125000000" "0.000000000000"))
("AB-12" "DIN" 0.151875 0.9 0.0 0.0 1 3 ("9.733459375000" "19.848125000000" "0.000000000000"))
("AB-12" "DIN" 0.151875 0.9 0.0 0.0 2 3 ("9.473753125000" "19.848125000000" "0.000000000000"))
("Wi" "DIN" 0.151875 0.9 0.0 0.0 1 0 ("9.900901562500" "20.000000000000" "0.000000000000"))
("Wi" "DIN" 0.151875 0.9 0.0 0.0 2 0 ("9.808637500000" "20.000000000000" "0.000000000000"))
("Wi" "DIN" 0.151875 0.9 0.0 0.0 4 0 ("9.900901562500" "19.924062500000" "0.000000000000"))
("Wi" "DIN" 0.151875 0.9 0.0 0.0 0 1 ("10.000000000000" "20.037968750000" "0.000000000000"))
("Wi" "DIN" 0.151875 0.9 0.0 0.0 1 1 ("9.900901562500" "20.037968750000" "0.000000000000"))
("Wi" "DIN" 0.151875 0.9 0.0 0.0 2 1 ("9.808637500000" "20.037968750000" "0.000000000000"))
("Wi" "DIN" 0.151875 0.9 0.0 0.0 0 2 ("10.000000000000" "19.924062500000" "0.000000000000"))
("Wi" "DIN" 0.151875 0.9 0.0 0.0 1 2 ("9.900901562500" "19.924062500000" "0.000000000000"))
("Wi" "DIN" 0.151875 0.9 0.0 0.0 2 2 ("9.808637500000" "19.924062500000" "0.000000000000"))
("Wi" "DIN" 0.151875 0.9 0.0 0.0 0 3 ("10.000000000000" "19.848125000000" "0.000000000000"))
("Wi" "DIN" 0.151875 0.9 0.0 0.0 1 3 ("9.900901562500" "19.848125000000" "0.000000000000"))
("Wi" "DIN" 0.151875 0.9 0.0 0.0 2 3 ("9.808637500000" "19.848125000000" "0.000000000000"))
("250" "DIN" 0.25 1.0 0.2618 0.5236 4 0 ("9.813518004965" "19.747996596198" "0.000000000000"))
("250" "DIN" 0.25 1.0 0.2618 0.5236 1 2 ("9.813518004965" "19.747996596198" "0.000000000000"))
("250" "DIN" 0.25 1.0 0.2618 0.5236 2 3 ("9.637861319825" "19.502243205650" "0.000000000000"))
("250" "DIN" 0.25 1.0 0.2618 0.5236 0 1 ("9.968749933727" "20.054126549474" "0.000000000000"))
"#;

#[test]
fn save_keeps_the_start_when_a_missing_shx_is_drawn_with_another_font() {
    // A missing SHX is drawn with FONTALT or a stand-in: another font's widths, so
    // the start AutoCAD wrote for the real font stays.
    let mut doc = start_doc();
    assert!(
        crate::io::font_repo::find_shx_font("tyrex-no-such-font.shx", None).is_none(),
        "premise: the font exists nowhere"
    );
    let measured = add_case(&mut doc, 0, &Case::new("Arial"));
    let missing = add_case(&mut doc, 1, &Case::new("Missing"));
    for (ext, loaded) in saved_copies(&doc) {
        assert_moved(&loaded, &measured, arial_centre(), &format!("{ext} measurable Arial"));
        assert_kept(&loaded, &missing, alignment(), &format!("{ext} missing SHX"));
    }
}
