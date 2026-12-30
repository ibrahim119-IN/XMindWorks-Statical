use crate::scene::Scene;
use codec::entities::hatch::{BoundaryEdge, BoundaryPath, Hatch, PolylineEdge, SplineEdge};
use codec::types::{Vector2, Vector3};
use kernel::geom2d::{refine_spline_boundary, triangulate_rings, Curve, NurbsCurve};
use kernel::tessellation::DEFAULT_ANGLE;

fn narrow(clearance: f64, offset: [f64; 2]) -> NurbsCurve {
    let line = |a: [f64; 2], b: [f64; 2]| {
        [
            a,
            std::array::from_fn(|i| a[i] + (b[i] - a[i]) / 3.0),
            std::array::from_fn(|i| a[i] + 2.0 * (b[i] - a[i]) / 3.0),
            b,
        ]
    };
    let [a, b, c, d, e, f] = [
        [-1.0, -1.0],
        [0.0, -1.0],
        [0.0, 1.0],
        [clearance, 0.999],
        [-0.5, 1.5],
        [-1.0, 1.5],
    ];
    // The returning cubic passes close to the vertical side b--c.
    let spans = [
        line(a, b),
        line(b, c),
        line(c, d),
        [d, [clearance, 1.1], [-0.3, 1.5], e],
        line(e, f),
        line(f, a),
    ];
    let mut controls = vec![a];
    for span in spans {
        controls.extend_from_slice(&span[1..]);
    }
    for p in &mut controls {
        for i in 0..2 {
            p[i] += offset[i];
        }
    }
    let mut knots = vec![0.0; 4];
    for i in 1..6 {
        knots.extend([i as f64; 3]);
    }
    knots.extend([6.0; 4]);
    NurbsCurve::new(3, controls, knots, None).unwrap()
}

fn edge(spline: NurbsCurve) -> BoundaryEdge {
    BoundaryEdge::Spline(SplineEdge {
        degree: spline.degree() as i32,
        rational: false,
        periodic: false,
        knots: spline.knots().to_vec(),
        control_points: spline
            .control_points()
            .iter()
            .map(|p| Vector3::new(p[0], p[1], 0.0))
            .collect(),
        fit_points: Vec::new(),
        start_tangent: Vector2::new(0.0, 0.0),
        end_tangent: Vector2::new(0.0, 0.0),
    })
}

fn rectangle(a: [f64; 2], b: [f64; 2], offset: [f64; 2]) -> BoundaryPath {
    let points = [a, [b[0], a[1]], b, [a[0], b[1]]]
        .map(|p| Vector2::new(p[0] + offset[0], p[1] + offset[1]));
    let mut path = BoundaryPath::new();
    path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(
        points.to_vec(),
        true,
    )));
    path
}

#[test]
fn narrow_fill_preserves_corners_holes_and_shared_origin() {
    let curve = narrow(0.00001, [0.0; 2]);
    let area: f64 = (0..6)
        .map(|i| {
            Curve::Nurbs(curve.trimmed(i as f64 / 6.0, (i + 1) as f64 / 6.0).unwrap())
                .enclosed_area()
        })
        .sum();
    for (offset, shuffled, multiple) in [
        ([0.0; 2], false, false),
        ([1e6, -1e6], false, false),
        ([0.0; 2], true, true),
        ([1e6, -1e6], true, true),
    ] {
        let spline = narrow(0.00001, offset);
        let mut path = BoundaryPath::new();
        path.edges = if shuffled {
            let (a, b) = spline.split_at(0.5).unwrap();
            vec![edge(b), edge(a.reversed())]
        } else {
            vec![edge(spline.clone())]
        };
        let mut hatch = Hatch::new();
        hatch.is_solid = true;
        hatch.paths.push(path);
        if multiple {
            hatch.paths.extend([
                rectangle([-0.8, -0.8], [-0.2, -0.2], offset),
                rectangle([-0.6, -0.6], [-0.4, -0.4], offset),
                rectangle([1.0, -1.0], [2.0, 2.5], offset),
            ]);
        }
        let model = Scene::hatch_model_from_dxf(&hatch, [1.0; 4]).unwrap();
        if multiple {
            assert_eq!(model.world_origin, [offset[0] + 0.5, offset[1] + 0.75]);
        }
        let project = |p: [f64; 2]| {
            [
                (p[0] - model.world_origin[0]) as f32,
                (p[1] - model.world_origin[1]) as f32,
            ]
        };
        let original = Curve::Nurbs(spline.clone()).tessellate_angle(DEFAULT_ANGLE);
        let original: Vec<_> = original
            .into_iter()
            .map(|p| project(p).map(f64::from))
            .collect();
        assert!(triangulate_rings(&[original]).1.is_empty());
        for i in 0..=6 {
            assert!(model
                .boundary
                .contains(&project(spline.point_at(i as f64 / 6.0))));
        }
        assert_eq!(model.boundary_paths.as_deref().unwrap(), &hatch.paths);
        let (vertices, indices) = model.fill_mesh().unwrap();
        assert!(!indices.is_empty());
        let mut filled_area = 0.0;
        for triangle in indices.chunks_exact(3) {
            let [a, b, c] = [triangle[0], triangle[1], triangle[2]]
                .map(|i| vertices[i as usize].map(f64::from));
            let twice_area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            assert!(twice_area > 0.0);
            filled_area += twice_area * 0.5;
            if multiple {
                let p =
                    [0, 1].map(|i| (a[i] + b[i] + c[i]) / 3.0 + model.world_origin[i] - offset[i]);
                let inside = |lo, hi| p.iter().all(|&v| v > lo && v < hi);
                assert!(!inside(-0.8, -0.2) || inside(-0.6, -0.4));
            }
        }
        let expected = area + if multiple { 3.5 - 0.36 + 0.04 } else { 0.0 };
        assert!(
            (filled_area - expected).abs() < 0.001,
            "{filled_area} vs {expected}"
        );
    }
}

