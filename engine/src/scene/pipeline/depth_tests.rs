//! Pixel regressions for projection and draw-order clipping, using the actual
//! wire pipelines in both storage and WebGL-compatible packed modes.
use super::*;
use crate::scene::view::camera::{Camera, Projection};
use crate::scene::view::render::software_adapter;
use iced::futures::executor::block_on;

pub(super) const SIZE: u32 = 512;

pub(super) fn pixels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &mut Pipeline,
    uniforms: &Uniforms,
    wires: &[WireModel],
    depths: &rustc_hash::FxHashMap<u64, [f32; 2]>,
) -> Vec<u8> {
    pixels_with_flags(device, queue, pipeline, uniforms, wires, depths, [false; 3])
}

/// `flags` are the render pass's (mesh_wireframe, hidden_line, show_3d_edges),
/// as `render_mode_flags` gives them for a view's mode.
fn pixels_with_flags(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &mut Pipeline,
    uniforms: &Uniforms,
    wires: &[WireModel],
    depths: &rustc_hash::FxHashMap<u64, [f32; 2]>,
    flags: [bool; 3],
) -> Vec<u8> {
    pipeline.ensure_depth_texture(device, Size::new(SIZE, SIZE));
    pipeline.upload_uniforms(device, queue, uniforms);
    pipeline.gpu_wires = std::sync::Arc::new(WireGpu::from_batch(
        device,
        queue,
        wires,
        depths,
        pipeline.wire_const_bgl.as_ref(),
    ));
    render_pixels(device, queue, pipeline, flags)
}

/// Draws the pipeline's current resident batches into an offscreen target and
/// reads the RGBA bytes back. The caller uploads its uniforms and batches first.
pub(super) fn render_pixels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &mut Pipeline,
    flags: [bool; 3],
) -> Vec<u8> {
    let size = wgpu::Extent3d {
        width: SIZE,
        height: SIZE,
        depth_or_array_layers: 1,
    };
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("draw-order regression"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("draw-order readback"),
        size: (SIZE * SIZE * 4) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    let rect = Rectangle {
        x: 0,
        y: 0,
        width: SIZE,
        height: SIZE,
    };
    pipeline.render(
        &mut encoder,
        &view,
        Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32)),
        rect,
        rect,
        [0., 0., 0., 1.],
        flags[0],
        flags[1],
        flags[2],
    );
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: Some(SIZE),
            },
        },
        size,
    );
    queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        tx.send(r).unwrap();
    });
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let result = readback.slice(..).get_mapped_range().to_vec();
    readback.unmap();
    result
}

fn color_at(bytes: &[u8], ndc_x: f32) -> [u32; 3] {
    let x = ((ndc_x * 0.5 + 0.5) * SIZE as f32) as usize;
    let mut color = [0; 3];
    for col in x - 2..=x + 2 {
        let offset = (SIZE as usize / 2 * SIZE as usize + col) * 4;
        for c in 0..3 {
            color[c] += bytes[offset + c] as u32;
        }
    }
    color
}

