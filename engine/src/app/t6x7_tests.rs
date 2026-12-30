//! T6-X7 regression tests: a save never writes a record under handle 0, and a
//! column MTEXT keeps the reference width AutoCAD gives its columns.
use super::OpenCADStudio;

/// Adds one record to every symbol table through the table API with no handle, the
/// way the creation paths do, and one block record (its BLOCK and ENDBLK entities
/// carry no handle either).
fn add_records_without_handles(app: &mut OpenCADStudio) {
    use codec::{
        AppId, BlockRecord, DimStyle, Layer, LineType, TextStyle, Ucs, VPort, View, VxTableRecord,
    };
    let i = app.active_tab;
    let doc = &mut app.tabs[i].scene.document;
    doc.layers.add(Layer::new("T6X7LAYER")).unwrap();
    doc.line_types.add(LineType::new("T6X7LTYPE")).unwrap();
    doc.text_styles.add(TextStyle::new("T6X7STYLE")).unwrap();
    doc.dim_styles.add(DimStyle::new("T6X7DIM")).unwrap();
    doc.app_ids.add(AppId::new("T6X7APP")).unwrap();
    doc.views.add(View::new("T6X7VIEW")).unwrap();
    doc.vports.add(VPort::new("T6X7VPORT")).unwrap();
    doc.ucss.add(Ucs::new("T6X7UCS")).unwrap();
    doc.vx_table.add(VxTableRecord::new("T6X7VX")).unwrap();
    doc.block_records
        .add(BlockRecord::new("T6X7BLOCK"))
        .unwrap();
}

/// The DXF records whose handle (group 5) is 0, as (record type, record name).
fn records_under_handle_zero(text: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = Vec::new();
    let mut kind = String::new();
    let mut name = String::new();
    let mut i = 0;
    while i + 1 < lines.len() {
        let code = lines[i].trim();
        let value = lines[i + 1].trim();
        if code == "0" {
            kind = value.to_string();
            name.clear();
        } else if code == "2" && name.is_empty() {
            name = value.to_string();
        } else if code == "5" && value == "0" {
            found.push((kind.clone(), name.clone()));
        }
        i += 2;
    }
    found
}

#[test]
fn a_dxf_save_writes_no_record_under_handle_zero() {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    add_records_without_handles(&mut app);
    let path = std::env::temp_dir().join(format!("ocs_t6x7_zero_{}.dxf", std::process::id()));
    let p = path.to_string_lossy().replace('\\', "\\\\");
    let reply = app.automation_op(&format!(
        r#"{{"op":"save","path":"{p}","target_version":"AC1032","allow_lossy":true}}"#
    ));
    assert_eq!(reply["ok"], true, "{reply}");
    let text = std::fs::read_to_string(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    let zero = records_under_handle_zero(&text);
    assert!(
        zero.is_empty(),
        "a DXF save writes records under handle 0 (AutoCAD refuses them): {zero:?}"
    );
}

#[test]
fn a_dwg_save_keeps_every_record_made_without_a_handle() {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    add_records_without_handles(&mut app);
    let path = std::env::temp_dir().join(format!("ocs_t6x7_keep_{}.dwg", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let p = path.to_string_lossy().replace('\\', "\\\\");
    assert_eq!(
        app.automation_op(&format!(r#"{{"op":"save","path":"{p}"}}"#))["ok"],
        true
    );
    assert_eq!(
        app.automation_op(&format!(r#"{{"op":"open","path":"{p}"}}"#))["ok"],
        true
    );
    let i = app.active_tab;
    let doc = &app.tabs[i].scene.document;
    // The VX table exists only in DWG R13-R2000; an R2018 save does not write it,
    // so it is not checked here.
    let missing: Vec<&str> = [
        ("T6X7LAYER", doc.layers.get("T6X7LAYER").is_some()),
        ("T6X7LTYPE", doc.line_types.get("T6X7LTYPE").is_some()),
        ("T6X7STYLE", doc.text_styles.get("T6X7STYLE").is_some()),
        ("T6X7DIM", doc.dim_styles.get("T6X7DIM").is_some()),
        ("T6X7APP", doc.app_ids.get("T6X7APP").is_some()),
        ("T6X7VIEW", doc.views.get("T6X7VIEW").is_some()),
        ("T6X7VPORT", doc.vports.get("T6X7VPORT").is_some()),
        ("T6X7UCS", doc.ucss.get("T6X7UCS").is_some()),
        ("T6X7BLOCK", doc.block_records.get("T6X7BLOCK").is_some()),
    ]
    .iter()
    .filter(|(_, present)| !present)
    .map(|(name, _)| *name)
    .collect();
    let _ = std::fs::remove_file(&path);
    let sidecar = path.with_file_name(format!(
        ".{}.ocs.lock",
        path.file_name().unwrap().to_string_lossy()
    ));
    let _ = std::fs::remove_file(sidecar);
    assert!(
        missing.is_empty(),
        "records dropped by a DWG save/open round trip: {missing:?}"
    );
}

/// Makes the static column MTEXT of the corpus (two columns of 30 with a 5 gutter)
/// through the MTEXT command, and returns the entity the editor would commit.
fn static_column_mtext(app: &mut OpenCADStudio) -> codec::MText {
    let mut failures: Vec<String> = Vec::new();
    super::t6x4_corpus::steps(
        app,
        "static-columns",
        "MTEXT",
        &["0,0", "C", "S", "2", "30", "5", "60,40"],
        &mut failures,
    );
    assert!(failures.is_empty(), "{failures:?}");
    let editor = app.mtext_editor.as_ref().expect("the MTEXT editor is open");
    editor.build_mtext()
}

#[test]
fn static_columns_take_the_reference_width_autocad_gives_them() {
    // Two 30-wide columns with a 5 gutter: AutoCAD stores 65 (= 2 x 30 + 5) as the
    // reference width, not the 60 the drawn box gives.
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let mtext = static_column_mtext(&mut app);
    assert_eq!(mtext.column_data.column_type, 1);
    assert!(
        (mtext.rectangle_width - 65.0).abs() < 1e-9,
        "static reference width {} is not 65",
        mtext.rectangle_width
    );
}
