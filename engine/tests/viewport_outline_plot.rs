//! A non-rectangular viewport plots its content clipped to its true outline,
//! not to its bounding rectangle. Checked on the projected plot geometry that
//! `Scene::plot_wire_groups` and `Scene::viewport_plot_fills` hand to the PDF
//! and print exporters.
#![cfg(not(target_arch = "wasm32"))]

use codec::entities::hatch::{BoundaryEdge, BoundaryPath, LineEdge};
use codec::entities::{Hatch, Line, LwPolyline, LwVertex, Viewport};
use codec::types::{Vector2, Vector3};
use codec::EntityType;
use OpenCADStudio::scene::Scene;

const EPS: f64 = 1e-3;

/// Even-odd containment of `p` in the closed ring.
fn inside(ring: &[[f64; 2]], p: [f64; 2]) -> bool {
    let n = ring.len();
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (ring[j], ring[i]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if p[0] < x {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

fn distance_to_ring(ring: &[[f64; 2]], p: [f64; 2]) -> f64 {
    let n = ring.len();
    (0..n)
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len2 = dx * dx + dy * dy;
            let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
            let (x, y) = (a[0] + dx * t, a[1] + dy * t);
            (p[0] - x).hypot(p[1] - y)
        })
        .fold(f64::INFINITY, f64::min)
}

/// Inside the ring, or within `EPS` of its outline.
fn inside_or_on(ring: &[[f64; 2]], p: [f64; 2]) -> bool {
    inside(ring, p) || distance_to_ring(ring, p) <= EPS
}

fn ring(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    points.to_vec()
}

/// Paper space of `Layout1` in the bundled fixture, with a closed clip
/// boundary and a viewport that shows the model through it.
///
/// The viewport is 40 x 40 paper units centred on (50, 50) and shows 100 model
/// units high, so the scale is 0.4 and the model point (50, 50) lands on the
/// viewport centre.
fn polygonal_viewport(outline: &[[f64; 2]]) -> Scene {
    let mut scene = Scene::new();
    scene.document = OpenCADStudio::io::load_bytes(
        "embedded-image-print.dxf",
        include_bytes!("fixtures/embedded-image-print.dxf").to_vec(),
    )
    .expect("fixture DXF with a Layout1");

    scene.set_current_layout("Layout1".into());
    let mut clip = LwPolyline::new();
    clip.is_closed = true;
    clip.vertices = outline
        .iter()
        .map(|p| LwVertex::new(Vector2::new(p[0], p[1])))
        .collect();
    let clip_handle = scene.add_entity(EntityType::LwPolyline(clip));

    let mut viewport = Viewport::new();
    viewport.center = Vector3::new(50.0, 50.0, 0.0);
    viewport.width = 40.0;
    viewport.height = 40.0;
    viewport.view_height = 100.0;
    viewport.view_center = Vector3::new(50.0, 50.0, 0.0);
    viewport.id = 2;
    viewport.status.is_on = true;
    viewport.status.non_rectangular_clipping = true;
    viewport.clip_boundary_handle = clip_handle;
    scene.add_entity(EntityType::Viewport(viewport));
    scene
}

fn add_model_line(scene: &mut Scene, start: [f64; 2], end: [f64; 2]) {
    scene.set_current_layout("Model".into());
    let mut line = Line::new();
    line.start = Vector3::new(start[0], start[1], 0.0);
    line.end = Vector3::new(end[0], end[1], 0.0);
    scene.add_entity(EntityType::Line(line));
    scene.set_current_layout("Layout1".into());
}

fn model_points(scene: &Scene) -> Vec<[f64; 2]> {
    let (_, model) = scene.plot_wire_groups(None);
    model
        .iter()
        .flat_map(|w| w.points.iter())
        .filter(|p| p[0].is_finite() && p[1].is_finite())
        .map(|p| [p[0] as f64, p[1] as f64])
        .collect()
}

#[test]
fn triangular_outline_clips_wires_to_its_edges() {
    // Triangle with its base on y = 30 and apex at (50, 70). At y = 50 its
    // edges sit at x = 40 and x = 60.
    let outline = ring(&[[30.0, 30.0], [70.0, 30.0], [50.0, 70.0]]);
    let mut scene = polygonal_viewport(&outline);
    // Model line through the viewport centre, far wider than the outline.
    add_model_line(&mut scene, [-100.0, 50.0], [200.0, 50.0]);

    let points = model_points(&scene);
    assert!(!points.is_empty(), "the line must reach the plot");
    for p in &points {
        assert!(
            inside_or_on(&outline, *p),
            "plotted point {p:?} lies outside the triangular outline"
        );
    }
    // The cut ends sit exactly on the two slanted edges.
    for x in [40.0, 60.0] {
        assert!(
            points
                .iter()
                .any(|p| (p[0] - x).abs() < EPS && (p[1] - 50.0).abs() < EPS),
            "no clipped end at x = {x} on the outline"
        );
    }
}

#[test]
fn concave_outline_removes_the_notch() {
    // A U open at the top: the notch spans x in (40, 60) for y > 40, so the
    // line at y = 50 must end at x = 40 and resume at x = 60.
    let outline = ring(&[
        [30.0, 30.0],
        [70.0, 30.0],
        [70.0, 70.0],
        [60.0, 70.0],
        [60.0, 40.0],
        [40.0, 40.0],
        [40.0, 70.0],
        [30.0, 70.0],
    ]);
    let mut scene = polygonal_viewport(&outline);
    add_model_line(&mut scene, [-100.0, 50.0], [200.0, 50.0]);

    let points = model_points(&scene);
    assert!(!points.is_empty());
    for p in &points {
        assert!(
            inside_or_on(&outline, *p),
            "plotted point {p:?} lies outside the U-shaped outline"
        );
        assert!(
            !(p[0] > 40.0 + EPS && p[0] < 60.0 - EPS),
            "plotted point {p:?} falls inside the notch"
        );
    }
    for x in [30.0, 40.0, 60.0, 70.0] {
        assert!(
            points
                .iter()
                .any(|p| (p[0] - x).abs() < EPS && (p[1] - 50.0).abs() < EPS),
            "no clipped end at x = {x}"
        );
    }
}

#[test]
fn solid_hatch_is_clipped_to_the_outline_area() {
    // Triangle outline; the hatch square (paper 30..110 x 30..70) contains it,
    // so the plotted hatch covers exactly the triangle's area of 800.
    let outline = ring(&[[30.0, 30.0], [70.0, 30.0], [50.0, 70.0]]);
    let mut scene = polygonal_viewport(&outline);
    scene.set_current_layout("Model".into());
    let mut path = BoundaryPath::new();
    for (s, e) in [
        ((0.0, 0.0), (200.0, 0.0)),
        ((200.0, 0.0), (200.0, 100.0)),
        ((200.0, 100.0), (0.0, 100.0)),
        ((0.0, 100.0), (0.0, 0.0)),
    ] {
        path.edges.push(BoundaryEdge::Line(LineEdge {
            start: Vector2::new(s.0, s.1),
            end: Vector2::new(e.0, e.1),
        }));
    }
    let mut hatch = Hatch::new();
    hatch.paths.push(path);
    scene.add_entity(EntityType::Hatch(hatch));
    scene.populate_hatches_from_document();
    scene.set_current_layout("Layout1".into());
    scene.populate_hatches_from_document();

    let (_, hatches, _, _, _) = scene.viewport_plot_fills();
    assert!(!hatches.is_empty(), "the solid hatch must reach the plot");
    let mut area = 0.0;
    for hatch in &hatches {
        // Each ring is NaN-separated; sum the shoelace area of every ring.
        let mut current: Vec<[f64; 2]> = Vec::new();
        let mut close = |current: &mut Vec<[f64; 2]>| {
            if current.len() >= 3 {
                let n = current.len();
                let s: f64 = (0..n)
                    .map(|i| {
                        let (a, b) = (current[i], current[(i + 1) % n]);
                        a[0] * b[1] - b[0] * a[1]
                    })
                    .sum();
                area += 0.5 * s;
            }
            current.clear();
        };
        for p in hatch.boundary.iter() {
            if p[0].is_nan() || p[1].is_nan() {
                close(&mut current);
                continue;
            }
            let q = [p[0] as f64, p[1] as f64];
            assert!(
                inside_or_on(&outline, q),
                "hatch vertex {q:?} lies outside the outline"
            );
            current.push(q);
        }
        close(&mut current);
    }
    assert!(
        (area.abs() - 800.0).abs() < 0.05,
        "clipped hatch area should equal the triangle's 800, got {area}"
    );
}

#[test]
fn degenerate_outline_plots_nothing_in_its_viewport() {
    // Two vertices enclose no area; the viewport shows nothing, as the screen.
    let outline = ring(&[[30.0, 30.0], [70.0, 30.0]]);
    let mut scene = polygonal_viewport(&outline);
    add_model_line(&mut scene, [-100.0, 50.0], [200.0, 50.0]);
    assert!(model_points(&scene).is_empty());
}

#[test]
fn viewport_solid_fill_is_projected_onto_the_sheet() {
    // A 2D SOLID crossing a rectangular viewport: its fill must print on the
    // sheet inside the viewport, not at its model-space coordinates.
    let mut scene = Scene::new();
    scene.document = OpenCADStudio::io::load_bytes(
        "embedded-image-print.dxf",
        include_bytes!("fixtures/embedded-image-print.dxf").to_vec(),
    )
    .expect("fixture DXF with a Layout1");
    scene.set_current_layout("Model".into());
    // FILLMODE on: a solid is filled, not drawn as an outline.
    scene.document.header.fill_mode = true;
    let solid = codec::entities::Solid::new(
        Vector3::new(-100.0, 40.0, 0.0),
        Vector3::new(200.0, 40.0, 0.0),
        Vector3::new(-100.0, 60.0, 0.0),
        Vector3::new(200.0, 60.0, 0.0),
    );
    scene.add_entity(EntityType::Solid(solid));
    scene.set_current_layout("Layout1".into());
    let mut viewport = Viewport::new();
    viewport.center = Vector3::new(50.0, 50.0, 0.0);
    viewport.width = 40.0;
    viewport.height = 40.0;
    viewport.view_height = 100.0;
    viewport.view_center = Vector3::new(50.0, 50.0, 0.0);
    viewport.id = 2;
    viewport.status.is_on = true;
    scene.add_entity(EntityType::Viewport(viewport));

    let (_, model) = scene.plot_wire_groups(None);
    let fills: Vec<[f32; 3]> = model
        .iter()
        .flat_map(|w| w.fill_tris.iter().copied())
        .collect();
    assert!(!fills.is_empty(), "the solid's fill must reach the plot");
    for p in &fills {
        assert!(
            (30.0..=70.0).contains(&(p[0] as f64)) && (30.0..=70.0).contains(&(p[1] as f64)),
            "solid fill vertex {p:?} is not on the viewport's sheet area"
        );
    }
    // Clipped to the viewport: x 30..70 by y 46..54 (the solid's paper band).
    let area: f64 = model
        .iter()
        .flat_map(|w| w.fill_tris.chunks_exact(3))
        .map(|t| {
            let (a, b, c) = (t[0], t[1], t[2]);
            let cr = (b[0] as f64 - a[0] as f64) * (c[1] as f64 - a[1] as f64)
                - (c[0] as f64 - a[0] as f64) * (b[1] as f64 - a[1] as f64);
            0.5 * cr.abs()
        })
        .sum();
    assert!(
        (area - 320.0).abs() < 0.05,
        "clipped solid fill area should be 40 x 8 = 320, got {area}"
    );
}

/// A rectangular paper viewport over model space, 40 x 40 units centred on
/// (50, 50) with a scale of 0.4, carrying the given plot switches.
fn plot_switch_scene(hide_plot: bool, shade_plot_mode: i16) -> Scene {
    let mut scene = Scene::new();
    scene.document = OpenCADStudio::io::load_bytes(
        "embedded-image-print.dxf",
        include_bytes!("fixtures/embedded-image-print.dxf").to_vec(),
    )
    .expect("fixture DXF with a Layout1");
    scene.set_current_layout("Layout1".into());
    let mut viewport = Viewport::new();
    viewport.center = Vector3::new(50.0, 50.0, 0.0);
    viewport.width = 40.0;
    viewport.height = 40.0;
    viewport.view_height = 100.0;
    viewport.view_center = Vector3::new(50.0, 50.0, 0.0);
    viewport.id = 2;
    viewport.status.is_on = true;
    viewport.status.hide_plot = hide_plot;
    viewport.shade_plot_mode = shade_plot_mode;
    viewport.render_mode = codec::entities::ViewportRenderMode::GouraudShaded;
    scene.add_entity(EntityType::Viewport(viewport));
    scene
}

#[test]
fn hide_plot_viewport_plots_no_content() {
    let mut scene = plot_switch_scene(true, 0);
    add_model_line(&mut scene, [-100.0, 50.0], [200.0, 50.0]);
    assert!(
        model_points(&scene).is_empty(),
        "a Plot=No viewport must not plot"
    );
    let (_, hatches, wipeouts, _, _) = scene.viewport_plot_fills();
    assert!(hatches.is_empty() && wipeouts.is_empty());
}

#[test]
fn viewport_shade_plot_property_selects_the_plotted_fills() {
    // A 3-D face crossing the viewport: its fill is kept for As Displayed and
    // Rendered, and removed for Wireframe.
    fn fill_count(shade_plot_mode: i16) -> usize {
        let mut scene = plot_switch_scene(false, shade_plot_mode);
        scene.set_current_layout("Model".into());
        let face = codec::entities::Face3D::new(
            Vector3::new(-100.0, 40.0, 0.0),
            Vector3::new(200.0, 40.0, 0.0),
            Vector3::new(200.0, 60.0, 0.0),
            Vector3::new(-100.0, 60.0, 0.0),
        );
        scene.add_entity(EntityType::Face3D(face));
        scene.set_current_layout("Layout1".into());
        let (_, model) = scene.plot_wire_groups(None);
        model.iter().map(|w| w.fill_tris.len()).sum()
    }
    assert!(
        fill_count(0) > 0,
        "As Displayed keeps the viewport's rendered fill"
    );
    assert_eq!(fill_count(1), 0, "Wireframe shade plot removes 3-D fills");
    assert!(fill_count(3) > 0, "Rendered shade plot keeps the 3-D fill");
}

/// A Hidden viewport cuts each edge where a 3-D face stands in front of it.
#[test]
fn hidden_viewport_removes_the_edges_a_face_covers() {
    // Face at z = 0 spans model x 20..80, y 30..70 and is nearer the viewer than
    // the line at z = -5, which runs along y = 50 through all of it. At the
    // viewport's 0.4 scale, the face covers paper x 38..62 of the line.
    let mut scene = plot_switch_scene(false, 2);
    scene.set_current_layout("Model".into());
    let face = codec::entities::Face3D::new(
        Vector3::new(20.0, 30.0, 0.0),
        Vector3::new(80.0, 30.0, 0.0),
        Vector3::new(80.0, 70.0, 0.0),
        Vector3::new(20.0, 70.0, 0.0),
    );
    scene.add_entity(EntityType::Face3D(face));
    let mut line = Line::new();
    line.start = Vector3::new(-100.0, 50.0, -5.0);
    line.end = Vector3::new(200.0, 50.0, -5.0);
    scene.add_entity(EntityType::Line(line));
    scene.set_current_layout("Layout1".into());

    let points = model_points(&scene);
    let on_line: Vec<f64> = points
        .iter()
        .filter(|p| (p[1] - 50.0).abs() < EPS)
        .map(|p| p[0])
        .collect();
    assert!(
        !on_line.is_empty(),
        "the line must still plot outside the face"
    );
    assert!(
        on_line.iter().all(|&x| x < 38.0 + EPS || x > 62.0 - EPS),
        "no part of the line behind the face may plot: {on_line:?}"
    );
    for x in [38.0, 62.0] {
        assert!(
            on_line.iter().any(|&p| (p - x).abs() < EPS),
            "the cut must end exactly on the face's edge at x = {x}"
        );
    }
}