#[test]
fn valid_samples_are_unchanged_and_invalid_samples_stay_rejected() {
    for clearance in [0.01, 0.000001, 0.000002, 0.000005] {
        let spline = narrow(clearance, [0.0; 2]);
        let original = Curve::Nurbs(spline.clone()).tessellate_angle(DEFAULT_ANGLE);
        let mut path = BoundaryPath::new();
        path.edges.push(edge(spline));
        let mut hatch = Hatch::new();
        hatch.is_solid = true;
        hatch.paths.push(path);
        let model = Scene::hatch_model_from_dxf(&hatch, [1.0; 4]).unwrap();
        let expected: Vec<_> = original
            .iter()
            .map(|p| {
                [
                    (p[0] - model.world_origin[0]) as f32,
                    (p[1] - model.world_origin[1]) as f32,
                ]
            })
            .collect();
        assert_eq!(model.boundary.as_ref(), &expected);
        assert_eq!(model.fill_mesh().unwrap().1.is_empty(), clearance < 0.01);
    }
    let curve = Curve::Nurbs(narrow(0.01, [0.0; 2]));
    assert!(refine_spline_boundary(
        &curve.tessellate_angle(DEFAULT_ANGLE),
        || panic!("valid path resampled"),
        |p| p,
        1e-5
    )
    .unwrap()
    .is_none());
    assert!(refine_spline_boundary(
        &vec![[0.0; 2]; 16_385],
        || panic!("size cap ignored"),
        |p| p,
        1e-5
    )
    .is_err());
}

#[test]
fn recovered_spline_boundary_is_kept_past_the_old_vertex_cap() {
    let curve = Curve::Nurbs(narrow(0.00001, [0.0; 2]));
    let original = curve.tessellate_angle(DEFAULT_ANGLE);
    let Curve::Nurbs(spline) = curve.clone() else {
        unreachable!()
    };
    let mut path = BoundaryPath::new();
    path.edges.push(edge(spline));
    let mut hatch = Hatch::new();
    hatch.is_solid = true;
    hatch.paths.push(path);
    let count = 16_384 - original.len() - 2;
    let points = (0..count)
        .map(|i| {
            let angle = std::f64::consts::TAU * i as f64 / count as f64;
            Vector2::new(1.5 + 0.5 * angle.cos(), 0.75 + 1.75 * angle.sin())
        })
        .collect();
    let mut other = BoundaryPath::new();
    other.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(points, true)));
    hatch.paths.push(other);
    let model = Scene::hatch_model_from_dxf(&hatch, [1.0; 4]).unwrap();
    let project = |p: [f64; 2]| {
        [
            (p[0] - model.world_origin[0]) as f32 as f64,
            (p[1] - model.world_origin[1]) as f32 as f64,
        ]
    };
    let chord = kernel::geom2d::boundary_chord_tolerance(&original);
    let refined = refine_spline_boundary(&original, || vec![curve], project, chord)
        .unwrap()
        .expect("the crossed spline is refined");
    assert!(refined.len() > original.len());
    assert!(model.boundary.len() > 16_384, "{}", model.boundary.len());
    let expected: Vec<_> = refined
        .into_iter()
        .map(|p| project(p).map(|v| v as f32))
        .collect();
    assert_eq!(&model.boundary[..expected.len()], expected.as_slice());
}

