//! File exchange through the app's own owners: `save_as_version` writes and
//! `load_file` opens, the same functions the save and open commands use. These
//! are root-crate tests, so the CI gate runs them.

use super::{load_file, save_as_version};
use codec::entities::dimension::DimensionLinear;
use codec::entities::hatch::{BoundaryEdge, BoundaryPath, BoundaryPathFlags, LineEdge};
use codec::entities::{
    Arc, Circle, Dimension, Ellipse, EntityType, Hatch, Insert, Line, LwPolyline, LwVertex, MText,
    Spline, Text,
};
use codec::objects::{AssocDimDependencyBody, AssociativeData, AssociativeObject, ObjectType};
use codec::tables::BlockRecord;
use codec::types::{DxfVersion, Vector2, Vector3};
use codec::CadDocument;
use std::path::PathBuf;

/// A scratch directory that is removed when the test ends, even on failure.
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "ocs_file_exchange_{tag}_{}_{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Entity data as the file keeps it: bookkeeping that a save renumbers or
/// derives (handles, owners, reactors, the DWG source cache, the baked
/// dimension block name, and the spline and MText encodings that DWG and DXF
/// derive from the geometry) is cleared on both sides before comparing.
fn normalized(entity: &EntityType) -> EntityType {
    let mut entity = entity.clone();
    {
        let common = entity.common_mut();
        common.handle = codec::Handle::NULL;
        common.owner_handle = codec::Handle::NULL;
        common.reactors.clear();
        common.xdictionary_handle = None;
        common.entity_mode = None;
        common.raw_record = None;
        common.layer_handle = None;
    }
    match &mut entity {
        EntityType::Spline(spline) => {
            spline.dxf_flags = 0;
            spline.dwg_flags1 = 0;
            spline.dwg_scenario = None;
        }
        EntityType::MText(mtext) => mtext.dwg_x_direction = None,
        EntityType::Dimension(dimension) => dimension.base_mut().block_name.clear(),
        _ => {}
    }
    entity
}

/// The entities of a drawing as drawn: the Block and BlockEnd records and the
/// geometry a save bakes into a dimension's anonymous `*D` block are the file's
/// picture of each dimension, not drawing entities, so they are left out.
fn drawn_entities(doc: &CadDocument) -> Vec<EntityType> {
    let pictures: std::collections::HashSet<codec::Handle> = doc
        .block_records
        .iter()
        .filter(|record| record.name.starts_with("*D"))
        .map(|record| record.handle)
        .collect();
    doc.entities()
        .filter(|entity| {
            !matches!(entity, EntityType::Block(_) | EntityType::BlockEnd(_))
                && !pictures.contains(&entity.common().owner_handle)
        })
        .cloned()
        .collect()
}

/// The entity kind, its owner and its data, enough to name it in a failure.
fn short(entity: &EntityType) -> String {
    let debug = format!("{entity:?}");
    let kind = debug.split('(').next().unwrap_or_default();
    let owner = entity.common().owner_handle.value();
    let tail = debug
        .rfind("start:")
        .or_else(|| debug.rfind("center:"))
        .unwrap_or(0);
    let data: String = debug[tail..].chars().take(200).collect();
    format!("{kind} owner {owner:X}: {data}")
}