#[test]
#[ignore = "requires a GPU adapter"]
fn wipeout_respects_close_block_draw_order() {
    use codec::{entities::Wipeout, types::Vector2, EntityType};
    use crate::scene::{model::wire_model::TangentGeom, Scene};

    let (_instance, adapter) = software_adapter();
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
        let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
        let mut uniforms = Uniforms::new(&Camera::default(), bounds, false);
        uniforms.view_rot = glam::Mat4::IDENTITY;
        uniforms.eye_high = [0.; 3];
        uniforms.eye_low = [0.; 3];
        let mut scene = Scene::new();
        scene.add_entity(EntityType::Wipeout(Wipeout::polygonal(
            &[
                Vector2::new(-0.7, -0.7),
                Vector2::new(0.7, -0.7),
                Vector2::new(0.7, 0.7),
                Vector2::new(-0.7, 0.7),
            ],
            0.5,
        )));
        let mut masks = scene.wipeout_models_arc().as_ref().clone();
        assert_eq!(masks.len(), 1);
        masks[0].color = [0., 0., 0., 1.];
        masks[0].draw_depth = 0.1;
        pipeline.upload_wipeouts(&device, &queue, &masks, &mut Default::default());
        // Block children share a narrow sub-range of their insert's order.
        // The mask must hide earlier geometry without erasing later geometry.
        let depths = [(1, [0.0998, 0.]), (2, [0.1002, 0.])].into_iter().collect();
        for kind in ["line", "circle", "arc", "ellipse"] {
            let wires: Vec<_> = [(-0.3, 1), (0.3, 2)]
                .into_iter()
                .map(|(x, id)| {
                    let mut wire = WireModel::solid(
                        id.to_string(),
                        Vec::new(),
                        [1.; 4],
                        false,
                    );
                    let center = [x as f64 - 0.1, 0., 0.5];
                    let axis_x = [1., 0., 0.];
                    let axis_y = [0., 1., 0.];
                    match kind {
                        "circle" => wire.tangent_geoms.push(TangentGeom::PlanarCircle {
                            center, axis_x, axis_y, radius: 0.1,
                        }),
                        "arc" => wire.tangent_geoms.push(TangentGeom::Arc {
                            center, axis_x, axis_y, radius: 0.1,
                            start_angle: -std::f64::consts::FRAC_PI_2,
                            end_angle: std::f64::consts::FRAC_PI_2,
                        }),
                        "ellipse" => wire.tangent_geoms.push(TangentGeom::PlanarEllipse {
                            center, major_axis: [0.1, 0., 0.], normal: [0., 0., 1.],
                            minor_axis_ratio: 0.6, start_param: 0., end_param: std::f64::consts::TAU,
                        }),
                        _ => wire.points = vec![[x, -0.65, 0.5], [x, 0.65, 0.5]],
                    }
                    wire
                })
                .collect();
            let set = crate::scene::resident::ResidentWires::new(std::sync::Arc::new(wires.clone()));
            pipeline.gpu_circles = std::sync::Arc::new(pipeline.upload_circles(&device, &queue, &set, &depths));
            pipeline.gpu_ellipses = std::sync::Arc::new(pipeline.upload_ellipses(&device, &queue, &set, &depths));
            let bytes = pixels(&device, &queue, &mut pipeline, &uniforms, &wires, &depths);
            assert_eq!(color_at(&bytes, -0.3), [0; 3], "mask must cover earlier {kind}");
            assert_ne!(color_at(&bytes, 0.3), [0; 3], "mask erased later {kind}, packed={packed}");
        }
        assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    }
}

#[test]
#[ignore = "requires a GPU adapter"]
fn perspective_draw_order_keeps_flat_lines_visible() {
    let (_instance, adapter) = software_adapter();
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let mut failures = Vec::new();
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
        for projection in [Projection::Orthographic, Projection::Perspective] {
            let camera = Camera {
                distance: 102.03651,
                fov_y: 0.47108996,
                rotation: glam::Quat::IDENTITY,
                target: glam::DVec3::ZERO,
                projection,
                ..Camera::default()
            };
            // Same 17-entity draw-order labels as the reported drawing. Its
            // missing line (45EB) occupies index 1 with depth -0.5794896.
            let depths = (0..17)
                .map(|i| {
                    (
                        i + 1,
                        [
                            (-800_000_000_i64 + 88_888_888 * (i + 1) as i64) as f32
                                / 1_073_741_824.,
                            0.,
                        ],
                    )
                })
                .collect();
            let wires: Vec<_> = (0..17)
                .map(|i| {
                    let x = (-0.8 + i as f32 * 0.1) * camera.ortho_size();
                    let h = camera.ortho_size() * 0.65;
                    WireModel::solid(
                        (i + 1).to_string(),
                        vec![[x, -h, 0.], [x, h, 0.]],
                        if i < 2 { [1., 0.3, 0.2, 1.] } else { [1.; 4] },
                        false,
                    )
                })
                .collect();
            let bytes = pixels(
                &device,
                &queue,
                &mut pipeline,
                &Uniforms::new(&camera, bounds, false),
                &wires,
                &depths,
            );
            if let Ok(path) = std::env::var("OCS_DEPTH_TEST_IMAGES") {
                let path = std::path::Path::new(&path);
                std::fs::create_dir_all(path).unwrap();
                image::save_buffer(
                    path.join(format!(
                        "{projection:?}-{}.png",
                        if packed { "packed" } else { "storage" }
                    )),
                    &bytes,
                    SIZE,
                    SIZE,
                    image::ColorType::Rgba8,
                )
                .unwrap();
            }
            for i in 0..17 {
                if color_at(&bytes, -0.8 + i as f32 * 0.1) == [0; 3] {
                    failures.push(format!("{projection:?}, packed={packed}, line {i}"));
                }
            }
        }
        assert!(
            block_on(validation.pop()).is_none(),
            "GPU validation failed"
        );
    }
    assert!(
        failures.is_empty(),
        "visible lines were clipped: {failures:?}"
    );
}

/// The NDC depth that one draw-order unit moves an entity, read from the shader
/// that applies it, so the test follows the constant rather than a copy of it.
fn draw_order_ndc_per_unit() -> f64 {
    let source = include_str!("../../shaders/draw_order.wgsl");
    let line = source
        .lines()
        .find(|line| line.trim_start().starts_with("const DRAW_ORDER_NDC_PER_UNIT"))
        .expect("draw_order.wgsl declares DRAW_ORDER_NDC_PER_UNIT");
    line.split('=')
        .nth(1)
        .and_then(|value| value.trim().trim_end_matches(';').trim().parse().ok())
        .expect("DRAW_ORDER_NDC_PER_UNIT is a float literal")
}

