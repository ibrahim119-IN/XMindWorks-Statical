//! OC02 regressions through the existing application query/measure owners.

use codec::entities::{Ellipse, Line, LwPolyline, LwVertex, Spline};
use codec::types::{Vector2, Vector3};
use codec::EntityType;
use serde_json::{json, Value};

use crate::app::OpenCADStudio;
use crate::entities::traits::EntityTypeOps;

fn add(app: &mut OpenCADStudio, entity: EntityType) -> codec::Handle {
    app.tabs[app.active_tab].scene.add_entity(entity)
}

fn handle_text(handle: codec::Handle) -> String {
    format!("{:X}", handle.value())
}

fn read(app: &mut OpenCADStudio, request: Value) -> Value {
    app.control_request(request).0
}

fn assert_near(actual: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: expected {expected:.16}, got {actual:.16} (tol {tolerance})"
    );
}

#[test]
fn control_query_keeps_a_micrometre_line_intersection() {
    let mut app = OpenCADStudio::new_for_test();
    let first = add(
        &mut app,
        EntityType::Line(Line::from_coords(-5e-7, 0.0, 0.0, 5e-7, 0.0, 0.0)),
    );
    let second = add(
        &mut app,
        EntityType::Line(Line::from_coords(0.0, -5e-7, 0.0, 0.0, 5e-7, 0.0)),
    );

    let result = read(
        &mut app,
        json!({
            "op":"query",
            "intersections":[handle_text(first), handle_text(second)]
        }),
    );

    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["count"], 1, "{result}");
    let point = result["intersections"][0]["point"].as_array().unwrap();
    assert_near(point[0].as_f64().unwrap(), 0.0, 1e-12, "intersection x");
    assert_near(point[1].as_f64().unwrap(), 0.0, 1e-12, "intersection y");
}

#[test]
fn control_measure_retains_unit_square_area_at_large_coordinates() {
    let mut app = OpenCADStudio::new_for_test();
    let origin = 1_000_000_000.0;
    let mut square = LwPolyline::default();
    square.is_closed = true;
    square.elevation = 23.0;
    square.vertices = vec![
        LwVertex::from_coords(origin, origin),
        LwVertex::from_coords(origin + 1.0, origin),
        LwVertex::from_coords(origin + 1.0, origin + 1.0),
        LwVertex::from_coords(origin, origin + 1.0),
    ];
    let handle = add(&mut app, EntityType::LwPolyline(square));

    let result = read(
        &mut app,
        json!({"op":"measure","handles":[handle_text(handle)]}),
    );

    assert_eq!(result["ok"], true, "{result}");
    let curve = &result["measurements"][0]["curve"];
    assert_eq!(curve["closed"], true, "{result}");
    assert_near(
        curve["area"].as_f64().unwrap(),
        1.0,
        1e-9,
        "unit-square area",
    );
    assert_near(
        curve["length"].as_f64().unwrap(),
        4.0,
        1e-9,
        "unit-square length",
    );
}

#[test]
fn control_measure_reports_source_spline_bounds_in_its_elevated_plane() {
    let mut app = OpenCADStudio::new_for_test();
    let mut spline = Spline::new();
    spline.degree = 2;
    spline.normal = Vector3::UNIT_Z;
    spline.control_points = vec![
        Vector3::new(0., 0., 7.),
        Vector3::new(1., 2., 7.),
        Vector3::new(2., 0., 7.),
    ];
    spline.knots = vec![0., 0., 0., 1., 1., 1.];
    let handle = add(&mut app, EntityType::Spline(spline));
    let result = read(
        &mut app,
        json!({"op":"measure","handles":[handle_text(handle)]}),
    );
    assert_eq!(result["ok"], true, "{result}");
    let bounds = &result["measurements"][0]["bounds"];
    assert_eq!(bounds["min"], json!([0., 0., 7.]));
    let max = bounds["max"].as_array().unwrap();
    for (coordinate, expected) in max.iter().zip([2., 1., 7.]) {
        assert_near(
            coordinate.as_f64().unwrap(),
            expected,
            1e-10,
            "source bound",
        );
    }
}