fn assert_same_entities(label: &str, expected: &CadDocument, reread: &CadDocument) {
    let want_raw = drawn_entities(expected);
    let got_raw = drawn_entities(reread);
    let want: Vec<EntityType> = want_raw.iter().map(normalized).collect();
    let got: Vec<EntityType> = got_raw.iter().map(normalized).collect();
    let missing: Vec<String> = want_raw
        .iter()
        .zip(&want)
        .filter(|(_, entity)| !got.contains(entity))
        .map(|(raw, _)| short(raw))
        .collect();
    let extra: Vec<String> = got_raw
        .iter()
        .zip(&got)
        .filter(|(_, entity)| !want.contains(entity))
        .map(|(raw, _)| short(raw))
        .collect();
    let duplicated: Vec<String> = got_raw
        .iter()
        .zip(&got)
        .enumerate()
        .filter(|(index, (_, entity))| got[..*index].contains(entity))
        .map(|(_, (raw, _))| short(raw))
        .collect();
    assert!(
        missing.is_empty()
            && extra.is_empty()
            && duplicated.is_empty()
            && got.len() == want.len(),
        "{label}: drawn entities changed on save/open ({} before, {} after)\n  missing: {missing:#?}\n  extra: {extra:#?}\n  duplicated: {duplicated:#?}\n  block records: {:?}",
        want.len(),
        got.len(),
        reread
            .block_records
            .iter()
            .map(|record| (record.name.clone(), record.handle.value()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn header_units_and_angles_survive_dxf_and_dwg_save_and_open() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.header.angle_base = std::f64::consts::FRAC_PI_4;
    doc.header.angle_direction = 1;
    doc.header.insertion_units = 4;
    doc.header.linear_unit_format = 2;
    doc.header.linear_unit_precision = 4;
    doc.header.angular_unit_format = 1;
    doc.header.angular_unit_precision = 2;
    doc.header.measurement = 1;
    doc.header.dimension_associativity = 2;

    let dir = TempDir::new("header");
    for name in ["header.dxf", "header.dwg"] {
        let path = dir.path(name);
        save_as_version(&doc, &path, DxfVersion::AC1032).expect("save");
        let opened = load_file(&path).expect("open");
        let h = &opened.header;
        assert_eq!(
            (
                h.angle_base,
                h.angle_direction,
                h.insertion_units,
                h.linear_unit_format,
                h.linear_unit_precision,
                h.angular_unit_format,
                h.angular_unit_precision,
                h.measurement,
                h.dimension_associativity,
            ),
            (std::f64::consts::FRAC_PI_4, 1, 4, 2, 4, 1, 2, 1, 2,),
            "{name}: header variables after save and open"
        );
    }
}

#[test]
fn core_drawing_survives_dxf_and_dwg_save_and_open() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);

    doc.add_entity(EntityType::Line(Line::from_coords(
        0.1, 0.2, 0.0, 12.5, -3.5, 0.0,
    )))
    .unwrap();
    doc.add_entity(EntityType::Arc(Arc::from_coords(
        1.1, -2.2, 0.3, 3.25, 0.1, 4.2,
    )))
    .unwrap();
    doc.add_entity(EntityType::Circle(Circle::from_coords(
        -7.25, 9.125, 0.0, 2.0,
    )))
    .unwrap();
    let mut ellipse = Ellipse::from_center_axes(
        Vector3::new(4.0, 5.0, 0.0),
        Vector3::new(7.7, 1.1, 0.0),
        0.37,
    );
    ellipse.start_parameter = 0.2;
    ellipse.end_parameter = 5.1;
    doc.add_entity(EntityType::Ellipse(ellipse)).unwrap();

    let mut polyline = LwPolyline::new();
    for (x, y, bulge, start, end) in [
        (0.0, 0.0, 0.5, 0.25, 0.5),
        (10.0, 0.0, 0.0, 0.0, 0.0),
        (10.0, 10.0, -0.3, 1.0, 0.75),
    ] {
        let mut vertex = LwVertex::new(Vector2::new(x, y));
        vertex.bulge = bulge;
        vertex.start_width = start;
        vertex.end_width = end;
        polyline.add_vertex(vertex);
    }
    doc.add_entity(EntityType::LwPolyline(polyline)).unwrap();

    let points = vec![
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 20.0, 0.0),
        Vector3::new(30.0, 20.0, 0.0),
        Vector3::new(40.0, 0.0, 0.0),
    ];
    let mut spline = Spline::from_control_points(3, points);
    spline.weights = vec![1.0, 0.5, 2.0, 1.0];
    spline.flags.rational = true;
    doc.add_entity(EntityType::Spline(spline)).unwrap();

    // A hatch with an outer boundary and a hole, each associated with a line.
    let outer_line = doc
        .add_entity(EntityType::Line(Line::from_coords(
            0.0, 0.0, 0.0, 10.0, 0.0, 0.0,
        )))
        .unwrap();
    let hole_line = doc
        .add_entity(EntityType::Line(Line::from_coords(
            3.0, 3.0, 0.0, 7.0, 3.0, 0.0,
        )))
        .unwrap();
    let edge = |a: (f64, f64), b: (f64, f64)| {
        BoundaryEdge::Line(LineEdge {
            start: Vector2::new(a.0, a.1),
            end: Vector2::new(b.0, b.1),
        })
    };
    let mut hatch = Hatch::solid();
    hatch.is_associative = true;
    hatch.seed_points.push(Vector2::new(5.0, 1.0));
    let mut outer = BoundaryPath::with_flags(BoundaryPathFlags::EXTERNAL);
    outer.edges = vec![
        edge((0.0, 0.0), (10.0, 0.0)),
        edge((10.0, 0.0), (10.0, 10.0)),
        edge((10.0, 10.0), (0.0, 10.0)),
        edge((0.0, 10.0), (0.0, 0.0)),
    ];
    outer.boundary_handles = vec![outer_line];
    hatch.add_path(outer);
    let mut hole = BoundaryPath::with_flags(BoundaryPathFlags::DEFAULT);
    hole.edges = vec![
        edge((3.0, 3.0), (7.0, 3.0)),
        edge((7.0, 3.0), (7.0, 7.0)),
        edge((7.0, 7.0), (3.0, 7.0)),
        edge((3.0, 7.0), (3.0, 3.0)),
    ];
    hole.boundary_handles = vec![hole_line];
    hatch.add_path(hole);
    doc.add_entity(EntityType::Hatch(hatch)).unwrap();

    let mut text = Text::with_value("TYREX 2D 12.5", Vector3::new(1.5, -2.5, 0.0));
    text.height = 2.75;
    text.oblique_angle = 0.1;
    doc.add_entity(EntityType::Text(text)).unwrap();

    let mut mtext = MText::with_value("Line one\\PLine two", Vector3::new(-4.0, 8.25, 0.0));
    mtext.height = 3.5;
    mtext.rectangle_width = 120.0;
    mtext.rotation = 0.45;
    doc.add_entity(EntityType::MText(mtext)).unwrap();

    // An associative linear dimension with its dependency object in its reactors.
    let dimension = doc
        .add_entity(EntityType::Dimension(Dimension::Linear(
            DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0)),
        )))
        .unwrap();
    let dependency = doc.allocate_handle();
    doc.objects.insert(
        dependency,
        ObjectType::Associative(AssociativeObject {
            handle: dependency,
            owner: doc.header.named_objects_dict_handle,
            dxf_name: "ASSOCDIMDEPENDENCYBODY".to_string(),
            cpp_class_name: "AcDbAssocDimDependencyBody".to_string(),
            data: AssociativeData::DimDependencyBody(AssocDimDependencyBody {
                dependency_body_version: 1,
                base_version: 2,
                name: "TYREX_LINEAR".to_string(),
                class_version: 1,
            }),
            ..Default::default()
        }),
    );
    doc.get_entity_mut(dimension)
        .unwrap()
        .common_mut()
        .reactors
        .push(dependency);

    // An insert of a block that holds one line.
    let mut record = BlockRecord::new("TYREX_DOOR");
    record.handle = doc.allocate_handle();
    record.block_entity_handle = doc.allocate_handle();
    record.block_end_handle = doc.allocate_handle();
    let door = record.handle;
    doc.block_records.add(record).unwrap();
    // An entity owned by a block record is routed into that block by add_entity.
    let mut inner = Line::from_coords(0.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    inner.common.owner_handle = door;
    doc.add_entity(EntityType::Line(inner)).unwrap();
    let mut insert =
        Insert::new("TYREX_DOOR", Vector3::new(10.5, 20.25, 0.0)).with_scale(2.0, 1.5, 1.0);
    insert.rotation = std::f64::consts::FRAC_PI_4;
    doc.add_entity(EntityType::Insert(insert)).unwrap();

    let dir = TempDir::new("core");
    for name in ["core.dxf", "core.dwg"] {
        let path = dir.path(name);
        save_as_version(&doc, &path, DxfVersion::AC1032).expect("save");
        let opened = load_file(&path).expect("open");
        assert_same_entities(name, &doc, &opened);
    }
}