#[test]
fn hatch_with_twenty_thousand_boundary_vertices_loads_every_loop() {
    let count = 20_000;
    let ring: Vec<Vector2> = (0..count)
        .map(|i| {
            let angle = std::f64::consts::TAU * i as f64 / count as f64;
            Vector2::new(1000.0 * angle.cos(), 1000.0 * angle.sin())
        })
        .collect();
    let mut outer = BoundaryPath::new();
    outer.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(ring, true)));
    let mut hatch = Hatch::new();
    hatch.is_solid = true;
    hatch.paths.push(outer);
    // An island after the big loop: the old cap cut it off, which flipped the
    // even-odd parity for everything after it.
    hatch.paths.push(rectangle([-1.0, -1.0], [1.0, 1.0], [0.0, 0.0]));
    let model = Scene::hatch_model_from_dxf(&hatch, [1.0; 4]).unwrap();
    let finite = model
        .boundary
        .iter()
        .filter(|p| p[0].is_finite() && p[1].is_finite())
        .count();
    assert!(finite >= count + 4, "{finite}");
    let separators = model.boundary.iter().filter(|p| p[0].is_nan()).count();
    assert_eq!(separators, 1);
    assert!(model
        .boundary
        .iter()
        .any(|p| (p[0] - 1.0).abs() < 1e-4 && (p[1] - 1.0).abs() < 1e-4));
    assert!(model.fill_mesh().unwrap().1.len() >= 3 * (count + 4 - 2));
}

#[test]
fn hatch_loops_past_the_old_vertex_cap_are_all_loaded() {
    // Two 10,000-vertex loops and a small island: the second loop crosses the
    // old 16,384 cap, which dropped it and the island after it.
    let ring = |count: usize, radius: f64, offset: f64| -> Vec<Vector2> {
        (0..count)
            .map(|i| {
                let angle = std::f64::consts::TAU * i as f64 / count as f64;
                Vector2::new(
                    offset + radius * angle.cos(),
                    radius * angle.sin(),
                )
            })
            .collect()
    };
    let mut hatch = Hatch::new();
    hatch.is_solid = true;
    for points in [ring(10_000, 1000.0, 0.0), ring(10_000, 100.0, 500.0)] {
        let mut path = BoundaryPath::new();
        path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(points, true)));
        hatch.paths.push(path);
    }
    hatch.paths.push(rectangle([-1.0, -1.0], [1.0, 1.0], [0.0, 0.0]));
    let model = Scene::hatch_model_from_dxf(&hatch, [1.0; 4]).unwrap();
    let separators = model.boundary.iter().filter(|p| p[0].is_nan()).count();
    assert_eq!(separators, 2, "every loop must be kept");
    assert!(model.boundary.len() >= 20_000 + 4);
    assert!(model
        .boundary
        .iter()
        .any(|p| (p[0] - 1.0).abs() < 1e-4 && (p[1] - 1.0).abs() < 1e-4));
    assert!(model
        .boundary
        .iter()
        .any(|p| (p[0] - 600.0).abs() < 1.0 && p[1].abs() < 1.0));
}

#[test]
fn unknown_imported_pattern_keeps_its_name_and_invents_no_lines() {
    let mut hatch = Hatch::new();
    hatch.is_solid = false;
    hatch.pattern = codec::entities::hatch::HatchPattern::new("NO_SUCH_PATTERN_H1B");
    hatch.pattern_type = codec::entities::hatch::HatchPatternType::Predefined;
    hatch.pattern_scale = 1.0;
    hatch.pattern_angle = 0.0;
    hatch.paths.push(rectangle([0.0, 0.0], [10.0, 10.0], [0.0, 0.0]));
    let model = Scene::hatch_model_from_dxf(&hatch, [1.0; 4]).unwrap();
    assert_eq!(model.name, "NO_SUCH_PATTERN_H1B");
    assert!(matches!(
        &model.pattern,
        crate::scene::model::hatch_model::HatchPattern::Pattern(families) if families.is_empty()
    ));
    assert!(model.pattern_raster().segments.is_empty());
    let notices = Scene::unresolved_pattern_notices([&hatch]);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("NO_SUCH_PATTERN_H1B"), "{notices:?}");
}

#[test]
fn refused_spline_boundaries_are_counted_once_per_reason() {
    use kernel::geom2d::BoundaryRecoveryError as Refusal;
    let lines = Scene::sampled_boundary_notice_lines(&[
        Refusal::TooManyPoints { limit: 16_384 },
        Refusal::Degenerate,
        Refusal::TooManyPoints { limit: 16_384 },
    ]);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].starts_with("2 hatch(es)"), "{lines:?}");
    assert!(lines[0].contains("more than 16384 points"), "{lines:?}");
    assert!(lines[1].starts_with("1 hatch(es)"), "{lines:?}");
    assert!(lines[1].contains("no usable extent"), "{lines:?}");
    assert!(Scene::sampled_boundary_notice_lines(&[]).is_empty());
}

