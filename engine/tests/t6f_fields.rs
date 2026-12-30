//! T6-F: a field in MTEXT is stored the way AutoCAD 2027 stores it (DXF 2018).
//!
//! The MTEXT holds the evaluated text. Its extension dictionary holds
//! ACAD_FIELD -> TEXT -> the `_text` container, whose template names the child
//! fields by `%<\_FldIdx n>%` marker, and the drawing's FIELDLIST lists them all.
//! These tests write through the real writer and read back through the reader.

use std::io::Cursor;

use codec::entities::{Circle, EntityType, MText};
use codec::fields::NewField;
use codec::types::{DxfVersion, Vector3};
use codec::{CadDocument, DxfReader, DxfWriter};

const TEMPLATE: &str = "Date %<\\_FldIdx 0>%  Sum %<\\_FldIdx 1>%";

/// An MTEXT with a date field and a nested AcExpr field, as AutoCAD holds them.
fn document_with_fields() -> (CadDocument, codec::types::Handle) {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let host = doc
        .add_entity(EntityType::MText(MText::with_value(
            "Date 10/13/2026  Sum 20.0000",
            Vector3::new(30.0, -10.0, 0.0),
        )))
        .unwrap();
    let date = NewField::new(r#"\AcVar Date \f "M/d/yyyy""#, "10/13/2026");
    let expr = NewField::new(r#"\AcExpr (2+3)*4 \f "%lu2""#, "20.0000");
    doc.set_text_field(host, TEMPLATE, vec![date, expr]);
    (doc, host)
}

/// Whether the DXF text holds group `code` whose value on the next line is `value`.
fn has_group(text: &str, code: &str, value: &str) -> bool {
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    lines
        .windows(2)
        .any(|w| w[0].trim() == code && w[1].trim() == value)
}

fn write_read(doc: &CadDocument) -> (Vec<u8>, CadDocument) {
    let bytes = DxfWriter::new(doc).write_to_vec().expect("DXF write");
    let read = DxfReader::from_reader(Cursor::new(bytes.clone()))
        .expect("DXF reader")
        .read()
        .expect("DXF read");
    (bytes, read)
}

fn mtext_handle(doc: &CadDocument) -> codec::types::Handle {
    doc.entities()
        .find_map(|e| match e {
            EntityType::MText(m) => Some(m.common.handle),
            _ => None,
        })
        .expect("an MText")
}

#[test]
fn field_objects_are_written_in_autocad_group_layout() {
    let (doc, _) = document_with_fields();
    let (bytes, _) = write_read(&doc);
    let text = String::from_utf8_lossy(&bytes);
    // The container, its template and its children, by their AutoCAD group codes.
    assert!(
        has_group(&text, "1", "_text"),
        "the container is the _text field"
    );
    assert!(
        has_group(&text, "2", TEMPLATE),
        "the template keeps its markers"
    );
    assert!(
        has_group(&text, "2", r#"\AcVar Date \f "M/d/yyyy""#),
        "the date code is stored"
    );
    assert!(
        has_group(&text, "2", r#"\AcExpr (2+3)*4 \f "%lu2""#),
        "the AcExpr code is stored"
    );
    assert!(
        has_group(&text, "3", "ACAD_FIELD"),
        "the MTEXT's extension dictionary holds ACAD_FIELD"
    );
    assert!(
        has_group(&text, "100", "AcDbFieldList"),
        "the drawing lists its fields"
    );
    assert!(
        has_group(&text, "6", "ACFD_FIELDTEXT_CHECKSUM"),
        "the container keeps its checksum"
    );
}

#[test]
fn field_survives_a_dxf_round_trip_as_a_live_field() {
    let (doc, _) = document_with_fields();
    let (_, read) = write_read(&doc);
    let host = mtext_handle(&read);
    let (template, fields) =
        codec::fields::host_fields(&read, host).expect("the MTEXT still holds its field");
    assert_eq!(template, TEMPLATE);
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].code, r#"\AcVar Date \f "M/d/yyyy""#);
    assert_eq!(fields[1].code, r#"\AcExpr (2+3)*4 \f "%lu2""#);
    assert_eq!(fields[1].value, "20.0000");
    let Some(EntityType::MText(m)) = read.get_entity(host) else {
        panic!("MText")
    };
    assert_eq!(
        m.value, "Date 10/13/2026  Sum 20.0000",
        "the MTEXT holds the evaluated text"
    );
}

#[test]
fn object_property_field_follows_its_circle_on_update() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let circle = doc
        .add_entity(EntityType::Circle(Circle::from_center_radius(
            Vector3::new(0.0, 0.0, 0.0),
            10.0,
        )))
        .unwrap();
    let host = doc
        .add_entity(EntityType::MText(MText::with_value(
            "Area 314.16",
            Vector3::new(30.0, -30.0, 0.0),
        )))
        .unwrap();
    let area = NewField::new(
        r#"\AcObjProp Object(%<\_ObjIdx 0>%).Area \f "%lu2""#,
        "314.16",
    );
    let mut area = area;
    area.objects = vec![circle];
    doc.set_text_field(host, "Area %<\\_FldIdx 0>%", vec![area]);

    // The circle changes (a SCALE by 2): the field follows on UPDATEFIELD.
    if let Some(EntityType::Circle(c)) = doc.get_entity_mut(circle) {
        c.radius = 20.0;
    }
    let ctx = NoContext;
    let (changed, _) = doc.update_fields(&ctx, 32, None);
    assert_eq!(changed, vec![host], "the MTEXT's field value changed");
    let Some(EntityType::MText(m)) = doc.get_entity(host) else {
        panic!("MText")
    };
    assert_eq!(
        m.value, "Area 1256.6371",
        "the area of the scaled circle, to the units precision (LUPREC 4)"
    );
}

struct NoContext;

impl codec::fields::FieldContext for NoContext {
    fn now_julian(&self) -> f64 {
        2_461_000.5
    }
}

// --- T6-F round 2, item 1: AutoCAD date patterns ---

/// Tuesday 13 October 2026 05:00:01 local time, as a Julian day (a quarter
/// second keeps the rounded seconds at 1).
const FIXED_JD: f64 = 2_461_326.5 + (5.0 * 3600.0 + 1.0 + 0.25) / 86_400.0;

struct FixedClock {
    now: f64,
    created: f64,
    modified: f64,
    plotting: bool,
}

impl codec::fields::FieldContext for FixedClock {
    fn now_julian(&self) -> f64 {
        self.now
    }
    fn file_times(&self) -> Option<(f64, f64)> {
        Some((self.created, self.modified))
    }
    fn plotting(&self) -> bool {
        self.plotting
    }
}

fn fixed_clock(plotting: bool) -> FixedClock {
    FixedClock {
        now: FIXED_JD,
        created: FIXED_JD - 30.0,
        modified: FIXED_JD - 1.0,
        plotting,
    }
}

#[test]
fn date_patterns_evaluate_as_autocad_writes_them() {
    use codec::fields::evaluate_code;
    let doc = CadDocument::with_version(DxfVersion::AC1032);
    let ctx = fixed_clock(false);
    // Every choice of the Field dialog's date list, with its value for the fixed time.
    let cases = [
        ("M/d/yyyy", "10/13/2026"),
        ("dddd, MMMM dd, yyyy", "Tuesday, October 13, 2026"),
        ("MMMM d, yyyy", "October 13, 2026"),
        ("M/d/yy", "10/13/26"),
        ("yyyy-MM-dd", "2026-10-13"),
        ("d-MMM-yy", "13-Oct-26"),
        ("M.d.yyyy", "10.13.2026"),
        ("MMM. d, yy", "Oct. 13, 26"),
        ("d MMMM yyyy", "13 October 2026"),
        ("dd.MM.yyyy", "13.10.2026"),
        ("dd/MM/yyyy", "13/10/2026"),
        ("yyyy/MM/dd", "2026/10/13"),
        ("yyyy-M-d", "2026-10-13"),
        ("MMMM yy", "October 26"),
        ("MMM-yy", "Oct-26"),
        ("M/d/yyyy h:mm tt", "10/13/2026 5:00 AM"),
        ("M/d/yyyy h:mm:ss tt", "10/13/2026 5:00:01 AM"),
        ("h:mm tt", "5:00 AM"),
        ("h:mm:ss tt", "5:00:01 AM"),
        ("HH:mm", "05:00"),
        ("HH:mm:ss", "05:00:01"),
        (
            "dddd, MMMM dd, yyyy h:mm:ss tt",
            "Tuesday, October 13, 2026 5:00:01 AM",
        ),
        // Legacy strftime-style codes saved by older builds still evaluate.
        ("%x", "10/13/2026"),
        ("%X", "5:00:01 AM"),
    ];
    for (pattern, expected) in cases {
        let code = format!(r#"\AcVar Date \f "{pattern}""#);
        assert_eq!(
            evaluate_code(&doc, &code, &[], None, &ctx).as_deref(),
            Some(expected),
            "pattern {pattern}"
        );
    }
}

#[test]
fn creation_save_and_plot_dates_use_the_same_patterns() {
    use codec::fields::evaluate_code;
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.source_path = Some("drawing.dxf".into());
    let ctx = fixed_clock(false);
    // CreateDate and SaveDate show the file's creation and last-write times.
    assert_eq!(
        evaluate_code(&doc, r#"\AcVar CreateDate \f "M/d/yyyy""#, &[], None, &ctx).as_deref(),
        Some("9/13/2026")
    );
    assert_eq!(
        evaluate_code(
            &doc,
            r#"\AcVar SaveDate \f "dddd, MMMM dd, yyyy""#,
            &[],
            None,
            &ctx
        )
        .as_deref(),
        Some("Monday, October 12, 2026")
    );
    // PlotDate is the plot time while plotting; otherwise it has no value yet.
    assert_eq!(
        evaluate_code(
            &doc,
            r#"\AcVar PlotDate \f "dddd, MMMM dd, yyyy""#,
            &[],
            None,
            &fixed_clock(true)
        )
        .as_deref(),
        Some("Tuesday, October 13, 2026")
    );
    assert_eq!(
        evaluate_code(&doc, r#"\AcVar PlotDate \f "M/d/yyyy""#, &[], None, &ctx).as_deref(),
        Some("----")
    );
}

// --- T6-F round 2, item 2: typed child values as AutoCAD stores them ---

use codec::entities::table::CellValueType;

/// A SYSTEMTIME (eight little-endian 16-bit parts) as the 16 bytes a date stores.
fn systemtime(parts: [u16; 8]) -> Vec<u8> {
    parts.iter().flat_map(|p| p.to_le_bytes()).collect()
}

#[test]
fn a_date_field_is_stored_as_a_date_value_with_the_systemtime() {
    let doc = CadDocument::with_version(DxfVersion::AC1032);
    let cell = codec::fields::evaluate_value(
        &doc,
        r#"\AcVar Date \f "M/d/yyyy""#,
        &[],
        None,
        &fixed_clock(false),
    )
    .expect("the date evaluates");
    assert_eq!(cell.value_type, CellValueType::Date);
    // Tuesday 13 October 2026 05:00:01 (day of week 2, Sunday 0), milliseconds 0.
    assert_eq!(cell.binary_value, systemtime([2026, 10, 2, 13, 5, 0, 1, 0]));
    assert_eq!(cell.formatted_value, "10/13/2026");
}

#[test]
fn numeric_formula_results_are_long_when_whole_and_double_otherwise() {
    let doc = CadDocument::with_version(DxfVersion::AC1032);
    let ctx = fixed_clock(false);
    let whole =
        codec::fields::evaluate_value(&doc, r#"\AcExpr (2+3)*4 \f "%lu2""#, &[], None, &ctx)
            .expect("the formula evaluates");
    assert_eq!(whole.value_type, CellValueType::Long);
    assert_eq!(whole.numeric_value, 20.0);
    assert_eq!(whole.formatted_value, "20.0000");
    let real = codec::fields::evaluate_value(&doc, r#"\AcExpr (10/4)"#, &[], None, &ctx)
        .expect("the formula evaluates");
    assert_eq!(real.value_type, CellValueType::Double);
    assert_eq!(real.numeric_value, 2.5);
    assert_eq!(real.formatted_value, "2.500000");
}

#[test]
fn typed_child_values_round_trip_through_dxf_as_autocad_writes_them() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let host = doc
        .add_entity(EntityType::MText(MText::with_value(
            "Date 10/13/2026  Sum 20.0000",
            Vector3::new(30.0, -10.0, 0.0),
        )))
        .unwrap();
    let ctx = fixed_clock(false);
    let date_code = r#"\AcVar Date \f "M/d/yyyy""#;
    let expr_code = r#"\AcExpr (2+3)*4 \f "%lu2""#;
    let date = NewField::with_value(
        date_code,
        codec::fields::evaluate_value(&doc, date_code, &[], None, &ctx).unwrap(),
    );
    let expr = NewField::with_value(
        expr_code,
        codec::fields::evaluate_value(&doc, expr_code, &[], None, &ctx).unwrap(),
    );
    doc.set_text_field(host, TEMPLATE, vec![date, expr]);

    let (bytes, read) = write_read(&doc);
    let text = String::from_utf8_lossy(&bytes);
    // AutoCAD's group layout: the date child is type 8 with 16 bytes of
    // SYSTEMTIME (310, hex), the formula child is type 1 holding 20 (91).
    assert!(
        has_group(&text, "310", "EA070A0002000D000500000001000000"),
        "the SYSTEMTIME blob"
    );
    assert!(has_group(&text, "92", "16"), "the blob's size");
    assert!(has_group(&text, "91", "20"), "the integer result");

    let host = mtext_handle(&read);
    let (_, fields) = codec::fields::host_fields(&read, host).expect("the MTEXT holds its fields");
    assert_eq!(fields[0].value_cell.value_type, CellValueType::Date);
    assert_eq!(
        fields[0].value_cell.binary_value,
        systemtime([2026, 10, 2, 13, 5, 0, 1, 0])
    );
    assert_eq!(fields[0].value_cell.formatted_value, "10/13/2026");
    assert_eq!(fields[1].value_cell.value_type, CellValueType::Long);
    assert_eq!(fields[1].value_cell.numeric_value, 20.0);
    assert_eq!(fields[1].value_cell.formatted_value, "20.0000");
}