#[test]
fn control_query_projects_an_ellipse_point_to_the_source_curve() {
    let mut app = OpenCADStudio::new_for_test();
    let (a, b, cx, cy, parameter, offset) = (
        5.0_f64,
        2.0_f64,
        31.0_f64,
        -17.0_f64,
        std::f64::consts::PI / 7.0,
        0.375_f64,
    );
    let mut ellipse = Ellipse::default();
    ellipse.center = Vector3::new(cx, cy, 9.0);
    ellipse.major_axis = Vector3::new(a, 0.0, 0.0);
    ellipse.minor_axis_ratio = b / a;
    ellipse.normal = Vector3::UNIT_Z;
    let handle = add(&mut app, EntityType::Ellipse(ellipse));

    let (sin_t, cos_t) = parameter.sin_cos();
    let expected = [cx + a * cos_t, cy + b * sin_t];
    let mut normal = [cos_t / a, sin_t / b];
    let normal_length = normal[0].hypot(normal[1]);
    normal[0] /= normal_length;
    normal[1] /= normal_length;
    let query = [
        expected[0] + offset * normal[0],
        expected[1] + offset * normal[1],
    ];

    let result = read(
        &mut app,
        json!({"op":"query","type":"Ellipse","near":query,"limit":1}),
    );

    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["entities"][0]["handle"], handle_text(handle));
    let closest = result["entities"][0]["closest_point"].as_array().unwrap();
    assert_near(
        closest[0].as_f64().unwrap(),
        expected[0],
        1e-8,
        "ellipse closest x",
    );
    assert_near(
        closest[1].as_f64().unwrap(),
        expected[1],
        1e-8,
        "ellipse closest y",
    );
    assert_near(
        result["entities"][0]["distance"].as_f64().unwrap(),
        offset,
        1e-8,
        "ellipse nearest distance",
    );
}

#[test]
fn control_query_finds_a_rational_spline_on_a_narrow_knot_span() {
    let mut app = OpenCADStudio::new_for_test();
    let mut spline = Spline::new();
    spline.degree = 1;
    spline.flags.rational = true;
    spline.flags.planar = true;
    spline.control_points = vec![
        Vector3::new(-10.0, 1.0, 0.0),
        Vector3::new(10.0, 1.0, 0.0),
        Vector3::new(-10.0, 10.0, 0.0),
        Vector3::new(10.0, -10.0, 0.0),
    ];
    spline.knots = vec![0.0, 0.0, 0.5, 0.999_999, 1.0, 1.0];
    spline.weights = vec![1.0, 2.0, 1.0, 3.0];
    spline.normal = Vector3::UNIT_Z;
    let handle = add(&mut app, EntityType::Spline(spline));

    let result = read(
        &mut app,
        json!({"op":"query","type":"Spline","near":[0.0,0.0],"limit":1}),
    );

    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["entities"][0]["handle"], handle_text(handle));
    let entity = &result["entities"][0];
    assert!(entity["distance"].as_f64().unwrap() < 1e-8, "{result}");
    let closest = entity["closest_point"].as_array().unwrap();
    assert!(closest[0].as_f64().unwrap().abs() < 1e-8, "{result}");
    assert!(closest[1].as_f64().unwrap().abs() < 1e-8, "{result}");
}

#[test]
fn control_query_chooses_the_nearer_branch_of_a_spline_bowtie() {
    let mut app = OpenCADStudio::new_for_test();
    let mut spline = Spline::new();
    spline.degree = 1;
    spline.control_points = vec![
        Vector3::new(-1.0, -1.0, 0.0),
        Vector3::new(1.0, 1.0, 0.0),
        Vector3::new(-1.0, 1.0, 0.0),
        Vector3::new(1.0, -1.0, 0.0),
    ];
    spline.knots = vec![0.0, 0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0, 1.0];
    spline.normal = Vector3::UNIT_Z;
    let handle = add(&mut app, EntityType::Spline(spline));

    let result = read(
        &mut app,
        json!({"op":"query","type":"Spline","near":[0.2,0.05],"limit":1}),
    );

    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["entities"][0]["handle"], handle_text(handle));
    let closest = result["entities"][0]["closest_point"].as_array().unwrap();
    assert_near(
        closest[0].as_f64().unwrap(),
        0.125,
        1e-8,
        "nearer bowtie branch x",
    );
    assert_near(
        closest[1].as_f64().unwrap(),
        0.125,
        1e-8,
        "nearer bowtie branch y",
    );
}

