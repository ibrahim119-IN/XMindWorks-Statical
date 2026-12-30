//! R1-004: a thin ellipse keeps every stroke pixel. Each readback is checked against
//! the kernel's exact closest-point distance, not against a copy of the shader's
//! solve, so a wrong solve shows as missing or spilled pixels.
use super::depth_tests::{pixels, SIZE};
use super::*;
use crate::scene::model::wire_model::TangentGeom;
use crate::scene::view::camera::{Camera, Projection};
use crate::scene::view::render::software_adapter;
use iced::futures::executor::block_on;
use std::sync::Arc;

/// A full ellipse centred on the origin: major radius `major`, minor radius
/// `ratio * major`, major axis turned `angle` radians from X. Solid, green.
fn ellipse(major: f64, ratio: f64, angle: f64) -> WireModel {
    let mut wire = WireModel::solid("1".into(), Vec::new(), [0.0, 1.0, 0.0, 1.0], false);
    wire.tangent_geoms.push(TangentGeom::PlanarEllipse {
        center: [0.0, 0.0, 0.0],
        major_axis: [major * angle.cos(), major * angle.sin(), 0.0],
        normal: [0.0, 0.0, 1.0],
        minor_axis_ratio: ratio,
        start_param: 0.0,
        end_param: std::f64::consts::TAU,
    });
    wire
}

/// A plan view centred on the origin, `distance` world units from the target.
fn plan_camera(distance: f32) -> Camera {
    Camera {
        distance,
        fov_y: 0.471_089_96,
        rotation: glam::Quat::IDENTITY,
        target: glam::DVec3::ZERO,
        projection: Projection::Orthographic,
        ..Camera::default()
    }
}

/// R1-004: for each axis ratio and orientation, every pixel whose centre is within
/// half a pixel of the kernel's ellipse is lit, and no pixel 1.5 px or more away is.
/// Run on the ellipse pipeline, straight from its instance upload (the wire gate is
/// not consulted), at ratios from 0.2 down to 0.05, at two sizes.
#[test]
#[ignore = "requires a GPU adapter"]
fn thin_ellipses_keep_every_stroke_pixel_against_the_kernel_distance() {
    let (_instance, adapter) = software_adapter();
    let (device, queue) =
        block_on(adapter.request_device(&Default::default())).expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let depths: rustc_hash::FxHashMap<u64, [f32; 2]> = Default::default();
    let mut cases = Vec::new();
    for ratio in [0.2, 0.15, 0.1, 0.07, 0.05] {
        for angle in [0.0, 0.5, 1.2] {
            cases.push((100.0, 500.0, ratio, angle));
            cases.push((1000.0, 5000.0, ratio, angle));
        }
    }
    for (major, distance, ratio, angle) in cases {
        let camera = plan_camera(distance);
        let uniforms = Uniforms::new(&camera, bounds, false);
        let world_per_pixel = 2.0 * f64::from(camera.ortho_size()) / f64::from(SIZE);
        let wire = ellipse(major, ratio, angle);
        let kernel_ellipse = kernel::geom2d::Curve::Ellipse(kernel::geom2d::EllipseArc::full(
            kernel::geom2d::Ellipse {
                centre: [0.0, 0.0],
                major_radius: major,
                minor_radius: major * ratio,
                major_axis: [angle.cos(), angle.sin()],
            },
        ));
        let set = crate::scene::resident::ResidentWires::new(Arc::new(vec![wire.clone()]));
        pipeline.gpu_ellipses = Arc::new(pipeline.upload_ellipses(&device, &queue, &set, &depths));
        let bytes = pixels(&device, &queue, &mut pipeline, &uniforms, &[], &depths);
        let (mut stroke, mut missing, mut spilled) = (0usize, Vec::new(), Vec::new());
        for py in 0..SIZE as usize {
            for px in 0..SIZE as usize {
                let world = [
                    (px as f64 + 0.5 - f64::from(SIZE) / 2.0) * world_per_pixel,
                    (f64::from(SIZE) / 2.0 - (py as f64 + 0.5)) * world_per_pixel,
                ];
                let distance_px = kernel::geom2d::closest_point(&kernel_ellipse, world).distance
                    / world_per_pixel;
                let green = bytes[(py * SIZE as usize + px) * 4 + 1];
                if distance_px <= 0.5 {
                    stroke += 1;
                    if green < 127 {
                        missing.push((px, py));
                    }
                } else if distance_px >= 1.5 && green > 0 {
                    spilled.push((px, py));
                }
            }
        }
        let case = format!("major {major} ratio {ratio} angle {angle}");
        assert!(stroke > 300, "{case}: only {stroke} stroke pixels");
        assert!(
            missing.is_empty(),
            "{case}: {} stroke pixels are missing, first {:?}",
            missing.len(),
            &missing[..missing.len().min(5)]
        );
        assert!(
            spilled.is_empty(),
            "{case}: {} pixels are lit off the ellipse, first {:?}",
            spilled.len(),
            &spilled[..spilled.len().min(5)]
        );
    }
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}