#[test]
fn nan_entity_save_reports_error_and_keeps_the_file_and_document() {
    let dir = TempDir::new("nan");
    let path = dir.path("drawing.dxf");

    let mut good = CadDocument::with_version(DxfVersion::AC1032);
    good.add_entity(EntityType::Line(Line::from_coords(
        0.0, 0.0, 0.0, 10.0, 0.0, 0.0,
    )))
    .unwrap();
    save_as_version(&good, &path, DxfVersion::AC1032).expect("first save");
    let before_bytes = std::fs::read(&path).unwrap();

    let mut bad = CadDocument::with_version(DxfVersion::AC1032);
    let mut line = Line::from_coords(0.0, 0.0, 0.0, 10.0, 10.0, 0.0);
    line.end.y = f64::NAN;
    bad.add_entity(EntityType::Line(line)).unwrap();
    let document_before = format!("{bad:?}");

    let error = save_as_version(&bad, &path, DxfVersion::AC1032)
        .expect_err("a NaN endpoint must not be saved");
    assert!(error.contains("group code 21"), "{error}");
    assert!(error.contains("LINE entity handle"), "{error}");

    assert_eq!(
        std::fs::read(&path).unwrap(),
        before_bytes,
        "the existing drawing was replaced or truncated"
    );
    assert_eq!(
        std::fs::read_dir(&dir.0).unwrap().count(),
        1,
        "a temporary save file was left behind"
    );
    assert_eq!(format!("{bad:?}"), document_before, "the document changed");

    let fresh = dir.path("fresh.dxf");
    assert!(save_as_version(&bad, &fresh, DxfVersion::AC1032).is_err());
    assert!(
        !fresh.exists(),
        "a failed save created the destination file"
    );
}