#[test]
fn control_query_preserves_both_intersection_parameters_on_a_spline_bowtie() {
    let mut app = OpenCADStudio::new_for_test();
    let mut spline = Spline::new();
    spline.degree = 1;
    spline.control_points = vec![
        Vector3::new(-1.0, -1.0, 0.0),
        Vector3::new(1.0, 1.0, 0.0),
        Vector3::new(-1.0, 1.0, 0.0),
        Vector3::new(1.0, -1.0, 0.0),
    ];
    spline.knots = vec![0.0, 0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0, 1.0];
    spline.normal = Vector3::UNIT_Z;
    let spline_handle = add(&mut app, EntityType::Spline(spline));
    let line_handle = add(
        &mut app,
        EntityType::Line(Line::from_coords(-2.0, 0.0, 0.0, 2.0, 0.0, 0.0)),
    );

    let result = read(
        &mut app,
        json!({
            "op":"query",
            "intersections":[handle_text(spline_handle), handle_text(line_handle)]
        }),
    );

    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["count"], 2, "{result}");
    let crossings = result["intersections"].as_array().unwrap();
    for crossing in crossings {
        let point = crossing["point"].as_array().unwrap();
        assert_near(
            point[0].as_f64().unwrap(),
            0.0,
            1e-9,
            "bowtie intersection x",
        );
        assert_near(
            point[1].as_f64().unwrap(),
            0.0,
            1e-9,
            "bowtie intersection y",
        );
        assert_near(
            crossing["parameter_second"].as_f64().unwrap(),
            0.5,
            1e-9,
            "line intersection parameter",
        );
    }
    let mut spline_parameters = crossings
        .iter()
        .map(|crossing| crossing["parameter_first"].as_f64().unwrap())
        .collect::<Vec<_>>();
    spline_parameters.sort_by(|left, right| left.partial_cmp(right).unwrap());
    assert_near(
        spline_parameters[0],
        1.0 / 6.0,
        1e-8,
        "first bowtie branch parameter",
    );
    assert_near(
        spline_parameters[1],
        5.0 / 6.0,
        1e-8,
        "second bowtie branch parameter",
    );
}

#[test]
fn lwpolyline_mass_properties_use_the_area_centroid_with_arc_bite_and_wcs_plane() {
    let mut app = OpenCADStudio::new_for_test();
    let (tx, ty, elevation) = (1_000_000_000.0, -1_000_000_000.0, 37.0);
    let mut outline = LwPolyline::default();
    outline.is_closed = true;
    outline.elevation = elevation;
    outline.normal = Vector3::UNIT_Z;
    outline.vertices = vec![
        LwVertex::with_bulge(Vector2::new(tx, ty), 1.0),
        LwVertex::from_coords(tx + 4.0, ty),
        LwVertex::from_coords(tx + 4.0, ty + 1.0),
        LwVertex::from_coords(tx + 1.0, ty + 1.0),
        LwVertex::from_coords(tx + 1.0, ty + 4.0),
        LwVertex::from_coords(tx, ty + 4.0),
    ];
    let entity = EntityType::LwPolyline(outline.clone());
    let handle = add(&mut app, entity.clone());
    let stored = app.tabs[app.active_tab]
        .scene
        .document
        .get_entity(handle)
        .expect("the test polyline is stored in the app document");
    let props = stored.mass_props().expect("LWPOLYLINE mass properties");

    // The chord-bounded concave L has area 7 and first moments 19/2 in X/Y.
    // The positive bulge on its bottom edge adds the lower half-disc of radius
    // 2: area 2π, X moment 4π, and Y moment −16/3.
    let expected_area = 7.0 + 2.0 * std::f64::consts::PI;
    let expected_local_x = (19.0 / 2.0 + 4.0 * std::f64::consts::PI) / expected_area;
    let expected_local_y = (25.0 / 6.0) / expected_area;
    assert_near(props.area, expected_area, 1e-8, "LWPOLYLINE area");
    assert_near(props.cx, tx + expected_local_x, 2e-6, "WCS area-centroid x");
    assert_near(props.cy, ty + expected_local_y, 2e-6, "WCS area-centroid y");

    // MassProps retains its existing XY-only contract; verify the source
    // curve's plane lift separately so the adapter has not lost the elevation.
    let planar = crate::entities::curve::entity_curve(&EntityType::LwPolyline(outline))
        .expect("the planar source curve");
    let centroid = planar
        .curve
        .enclosed_centroid()
        .expect("nonzero enclosed area");
    let world = planar.plane.point_at(centroid);
    assert_near(world[0], tx + expected_local_x, 2e-6, "lifted centroid x");
    assert_near(world[1], ty + expected_local_y, 2e-6, "lifted centroid y");
    assert_near(world[2], elevation, 1e-12, "lifted centroid z");
}

