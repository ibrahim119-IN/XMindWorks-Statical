//! R1-001: a hatch fill is evaluated on its own plane. A fill on a tilted or
//! vertical plane, or on a horizontal plane above z = 0, covers exactly the pixels
//! inside its outline, on both the storage and the texture backend. Each readback
//! is compared with the outline projected through the same camera.
use super::depth_tests::{pixels, SIZE};
use super::*;
use crate::scene::model::hatch_model::{FillPlane, HatchModel, HatchPattern};
use crate::scene::view::camera::{Camera, Projection};
use crate::scene::view::render::software_adapter;
use iced::futures::executor::block_on;
use std::sync::Arc;

/// The solid fill colour the readbacks look for (opaque green).
const FILL: [f32; 4] = [0.0, 1.0, 0.0, 1.0];

/// A solid hatch on `plane`, bounded by the plane-local `ring`. Its XY render
/// boundary is the XY projection of that ring, anchored at its first point as
/// the draw command anchors it.
fn plane_hatch(plane: FillPlane, ring: &[[f64; 2]]) -> HatchModel {
    let world: Vec<[f64; 3]> = ring
        .iter()
        .map(|&[u, v]| {
            std::array::from_fn(|axis| {
                plane.origin[axis] + u * plane.x_axis[axis] + v * plane.y_axis[axis]
            })
        })
        .collect();
    let origin = [world[0][0], world[0][1]];
    let boundary: Vec<[f32; 2]> = world
        .iter()
        .map(|p| [(p[0] - origin[0]) as f32, (p[1] - origin[1]) as f32])
        .collect();
    HatchModel { selection_root: None,
        pattern_origin: None,
        pattern_base: None,
        custom_pattern: false,
        render_instance: None,
        world_origin: origin,
        boundary: Arc::new(boundary),
        boundary_wcs: None,
        fill_plane: Some(plane),
        fill_plane_boundary: Some(Arc::new(ring.to_vec())),
        boundary_exterior: None,
        boundary_sources: None,
        boundary_paths: None,
        style: codec::entities::HatchStyleType::Normal,
        pattern: HatchPattern::Solid,
        name: "SOLID".into(),
        color: FILL,
        aci: 0,
        line_weight_px: 1.0,
        angle_offset: 0.0,
        scale: 1.0,
        draw_depth: 0.0,
        plot_viewport: None,
        plot_style_name: None,
    }
}

/// The outline of `ring` on `plane` in world space, closed by repeating its first point.
fn outline_world(plane: &FillPlane, ring: &[[f64; 2]]) -> Vec<[f64; 3]> {
    ring.iter()
        .map(|&[u, v]| {
            std::array::from_fn(|axis| {
                plane.origin[axis] + u * plane.x_axis[axis] + v * plane.y_axis[axis]
            })
        })
        .collect()
}

/// The south-east isometric camera, fitted to the box `min..max`.
fn iso_camera(min: [f64; 3], max: [f64; 3]) -> Camera {
    let mut camera = Camera {
        rotation: glam::Quat::from_rotation_arc(
            glam::Vec3::Z,
            glam::Vec3::new(1.0, -1.0, 1.0).normalize(),
        ),
        projection: Projection::Orthographic,
        ..Camera::default()
    };
    camera.fit_to_bounds_f64(
        glam::DVec3::from_array(min),
        glam::DVec3::from_array(max),
        1.0,
    );
    camera
}

fn pixel(bytes: &[u8], x: usize, y: usize) -> [u8; 3] {
    let offset = (y * SIZE as usize + x) * 4;
    [bytes[offset], bytes[offset + 1], bytes[offset + 2]]
}