// A 200,000-entity drawing seeds its draw-order labels at the smallest spacing a
// real drawing gets. Adjacent labels must stay at least two 24-bit depth steps
// apart after the per-unit NDC step, or ties fall to pass order and a wipeout can
// hide the text drawn after it (R1-009).
#[test]
fn neighbouring_draw_order_labels_stay_distinct_at_the_largest_drawing() {
    let order: Vec<(u64, u64)> = (1..=200_000u64).map(|handle| (handle, handle)).collect();
    let entries = crate::scene::seed_draw_depth_entries(order);
    let smallest_gap = entries
        .windows(2)
        .map(|pair| (pair[1].label - pair[0].label) as f64)
        .fold(f64::INFINITY, f64::min);
    let gap_ndc = smallest_gap * 2f64.powi(-30) * draw_order_ndc_per_unit();
    let depth_step = 2f64.powi(-24);
    assert!(
        gap_ndc >= 2.0 * depth_step,
        "neighbouring labels are {gap_ndc:e} NDC apart, under two depth steps ({depth_step:e})"
    );
}

#[test]
fn all_draw_order_shaders_validate() {
    for source in [
        draw_order_shader!("wire.wgsl"),
        draw_order_shader!("wire_indexed.wgsl"),
        draw_order_shader!("block_wire.wgsl"),
        draw_order_shader!("block_wire_storage.wgsl"),
        draw_order_shader!("circle.wgsl"),
        draw_order_shader!("ellipse.wgsl"),
        draw_order_shader!("text.wgsl"),
        draw_order_shader!("block_text.wgsl"),
        draw_order_shader!("face3d.wgsl"),
        draw_order_shader!("block_face3d.wgsl"),
        draw_order_shader!("hatch.wgsl"),
        draw_order_shader!("hatch_texture.wgsl"),
        draw_order_shader!("image.wgsl"),
        wipeout_shader!("wipeout_boundary_uniform.wgsl"),
        wipeout_shader!("wipeout_boundary_storage.wgsl"),
    ] {
        let module = naga::front::wgsl::parse_str(source).expect("composed shader parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("composed shader validates");
    }
}

#[test]
#[ignore = "requires a GPU adapter"]
fn draw_order_preserves_clip_boundaries_sorting_and_mesh_occlusion() {
    use crate::scene::model::mesh_model::{MeshLodSet, MeshModel};
    let (_instance, adapter) = software_adapter();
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
        let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
        let mut uniforms = Uniforms::new(&Camera::default(), bounds, false);
        uniforms.view_rot = glam::Mat4::IDENTITY;
        uniforms.eye_high = [0.; 3];
        uniforms.eye_low = [0.; 3];
        let line = |id: u64, x: f32, z: f32, color: [f32; 4]| {
            WireModel::solid(
                id.to_string(),
                vec![[x, -0.65, z], [x, 0.65, z]],
                color,
                false,
            )
        };
        // Both bias signs, the paper's -2 order, and already-clipped geometry.
        let cases = [
            (0.00001, 2., true),
            (0.00001, -2., true),
            (0.99999, 2., true),
            (0.99999, -2., true),
            (-0.00001, -2., false),
            (1.00001, 2., false),
            (0., 2., true),
            (1., -2., true),
            (0.5, 0., true),
        ];
        let wires: Vec<_> = cases
            .iter()
            .enumerate()
            .map(|(i, (z, _, _))| line(i as u64 + 1, -0.8 + i as f32 * 0.2, *z, [1.; 4]))
            .collect();
        let depths = cases
            .iter()
            .enumerate()
            .map(|(i, (_, order, _))| (i as u64 + 1, [*order, 0.]))
            .collect();
        let bytes = pixels(&device, &queue, &mut pipeline, &uniforms, &wires, &depths);
        for (i, (z, order, visible)) in cases.iter().enumerate() {
            assert_eq!(
                color_at(&bytes, -0.8 + i as f32 * 0.2) != [0; 3],
                *visible,
                "packed={packed}, depth={z}, order={order}"
            );
        }

        // Coplanar draw order must work close to both planes, for negative
        // ranks too, regardless of the order in which the GPU sees the wires.
        for z in [0.0001, 0.5, 0.9999] {
            for (back, front) in [(-0.7, 0.7), (-2., -0.9), (0.3, 0.8)] {
                let depths = rustc_hash::FxHashMap::from_iter([(1, [back, 0.]), (2, [front, 0.])]);
                let mut wires = [
                    line(1, 0., z, [1., 0., 0., 1.]),
                    line(2, 0., z, [0., 1., 0., 1.]),
                ];
                for _ in 0..2 {
                    let bytes = pixels(&device, &queue, &mut pipeline, &uniforms, &wires, &depths);
                    let [red, green, _] = color_at(&bytes, 0.);
                    assert!(
                        green > 0 && red == 0,
                        "draw order reversed at z={z}, packed={packed}"
                    );
                    wires.reverse();
                }
            }
        }

        // A real triangle mesh still occludes a wire behind it. A wire in front
        // stays visible: neutral draw order must retain geometric depth.
        pipeline.upload_mesh_batch(
            &device,
            &queue,
            &[MeshLodSet::from_single(MeshModel {
                name: "100".into(),
                verts: vec![
                    [-0.6, -0.8, 0.5],
                    [0.6, -0.8, 0.5],
                    [0.6, 0.8, 0.5],
                    [-0.6, 0.8, 0.5],
                ],
                verts_low: Vec::new(),
                normals: vec![[0., 0., 1.]; 4],
                indices: vec![0, 1, 2, 0, 2, 3],
                triangle_material_handles: Vec::new(),
                triangle_colors: Vec::new(),
                color: [0., 1., 0., 1.],
                selected: false,
            })],
            &mut Default::default(),
        );
        let mesh_only = pixels(
            &device,
            &queue,
            &mut pipeline,
            &uniforms,
            &[],
            &Default::default(),
        );
        assert_ne!(
            color_at(&mesh_only, -0.3),
            [0; 3],
            "mesh must produce pixels"
        );
        let bytes = pixels(
            &device,
            &queue,
            &mut pipeline,
            &uniforms,
            &[
                line(1, -0.3, 0.6, [1., 0., 0., 1.]),
                line(2, 0.3, 0.4, [0., 0., 1., 1.]),
            ],
            &Default::default(),
        );
        assert_eq!(
            color_at(&bytes, -0.3),
            color_at(&mesh_only, -0.3),
            "mesh failed to occlude the rear wire, packed={packed}"
        );
        let [red, _, blue] = color_at(&bytes, 0.3);
        assert!(blue > red, "mesh hid the front wire, packed={packed}");
        assert!(
            block_on(validation.pop()).is_none(),
            "GPU validation failed"
        );
    }
}

