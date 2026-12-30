//! Save and reopen for every EntityType variant. Each variant has its own test. One entity of the
//! variant is committed to a drawing through `Scene::add_entity`, the path the app adds entities by.
//! The drawing is saved through the app's save path as DXF and as DWG and reopened through its open
//! path. The reopened drawing must write the same DXF text as the drawing it came from; for DWG the
//! ENTITIES section is compared, since the header and tables are the writer's own. The Table case
//! also compares its BLOCKS section, with anonymous block names compared by use. A variant that
//! changes or loses something on that path is ignored with its difference named in the test, and a
//! field a format declares lossy is excepted in the test that names it, with the reason.

use std::f64::consts::TAU;

use codec::entities::{
    Arc, AttributeDefinition, AttributeEntity, Block, BlockEnd, Body, Circle, Dimension,
    DimensionAligned, Ellipse, Face3D, Hatch, Helix, Insert, Leader, Light, Line, LwPolyline,
    LwVertex, MLine, MText, Mesh, MultiLeader, Ole2Frame, Point, PolyfaceMesh, PolygonMeshEntity,
    Polyline, Polyline2D, Polyline3D, RasterImage, Ray, Region, SectionSymbol, Shape, Solid,
    Solid3D, Spline, Surface, SurfaceKind, Table, Text, Tolerance, Underlay, UnderlayType,
    UnknownEntity, Vertex2D, Vertex3D, Vertex3DPolyline, ViewBorder, Viewport, Wipeout, XLine,
};
use codec::types::{Transform, Vector2, Vector3};
use codec::{CadDocument, DxfVersion, EntityType};
use OpenCADStudio::io;
use OpenCADStudio::scene::Scene;

/// The version the round trip writes, the current AutoCAD release.
const VERSION: DxfVersion = DxfVersion::AC1032;

fn saved(document: &CadDocument, ext: &str) -> Vec<u8> {
    io::save_to_bytes(document, ext, VERSION)
        .unwrap_or_else(|error| panic!("{ext} save failed: {error}"))
}

fn dxf_text(document: &CadDocument) -> String {
    String::from_utf8(saved(document, "dxf")).expect("DXF is text")
}

/// The ENTITIES section of a DXF text. The header and tables are the writer's own (version,
/// handle seed, code page), so a DWG comparison looks at the drawn objects only.
fn entities_section(text: &str) -> &str {
    let start = text
        .find("ENTITIES")
        .expect("the DXF has an ENTITIES section");
    let end = text[start..]
        .find("ENDSEC")
        .map(|at| start + at)
        .expect("the section ends");
    &text[start..end]
}

/// The first line where two DXF texts differ, so a failure does not print two whole drawings.
fn first_difference(before: &str, after: &str) -> String {
    let before_lines: Vec<&str> = before.lines().collect();
    let after_lines: Vec<&str> = after.lines().collect();
    match before_lines
        .iter()
        .zip(after_lines.iter())
        .position(|(old, new)| old != new)
    {
        Some(at) => format!(
            "line {} is {:?} before and {:?} after (the line above is {:?})",
            at + 1,
            before_lines[at],
            after_lines[at],
            before_lines[at.saturating_sub(1)]
        ),
        None => format!(
            "{} lines before and {} after",
            before_lines.len(),
            after_lines.len()
        ),
    }
}

/// Commits `entity` to a new drawing, then checks its DXF and DWG save and reopen.
fn check_round_trip(name: &str, entity: EntityType) {
    let mut scene = Scene::new();
    let handle = scene.add_entity(entity);
    assert!(!handle.is_null(), "{name}: the drawing refused the entity");
    check_saved_and_reopened(name, &scene);
}

/// The BLOCKS section of a DXF text: the block definitions and their contents.
fn blocks_section(text: &str) -> &str {
    let start = text
        .find("\r\nBLOCKS\r\n")
        .map(|at| at + 2)
        .expect("the DXF has a BLOCKS section");
    let end = text[start..]
        .find("ENDSEC")
        .map(|at| start + at)
        .expect("the section ends");
    &text[start..end]
}

/// The length of an anonymous block name at the start of `text`: `*`, then T, U or D, then digits.
/// Zero when the text does not start with one.
fn anonymous_name_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    if bytes.len() < 3 || bytes[0] != b'*' || !matches!(bytes[1], b'T' | b'U' | b'D') {
        return 0;
    }
    let digits = bytes[2..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digits == 0 {
        0
    } else {
        2 + digits
    }
}