#[test]
fn control_measure_and_centroid_preserve_a_tilted_y_normal_source_plane() {
    let mut app = OpenCADStudio::new_for_test();
    let mut square = LwPolyline::default();
    square.is_closed = true;
    square.elevation = 7.0;
    square.normal = Vector3::new(0.0, 1.0, 0.0);
    square.vertices = vec![
        LwVertex::from_coords(0.0, 0.0),
        LwVertex::from_coords(2.0, 0.0),
        LwVertex::from_coords(2.0, 2.0),
        LwVertex::from_coords(0.0, 2.0),
    ];
    let entity = EntityType::LwPolyline(square);
    let handle = add(&mut app, entity.clone());
    let stored = app.tabs[app.active_tab]
        .scene
        .document
        .get_entity(handle)
        .expect("the tilted source polyline is stored in the app document");
    let props = stored.mass_props().expect("LWPOLYLINE mass properties");
    assert_near(props.cx, -1.0, 1e-12, "tilted WCS centroid x");
    assert_near(props.cy, 7.0, 1e-12, "tilted WCS centroid y");

    let planar = crate::entities::curve::entity_curve(stored)
        .expect("the source curve remains planar on its tilted frame");
    assert!(!planar.plane.is_xy_aligned());
    let start = planar.point_at(0.0);
    assert_near(start[0], 0.0, 1e-12, "tilted source start x");
    assert_near(start[1], 7.0, 1e-12, "tilted source start y");
    assert_near(start[2], 0.0, 1e-12, "tilted source start z");
    let center = planar
        .curve
        .enclosed_centroid()
        .expect("nonzero enclosed area");
    let world = planar.plane.point_at(center);
    assert_near(world[0], -1.0, 1e-12, "tilted centroid x");
    assert_near(world[1], 7.0, 1e-12, "tilted centroid y");
    assert_near(world[2], 1.0, 1e-12, "tilted centroid z");

    // The app measurement contract remains scalar and planar: it reports
    // true source-curve length and area without exposing a new 3D schema.
    let result = read(
        &mut app,
        json!({"op":"measure","handles":[handle_text(handle)]}),
    );
    assert_eq!(result["ok"], true, "{result}");
    let curve = &result["measurements"][0]["curve"];
    assert_near(curve["area"].as_f64().unwrap(), 4.0, 1e-12, "tilted area");
    assert_near(
        curve["length"].as_f64().unwrap(),
        8.0,
        1e-12,
        "tilted length",
    );
}