fn inside_polygon(x: f64, y: f64, polygon: &[(f64, f64)]) -> bool {
    let mut inside = false;
    let mut j = polygon.len() - 1;
    for i in 0..polygon.len() {
        let (xi, yi) = polygon[i];
        let (xj, yj) = polygon[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn distance_to_outline(x: f64, y: f64, polygon: &[(f64, f64)]) -> f64 {
    let mut best = f64::INFINITY;
    let mut j = polygon.len() - 1;
    for i in 0..polygon.len() {
        let (ax, ay) = polygon[j];
        let (bx, by) = polygon[i];
        let (dx, dy) = (bx - ax, by - ay);
        let length_sq = dx * dx + dy * dy;
        let t = if length_sq > 0.0 {
            (((x - ax) * dx + (y - ay) * dy) / length_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        best = best.min(((ax + dx * t) - x).hypot((ay + dy * t) - y));
        j = i;
    }
    best
}

/// Compares the filled pixels of `bytes` with the interior of the projected outline.
/// Pixels within 1.5 px of the outline are left out, as an edge is not a fill
/// decision. Returns `(filled pixels, mismatched pixels)`.
fn fill_against_outline(
    camera: &Camera,
    bounds: Rectangle,
    bytes: &[u8],
    outline: &[[f64; 3]],
) -> (usize, usize) {
    let polygon: Vec<(f64, f64)> = outline
        .iter()
        .map(|&p| {
            let s = camera
                .project(glam::DVec3::from_array(p), bounds)
                .expect("the outline is in front of the eye");
            (s.x as f64, s.y as f64)
        })
        .collect();
    let (mut filled, mut mismatched) = (0, 0);
    for py in 0..SIZE as usize {
        for px in 0..SIZE as usize {
            let centre = (px as f64 + 0.5, py as f64 + 0.5);
            let [r, g, b] = pixel(bytes, px, py);
            let is_fill = g >= 247 && r <= 8 && b <= 8;
            filled += usize::from(is_fill);
            if distance_to_outline(centre.0, centre.1, &polygon) < 1.5 {
                continue;
            }
            if inside_polygon(centre.0, centre.1, &polygon) != is_fill {
                mismatched += 1;
            }
        }
    }
    (filled, mismatched)
}

/// Renders `hatches` alone on each backend and checks each against its outline.
/// `cases` holds `(name, plane, plane-local ring, camera box min, camera box max)`.
fn check_fills(cases: &[(&str, FillPlane, Vec<[f64; 2]>, [f64; 3], [f64; 3])]) {
    let (_instance, adapter) = software_adapter();
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    for packed in [false, true] {
        let mut limits = adapter.limits();
        if packed {
            limits.max_storage_buffers_per_shader_stage = 0;
        }
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: limits,
            ..Default::default()
        }))
        .expect("GPU device");
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        for (name, plane, ring, min, max) in cases {
            let camera = iso_camera(*min, *max);
            let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
            pipeline.upload_hatches(&device, &queue, &[plane_hatch(*plane, ring)]);
            let uniforms = Uniforms::new(&camera, bounds, false);
            let bytes = pixels(
                &device,
                &queue,
                &mut pipeline,
                &uniforms,
                &[],
                &Default::default(),
            );
            let outline = outline_world(plane, ring);
            let (filled, mismatched) = fill_against_outline(&camera, bounds, &bytes, &outline);
            assert!(
                filled > 300,
                "{name} packed={packed}: only {filled} pixels are filled, the fill is missing"
            );
            assert_eq!(
                mismatched, 0,
                "{name} packed={packed}: {mismatched} pixels disagree with the outline interior"
            );
        }
        assert!(
            block_on(validation.pop()).is_none(),
            "GPU validation failed"
        );
    }
}

/// The rectangle 0..40 by 0..20 in plane coordinates.
fn rectangle() -> Vec<[f64; 2]> {
    vec![[0.0, 0.0], [40.0, 0.0], [40.0, 20.0], [0.0, 20.0]]
}

/// A plane tilted 30 degrees about X, rising from z = 50.
fn tilted_plane() -> FillPlane {
    let (s, c) = (30f64.to_radians().sin(), 30f64.to_radians().cos());
    FillPlane {
        origin: [0.0, 0.0, 50.0],
        x_axis: [1.0, 0.0, 0.0],
        y_axis: [0.0, c, s],
    }
}

/// R1-001: a fill on a plane tilted 30 degrees, at z = 50, covers exactly the
/// pixels inside its outline in an isometric 3D view.
#[test]
#[ignore = "requires a GPU adapter"]
fn tilted_plane_fill_covers_exactly_the_outline_interior() {
    let plane = tilted_plane();
    let (s, c) = (30f64.to_radians().sin(), 30f64.to_radians().cos());
    check_fills(&[(
        "tilted 30 degrees about X at z = 50",
        plane,
        rectangle(),
        [0.0, 0.0, 50.0],
        [40.0, 20.0 * c, 50.0 + 20.0 * s],
    )]);
}

/// R1-001: a fill on a vertical plane (its XY projection is a line) is drawn in 3D
/// and covers exactly its outline.
#[test]
#[ignore = "requires a GPU adapter"]
fn vertical_plane_fill_covers_exactly_the_outline_interior() {
    let plane = FillPlane {
        origin: [0.0, 0.0, 0.0],
        x_axis: [1.0, 0.0, 0.0],
        y_axis: [0.0, 0.0, 1.0],
    };
    check_fills(&[(
        "vertical plane y = 0",
        plane,
        rectangle(),
        [0.0, 0.0, 0.0],
        [40.0, 0.0, 20.0],
    )]);
}

/// R1-001: a horizontal fill above z = 0 is drawn at its own height, so it covers
/// exactly its outline in 3D (the XY fill would sit at z = 0).
#[test]
#[ignore = "requires a GPU adapter"]
fn elevated_horizontal_fill_covers_exactly_the_outline_interior() {
    let plane = FillPlane {
        origin: [0.0, 0.0, 50.0],
        x_axis: [1.0, 0.0, 0.0],
        y_axis: [0.0, 1.0, 0.0],
    };
    check_fills(&[(
        "horizontal plane z = 50",
        plane,
        rectangle(),
        [0.0, 0.0, 50.0],
        [40.0, 20.0, 50.0],
    )]);
}

/// R1-001 control: a plan-view fill on the ground plane keeps the XY path and covers
/// exactly its outline.
#[test]
#[ignore = "requires a GPU adapter"]
fn plan_view_fill_covers_exactly_the_outline_interior() {
    let plane = FillPlane {
        origin: [0.0, 0.0, 0.0],
        x_axis: [1.0, 0.0, 0.0],
        y_axis: [0.0, 1.0, 0.0],
    };
    check_fills(&[(
        "plan view on the ground plane",
        plane,
        rectangle(),
        [0.0, 0.0, 0.0],
        [40.0, 20.0, 0.0],
    )]);
}

/// PF1-017 `hatch_pattern_2000_edges`: the pattern-line raster of a hatch bounded
/// by a 2,000-edge ring, with one PAT line family. Benches cannot build a hatch
/// model, so the metric is measured here, through the same `pattern_raster` the
/// scene calls. Run with `--ignored --nocapture`.
#[test]
#[ignore = "measurement: prints hatch_pattern_2000_edges"]
fn hatch_pattern_2000_edges() {
    use crate::scene::model::hatch_model::{PatFamily, PatternRaster};
    use std::time::Instant;

    const EDGES: usize = 2_000;
    const SAMPLES: usize = 5;
    let ring: Vec<[f64; 2]> = (0..EDGES)
        .map(|k| {
            let angle = k as f64 / EDGES as f64 * std::f64::consts::TAU;
            [400.0 * angle.cos(), 400.0 * angle.sin()]
        })
        .collect();
    let origin = ring[0];
    let boundary: Vec<[f32; 2]> = ring
        .iter()
        .map(|p| [(p[0] - origin[0]) as f32, (p[1] - origin[1]) as f32])
        .collect();
    let hatch = HatchModel { selection_root: None,
        pattern_origin: None,
        pattern_base: None,
        custom_pattern: false,
        render_instance: None,
        world_origin: origin,
        boundary: Arc::new(boundary),
        boundary_wcs: None,
        fill_plane: None,
        fill_plane_boundary: None,
        boundary_exterior: None,
        boundary_sources: None,
        boundary_paths: None,
        style: codec::entities::HatchStyleType::Normal,
        pattern: HatchPattern::Pattern(vec![PatFamily {
            angle_deg: 45.0,
            x0: 0.0,
            y0: 0.0,
            dx: 0.0,
            dy: 2.0,
            dashes: Vec::new(),
        }]),
        name: "ANSI31".into(),
        color: FILL,
        aci: 0,
        line_weight_px: 1.0,
        angle_offset: 0.0,
        scale: 1.0,
        draw_depth: 0.0,
        plot_viewport: None,
        plot_style_name: None,
    };

    let mut times = Vec::with_capacity(SAMPLES);
    let mut segments = 0usize;
    for _ in 0..SAMPLES {
        let started = Instant::now();
        let raster: PatternRaster = std::hint::black_box(hatch.pattern_raster());
        times.push(started.elapsed().as_micros() as f64);
        segments = raster.segments.len();
        assert!(!raster.truncated, "the raster is complete, not budget-cut");
    }
    times.sort_by(|a, b| a.total_cmp(b));
    let median = times[SAMPLES / 2];
    println!(
        "hatch_pattern_2000_edges: median {median:.2} us over {SAMPLES} samples, {segments} pattern segments"
    );
    // About four times the first release median (2,334 us).
    const BOUND_US: f64 = 10_000.0;
    assert!(
        median <= BOUND_US,
        "hatch pattern median {median:.0} us is over {BOUND_US:.0} us"
    );
    assert!(segments > 0, "the ring is filled with pattern lines");
}

/// S1-U5a: the selection tint is applied in place, per unique fill and per
/// instanced copy, on both backends, and taken off again, with no re-upload.
#[test]
#[ignore = "requires a GPU adapter"]
fn selection_tint_is_applied_in_place_per_fill_and_per_copy() {
    use crate::scene::model::instance_model::{next_source_id, RenderInstance};
    let ground = FillPlane {
        origin: [0.0, 0.0, 0.0],
        x_axis: [1.0, 0.0, 0.0],
        y_axis: [0.0, 1.0, 0.0],
    };
    let square = |x: f64| -> Vec<[f64; 2]> {
        vec![[x, 0.0], [x + 10.0, 0.0], [x + 10.0, 10.0], [x, 10.0]]
    };
    let root = |value: u64| Some(codec::Handle::new(value));
    let mut unique = plane_hatch(ground, &square(0.0));
    unique.selection_root = root(1);
    let source_id = next_source_id();
    let copy = |dx: f64, value: u64| {
        let mut model = plane_hatch(ground, &square(20.0));
        model.fill_plane = None;
        model.fill_plane_boundary = None;
        model.render_instance = Some(RenderInstance {
            source_id,
            translation: [dx, 0.0, 0.0],
        });
        model.selection_root = root(value);
        model
    };
    unique.fill_plane = None;
    unique.fill_plane_boundary = None;
    let hatches = [unique, copy(0.0, 2), copy(20.0, 3)];
    let centres = [[5.0, 5.0, 0.0], [25.0, 5.0, 0.0], [45.0, 5.0, 0.0]];

    let (_instance, adapter) = software_adapter();
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let camera = iso_camera([0.0, 0.0, 0.0], [50.0, 10.0, 0.0]);
    let uniforms = Uniforms::new(&camera, bounds, false);
    let tinted = |rgb: [u8; 3]| rgb[2] >= 247 && rgb[1] < 180 && rgb[0] < 80;
    let plain = |rgb: [u8; 3]| rgb[1] >= 247 && rgb[0] <= 8 && rgb[2] <= 8;
    for packed in [false, true] {
        let mut limits = adapter.limits();
        if packed {
            limits.max_storage_buffers_per_shader_stage = 0;
        }
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: limits,
            ..Default::default()
        }))
        .expect("GPU device");
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        pipeline.upload_hatches(&device, &queue, &hatches);
        for selected in [vec![], vec![3u64], vec![1, 2], vec![]] {
            let set: rustc_hash::FxHashSet<codec::Handle> =
                selected.iter().map(|&value| codec::Handle::new(value)).collect();
            pipeline.apply_hatch_tint(&queue, &set);
            let bytes = pixels(&device, &queue, &mut pipeline, &uniforms, &[], &Default::default());
            for (index, centre) in centres.iter().enumerate() {
                let s = camera
                    .project(glam::DVec3::from_array(*centre), bounds)
                    .expect("in front of the eye");
                let rgb = pixel(&bytes, s.x as usize, s.y as usize);
                let want_tint = selected.contains(&(index as u64 + 1));
                assert!(
                    if want_tint { tinted(rgb) } else { plain(rgb) },
                    "packed={packed} selected={selected:?} fill {index}: {rgb:?}"
                );
            }
        }
        assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    }
}