/// Whether `pattern` (bytes, most significant bit of each byte first, as DWG
/// streams are written) occurs at any bit offset of `bytes`.
fn contains_bit_pattern(bytes: &[u8], pattern: &[u8]) -> bool {
    let bit = |data: &[u8], index: usize| (data[index / 8] >> (7 - index % 8)) & 1;
    let bits = bytes.len() * 8;
    let needed = pattern.len() * 8;
    (0..bits.saturating_sub(needed) + 1).any(|offset| {
        (0..needed).all(|index| bit(bytes, offset + index) == bit(pattern, index))
    })
}

// An angular dimension is 90 degrees in the drawing, and its measurement is
// radians in both file formats (DXF group 42, DWG actual measurement): a
// saved drawing carries pi/2 and opens back as 90 degrees.
#[test]
fn angular_measurement_is_radians_in_dxf_and_dwg_and_degrees_in_the_drawing() {
    use codec::entities::DimensionAngular3Pt;

    let mut doc = CadDocument::with_version(DxfVersion::AC1015);
    let mut dim = DimensionAngular3Pt::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 0.0),
        Vector3::new(0.0, 10.0, 0.0),
    );
    dim.definition_point = Vector3::new(5.0, 5.0, 0.0);
    doc.add_entity(EntityType::Dimension(Dimension::Angular3Pt(dim)))
        .unwrap();

    let dir = TempDir::new("angular");
    for name in ["angular.dxf", "angular.dwg"] {
        let path = dir.path(name);
        save_as_version(&doc, &path, DxfVersion::AC1015).expect("save");
        let opened = load_file(&path).expect("open");
        let measured = opened
            .entities()
            .find_map(|entity| match entity {
                EntityType::Dimension(dimension) => {
                    Some(dimension.base().actual_measurement)
                }
                _ => None,
            })
            .expect("the dimension survives");
        assert!(
            (measured - 90.0).abs() < 1e-9,
            "{name}: reopened measurement {measured}"
        );
    }

    let radians = std::f64::consts::FRAC_PI_2;
    let dxf = std::fs::read_to_string(dir.path("angular.dxf")).unwrap();
    let lines: Vec<&str> = dxf.lines().map(str::trim).collect();
    let stored: Vec<f64> = lines
        .chunks(2)
        .filter(|pair| pair.len() == 2 && pair[0] == "42")
        .filter_map(|pair| pair[1].parse::<f64>().ok())
        .collect();
    assert!(
        stored.iter().any(|value| (value - radians).abs() < 1e-9),
        "DXF group 42 must hold pi/2, got {stored:?}"
    );

    // The DWG stores the same measurement as a bit double: search the file for
    // the little-endian bytes of pi/2 at any bit offset.
    let dwg = std::fs::read(dir.path("angular.dwg")).unwrap();
    let pattern = radians.to_le_bytes();
    assert!(
        contains_bit_pattern(&dwg, &pattern),
        "the DWG must store the measurement as pi/2 radians"
    );
}

