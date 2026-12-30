use opencadcodec::objects::{
    Material, MaterialProceduralValue, MaterialTexture, ObjectType,
};
use opencadcodec::{CadDocument, DxfWriter, Handle};

/// The names of every group 300 in a text DXF, in file order.
fn table_names(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    lines
        .chunks(2)
        .filter(|pair| pair.len() == 2 && pair[0] == "300")
        .map(|pair| pair[1].to_string())
        .collect()
}

#[test]
fn a_procedural_table_past_the_16_bit_count_is_written_whole() {
    // C2-011: the table has no 16-bit count on disk, so every entry past
    // i16::MAX must be written, not dropped by a cap.
    const ENTRIES: usize = 40_000;
    let mut document = CadDocument::new();
    let mut material = Material::new();
    material.handle = Handle::new(0x10);
    material.diffuse_map.source = 2;
    material.diffuse_map.texture = Some(MaterialTexture {
        mode: 2,
        procedural: Some(MaterialProceduralValue::Table(
            (0..ENTRIES)
                .map(|i| (format!("e{i}"), MaterialTexture::default()))
                .collect(),
        )),
        table_end: true,
        ..MaterialTexture::default()
    });
    let handle = material.handle;
    document
        .objects
        .insert(handle, ObjectType::Material(material));

    let bytes = DxfWriter::new(&document).write_to_vec().unwrap();
    let text = String::from_utf8(bytes).unwrap();
    // The default document writes its own group 300 values elsewhere; the table
    // names are the `e<number>` ones.
    let names: Vec<String> = table_names(&text)
        .into_iter()
        .filter(|n| n.starts_with('e') && n[1..].chars().all(|c| c.is_ascii_digit()))
        .collect();
    assert_eq!(names.len(), ENTRIES);
    for (i, name) in names.iter().enumerate() {
        assert_eq!(name, &format!("e{i}"));
    }
}
