//! Document model invariants through the `CadDocument` API: handle limits,
//! duplicate table names, erase and restore, layout names, underlay owners,
//! XDATA application names and MLINE style sorting.

use std::io::Cursor;

use opencadcodec::entities::{EntityType, Line};
use opencadcodec::objects::{MLineStyle, MLineStyleElement, ObjectType};
use opencadcodec::tables::{Layer, VPort};
use opencadcodec::types::Handle;
use opencadcodec::xdata::{ExtendedData, ExtendedDataRecord};
use opencadcodec::{CadDocument, DwgReader, DwgWriter, DxfReader, DxfWriter};

fn line_with_handle(handle: u64) -> EntityType {
    let mut line = Line::from_coords(0.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    line.common.handle = Handle::new(handle);
    EntityType::Line(line)
}

fn read_text(text: &str) -> CadDocument {
    DxfReader::from_reader(Cursor::new(text.as_bytes().to_vec()))
        .expect("create DXF reader")
        .read()
        .expect("read DXF")
}

fn model_space_handles(doc: &CadDocument) -> Vec<Handle> {
    doc.block_records
        .get("*Model_Space")
        .expect("*Model_Space exists")
        .entity_handles
        .clone()
}

#[test]
fn the_reserved_maximum_handle_is_refused_and_nothing_changes() {
    let mut doc = CadDocument::new();
    let counter = doc.next_handle();

    let error = doc
        .add_entity(line_with_handle(u64::MAX))
        .expect_err("FFFFFFFFFFFFFFFF is reserved and is refused");
    assert!(error.to_string().contains("FFFFFFFFFFFFFFFF"), "{error}");

    assert_eq!(doc.next_handle(), counter, "the allocator is unchanged");
    assert_eq!(doc.entities().count(), 0);
    assert!(model_space_handles(&doc).is_empty());
}

#[test]
fn a_file_handle_at_the_limit_is_read_with_a_fresh_handle_and_a_notice() {
    const LINE_AT_LIMIT: &str = "0\nSECTION\n2\nENTITIES\n\
0\nLINE\n5\nFFFFFFFFFFFFFFFF\n8\n0\n10\n0\n20\n0\n30\n0\n11\n1\n21\n1\n31\n0\n\
0\nENDSEC\n0\nEOF\n";
    let doc = read_text(LINE_AT_LIMIT);

    assert_eq!(doc.entities().count(), 1, "the line is kept");
    let stored = doc.entities().next().expect("one entity").common().handle;
    assert_ne!(stored, Handle::NULL);
    assert_ne!(stored.value(), u64::MAX, "the stored line has a fresh handle");
    assert!(
        doc.notifications
            .iter()
            .any(|note| note.message.contains("reserved")),
        "the remap is reported"
    );
}

#[test]
fn an_allocator_at_the_limit_never_yields_the_null_handle_or_panics() {
    // The file's last handle is one below the limit, so the counter ends at the limit.
    const LINE_BELOW_LIMIT: &str = "0\nSECTION\n2\nENTITIES\n\
0\nLINE\n5\nFFFFFFFFFFFFFFFE\n8\n0\n10\n0\n20\n0\n30\n0\n11\n1\n21\n1\n31\n0\n\
0\nENDSEC\n0\nEOF\n";
    let mut doc = read_text(LINE_BELOW_LIMIT);

    let allocated = doc.allocate_handle();
    assert_ne!(allocated, Handle::NULL, "the allocator never yields NULL");
    assert_eq!(allocated.value(), u64::MAX, "the last handle is the limit itself");

    // A new entity without a handle needs a handle at the limit: refused.
    let mut line = Line::from_coords(0.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    line.common.handle = Handle::NULL;
    assert!(doc.add_entity(EntityType::Line(line)).is_err());
    assert_eq!(doc.entities().count(), 1);
}

#[test]
fn duplicate_vport_records_each_get_their_own_handle() {
    let mut doc = CadDocument::new();
    // A new document has its own *Active; start from an empty VPORT table.
    doc.vports.clear();
    for _ in 0..3 {
        doc.vports.add_allow_duplicate(VPort::new("*Active"));
    }
    assert!(doc.vports.iter().all(|vport| vport.handle.is_null()));

    doc.assign_table_entry_handles();

    let handles: Vec<Handle> = doc.vports.iter().map(|vport| vport.handle).collect();
    assert_eq!(handles.len(), 3, "no duplicate VPORT is dropped");
    assert!(handles.iter().all(|handle| !handle.is_null()));
    let mut distinct = handles.clone();
    distinct.sort_by_key(|handle| handle.value());
    distinct.dedup();
    assert_eq!(distinct.len(), 3, "each VPORT has its own handle");
}

#[test]
fn add_layout_refuses_empty_and_forbidden_names() {
    let mut doc = CadDocument::new();
    let block_count = doc.block_records.len();
    let objects_count = doc.objects.len();

    assert!(doc.add_layout("").is_err());
    assert!(doc.add_layout("a/b").is_err());
    assert!(doc.add_layout("a*b").is_err());

    assert_eq!(doc.block_records.len(), block_count, "no block record is added");
    assert_eq!(doc.objects.len(), objects_count, "no layout object is added");
}

#[test]
fn layout_names_are_unique_case_insensitively() {
    let mut doc = CadDocument::new();
    doc.add_layout("Plan").expect("Plan is added");
    assert!(doc.add_layout("PLAN").is_err());
    assert!(doc.add_layout("plan").is_err());
}

#[test]
fn deleting_a_non_last_layout_frees_its_paper_space_name_for_the_next() {
    let mut doc = CadDocument::new();
    doc.add_layout("A").expect("A is added");
    doc.add_layout("B").expect("B is added");

    // Remove layout A the way a layout delete does: its block record and object.
    let (a_handle, a_block) = doc
        .objects
        .iter()
        .find_map(|(handle, object)| match object {
            ObjectType::Layout(layout) if layout.name == "A" => {
                Some((*handle, layout.block_record))
            }
            _ => None,
        })
        .expect("layout A exists");
    let a_block_name = doc
        .block_records
        .iter()
        .find(|record| record.handle == a_block)
        .map(|record| record.name.clone())
        .expect("A's block record exists");
    doc.block_records.remove(&a_block_name);
    doc.objects.remove(&a_handle);

    doc.add_layout("C")
        .expect("C is added after the delete, its paper-space name is free");
    let c_block = doc
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::Layout(layout) if layout.name == "C" => Some(layout.block_record),
            _ => None,
        })
        .expect("layout C exists");
    let c_name = doc
        .block_records
        .iter()
        .find(|record| record.handle == c_block)
        .map(|record| record.name.clone())
        .expect("C's block record exists");
    assert_eq!(c_name, a_block_name, "C takes the name the delete freed");
    assert!(doc.block_records.get("*Paper_Space1").is_some(), "B keeps its name");
}