/// T6-G: groups keep their name, description, selectable flag, unnamed flag,
/// members and the reactor each member holds, through DXF and DWG.
#[test]
fn groups_survive_dxf_and_dwg_save_and_open() {
    use crate::scene::{NewGroup, Scene};

    let mut scene = Scene::new();
    let mut line = |x: f64| {
        scene.add_entity(EntityType::Line(Line::from_coords(x, 0.0, 0.0, x + 1.0, 0.0, 0.0)))
    };
    let (a, b, c) = (line(0.0), line(1.0), line(2.0));
    let _ungrouped = line(3.0);
    scene
        .insert_group(NewGroup {
            name: Some("MYG".to_string()),
            description: "two lines".to_string(),
            selectable: false,
            handles: vec![a, b],
        })
        .expect("named group");
    scene
        .insert_group(NewGroup {
            name: None,
            description: String::new(),
            selectable: true,
            handles: vec![c],
        })
        .expect("unnamed group");

    let dir = TempDir::new("groups");
    for name in ["groups.dxf", "groups.dwg"] {
        let path = dir.path(name);
        save_as_version(&scene.document, &path, DxfVersion::AC1032).expect("save");
        let opened = load_file(&path).expect("open");

        let groups: Vec<_> = opened
            .objects
            .values()
            .filter_map(|object| match object {
                ObjectType::Group(group) => Some(group.clone()),
                _ => None,
            })
            .collect();
        let named = groups
            .iter()
            .find(|group| group.name == "MYG")
            .unwrap_or_else(|| panic!("{name}: the named group comes back by name"));
        assert_eq!(named.description, "two lines", "{name}: description");
        assert!(!named.selectable, "{name}: selectable flag");
        assert!(!named.unnamed, "{name}: a named group is not unnamed");
        let unnamed = groups
            .iter()
            .find(|group| group.unnamed)
            .unwrap_or_else(|| panic!("{name}: the unnamed group keeps its unnamed flag"));
        assert_eq!(unnamed.name, "*A1", "{name}: unnamed group name");
        assert!(unnamed.selectable, "{name}: unnamed group is selectable");

        let x_of = |handle: codec::Handle| match opened.get_entity(handle) {
            Some(EntityType::Line(line)) => line.start.x,
            other => panic!("{name}: member is not a line: {other:?}"),
        };
        let mut named_xs: Vec<f64> = named.entities.iter().map(|h| x_of(*h)).collect();
        named_xs.sort_by(f64::total_cmp);
        assert_eq!(named_xs, vec![0.0, 1.0], "{name}: members of the named group");
        assert_eq!(
            unnamed.entities.iter().map(|h| x_of(*h)).collect::<Vec<_>>(),
            vec![2.0],
            "{name}: members of the unnamed group"
        );

        for member in &named.entities {
            let reactors = opened.get_entity(*member).map(|e| e.common().reactors.clone());
            assert!(
                reactors.is_some_and(|r| r.contains(&named.handle)),
                "{name}: a member keeps the named group as a reactor"
            );
        }
        let ungrouped: Vec<_> = drawn_entities(&opened)
            .into_iter()
            .filter(|e| matches!(e, EntityType::Line(l) if l.start.x == 3.0))
            .collect();
        assert_eq!(ungrouped.len(), 1, "{name}: the ungrouped line is drawn");
        assert!(ungrouped[0].common().reactors.is_empty(), "{name}: ungrouped line has no reactor");
    }
}