/// 2D wireframe keeps draw order at full strength; every shaded and 3D style uses
/// the tie-break, which orders only coplanar pairs (R1-014).
#[test]
fn draw_order_strength_is_one_in_2d_wireframe_and_the_tie_break_elsewhere() {
    use crate::scene::view::render::{draw_order_strength, TIE_BREAK_DRAW_ORDER_STRENGTH};
    use codec::entities::ViewportRenderMode as M;
    assert_eq!(draw_order_strength(M::Wireframe2D), 1.0);
    for mode in [
        M::Wireframe3D,
        M::HiddenLine,
        M::FlatShaded,
        M::GouraudShaded,
        M::FlatShadedWithEdges,
        M::GouraudShadedWithEdges,
    ] {
        assert_eq!(
            draw_order_strength(mode),
            TIE_BREAK_DRAW_ORDER_STRENGTH,
            "{mode:?}"
        );
    }
}

/// The tie-break sizing in draw_order.wgsl: the largest label (order 0.93) moves a
/// surface a few 24-bit depth steps, enough to beat a coplanar tie and far too
/// little to reorder anything behind a face.
#[test]
fn the_tie_break_moves_the_largest_label_a_few_depth_steps() {
    use crate::scene::view::render::TIE_BREAK_DRAW_ORDER_STRENGTH;
    let largest_order =
        crate::scene::DRAW_DEPTH_LABEL_MAX as f64 * crate::scene::DRAW_DEPTH_LABEL_SCALE as f64;
    let offset = largest_order * TIE_BREAK_DRAW_ORDER_STRENGTH as f64 * draw_order_ndc_per_unit();
    let depth_step = 2f64.powi(-24);
    assert!(
        offset >= 2.0 * depth_step && offset <= 8.0 * depth_step,
        "the largest label moves {offset:e} NDC, outside 2 to 8 depth steps ({depth_step:e})"
    );
}