/// The text with each anonymous block name (*T, *U or *D and digits) replaced by a placeholder
/// numbered in order of first use. Two texts agree when every reference points at the same block,
/// whatever the block's number, so AutoCAD's renumbering on save and open does not count.
fn anonymous_names_by_use(text: &str) -> String {
    let mut names: Vec<&str> = Vec::new();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('*') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let len = anonymous_name_len(tail);
        if len == 0 {
            out.push('*');
            rest = &tail[1..];
            continue;
        }
        let name = &tail[..len];
        let index = match names.iter().position(|seen| *seen == name) {
            Some(index) => index,
            None => {
                names.push(name);
                names.len() - 1
            }
        };
        out.push_str(&format!("*{}#{index}", &name[1..2]));
        rest = &tail[len..];
    }
    out.push_str(rest);
    out
}

/// Saves the drawing as DXF and as DWG, reopens each copy and checks it against the drawing.
fn check_saved_and_reopened(name: &str, scene: &Scene) {
    check_saved_and_reopened_with(name, scene, |text| entities_section(text).to_string());
}

/// As `check_saved_and_reopened`, comparing the DWG copy through `dwg_view` (the part of the DXF
/// text the DWG copy must keep).
fn check_saved_and_reopened_with(name: &str, scene: &Scene, dwg_view: fn(&str) -> String) {
    let original = dxf_text(&scene.document);

    let reopened = io::load_bytes("round_trip.dxf", saved(&scene.document, "dxf"))
        .unwrap_or_else(|error| panic!("{name}: DXF reopen failed: {error}"));
    let again = dxf_text(&reopened);
    assert!(
        again == original,
        "{name}: DXF changed across a save and reopen: {}",
        first_difference(&original, &again)
    );

    let reopened = io::load_bytes("round_trip.dwg", saved(&scene.document, "dwg"))
        .unwrap_or_else(|error| panic!("{name}: DWG reopen failed: {error}"));
    let again = dxf_text(&reopened);
    let (expected, actual) = (dwg_view(&original), dwg_view(&again));
    assert!(
        actual == expected,
        "{name}: DWG changed across a save and reopen: {}",
        first_difference(&expected, &actual)
    );
}

/// One test per variant: `round_trip_test!(name, "Variant", { entity })` checks the entity, and
/// `round_trip_test!(name, "Variant", ignore = "T1-017: ...", { entity })` keeps a failing one
/// ignored, with the difference in its reason.
macro_rules! round_trip_test {
    ($name:ident, $variant:literal, ignore = $reason:literal, $entity:expr) => {
        #[test]
        #[ignore = $reason]
        fn $name() {
            check_round_trip($variant, $entity);
        }
    };
    ($name:ident, $variant:literal, $entity:expr) => {
        #[test]
        fn $name() {
            check_round_trip($variant, $entity);
        }
    };
}

fn point3(x: f64, y: f64) -> Vector3 {
    Vector3::new(x, y, 0.0)
}

round_trip_test!(point_round_trip, "Point", {
    let mut point = Point::new();
    point.location = point3(3.0, 4.0);
    EntityType::Point(point)
});

round_trip_test!(line_round_trip, "Line", {
    let mut line = Line::new();
    line.start = point3(1.0, 2.0);
    line.end = point3(30.0, 40.0);
    EntityType::Line(line)
});

round_trip_test!(circle_round_trip, "Circle", {
    let mut circle = Circle::new();
    circle.center = point3(5.0, 6.0);
    circle.radius = 7.5;
    EntityType::Circle(circle)
});

round_trip_test!(arc_round_trip, "Arc", {
    let mut arc = Arc::new();
    arc.center = point3(1.0, 1.0);
    arc.radius = 4.0;
    arc.start_angle = 0.25;
    arc.end_angle = 2.0;
    EntityType::Arc(arc)
});

round_trip_test!(ellipse_round_trip, "Ellipse", {
    let mut ellipse = Ellipse::new();
    ellipse.center = point3(0.0, 0.0);
    ellipse.major_axis = point3(10.0, 0.0);
    ellipse.minor_axis_ratio = 0.5;
    ellipse.start_parameter = 0.0;
    ellipse.end_parameter = TAU;
    EntityType::Ellipse(ellipse)
});

round_trip_test!(lwpolyline_round_trip, "LwPolyline", {
    let mut polyline = LwPolyline::new();
    polyline.vertices = vec![
        LwVertex {
            location: Vector2::new(0.0, 0.0),
            bulge: 0.5,
            start_width: 0.0,
            end_width: 0.0,
            vertex_id: 0,
        },
        LwVertex {
            location: Vector2::new(20.0, 0.0),
            bulge: 0.0,
            start_width: 1.0,
            end_width: 2.0,
            vertex_id: 0,
        },
    ];
    polyline.is_closed = false;
    EntityType::LwPolyline(polyline)
});

round_trip_test!(text_round_trip, "Text", {
    let mut text = Text::new();
    text.insertion_point = point3(2.0, 3.0);
    text.value = "TYREX".to_string();
    text.height = 2.5;
    EntityType::Text(text)
});