#[test]
fn control_measure_does_not_flatten_a_nonplanar_spline() {
    let mut app = OpenCADStudio::new_for_test();
    let mut spline = Spline::new();
    spline.degree = 1;
    spline.control_points = vec![
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(1.0, 0.0, 0.0),
        Vector3::new(0.0, 1.0, 0.0),
        Vector3::new(0.0, 0.0, 1.0),
    ];
    spline.knots = vec![0.0, 0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0, 1.0];
    spline.normal = Vector3::UNIT_Z;
    let entity = EntityType::Spline(spline);
    assert!(crate::entities::curve::entity_curve(&entity).is_none());
    let handle = add(&mut app, entity);

    let result = read(
        &mut app,
        json!({"op":"measure","handles":[handle_text(handle)]}),
    );

    assert_eq!(result["ok"], true, "{result}");
    assert!(result["measurements"][0]["curve"].is_null(), "{result}");
}

#[test]
fn control_query_keeps_the_exact_endpoint_after_a_few_ulp_knot_span() {
    let mut app = OpenCADStudio::new_for_test();
    let mut spline = Spline::new();
    spline.degree = 1;
    spline.normal = Vector3::UNIT_Z;
    spline.control_points = vec![
        Vector3::new(-10., 0., 0.),
        Vector3::new(0., 0., 0.),
        Vector3::new(1., 0., 0.),
    ];
    spline.knots = vec![0., 0., 1. - 2_f64.powi(-50), 1., 1.];
    let handle = add(&mut app, EntityType::Spline(spline));
    let result = read(
        &mut app,
        json!({"op":"query","handle":handle_text(handle),"near":[1.,0.]}),
    );
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["entities"][0]["parameter"], json!(1.0), "{result}");
    assert_eq!(
        result["entities"][0]["closest_point"],
        json!([1., 0.]),
        "{result}"
    );
    assert_eq!(result["entities"][0]["distance"], json!(0.0), "{result}");
}

#[test]
fn control_measure_keeps_a_nonsmooth_source_knot_peak() {
    let mut app = OpenCADStudio::new_for_test();
    let mut spline = Spline::new();
    spline.degree = 1;
    spline.normal = Vector3::UNIT_Z;
    spline.control_points = vec![
        Vector3::new(0., 0., 7.),
        Vector3::new(1., 2., 7.),
        Vector3::new(2., 0., 7.),
    ];
    spline.knots = vec![0., 0., 0.5, 1., 1.];
    let handle = add(&mut app, EntityType::Spline(spline));
    let result = read(
        &mut app,
        json!({"op":"measure","handles":[handle_text(handle)]}),
    );
    assert_eq!(result["ok"], true, "{result}");
    let measurement = &result["measurements"][0];
    assert_eq!(measurement["bounds"]["min"], json!([0., 0., 7.]));
    assert_eq!(measurement["bounds"]["max"], json!([2., 2., 7.]));
    assert_near(
        measurement["curve"]["length"].as_f64().unwrap(),
        2. * 5_f64.sqrt(),
        1e-12,
        "piecewise linear length",
    );
}

#[test]
fn control_measure_uses_separate_full_multiplicity_span_lengths_and_plane_z() {
    let mut app = OpenCADStudio::new_for_test();
    let mut spline = Spline::new();
    spline.degree = 1;
    spline.normal = Vector3::UNIT_Z;
    spline.control_points = vec![
        Vector3::new(0., 0., 7.),
        Vector3::new(1., 20., 7.),
        Vector3::new(1., 0., 7.),
        Vector3::new(2., 1., 7.),
    ];
    spline.knots = vec![0., 0., 0.5, 0.5, 1., 1.];
    let handle = add(&mut app, EntityType::Spline(spline));
    let result = read(
        &mut app,
        json!({"op":"measure","handles":[handle_text(handle)]}),
    );
    assert_eq!(result["ok"], true, "{result}");
    let measured = &result["measurements"][0];
    assert_near(
        measured["curve"]["length"].as_f64().unwrap(),
        401_f64.sqrt() + 2_f64.sqrt(),
        1e-12,
        "separate source span length",
    );
    assert_eq!(
        measured["bounds"],
        json!({"min":[0.,0.,7.],"max":[2.,20.,7.]})
    );
}