/// Every shader that orders a vertex by draw order multiplies the order by the
/// view strength, so a shaded view (strength 0) drops the offset everywhere.
#[test]
fn every_draw_order_call_site_is_scaled_by_the_view_strength() {
    let shaders = [
        ("wire.wgsl", include_str!("../../shaders/wire.wgsl")),
        ("wire_indexed.wgsl", include_str!("../../shaders/wire_indexed.wgsl")),
        ("block_wire.wgsl", include_str!("../../shaders/block_wire.wgsl")),
        ("block_wire_storage.wgsl", include_str!("../../shaders/block_wire_storage.wgsl")),
        ("circle.wgsl", include_str!("../../shaders/circle.wgsl")),
        ("ellipse.wgsl", include_str!("../../shaders/ellipse.wgsl")),
        ("text.wgsl", include_str!("../../shaders/text.wgsl")),
        ("block_text.wgsl", include_str!("../../shaders/block_text.wgsl")),
        ("face3d.wgsl", include_str!("../../shaders/face3d.wgsl")),
        ("block_face3d.wgsl", include_str!("../../shaders/block_face3d.wgsl")),
        ("hatch.wgsl", include_str!("../../shaders/hatch.wgsl")),
        ("hatch_texture.wgsl", include_str!("../../shaders/hatch_texture.wgsl")),
        ("image.wgsl", include_str!("../../shaders/image.wgsl")),
        ("wipeout.wgsl", include_str!("../../shaders/wipeout.wgsl")),
    ];
    for (name, source) in shaders {
        let calls: Vec<&str> = source
            .lines()
            .filter(|line| line.contains("apply_draw_order("))
            .collect();
        assert!(!calls.is_empty(), "{name} orders its vertices");
        for line in calls {
            assert!(
                line.contains("* u.draw_order_strength)"),
                "{name} passes an unscaled order: {line}"
            );
        }
    }
}

/// With strength 0 or the tie-break a line just behind a face (later handle, so
/// order 2) keeps its geometric depth and stays hidden; with strength 1 (2D
/// wireframe) the same order pulls it in front of the face. Run once on a GPU
/// adapter.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_later_handle_line_behind_a_face_is_hidden_unless_drawn_as_2d_wireframe() {
    use crate::scene::model::mesh_model::{MeshLodSet, MeshModel};
    use crate::scene::view::render::TIE_BREAK_DRAW_ORDER_STRENGTH;
    let (_instance, adapter) = software_adapter();
    let (device, queue) =
        block_on(adapter.request_device(&Default::default())).expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let mut uniforms = Uniforms::new(&Camera::default(), bounds, false);
    uniforms.view_rot = glam::Mat4::IDENTITY;
    uniforms.eye_high = [0.; 3];
    uniforms.eye_low = [0.; 3];
    // A face at depth 0.5 across the middle of the view.
    pipeline.upload_mesh_batch(
        &device,
        &queue,
        &[MeshLodSet::from_single(MeshModel {
            name: "100".into(),
            verts: vec![
                [-0.6, -0.8, 0.5],
                [0.6, -0.8, 0.5],
                [0.6, 0.8, 0.5],
                [-0.6, 0.8, 0.5],
            ],
            verts_low: Vec::new(),
            normals: vec![[0., 0., 1.]; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
            triangle_material_handles: Vec::new(),
            triangle_colors: Vec::new(),
            color: [0., 1., 0., 1.],
            selected: false,
        })],
        &mut Default::default(),
    );
    let line = WireModel::solid(
        "1".into(),
        vec![[-0.3, -0.65, 0.52], [-0.3, 0.65, 0.52]],
        [1., 0., 0., 1.],
        false,
    );
    let depths: rustc_hash::FxHashMap<u64, [f32; 2]> =
        rustc_hash::FxHashMap::from_iter([(1, [2., 0.])]);
    let face_only = pixels(
        &device,
        &queue,
        &mut pipeline,
        &uniforms,
        &[],
        &Default::default(),
    );
    for (strength, shown) in [
        (0.0, false),
        (TIE_BREAK_DRAW_ORDER_STRENGTH, false),
        (1.0, true),
    ] {
        uniforms.draw_order_strength = strength;
        let bytes = pixels(
            &device,
            &queue,
            &mut pipeline,
            &uniforms,
            std::slice::from_ref(&line),
            &depths,
        );
        let visible = color_at(&bytes, -0.3) != color_at(&face_only, -0.3);
        assert_eq!(
            visible, shown,
            "strength {strength}: the line behind the face is shown={visible}"
        );
    }
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}