#[test]
fn a_hatch_without_a_spline_boundary_has_no_sampled_notice() {
    let hatch = user_defined_hatch(rectangle([0.0, 0.0], [10.0, 10.0], [0.0; 2]), 1.0);
    assert!(Scene::sampled_boundary_notices([&hatch]).is_empty());
    let mut notices = Vec::new();
    let noted = Scene::hatch_model_from_dxf_noting(&hatch, [1.0; 4], &mut notices).unwrap();
    let plain = Scene::hatch_model_from_dxf(&hatch, [1.0; 4]).unwrap();
    assert_eq!(noted.boundary.as_ref(), plain.boundary.as_ref());
    assert!(notices.is_empty(), "{notices:?}");
}

fn user_defined_hatch(boundary: BoundaryPath, spacing: f64) -> Hatch {
    let mut hatch = Hatch::new();
    hatch.is_solid = false;
    hatch.pattern_type = codec::entities::hatch::HatchPatternType::UserDefined;
    hatch.pattern = codec::entities::hatch::HatchPattern::new("_USER");
    hatch.pattern_angle = 0.0;
    hatch.pattern_scale = spacing;
    hatch.paths.push(boundary);
    hatch
}

#[test]
fn dense_pattern_keeps_every_line_inside_the_boundary() {
    // Horizontal lines every 0.3 units across a 2000 x 2000 square: the lines
    // at y = 1000 + 0.3k with 0 < y < 2000 are k in -3333..=3333, 6667 lines,
    // each spanning the full width. The old per-family cap kept 4096 of them.
    let hatch = user_defined_hatch(rectangle([0.0, 0.0], [2000.0, 2000.0], [0.0; 2]), 0.3);
    let model = Scene::hatch_model_from_dxf(&hatch, [1.0; 4]).unwrap();
    let raster = model.pattern_raster();
    assert!(!raster.truncated);
    assert_eq!(raster.segments.len(), 6667);
    assert!(raster
        .segments
        .iter()
        .all(|[a, b]| (b[0] - a[0]).abs() > 1999.0));
}

#[test]
fn pattern_budget_cuts_the_walk_and_says_so() {
    use crate::scene::model::hatch_model::PatternBudget;
    let hatch = user_defined_hatch(rectangle([0.0, 0.0], [2000.0, 2000.0], [0.0; 2]), 0.3);
    let model = Scene::hatch_model_from_dxf(&hatch, [1.0; 4]).unwrap();
    let full = model.pattern_raster().segments;

    let by_segments = model.pattern_raster_with_budget(
        None,
        PatternBudget {
            segments: 100,
            lines: usize::MAX,
        },
    );
    assert!(by_segments.truncated);
    assert_eq!(by_segments.segments.len(), 100);
    assert_eq!(by_segments.segments.as_slice(), &full[..100]);

    let by_lines = model.pattern_raster_with_budget(
        None,
        PatternBudget {
            segments: usize::MAX,
            lines: 10,
        },
    );
    assert!(by_lines.truncated);
    assert!(by_lines.segments.len() <= 10);

    let exact = model.pattern_raster_with_budget(
        None,
        PatternBudget {
            segments: full.len(),
            lines: usize::MAX,
        },
    );
    assert!(!exact.truncated, "a budget equal to the pattern must not report a cut");
    assert_eq!(exact.segments.len(), full.len());
}

#[test]
fn truncation_notice_names_the_hatch_and_what_was_exported() {
    let hatch = user_defined_hatch(rectangle([0.0, 0.0], [20.0, 20.0], [0.0; 2]), 1.0);
    let model = Scene::hatch_model_from_dxf(&hatch, [1.0; 4]).unwrap();
    let notice = model.pattern_truncation_notice(4321);
    assert!(notice.contains("4321"), "{notice}");
    assert!(notice.contains(&model.name), "{notice}");
    let reported = crate::io::pdf_export::export_message(
        "Exported: a.pdf".into(),
        std::slice::from_ref(&notice),
    );
    assert!(reported.starts_with("Exported: a.pdf "), "{reported}");
    assert!(reported.ends_with(&notice), "{reported}");
    assert_eq!(
        crate::io::pdf_export::export_message("Exported: a.pdf".into(), &[]),
        "Exported: a.pdf"
    );
}
