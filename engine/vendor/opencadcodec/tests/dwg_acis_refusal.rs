//! A save to a DWG version that cannot hold a body's ACIS data is refused, with one
//! message that counts the bodies by type, and a refused save writes nothing.
//! Binary ACIS (ASM 226, the data of AutoCAD 2027 drawings) is held from DWG 2004.

use opencadcodec::{
    entities::{
        acis::{SabWriter, SatVersion},
        solid3d::AcisData,
        Body, EntityType, Region, Solid3D, Surface, SurfaceKind,
    },
    types::DxfVersion,
    CadDocument, DwgReader, DwgWriter,
};
use std::io::Cursor;

const REGION_SAT: &str = include_str!("../examples/entity_atlas_assets/region.sat");

/// ACIS data as AutoCAD 2027 writes it: binary SAB whose header names ASM 226.
fn asm_acis() -> AcisData {
    let mut sat = AcisData::from_sat(REGION_SAT)
        .parse_sat()
        .expect("the sample SAT parses");
    sat.header.version = SatVersion::new(223, 0, 0);
    sat.header.product_version = "ASM 226.0.0.65535 NT".to_string();
    AcisData::from_sab(SabWriter::write(&sat))
}

/// A drawing of 3 regions, 2 3D solids, 1 surface and 1 body, all with ASM 226 data.
fn asm_drawing(version: DxfVersion) -> CadDocument {
    let mut document = CadDocument::with_version(version);
    for _ in 0..3 {
        let mut region = Region::new();
        region.acis_data = asm_acis();
        document
            .add_entity(EntityType::Region(region))
            .expect("the drawing takes the region");
    }
    for _ in 0..2 {
        let mut solid = Solid3D::new();
        solid.acis_data = asm_acis();
        document
            .add_entity(EntityType::Solid3D(solid))
            .expect("the drawing takes the solid");
    }
    let mut surface = Surface::new(SurfaceKind::Plane);
    surface.acis_data = asm_acis();
    document
        .add_entity(EntityType::Surface(Box::new(surface)))
        .expect("the drawing takes the surface");
    let mut body = Body::new();
    body.acis_data = asm_acis();
    document
        .add_entity(EntityType::Body(body))
        .expect("the drawing takes the body");
    document
}

#[test]
fn asm_bodies_are_refused_at_dwg_2000_with_their_counts() {
    let document = asm_drawing(DxfVersion::AC1015);
    let error = DwgWriter::write_to_vec(&document).expect_err("DWG 2000 cannot hold ASM 226 data");
    assert_eq!(
        error.to_string(),
        "3 regions, 2 3D solids, 1 surface and 1 body use ACIS data newer than ACIS 7.0, \
         which DWG 2000 cannot hold; save at DWG 2004 or later"
    );
}

#[test]
fn one_asm_body_is_named_in_the_singular() {
    let mut document = CadDocument::with_version(DxfVersion::AC1015);
    let mut region = Region::new();
    region.acis_data = asm_acis();
    document
        .add_entity(EntityType::Region(region))
        .expect("the drawing takes the region");
    let error = DwgWriter::write_to_vec(&document).expect_err("DWG 2000 cannot hold ASM 226 data");
    assert_eq!(
        error.to_string(),
        "1 region uses ACIS data newer than ACIS 7.0, which DWG 2000 cannot hold; \
         save at DWG 2004 or later"
    );
}

#[test]
fn refused_save_leaves_no_file_behind() {
    let path = std::env::temp_dir().join(format!("tyrex-acis-refusal-{}.dwg", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let document = asm_drawing(DxfVersion::AC1015);
    assert!(DwgWriter::write_to_file(&path, &document).is_err());
    assert!(
        !path.exists(),
        "a refused save must not create {}",
        path.display()
    );
}

#[test]
fn the_same_bodies_save_at_dwg_2004_and_read_back() {
    let document = asm_drawing(DxfVersion::AC1018);
    let bytes = DwgWriter::write_to_vec(&document).expect("DWG 2004 holds ASM 226 data");
    let saved = DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("the saved drawing reads back");
    let count = |is_kind: fn(&EntityType) -> bool| saved.entities().filter(|e| is_kind(e)).count();
    assert_eq!(count(|e| matches!(e, EntityType::Region(_))), 3);
    assert_eq!(count(|e| matches!(e, EntityType::Solid3D(_))), 2);
    assert_eq!(count(|e| matches!(e, EntityType::Surface(_))), 1);
    assert_eq!(count(|e| matches!(e, EntityType::Body(_))), 1);
}

#[test]
fn acis_7_text_and_empty_bodies_still_save_at_dwg_2000() {
    let mut document = CadDocument::with_version(DxfVersion::AC1015);
    document
        .add_entity(EntityType::Region(Region::from_sat(REGION_SAT)))
        .expect("the drawing takes the region");
    document
        .add_entity(EntityType::Body(Body::new()))
        .expect("the drawing takes the body");
    DwgWriter::write_to_vec(&document).expect("ACIS 7.0 text is held at DWG 2000");
}