#[test]
fn erased_entities_leave_the_live_membership_and_restore_once() {
    let mut doc = CadDocument::new();
    let handle = doc.add_entity(line_with_handle(0x90)).expect("LINE is added");

    let erased = doc.remove_entity_arc(handle).expect("the LINE is erased");
    assert!(doc.get_entity(handle).is_none());
    assert!(
        doc.live_members("*Model_Space").is_empty(),
        "an erased handle is not a live member"
    );

    doc.restore_entity_arc(erased).expect("the LINE is restored");
    assert!(doc.get_entity(handle).is_some());
    assert_eq!(
        doc.live_members("*Model_Space"),
        vec![handle],
        "the restored LINE is one member, not two"
    );
    assert_eq!(model_space_handles(&doc), vec![handle]);
}

#[test]
fn an_erased_block_member_is_not_counted_as_content() {
    let mut doc = CadDocument::new();
    let handle = doc.add_entity(line_with_handle(0x91)).expect("LINE is added");
    doc.remove_entity_arc(handle).expect("the LINE is erased");

    assert!(doc.live_members("*Model_Space").is_empty());
    assert!(doc.live_members("no such block").is_empty());
}

#[test]
fn an_underlay_definition_reports_its_owner() {
    let mut doc = CadDocument::new();
    let mut underlay = opencadcodec::entities::underlay::UnderlayDefinition::new(
        opencadcodec::entities::underlay::UnderlayType::Pdf,
    );
    underlay.handle = Handle::new(0xA0);
    underlay.owner_handle = Handle::new(0xA1);
    doc.objects
        .insert(Handle::new(0xA0), ObjectType::UnderlayDefinition(underlay));

    assert_eq!(doc.object_owner(Handle::new(0xA0)), Some(Handle::new(0xA1)));
}