round_trip_test!(mtext_round_trip, "MText", {
    let mut mtext = MText::default();
    mtext.insertion_point = point3(4.0, 5.0);
    mtext.value = "TYREX MTEXT".to_string();
    mtext.height = 3.0;
    mtext.rectangle_width = 60.0;
    EntityType::MText(mtext)
});

round_trip_test!(ray_round_trip, "Ray", {
    EntityType::Ray(Ray::new(point3(1.0, 1.0), point3(0.0, 1.0)))
});

round_trip_test!(xline_round_trip, "XLine", {
    EntityType::XLine(XLine::new(point3(-1.0, 2.0), point3(1.0, 0.0)))
});

round_trip_test!(
    polyline_round_trip,
    "Polyline",
    {
        let mut polyline = Polyline::new();
        polyline.vertices = vec![
            Vertex3D::new(point3(0.0, 0.0)),
            Vertex3D::new(point3(10.0, 5.0)),
        ];
        EntityType::Polyline(polyline)
    }
);

round_trip_test!(polyline2d_round_trip, "Polyline2D", {
    let mut polyline = Polyline2D::new();
    polyline.vertices = vec![
        Vertex2D::new(point3(0.0, 0.0)),
        Vertex2D::new(point3(10.0, 5.0)),
    ];
    EntityType::Polyline2D(polyline)
});

round_trip_test!(
    polyline3d_round_trip,
    "Polyline3D",
    {
        let mut polyline = Polyline3D::new();
        polyline.vertices = vec![
            Vertex3DPolyline::new(Vector3::new(0.0, 0.0, 0.0)),
            Vertex3DPolyline::new(Vector3::new(10.0, 5.0, 3.0)),
        ];
        EntityType::Polyline3D(polyline)
    }
);

round_trip_test!(helix_round_trip, "Helix", {
    EntityType::Helix(Box::new(Helix::new()))
});

round_trip_test!(spline_round_trip, "Spline", {
    let mut spline = Spline::new();
    spline.degree = 3;
    spline.knots = vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
    spline.control_points = vec![
        point3(0.0, 0.0),
        point3(3.0, 6.0),
        point3(7.0, 6.0),
        point3(10.0, 0.0),
    ];
    EntityType::Spline(spline)
});

round_trip_test!(dimension_round_trip, "Dimension", {
    EntityType::Dimension(Dimension::Aligned(DimensionAligned::new(
        point3(0.0, 0.0),
        point3(10.0, 0.0),
    )))
});

round_trip_test!(hatch_round_trip, "Hatch", {
    EntityType::Hatch(Hatch::new())
});

round_trip_test!(solid_round_trip, "Solid", {
    EntityType::Solid(Solid::new(
        point3(0.0, 0.0),
        point3(10.0, 0.0),
        point3(0.0, 5.0),
        point3(10.0, 5.0),
    ))
});

round_trip_test!(face3d_round_trip, "Face3D", {
    EntityType::Face3D(Face3D::new(
        point3(0.0, 0.0),
        point3(10.0, 0.0),
        point3(10.0, 5.0),
        point3(0.0, 5.0),
    ))
});

/// The block is defined through the app's BLOCK path, so the reference names a block the drawing
/// holds. That path converts the line into a reference to the new block, which stays in the drawing.
#[test]
fn insert_round_trip() {
    let mut scene = Scene::new();
    let mut line = Line::new();
    line.start = point3(0.0, 0.0);
    line.end = point3(4.0, 0.0);
    let line = scene.add_entity(EntityType::Line(line));
    scene
        .create_block_from_entities(
            &[line],
            "TYREX_BLOCK",
            &Transform::identity(),
            &Transform::identity(),
        )
        .expect("the block is created");
    let handle = scene.add_entity(EntityType::Insert(Insert::new(
        "TYREX_BLOCK",
        point3(1.0, 2.0),
    )));
    assert!(
        !handle.is_null(),
        "Insert: the drawing refused the reference"
    );
    check_saved_and_reopened("Insert", &scene);
}

round_trip_test!(block_round_trip, "Block", {
    EntityType::Block(Block::new("TYREX_BLOCK", point3(0.0, 0.0)))
});

round_trip_test!(block_end_round_trip, "BlockEnd", {
    EntityType::BlockEnd(BlockEnd::new())
});

round_trip_test!(viewport_round_trip, "Viewport", {
    EntityType::Viewport(Viewport::new())
});

round_trip_test!(attribute_definition_round_trip, "AttributeDefinition", {
    EntityType::AttributeDefinition(AttributeDefinition::new(
        "TAG1".to_string(),
        "Prompt".to_string(),
        "V1".to_string(),
    ))
});