/// A line on the same depth as a 2D solid fill is drawn over it on every frame in
/// each shaded style, at several depths, because the tie-break orders it in front
/// (R1-014). The fill is a flat overlay (no 3D residual), so it takes the same
/// draw-order depth path as a solid or hatch. Run once on a GPU adapter.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_line_coplanar_with_a_solid_fill_is_drawn_every_frame_in_shaded_styles() {
    use crate::scene::view::render::{draw_order_strength, render_mode_flags};
    use codec::entities::ViewportRenderMode as M;
    let (_instance, adapter) = software_adapter();
    let (device, queue) =
        block_on(adapter.request_device(&Default::default())).expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let mut uniforms = Uniforms::new(&Camera::default(), bounds, false);
    uniforms.view_rot = glam::Mat4::IDENTITY;
    uniforms.eye_high = [0.; 3];
    uniforms.eye_low = [0.; 3];
    let no_depths: rustc_hash::FxHashMap<u64, [f32; 2]> = Default::default();
    // The line is a late entity: its order is 0.9 of the 2^-30 label scale, close
    // to the largest a real drawing reaches. The fill (handle 2) keeps order 0.
    let line_depths: rustc_hash::FxHashMap<u64, [f32; 2]> =
        rustc_hash::FxHashMap::from_iter([(1, [0.9, 0.0])]);
    for mode in [
        M::HiddenLine,
        M::FlatShaded,
        M::GouraudShaded,
        M::FlatShadedWithEdges,
        M::GouraudShadedWithEdges,
    ] {
        let flags = render_mode_flags(mode);
        uniforms.flat_shade = if flags.flat_shade { 1.0 } else { 0.0 };
        uniforms.draw_order_strength = draw_order_strength(mode);
        let pass_flags = [false, flags.hidden_line, flags.show_3d_edges];
        for z in [0.2_f32, 0.5, 0.8] {
            let mut fill = WireModel::solid("2".into(), Vec::new(), [0., 1., 0., 1.], false);
            fill.fill_tris = vec![
                [-0.6, -0.8, z],
                [0.6, -0.8, z],
                [0.6, 0.8, z],
                [-0.6, -0.8, z],
                [0.6, 0.8, z],
                [-0.6, 0.8, z],
            ];
            let fill_set =
                crate::scene::resident::ResidentWires::new(std::sync::Arc::new(vec![fill.clone()]));
            pipeline.upload_face3d(
                &device,
                &queue,
                &[],
                &fill_set,
                false,
                flags.show_2d_solid_fills,
                glam::Vec3::Z,
                &no_depths,
            );
            let line = WireModel::solid(
                "1".into(),
                vec![[-0.3, -0.65, z], [-0.3, 0.65, z]],
                [1., 0., 0., 1.],
                false,
            );
            for frame in 0..2 {
                let bytes = pixels_with_flags(
                    &device,
                    &queue,
                    &mut pipeline,
                    &uniforms,
                    std::slice::from_ref(&line),
                    &line_depths,
                    pass_flags,
                );
                assert!(
                    color_at(&bytes, -0.3)[0] > 0,
                    "{mode:?} at z={z}, frame {frame}: the coplanar line is hidden by its fill"
                );
            }
        }
    }
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}

/// Pixel `(x, y)` of a readback from `pixels` (row 0 at the top).
fn pixel_at(bytes: &[u8], x: usize, y: usize) -> [u8; 3] {
    let offset = (y * SIZE as usize + x) * 4;
    [bytes[offset], bytes[offset + 1], bytes[offset + 2]]
}

/// Whether a pixel is the colour `want` (0 to 1 per channel) to within one step.
fn is_color(pixel: [u8; 3], want: [f32; 4]) -> bool {
    (0..3).all(|c| (pixel[c] as i32 - (want[c] * 255.0).round() as i32).abs() <= 2)
}

/// Screen pixel of a world point, as the pipeline draws it.
fn project_pixel(camera: &Camera, bounds: Rectangle, p: [f64; 3]) -> (usize, usize) {
    let s = camera
        .project(glam::DVec3::from_array(p), bounds)
        .expect("the sample point is in front of the eye");
    (
        (s.x as usize).min(SIZE as usize - 1),
        (s.y as usize).min(SIZE as usize - 1),
    )
}

/// The 3x3 pixels around a projected point, so a one-pixel line still counts.
fn around(point: (usize, usize)) -> Vec<(usize, usize)> {
    let mut pixels = Vec::new();
    for dy in -1i64..=1 {
        for dx in -1i64..=1 {
            let x = point.0 as i64 + dx;
            let y = point.1 as i64 + dy;
            if (0..SIZE as i64).contains(&x) && (0..SIZE as i64).contains(&y) {
                pixels.push((x as usize, y as usize));
            }
        }
    }
    pixels
}