#[test]
fn an_underlay_definition_keeps_its_owner_when_its_handles_are_renumbered() {
    let mut doc = CadDocument::new();
    // A LINE, an underlay definition and its dictionary all claim handles
    // that the file's entities use, so resolve_references renumbers them.
    doc.add_entity(line_with_handle(0xD0)).expect("LINE is added");
    doc.add_entity(line_with_handle(0xD1)).expect("LINE is added");
    doc.objects.insert(
        Handle::new(0xD1),
        ObjectType::Dictionary(opencadcodec::objects::Dictionary::new()),
    );
    let mut underlay = opencadcodec::entities::underlay::UnderlayDefinition::new(
        opencadcodec::entities::underlay::UnderlayType::Pdf,
    );
    underlay.handle = Handle::new(0xD0);
    underlay.owner_handle = Handle::new(0xD1);
    doc.objects
        .insert(Handle::new(0xD0), ObjectType::UnderlayDefinition(underlay));

    doc.resolve_references();

    let (underlay_handle, owner) = doc
        .objects
        .iter()
        .find_map(|(handle, object)| match object {
            ObjectType::UnderlayDefinition(value) => Some((*handle, value.owner_handle)),
            _ => None,
        })
        .expect("the underlay definition is kept");
    assert_ne!(underlay_handle, Handle::new(0xD0), "its handle was renumbered");
    assert!(
        matches!(doc.objects.get(&owner), Some(ObjectType::Dictionary(_))),
        "its owner still names a dictionary after the renumbering"
    );
    assert_eq!(doc.object_owner(underlay_handle), Some(owner));
}

#[test]
fn xdata_application_names_match_case_insensitively() {
    let mut data = ExtendedData::new();
    data.upsert_record(ExtendedDataRecord::new("AcadAnnotative"));
    data.upsert_record(ExtendedDataRecord::new("ACADANNOTATIVE"));

    assert_eq!(data.records().len(), 1, "one payload per application");
    assert_eq!(
        data.records()[0].application_name,
        "AcadAnnotative",
        "the first spelling is kept"
    );
    assert!(data.get_record("acadannotative").is_some());
    assert!(data.remove_record("ACADANNOTATIVE").is_some());
    assert!(data.records().is_empty());
}

#[test]
fn mline_style_sort_with_a_nan_offset_does_not_panic() {
    let mut style = MLineStyle::new("NaN");
    style.elements = vec![
        MLineStyleElement::new(1.0),
        MLineStyleElement::new(f64::NAN),
        MLineStyleElement::new(-1.0),
    ];
    style.sort_elements();

    let finite: Vec<f64> = style
        .elements
        .iter()
        .map(|element| element.offset)
        .filter(|offset| offset.is_finite())
        .collect();
    assert_eq!(finite, vec![-1.0, 1.0], "finite offsets are in ascending order");
}

#[test]
fn a_layer_with_a_held_handle_is_refused_as_an_entity_and_kept_as_a_layer() {
    let mut doc = CadDocument::new();
    let mut layer = Layer::new("WALLS");
    layer.handle = Handle::new(0xB0);
    doc.layers.add(layer).expect("layer is added");

    assert!(doc.add_entity(line_with_handle(0xB0)).is_err());
    assert_eq!(doc.layers.get("WALLS").map(|layer| layer.handle), Some(Handle::new(0xB0)));
}

#[test]
fn an_erased_entity_leaves_no_dangling_member_in_dxf_or_dwg() {
    let mut doc = CadDocument::new();
    let erased = doc
        .add_entity(EntityType::Line(Line::from_coords(0.0, 0.0, 0.0, 1.0, 0.0, 0.0)))
        .expect("LINE is added");
    let kept = doc
        .add_entity(EntityType::Line(Line::from_coords(2.0, 0.0, 0.0, 3.0, 0.0, 0.0)))
        .expect("LINE is added");
    doc.remove_entity_arc(erased).expect("the LINE is erased");

    let dxf = DxfWriter::new(&doc).write_to_vec().expect("DXF write failed");
    let dxf_doc = DxfReader::from_reader(Cursor::new(dxf))
        .expect("DXF reader init failed")
        .read()
        .expect("DXF read failed");
    let dwg = DwgWriter::write_to_vec(&doc).expect("DWG write failed");
    let dwg_doc = DwgReader::from_stream(Cursor::new(dwg))
        .read()
        .expect("DWG read failed");

    for (format, read) in [("DXF", &dxf_doc), ("DWG", &dwg_doc)] {
        assert!(read.get_entity(erased).is_none(), "{format}: the erased LINE is absent");
        assert!(read.get_entity(kept).is_some(), "{format}: the kept LINE is present");
        for record in read.block_records.iter() {
            for member in &record.entity_handles {
                assert!(
                    read.get_entity(*member).is_some(),
                    "{format}: block {} lists {member:?}, which the file does not hold",
                    record.name
                );
            }
        }
    }
}