round_trip_test!(attribute_entity_round_trip, "AttributeEntity", {
    EntityType::AttributeEntity(AttributeEntity::new("TAG1".to_string(), "V2".to_string()))
});

round_trip_test!(leader_round_trip, "Leader", {
    EntityType::Leader(Leader::new())
});

round_trip_test!(multileader_round_trip, "MultiLeader", {
    EntityType::MultiLeader(Box::new(MultiLeader::new()))
});

round_trip_test!(mline_round_trip, "MLine", {
    EntityType::MLine(MLine::new())
});

round_trip_test!(mesh_round_trip, "Mesh", EntityType::Mesh(Mesh::new()));

round_trip_test!(raster_image_round_trip, "RasterImage", {
    EntityType::RasterImage(RasterImage::new(
        "tyrex-sample.png",
        point3(0.0, 0.0),
        100.0,
        50.0,
    ))
});

round_trip_test!(solid3d_round_trip, "Solid3D", {
    EntityType::Solid3D(Solid3D::new())
});

round_trip_test!(region_round_trip, "Region", {
    EntityType::Region(Region::new())
});

round_trip_test!(body_round_trip, "Body", {
    EntityType::Body(Body::new())
});

round_trip_test!(surface_round_trip, "Surface", {
    EntityType::Surface(Box::new(Surface::new(SurfaceKind::Plane)))
});

/// AutoCAD renumbers anonymous blocks (*T, *U, *D) on every save and open, so the table's block is
/// compared by use rather than by name: its reference, the owner link and the block's contents
/// (ENTITIES and BLOCKS) must agree, and a link that breaks still differs.
#[test]
fn table_round_trip() {
    let mut scene = Scene::new();
    let handle = scene.add_entity(EntityType::Table(Box::new(Table::new(
        point3(0.0, 0.0),
        2,
        2,
    ))));
    assert!(!handle.is_null(), "Table: the drawing refused the entity");
    check_saved_and_reopened_with("Table", &scene, |text| {
        anonymous_names_by_use(&format!(
            "{}{}",
            entities_section(text),
            blocks_section(text)
        ))
    });
}

/// A link to a block must still break when the block is renumbered: the same reference under a new
/// number is equal, and a reference that moves to another block is not.
#[test]
fn anonymous_block_names_compare_by_use_and_still_see_a_broken_link() {
    let linked = "  2\r\n*T1\r\n 340\r\n*T1\r\n";
    let renumbered = "  2\r\n*T0\r\n 340\r\n*T0\r\n";
    let broken = "  2\r\n*T1\r\n 340\r\n*T0\r\n";
    assert_eq!(
        anonymous_names_by_use(linked),
        anonymous_names_by_use(renumbered)
    );
    assert_ne!(
        anonymous_names_by_use(linked),
        anonymous_names_by_use(broken)
    );
}

round_trip_test!(tolerance_round_trip, "Tolerance", {
    EntityType::Tolerance(Tolerance::new())
});

round_trip_test!(polyface_mesh_round_trip, "PolyfaceMesh", {
    EntityType::PolyfaceMesh(PolyfaceMesh::new())
});

round_trip_test!(wipeout_round_trip, "Wipeout", {
    EntityType::Wipeout(Wipeout::new())
});

round_trip_test!(shape_round_trip, "Shape", {
    EntityType::Shape(Shape::new())
});

round_trip_test!(underlay_round_trip, "Underlay", {
    EntityType::Underlay(Underlay::new(UnderlayType::Pdf))
});

// No Seqend case: a SEQEND is not an object on its own. It only closes a POLYLINE or INSERT
// sequence, so a codec that drops a lone SEQEND is correct. The Polyline cases write their own.

round_trip_test!(ole2frame_round_trip, "Ole2Frame", {
    EntityType::Ole2Frame(Ole2Frame::new())
});

round_trip_test!(polygon_mesh_round_trip, "PolygonMesh", {
    EntityType::PolygonMesh(PolygonMeshEntity::new())
});

round_trip_test!(light_round_trip, "Light", {
    EntityType::Light(Light::new())
});

round_trip_test!(section_symbol_round_trip, "SectionSymbol", {
    EntityType::SectionSymbol(SectionSymbol::new())
});

round_trip_test!(view_border_round_trip, "ViewBorder", {
    EntityType::ViewBorder(ViewBorder::new())
});

round_trip_test!(extended_round_trip, "Extended", {
    use codec::entities::{EntityCommon, ExtendedEntity, ExtendedEntityData};
    EntityType::Extended(Box::new(ExtendedEntity {
        common: EntityCommon::new(),
        data: ExtendedEntityData::Camera {
            view_handle: codec::Handle::NULL,
        },
    }))
});

round_trip_test!(unknown_round_trip, "Unknown", {
    EntityType::Unknown(UnknownEntity::new("ACAD_PROXY_ENTITY"))
});