/// A closed axis-aligned box `min..max`: six quads, each with its own normal.
fn box_mesh(min: [f32; 3], max: [f32; 3]) -> crate::scene::model::mesh_model::MeshModel {
    let [x0, y0, z0] = min;
    let [x1, y1, z1] = max;
    let faces: [([[f32; 3]; 4], [f32; 3]); 6] = [
        (
            [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]],
            [0., -1., 0.],
        ),
        (
            [[x1, y0, z0], [x1, y1, z0], [x1, y1, z1], [x1, y0, z1]],
            [1., 0., 0.],
        ),
        (
            [[x0, y1, z0], [x1, y1, z0], [x1, y1, z1], [x0, y1, z1]],
            [0., 1., 0.],
        ),
        (
            [[x0, y0, z0], [x0, y1, z0], [x0, y1, z1], [x0, y0, z1]],
            [-1., 0., 0.],
        ),
        (
            [[x0, y0, z0], [x1, y0, z0], [x1, y1, z0], [x0, y1, z0]],
            [0., 0., -1.],
        ),
        (
            [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]],
            [0., 0., 1.],
        ),
    ];
    let mut verts = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    for (quad, normal) in faces {
        let base = verts.len() as u32;
        verts.extend(quad);
        normals.extend([normal; 4]);
        indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    crate::scene::model::mesh_model::MeshModel {
        name: "box".into(),
        verts,
        verts_low: Vec::new(),
        normals,
        indices,
        triangle_material_handles: Vec::new(),
        triangle_colors: Vec::new(),
        color: [0.5, 0.5, 0.5, 1.0],
        selected: false,
    }
}

/// R1-014: in a shaded orthographic 3D view a line behind a solid's face is hidden,
/// the solid's own edges stay visible, and a line in front of the face is drawn.
/// The box is seen from the south-east isometric direction (eye at +x, -y, +z), so
/// its faces at y = 0, x = 40 and z = 40 face the viewer. Run on the storage and
/// the packed wire pipelines.
#[test]
#[ignore = "requires a GPU adapter"]
fn lines_behind_a_shaded_box_face_are_hidden_and_its_edges_stay_visible() {
    use crate::scene::model::mesh_model::MeshLodSet;
    use crate::scene::view::render::{draw_order_strength, render_mode_flags};
    use codec::entities::ViewportRenderMode as M;
    let (_instance, adapter) = software_adapter();
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let edge_color = [0., 0.2, 1., 1.];
    let hidden_color = [1., 0., 0., 1.];
    let front_color = [0., 1., 0., 1.];
    let min = [0.0_f64; 3];
    let max = [40.0_f64; 3];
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
    let corner = |i: usize| {
        [
            if i & 1 == 0 { min[0] } else { max[0] },
            if i & 2 == 0 { min[1] } else { max[1] },
            if i & 4 == 0 { min[2] } else { max[2] },
        ]
    };
    // The box's twelve edges, drawn as wires at order 0 (its own geometry).
    let mut base_wires = Vec::new();
    let mut depths: rustc_hash::FxHashMap<u64, [f32; 2]> = Default::default();
    for a in 0..8usize {
        for bit in [1usize, 2, 4] {
            let b = a | bit;
            if b != a {
                let id = 100 + base_wires.len() as u64;
                depths.insert(id, [0.0, 0.0]);
                base_wires.push(WireModel::solid_f64(
                    id.to_string(),
                    vec![corner(a), corner(b)],
                    edge_color,
                    false,
                ));
            }
        }
    }
    // A line 0.5 behind the front face (y = 0.5), one 0.5 in front (y = -0.5), both
    // at order 2 (a later handle), so only depth can hide the first.
    let hidden = WireModel::solid_f64(
        "1".into(),
        vec![[4.0, 0.5, 20.0], [36.0, 0.5, 20.0]],
        hidden_color,
        false,
    );
    let front = WireModel::solid_f64(
        "2".into(),
        vec![[4.0, -0.5, 20.0], [36.0, -0.5, 20.0]],
        front_color,
        false,
    );
    depths.insert(1, [2.0, 0.0]);
    depths.insert(2, [2.0, 0.0]);
    let mut with_hidden = base_wires.clone();
    with_hidden.push(hidden);
    let mut with_front = base_wires.clone();
    with_front.push(front);
    let samples: Vec<f64> = (6..=34).step_by(4).map(f64::from).collect();
    let edge_point = project_pixel(&camera, bounds, [20.0, 0.0, 40.0]);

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
        pipeline.upload_mesh_batch(
            &device,
            &queue,
            &[MeshLodSet::from_single(box_mesh([0.; 3], [40.; 3]))],
            &mut Default::default(),
        );
        let mut uniforms = Uniforms::new(&camera, bounds, false);
        for mode in [
            M::FlatShaded,
            M::GouraudShaded,
            M::FlatShadedWithEdges,
            M::GouraudShadedWithEdges,
            M::HiddenLine,
        ] {
            let flags = render_mode_flags(mode);
            uniforms.flat_shade = if flags.flat_shade { 1.0 } else { 0.0 };
            uniforms.draw_order_strength = draw_order_strength(mode);
            let pass_flags = [false, flags.hidden_line, flags.show_3d_edges];
            let mut render = |wires: &[WireModel]| {
                pixels_with_flags(
                    &device,
                    &queue,
                    &mut pipeline,
                    &uniforms,
                    wires,
                    &depths,
                    pass_flags,
                )
            };
            let base = render(&base_wires);
            let behind = render(&with_hidden);
            let in_front = render(&with_front);
            if mode != M::HiddenLine {
                for &x in &samples {
                    let (px, py) = project_pixel(&camera, bounds, [x, 0.5, 20.0]);
                    assert_ne!(
                        pixel_at(&base, px, py),
                        [0, 0, 0],
                        "{mode:?}: the face is not drawn behind the sample at x={x}"
                    );
                }
            }
            // The line behind the face: every pixel near it matches the render without it.
            for &x in &samples {
                let point = project_pixel(&camera, bounds, [x, 0.5, 20.0]);
                for (px, py) in around(point) {
                    assert_eq!(
                        pixel_at(&behind, px, py),
                        pixel_at(&base, px, py),
                        "{mode:?} packed={packed}: the line behind the face shows at ({px}, {py})"
                    );
                }
            }
            // The line in front of the face is drawn over it.
            let in_front_drawn = samples.iter().any(|&x| {
                around(project_pixel(&camera, bounds, [x, -0.5, 20.0]))
                    .into_iter()
                    .any(|(px, py)| is_color(pixel_at(&in_front, px, py), front_color))
            });
            assert!(
                in_front_drawn,
                "{mode:?} packed={packed}: the line in front of the face is hidden"
            );
            // The box's own edge on the face boundary stays visible.
            assert!(
                around(edge_point)
                    .into_iter()
                    .any(|(px, py)| is_color(pixel_at(&base, px, py), edge_color)),
                "{mode:?} packed={packed}: the box's own edge is hidden by its face"
            );
        }
        assert!(
            block_on(validation.pop()).is_none(),
            "GPU validation failed"
        );
    }
}

/// The plan-view 2D draw order is unchanged: at full strength (2D wireframe) the
/// line with the later order is drawn over a crossing coplanar line, whatever its
/// handle. Run on the storage and the packed wire pipelines.
#[test]
#[ignore = "requires a GPU adapter"]
fn plan_view_wireframe_draw_order_puts_the_later_line_on_top() {
    use crate::scene::view::render::{draw_order_strength, render_mode_flags};
    use codec::entities::ViewportRenderMode as M;
    let (_instance, adapter) = software_adapter();
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let camera = Camera {
        distance: 200.0,
        fov_y: 0.471_089_96,
        rotation: glam::Quat::IDENTITY,
        target: glam::DVec3::new(20.0, 20.0, 0.0),
        projection: Projection::Orthographic,
        ..Camera::default()
    };
    let red = [1., 0., 0., 1.];
    let green = [0., 1., 0., 1.];
    let across = WireModel::solid_f64("1".into(), vec![[0., 20., 0.], [40., 20., 0.]], red, false);
    let down = WireModel::solid_f64(
        "2".into(),
        vec![[20., 0., 0.], [20., 40., 0.]],
        green,
        false,
    );
    let crossing = project_pixel(&camera, bounds, [20.0, 20.0, 0.0]);
    let flags = render_mode_flags(M::Wireframe2D);
    let pass_flags = [false, flags.hidden_line, flags.show_3d_edges];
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
        let mut uniforms = Uniforms::new(&camera, bounds, false);
        uniforms.draw_order_strength = draw_order_strength(M::Wireframe2D);
        for (order_red, order_green, top) in [(0.9, 0.1, red), (0.1, 0.9, green)] {
            let depths: rustc_hash::FxHashMap<u64, [f32; 2]> =
                rustc_hash::FxHashMap::from_iter([(1, [order_red, 0.]), (2, [order_green, 0.])]);
            let bytes = pixels_with_flags(
                &device,
                &queue,
                &mut pipeline,
                &uniforms,
                &[across.clone(), down.clone()],
                &depths,
                pass_flags,
            );
            // The lines are half-covered at their edges, so the crossing mixes both
            // colours; the later line is drawn last and its channel dominates.
            let [r, g, _] = pixel_at(&bytes, crossing.0, crossing.1);
            let red_on_top = top == red;
            assert!(
                if red_on_top { r > g } else { g > r },
                "packed={packed}: orders {order_red}/{order_green} do not put the later line on top at {crossing:?}: {:?}",
                pixel_at(&bytes, crossing.0, crossing.1)
            );
        }
        assert!(
            block_on(validation.pop()).is_none(),
            "GPU validation failed"
        );
    }
}
