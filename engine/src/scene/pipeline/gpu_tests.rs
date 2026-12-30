use super::*;
use crate::scene::model::{mesh_model::MeshLodSet, mesh_model::MeshModel, wire_model::WireModel};
use codec::{types::Transform, Handle};
use crate::scene::view::render::software_adapter;
use crate::scene::record_candidate_tests::full_copies;
use crate::scene::Scene;
use iced::futures::executor::block_on;

#[test]
#[ignore = "requires a GPU adapter"]
fn heavy_drawings_fit_the_iced_descriptor_heap() {
    heavy_drawing_descriptor_case(false);
    heavy_drawing_descriptor_case(true);
}

fn heavy_drawing_descriptor_case(uniform_boundary: bool) {
    use super::depth_tests::SIZE;
    use crate::scene::model::hatch_model::{HatchPattern, PatFamily};
    use crate::scene::model::image_model::ImageQuadVertex;
    use crate::scene::model::instance_model::RenderInstance;
    use crate::scene::model::material_model::{MaterialImage, MeshMaterial};
    use crate::scene::view::camera::Camera;
    use codec::{entities::Wipeout, types::Vector2, EntityType};

    let (_instance, adapter) = software_adapter();
    let mut limits = wgpu::Limits {
        max_bind_groups: 2,
        max_non_sampler_bindings: 2048,
        ..adapter.limits()
    };
    if uniform_boundary {
        limits.max_storage_buffers_per_shader_stage = 0;
    }
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: limits,
        ..Default::default()
    }))
    .expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let mut pipeline = <MultiPipeline as iced::widget::shader::Pipeline>::new(
        &device, &queue, wgpu::TextureFormat::Rgba8Unorm,
    );
    let lost = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let lost_callback = std::sync::Arc::clone(&lost);
    device.set_device_lost_callback(move |reason, _| {
        if reason != wgpu::DeviceLostReason::Destroyed {
            lost_callback.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    let errors_before = gpu_errors_seen();
    pipeline.ensure_len(&device, &queue, 27);
    for inner in &mut pipeline.inners {
        let stencil_face = wgpu::StencilFaceState {
            compare: wgpu::CompareFunction::Equal,
            ..Default::default()
        };
        inner.hatch_gpu = hatch_gpu::HatchGpu::new(
            &device, wgpu::TextureFormat::Rgba8Unorm, &inner.frame_bgl,
            &wgpu::StencilState {
                front: stencil_face, back: stencil_face, read_mask: 0xff, write_mask: 0,
            },
            DeviceCapabilities::detect(&device), true,
        );
        inner.hatch_gpu.texture_sources = std::sync::Arc::clone(&pipeline.hatch_sources);
        assert_eq!(inner.hatch_gpu.backend_name(), "texture");
    }
    let mut wires: Vec<WireModel> = (0..5_000)
        .flat_map(|source| (0..2).map(move |instance| WireModel {
            name: (source * 2 + instance + 1).to_string(),
            points: vec![[instance as f32, 0.0, 0.0], [instance as f32, 1.0, 0.0]],
            render_instance: Some(RenderInstance {
                source_id: source,
                translation: [instance as f64, 0.0, 0.0],
            }),
            ..Default::default()
        }))
        .collect();
    let mut scene = Scene::new();
    for index in 0..5_000 {
        let x = index as f64;
        scene.add_entity(EntityType::Wipeout(Wipeout::polygonal(
            &[
                Vector2::new(x, 0.0), Vector2::new(x + 1.0, 0.0),
                Vector2::new(x + 1.0, 1.0), Vector2::new(x, 1.0),
            ],
            0.0,
        )));
    }
    let mut wipeouts = scene.wipeout_models_arc().as_ref().clone();
    let pixels = std::sync::Arc::new(vec![255; 4]);
    let mut material = MeshMaterial::entity_color([1.0; 4]);
    material.diffuse_map.image = Some(std::sync::Arc::new(MaterialImage {
        width: 1, height: 1, rgba: std::sync::Arc::clone(&pixels), path: String::new(),
    }));
    let mut meshes: Vec<MeshLodSet> = (0..1_000)
        .flat_map(|index| {
            let mesh = MeshModel {
                name: (index * 2 + 1).to_string(),
                verts: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                verts_low: Vec::new(), normals: Vec::new(), indices: vec![0, 1, 2],
                triangle_material_handles: Vec::new(), triangle_colors: Vec::new(),
                color: [1.0; 4], selected: false,
            };
            let mut textured = mesh.clone();
            textured.name = (index * 2 + 2).to_string();
            // index / 1000 gives 1000 distinct face colours in [0, 1).
            textured.triangle_colors = vec![Some([index as f32 / 1_000.0, 0.0, 0.0, 1.0])];
            let mut textured = MeshLodSet::from_single(textured);
            textured.material = Some(material.clone());
            [MeshLodSet::from_single(mesh), textured]
        })
        .collect();
    let corners = [[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
    let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    let mut images: Vec<_> = (0..200).map(|_| ImageModel {
        render_instance: None, file_path: String::new(), pixels: std::sync::Arc::clone(&pixels),
        width: 1, height: 1, opacity: 1.0, corners, corners_low: [[0.0; 3]; 4], draw_depth: 0.0,
        verts: [0, 1, 2, 0, 2, 3].into_iter().map(|index| ImageQuadVertex {
            pos: corners[index], uv: uvs[index], pos_low: [0.0; 3],
        }).collect(),
        pixelated: true, use_alpha: true,
    }).collect();
    let mut hatches: Vec<_> = (0..200).map(|index| {
        let mut hatch = wipeouts[0].clone();
        hatch.name = (index + 1).to_string();
        hatch.pattern = HatchPattern::Pattern(vec![PatFamily {
            angle_deg: 45.0, x0: 0.0, y0: 0.0, dx: 0.0, dy: 2.0, dashes: Vec::new(),
        }]);
        hatch
    }).collect();
    let depths = Default::default();
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let uniforms = Uniforms::new(&Camera::default(), bounds, false);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("heavy drawing frame"),
        size: wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT, view_formats: &[],
    });
    let target_view = target.create_view(&Default::default());
    let rect = Rectangle { x: 0, y: 0, width: SIZE, height: SIZE };
    let mut edited_sources = None;
    for upload in 0..3 {
        if upload == 1 {
            // Half of each population is removed; the survivors are edited.
            wires.truncate(wires.len() / 2);
            for wire in &mut wires {
                wire.color = [1.0, 0.0, 0.0, 1.0];
            }
            wipeouts.truncate(wipeouts.len() / 2);
            for wipeout in &mut wipeouts {
                wipeout.color = [1.0, 0.0, 0.0, 1.0];
            }
            meshes.truncate(meshes.len() / 2);
            for mesh in &mut meshes {
                for lod in &mut mesh.lods {
                    lod.color = [1.0, 0.0, 0.0, 1.0];
                }
            }
            images.truncate(images.len() / 2);
            for image in &mut images { image.opacity = 0.5; }
            hatches.truncate(hatches.len() / 2);
            for hatch in &mut hatches { hatch.color = [1.0, 0.0, 0.0, 1.0]; }
        }
        assert!(pipeline.begin_gpu_prepare());
        let refs: Vec<_> = wires.iter().collect();
        for inner in &mut pipeline.inners {
            inner.gpu_block_wires = std::sync::Arc::new(inner.upload_block_wires(
                &device, &queue, &refs, &depths, &mut pipeline.block_geometry,
            ));
            inner.upload_wipeouts(&device, &queue, &wipeouts, &mut pipeline.wipeout_cache);
            inner.upload_mesh_batch(&device, &queue, &meshes, &mut pipeline.mesh_material_cache);
            inner.upload_images(&device, &queue, &images);
            inner.upload_hatches(&device, &queue, &hatches);
            assert_eq!(inner.gpu_images.len(), images.len());
            assert_eq!(inner.hatch_gpu.view_slots().len(), hatches.len());
            let face_colours: rustc_hash::FxHashSet<_> = inner.gpu_mesh_batch.iter()
                .filter(|chunk| chunk.material.is_some())
                .map(|chunk| chunk.face_color.map(f32::to_bits)).collect();
            assert_eq!(face_colours.len(), if upload == 0 { 1_000 } else { 1_000 / 2 });
            assert!(inner.gpu_wipeouts.iter().all(|wipeout| wipeout.storage != uniform_boundary));
            inner.ensure_depth_texture(&device, Size::new(SIZE, SIZE));
            inner.upload_uniforms(&device, &queue, &uniforms);
        }
        let image_group = pipeline.inners[0].gpu_images[0].bind_group.as_ref();
        let hatch_group = pipeline.inners[0].hatch_gpu.view_slots()[0].0.clone();
        for inner in &pipeline.inners {
            assert!(inner.gpu_images.iter().all(|image| image.bind_group.as_ref() == image_group));
            assert!(inner.hatch_gpu.view_slots().iter().all(|(group, _)| *group == &hatch_group));
        }
        if upload == 1 {
            edited_sources = Some((image_group.clone(), hatch_group));
        } else if upload == 2 {
            let (image, hatch) = edited_sources.as_ref().unwrap();
            assert_eq!(image_group, image, "image sources persist across uploads");
            assert_eq!(&hatch_group, hatch, "hatch sources persist across uploads");
        }
        // Every slot has the heavy scene resident before any slot renders.
        let mut encoder = device.create_command_encoder(&Default::default());
        for inner in &pipeline.inners {
            inner.render(&mut encoder, &target_view, bounds, rect, rect, [0.0, 0.0, 0.0, 1.0], false, false, false);
        }
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        pipeline.finish_gpu_prepare();
        assert!(pipeline.live_descriptor_view_slots() < 1024);
        assert!(!lost.load(std::sync::atomic::Ordering::Relaxed));
    }
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(block_on(oom.pop()).is_none(), "GPU out of memory");
    assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    assert_eq!(gpu_errors_seen(), errors_before);
    assert!(!lost.load(std::sync::atomic::Ordering::Relaxed));
}

#[test]
#[ignore = "requires a GPU adapter"]
fn one_block_definition_uses_less_than_one_mib_of_pool_memory() {
    use crate::scene::model::instance_model::RenderInstance;
    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(), ..Default::default()
    })).expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut pipeline = <MultiPipeline as iced::widget::shader::Pipeline>::new(
        &device, &queue, wgpu::TextureFormat::Rgba8Unorm,
    );
    let wire = WireModel {
        points: vec![[0.0; 3], [1.0, 0.0, 0.0]],
        render_instance: Some(RenderInstance { source_id: 1, translation: [0.0; 3] }),
        ..Default::default()
    };
    pipeline.inners[0].gpu_block_wires = std::sync::Arc::new(pipeline.inners[0].upload_block_wires(
        &device, &queue, &[&wire], &Default::default(), &mut pipeline.block_geometry,
    ));
    let bytes = pipeline.gpu_live_bytes().block_geometry;
    assert!(bytes > 0);
    assert!(bytes < 1024 * 1024);
    queue.submit([]);
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(block_on(validation.pop()).is_none());
}

#[test]
#[ignore = "requires a GPU adapter"]
fn an_oversized_wipeout_does_not_stop_the_other_objects() {
    use super::depth_tests::{render_pixels, SIZE};
    use crate::scene::view::camera::Camera;
    use codec::{entities::Wipeout, types::Vector2, EntityType};
    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    })).expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut pipeline = <MultiPipeline as iced::widget::shader::Pipeline>::new(
        &device, &queue, wgpu::TextureFormat::Rgba8Unorm,
    );
    let mut scene = Scene::new();
    scene.add_entity(EntityType::Wipeout(Wipeout::polygonal(&[
        Vector2::new(-0.7, -0.7), Vector2::new(0.7, -0.7),
        Vector2::new(0.7, 0.7), Vector2::new(-0.7, 0.7),
    ], 0.0)));
    let mut small = scene.wipeout_models_arc()[0].clone();
    small.name = "small".into();
    small.color = [1.0, 0.0, 0.0, 1.0];
    let mut oversized = small.clone();
    oversized.name = "oversized".into();
    // Each boundary record occupies 16 bytes; floor(budget / 16) + 1
    // exceeds a pool page while still fitting the device's storage binding.
    let vertices = gpu_budget::buffer_budget(&device) / std::mem::size_of::<[f32; 4]>() + 1;
    assert!(vertices * std::mem::size_of::<[f32; 4]>() <= device.limits().max_storage_buffer_binding_size as usize);
    oversized.fill_plane_boundary = None;
    oversized.boundary = std::sync::Arc::new(vec![[0.0; 2]; vertices]);
    let _ = take_refused_hatch_notices();
    let errors = gpu_errors_seen();
    assert!(pipeline.begin_gpu_prepare());
    let inner = &mut pipeline.inners[0];
    inner.upload_wipeouts(&device, &queue, &[oversized, small], &mut pipeline.wipeout_cache);
    assert_eq!(inner.gpu_wipeouts.len(), 1);
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let mut uniforms = Uniforms::new(&Camera::default(), bounds, false);
    uniforms.view_rot = glam::Mat4::IDENTITY;
    uniforms.eye_high = [0.0; 3];
    uniforms.eye_low = [0.0; 3];
    inner.ensure_depth_texture(&device, Size::new(SIZE, SIZE));
    inner.upload_uniforms(&device, &queue, &uniforms);
    assert!(lit_pixels(&render_pixels(&device, &queue, inner, [false; 3])) > 0);
    pipeline.finish_gpu_prepare();
    assert_eq!(gpu_errors_seen(), errors);
    assert!(!pipeline.gpu_build_stopped);
    assert!(take_refused_hatch_notices().iter().any(|notice| notice.contains("oversized") && notice.contains("not drawn")));
    assert!(block_on(validation.pop()).is_none());
}

#[test]
#[ignore = "requires a GPU adapter"]
fn a_wipeout_with_a_page_base_and_dynamic_offset_preserves_pixels() {
    use super::depth_tests::{render_pixels, SIZE};
    use crate::scene::view::camera::Camera;
    use codec::{entities::Wipeout, types::Vector2, EntityType};
    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(), ..Default::default()
    })).expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut scene = Scene::new();
    // Identity clip coordinates span [-1, 1]; [2, 3]^2 is entirely clipped.
    for (lo, hi) in [(2.0, 3.0), (-0.7, 0.7)] {
        scene.add_entity(EntityType::Wipeout(Wipeout::polygonal(&[
            Vector2::new(lo, lo), Vector2::new(hi, lo),
            Vector2::new(hi, hi), Vector2::new(lo, hi),
        ], 0.0)));
    }
    let mut masks = scene.wipeout_models_arc().as_ref().clone();
    for mask in &mut masks { mask.color = [1.0, 0.0, 0.0, 1.0]; }
    pipeline.upload_wipeouts(&device, &queue, &masks, &mut Default::default());
    assert!(pipeline.gpu_wipeouts[1].boundary_base() > 0);
    assert!(pipeline.gpu_wipeouts[1].offsets[0] > 0);
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let mut uniforms = Uniforms::new(&Camera::default(), bounds, false);
    uniforms.view_rot = glam::Mat4::IDENTITY;
    uniforms.eye_high = [0.0; 3];
    uniforms.eye_low = [0.0; 3];
    pipeline.ensure_depth_texture(&device, Size::new(SIZE, SIZE));
    pipeline.upload_uniforms(&device, &queue, &uniforms);
    let shared = render_pixels(&device, &queue, &mut pipeline, [false; 3]);
    assert!(lit_pixels(&shared) > 0);
    pipeline.upload_wipeouts(&device, &queue, &masks[1..], &mut Default::default());
    assert_eq!(pipeline.gpu_wipeouts[0].boundary_base(), 0);
    assert_eq!(pipeline.gpu_wipeouts[0].offsets[0], 0);
    assert_eq!(shared, render_pixels(&device, &queue, &mut pipeline, [false; 3]));
    assert!(block_on(validation.pop()).is_none());
}

#[test]
#[ignore = "requires a GPU adapter"]
fn a_block_in_a_shared_page_preserves_pixels() {
    use super::depth_tests::{pixels, render_pixels, SIZE};
    use crate::scene::model::instance_model::RenderInstance;
    use crate::scene::view::camera::Camera;

    let (_instance, adapter) = software_adapter();
    for packed in [false, true] {
        let mut limits = adapter.limits();
        if packed {
            limits.max_storage_buffers_per_shader_stage = 0;
        }
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: limits, ..Default::default()
        })).expect("GPU device");
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
        let mut uniforms = Uniforms::new(&Camera::default(), bounds, false);
        uniforms.view_rot = glam::Mat4::IDENTITY;
        uniforms.eye_high = [0.0; 3];
        uniforms.eye_low = [0.0; 3];
        let wire = WireModel {
            name: "1".into(),
            points: vec![[-0.5, -0.5, 0.0], [0.5, 0.5, 0.0]],
            color: [1.0, 0.0, 0.0, 1.0],
            ..Default::default()
        };
        let depths = Default::default();
        let before = pixels(&device, &queue, &mut pipeline, &uniforms, &[wire.clone()], &depths);
        assert!(lit_pixels(&before) > 0);
        let block = WireModel {
            render_instance: Some(RenderInstance { source_id: 1, translation: [0.0; 3] }),
            ..wire
        };
        let other = WireModel {
            render_instance: Some(RenderInstance { source_id: 2, translation: [0.0; 3] }),
            ..block.clone()
        };
        let mut cache = wire_gpu::BlockGeometryCache::default();
        let batches = pipeline.upload_block_wires(
            &device, &queue, &[&other, &block], &depths, &mut cache,
        );
        assert_eq!(batches[0].const_bind_group, batches[1].const_bind_group);
        pipeline.gpu_wires = std::sync::Arc::new(Vec::new());
        pipeline.gpu_block_wires = std::sync::Arc::new(vec![batches[1].clone()]);
        let after = render_pixels(&device, &queue, &mut pipeline, [false; 3]);
        assert_eq!(before, after);
        assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    }
}

#[test]
#[ignore = "requires a GPU adapter"]
fn the_adapter_is_reported_once_per_device() {
    let (_instance, adapter) = software_adapter();
    let (device, _queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let mut seen = 0;
    // Drain whatever an earlier test on this process recorded.
    let _ = gpu_status_if_changed(&mut seen);

    record_gpu_adapter(&device);
    let info = adapter.get_info();
    let status = gpu_status_if_changed(&mut seen).expect("a new device moves the verdict");
    let reported = match &status {
        GpuStatus::Hardware(reported) | GpuStatus::Software(reported) => reported,
        other => panic!("a device must yield an adapter verdict, got {other:?}"),
    };
    assert_eq!(reported.name, info.name);
    assert_eq!(reported.backend, info.backend);
    assert_eq!(reported.device_type, info.device_type);
    assert_eq!(
        matches!(status, GpuStatus::Software(_)),
        info.device_type == wgpu::DeviceType::Cpu,
        "{status:?}"
    );
    assert!(
        gpu_status_if_changed(&mut seen).is_none(),
        "nothing changed, so the per-message check must stay silent"
    );
    assert_eq!(gpu_status(), status);
}

#[test]
#[ignore = "requires a GPU adapter"]
fn block_edits_preserve_cache_coordinates_and_arena_partition() {
    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb);
    // Definition geometry is shared across viewport slots, so it lives on the
    // MultiPipeline; a single-slot test supplies its own.
    let mut block_geometry = wire_gpu::BlockGeometryCache::default();
    let block = |handle: u64, x: f64| WireModel {
        name: handle.to_string(),
        points: vec![[x as f32, 0.0, 0.0], [x as f32 + 1.0, 0.0, 0.0]],
        render_instance: Some(crate::scene::model::instance_model::RenderInstance {
            source_id: 1,
            translation: [x, 0.0, 0.0],
        }),
        ..Default::default()
    };
    let first = block(1, 10.0);
    let second = block(2, 20.0);
    let depth = rustc_hash::FxHashMap::from_iter([(1, [0.1, 0.01]), (2, [0.2, 0.01])]);
    let original = pipeline.upload_block_wires(&device, &queue, &[&first, &second], &depth, &mut block_geometry);
    let unchanged = pipeline.upload_block_wires(&device, &queue, &[&first, &second], &depth, &mut block_geometry);
    assert_eq!(original[0].geometry_id(), unchanged[0].geometry_id());
    assert_eq!(original[0].instance_count, 2);

    let removed = pipeline.upload_block_wires(&device, &queue, &[&second], &depth, &mut block_geometry);
    assert_ne!(
        original[0].geometry_id(),
        removed[0].geometry_id(),
        "removing the base instance must replace vertices baked at its old position"
    );
    let moved = block(2, 30.0);
    let moved_gpu = pipeline.upload_block_wires(&device, &queue, &[&moved], &depth, &mut block_geometry);
    assert_ne!(removed[0].geometry_id(), moved_gpu[0].geometry_id());
    let restored = pipeline.upload_block_wires(&device, &queue, &[&first, &second], &depth, &mut block_geometry);
    assert_ne!(moved_gpu[0].geometry_id(), restored[0].geometry_id());
    assert_eq!(restored[0].instance_count, 2);
    assert_eq!(
        block_geometry.len(),
        1,
        "discard obsolete geometry"
    );

    // A live draw must keep its range; after the last draw drops it, a new
    // definition of the same size reuses that range and the page's group.
    drop((original, unchanged, removed, moved_gpu, restored));
    let _ = pipeline.upload_block_wires(&device, &queue, &[], &depth, &mut block_geometry);
    let first_range = pipeline.upload_block_wires(&device, &queue, &[&first], &depth, &mut block_geometry);
    let base = first_range[0].first_vertex;
    let group = std::sync::Arc::clone(&first_range[0].const_bind_group);
    drop(first_range);
    let _ = pipeline.upload_block_wires(&device, &queue, &[], &depth, &mut block_geometry);
    let replacement = WireModel {
        render_instance: Some(crate::scene::model::instance_model::RenderInstance {
            source_id: 2, translation: [10.0, 0.0, 0.0],
        }),
        ..first.clone()
    };
    let reused = pipeline.upload_block_wires(&device, &queue, &[&replacement], &depth, &mut block_geometry);
    assert_eq!(reused[0].first_vertex, base);
    assert_eq!(reused[0].const_bind_group, group);

    let mut slots = <MultiPipeline as iced::widget::shader::Pipeline>::new(
        &device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb,
    );
    slots.ensure_len(&device, &queue, 2);
    assert!(slots.begin_gpu_prepare());
    for (slot, wire) in [(0, &first), (1, &replacement)] {
        slots.inners[slot].gpu_block_wires = std::sync::Arc::new(slots.inners[slot].upload_block_wires(
            &device, &queue, &[wire], &depth, &mut slots.block_geometry,
        ));
    }
    slots.finish_gpu_prepare();
    assert_eq!(slots.block_geometry.len(), 2, "both slots contribute live keys");
    let geometry: Vec<_> = slots.inners.iter().map(|inner| std::sync::Arc::clone(&inner.gpu_block_wires)).collect();
    assert!(slots.begin_gpu_prepare());
    for (slot, wire) in [(1, &replacement), (0, &first)] {
        slots.inners[slot].gpu_block_wires = std::sync::Arc::new(slots.inners[slot].upload_block_wires(
            &device, &queue, &[wire], &depth, &mut slots.block_geometry,
        ));
        assert_eq!(slots.inners[slot].gpu_block_wires[0].geometry_id(), geometry[slot][0].geometry_id());
    }
    slots.finish_gpu_prepare();
    assert_eq!(slots.block_geometry.len(), 2);

    let line = WireModel {
        render_instance: None,
        ..first.clone()
    };
    let changed = [second];
    let (regular, _) = wire_arena::split_wire_slice(&changed);
    let runs = rustc_hash::FxHashMap::from_iter([(Handle::new(2), regular)]);
    for layout in [pipeline.wire_const_bgl.as_ref(), None] {
        let mut arena = wire_arena::PersistentWireArena::build(
            &device,
            &queue,
            &[&line],
            &depth,
            layout,
            false,
        )
        .unwrap();
        assert!(arena.patch(
            &queue,
            &[(Handle::new(2), crate::scene::ChangeKind::Added)],
            &runs,
            true,
            &depth
        ));
        assert_eq!(
            arena
                .wire_gpus()
                .iter()
                .map(|gpu| gpu.instance_count)
                .sum::<u32>(),
            1,
            "the block must not also enter the regular arena"
        );
    }
    queue.submit([]);
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}

/// S1-U5b: a non-terminal slab that changes length moves to the tail when every wire of the
/// arena draws by its draw-order depth, instead of a full arena rebuild; with a translucent wire in
/// the arena the same edit takes the full rebuild.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_non_terminal_resize_moves_its_slab_to_the_tail_unless_order_decides_a_pixel() {
    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb);
    let line = |handle: u64, points: &[[f32; 3]], alpha: f32| WireModel {
        name: handle.to_string(),
        points: points.to_vec(),
        color: [1.0, 1.0, 1.0, alpha],
        ..Default::default()
    };
    let depth = rustc_hash::FxHashMap::from_iter([
        (1, [0.1, 0.01]),
        (2, [0.2, 0.01]),
        (3, [0.3, 0.01]),
    ]);
    let grown = line(2, &[[0.0, 1.0, 0.0], [1.0, 2.0, 0.0], [2.0, 1.0, 0.0]], 1.0);
    let changed = [grown];
    let (regular, _) = wire_arena::split_wire_slice(&changed);
    let runs = rustc_hash::FxHashMap::from_iter([(Handle::new(2), regular)]);
    let cases = [pipeline.wire_const_bgl.as_ref(), None]
        .into_iter()
        .flat_map(|layout| [(layout, 1.0, true), (layout, 0.5, false)]);
    for (layout, third_alpha, relocates) in cases {
        let wires = [
            line(1, &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]], 1.0),
            line(2, &[[0.0, 1.0, 0.0], [1.0, 1.0, 0.0]], 1.0),
            line(3, &[[0.0, 2.0, 0.0], [1.0, 2.0, 0.0]], third_alpha),
        ];
        let refs: Vec<&WireModel> = wires.iter().collect();
        let mut arena =
            wire_arena::PersistentWireArena::build(&device, &queue, &refs, &depth, layout, false)
                .unwrap();
        let count = |arena: &wire_arena::PersistentWireArena| {
            arena
                .wire_gpus()
                .iter()
                .map(|gpu| gpu.instance_count)
                .sum::<u32>()
        };
        let before = count(&arena);
        let patched = arena.patch(
            &queue,
            &[(Handle::new(2), crate::scene::ChangeKind::Modified)],
            &runs,
            false,
            &depth,
        );
        let indexed = layout.is_some();
        assert_eq!(
            patched, relocates,
            "indexed {indexed}, third wire alpha {third_alpha}"
        );
        if relocates {
            assert_eq!(
                count(&arena),
                before + 2,
                "the grown slab is appended; its old slots stay blank"
            );
        }
    }
    queue.submit([]);
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}

// OCS_GPU_CHUNK_MIB=1 cargo test --lib bounded_gpu_uploads -- --ignored --nocapture
#[test]
#[ignore = "requires a GPU adapter and OCS_GPU_CHUNK_MIB=1"]
fn bounded_gpu_uploads_preserve_geometry_and_instancing() {
    let (_instance, adapter) = software_adapter();
    eprintln!("GPU regression adapter: {:?}", adapter.get_info());
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let budget = gpu_budget::buffer_budget(&device) as u64;
    assert_eq!(budget, 1024 * 1024, "run with OCS_GPU_CHUNK_MIB=1");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb);

    let line = WireModel {
        points: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
        ..Default::default()
    };
    let count = gpu_budget::max_storage_elements::<wire_gpu::WireConst>(&device) + 2;
    let wires = vec![line; count];
    for bgl in [pipeline.wire_const_bgl.as_ref(), None] {
        let chunks =
            wire_gpu::WireGpu::from_run(&device, &queue, &wires, &Default::default(), false, bgl);
        assert!(chunks.len() > 1);
        assert_eq!(
            chunks
                .iter()
                .map(|chunk| chunk.instance_count as usize)
                .sum::<usize>(),
            count
        );
        assert!(chunks
            .iter()
            .all(|chunk| chunk.instance_buffer.size() <= budget));
    }
    let segments = gpu_budget::max_elements::<wire_gpu::WireInstance>(&device) + 1;
    let dense = WireModel {
        points: (0..=segments).map(|i| [i as f32, 0.0, 0.0]).collect(),
        ..Default::default()
    };
    let chunks = wire_gpu::WireGpu::from_run(
        &device,
        &queue,
        &[dense],
        &Default::default(),
        false,
        pipeline.wire_const_bgl.as_ref(),
    );
    assert!(chunks.len() > 1);
    assert_eq!(
        chunks
            .iter()
            .map(|chunk| chunk.instance_count as usize)
            .sum::<usize>(),
        segments
    );
    assert!(chunks
        .iter()
        .all(|chunk| chunk.instance_buffer.size() <= budget));

    let vertices = vec![
        bytemuck::Zeroable::zeroed();
        gpu_budget::max_elements_grouped::<text_gpu::TextVertex>(&device, 6) + 6
    ];
    let text = text_gpu::upload_vertices(&device, &queue, &vertices);
    assert_eq!(text.len(), 2);
    assert_eq!(
        text.iter()
            .map(|chunk| chunk.vertex_count as usize)
            .sum::<usize>(),
        vertices.len()
    );
    assert!(text
        .iter()
        .all(|chunk| chunk.vertex_count % 6 == 0 && chunk.vertex_buffer.size() <= budget));

    let source = |triangles: usize| {
        let mut set = MeshLodSet::from_single(MeshModel {
            name: "7".to_owned(),
            verts: (0..triangles)
                .flat_map(|_| [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]])
                .collect(),
            verts_low: Vec::new(),
            normals: Vec::new(),
            indices: (0..triangles as u32 * 3).collect(),
            triangle_material_handles: Vec::new(),
            triangle_colors: Vec::new(),
            color: [1.0; 4],
            selected: false,
        });
        set.prepare_instance_source(Handle::new(7));
        set.lods.clear();
        set.instance_transform = Some(Transform::identity());
        set.instance_handle = Some(Handle::new(101));
        set
    };
    let triangles = gpu_budget::max_elements::<mesh_gpu::MeshVertex>(&device) / 3 + 1;
    let first = source(triangles);
    let mut second = first.clone();
    second.instance_handle = Some(Handle::new(102));
    let (mesh, total) = mesh_gpu::build_mesh_batch(&device, &queue, &[first, second]);
    assert!(mesh.len() > 1);
    assert_eq!(total, (triangles * 2) as u64);
    assert_eq!(
        mesh.iter()
            .map(|chunk| chunk.index_count as usize / 3)
            .sum::<usize>(),
        triangles
    );
    for chunk in &mesh {
        assert_eq!(
            chunk.instance_count, 2,
            "large geometry must remain instanced"
        );
        assert_eq!(chunk.handles.len(), 2);
        assert_eq!(chunk.highlight_ranges.len(), 2);
        assert!(chunk
            .highlight_ranges
            .iter()
            .all(|range| range.index_count == chunk.index_count && range.instance_start < 2));
        for buffer in [
            &chunk.vertex_buffer,
            &chunk.index_buffer,
            &chunk.transp_index_buffer,
            &chunk.edge_vertex_buffer,
            &chunk.wire_vertex_buffer,
            &chunk.instance_buffer,
        ] {
            assert!(
                buffer.size() <= budget,
                "buffer size {} exceeds {budget}",
                buffer.size()
            );
        }
    }

    let instance_count = gpu_budget::max_elements::<mesh_gpu::MeshInstanceGpu>(&device) + 1;
    let mut repeated = vec![source(1); instance_count];
    for (index, set) in repeated.iter_mut().enumerate() {
        set.instance_handle = Some(Handle::new(1000 + index as u64));
    }
    let (mesh, total) = mesh_gpu::build_mesh_batch(&device, &queue, &repeated);
    assert_eq!(mesh.len(), 2);
    assert_eq!(total, instance_count as u64);
    assert_eq!(mesh[0].vertex_buffer, mesh[1].vertex_buffer);
    assert_eq!(mesh[0].index_buffer, mesh[1].index_buffer);
    assert_eq!(
        mesh.iter()
            .map(|chunk| chunk.instance_count as usize)
            .sum::<usize>(),
        instance_count
    );
    for chunk in &mesh {
        assert!(chunk.instance_buffer.size() <= budget);
        assert_eq!(chunk.highlight_ranges.len(), chunk.instance_count as usize);
        assert!(chunk
            .highlight_ranges
            .iter()
            .all(|range| range.instance_start < chunk.instance_count));
    }

    queue.submit([]);
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}

/// The shadow map is 16 MiB and every slot used to hold one whether or not its
/// visual style enabled shadows. Now it is allocated on the transition, which
/// means the frame bind group is rebuilt while the device is watching — the one
/// path the other GPU tests never take.
#[test]
#[ignore = "requires a GPU adapter"]
fn toggling_shadows_reallocates_without_upsetting_the_device() {
    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb);

    assert!(
        pipeline.shadow_full.is_none(),
        "a fresh slot must not hold a shadow map"
    );
    let camera = crate::scene::view::camera::Camera::default();
    let bounds = iced::Rectangle::new(iced::Point::ORIGIN, iced::Size::new(64.0, 64.0));
    let with_shadows = |on: bool| {
        let mut u = Uniforms::new(&camera, bounds, false);
        u.shadow_params[0] = if on { 1.0 } else { 0.0 };
        u
    };

    // Off → on → off → on, so both transitions are exercised twice and the
    // second `on` proves the release did not leave the bind group stale.
    for expected in [true, false, true] {
        pipeline.upload_uniforms(&device, &queue, &with_shadows(expected));
        assert_eq!(
            pipeline.shadow_full.is_some(),
            expected,
            "shadow target should follow shadow_params[0]"
        );
    }
    // Releasing a cold slot gives it back and must rebuild the bind group too.
    pipeline.release_heavy_resources(&device);
    assert!(pipeline.shadow_full.is_none(), "a released slot holds none");

    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}

#[test]
#[ignore = "requires a GPU adapter"]
fn urgent_release_preserves_visible_panes_and_frees_cold_slots() {
    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .unwrap();
    let mut pipeline = <MultiPipeline as iced::widget::shader::Pipeline>::new(
        &device,
        &queue,
        wgpu::TextureFormat::Bgra8UnormSrgb,
    );
    let first = pipeline.resolve_slots(&device, &queue, &[10])[0];
    pipeline.inners[first].slot_id = 10;
    pipeline.inners[first].ensure_depth_texture(&device, Size::new(512, 512));
    let second = pipeline.resolve_slots(&device, &queue, &[20])[0];
    pipeline.inners[second].slot_id = 20;
    pipeline.inners[second].ensure_depth_texture(&device, Size::new(512, 512));
    pipeline.release_idle_slots(&device, &[second], true);
    assert_eq!(
        pipeline.inners[first].alloc_size,
        Size::new(512, 512),
        "a sibling pane prepared immediately before this pane is still visible"
    );

    pipeline
        .frame_rendered
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let next = pipeline.resolve_slots(&device, &queue, &[20]);
    assert_eq!(
        pipeline.release_idle_slots(&device, &next, true),
        0,
        "a previous-frame pane may still be prepared later in this frame"
    );
    pipeline
        .frame_rendered
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let next = pipeline.resolve_slots(&device, &queue, &[20]);
    assert_eq!(pipeline.release_idle_slots(&device, &next, true), 1);
    assert_eq!(pipeline.inners[first].alloc_size, Size::new(0, 0));
    assert_eq!(pipeline.inners[second].alloc_size, Size::new(512, 512));
}

#[test]
#[ignore = "requires a GPU adapter"]
fn late_device_errors_invalidate_uploaded_content_and_targets() {
    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .unwrap();
    let mut pipeline = <MultiPipeline as iced::widget::shader::Pipeline>::new(
        &device,
        &queue,
        wgpu::TextureFormat::Bgra8UnormSrgb,
    );
    let inner = &mut pipeline.inners[0];
    inner.cached_wire_id = 7;
    inner.wire_arena_id = 7;
    inner.ensure_depth_texture(&device, Size::new(512, 512));
    inner.render_sig = 7;
    inner.overlay_sig = 7;
    let before = gpu_errors_seen();
    let _rejected = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rejected test allocation"),
        size: device.limits().max_buffer_size + 4,
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    });
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(gpu_errors_seen() > before);
    inner.sync_gpu_error_epoch();
    assert_eq!(inner.cached_wire_id, u64::MAX);
    assert_eq!(inner.wire_arena_id, u64::MAX);
    assert_eq!(inner.alloc_size, Size::new(0, 0));
    assert_eq!(inner.render_sig, u64::MAX);
    assert_eq!(inner.overlay_sig, u64::MAX);
    assert_eq!(inner.background_source_id, usize::MAX);
    inner.cached_wire_id = 8;
    inner.sync_gpu_error_epoch();
    assert_eq!(
        inner.cached_wire_id, 8,
        "the same error must not invalidate twice"
    );
    assert!(pipeline.begin_gpu_prepare(), "one recovery build is allowed");
    pipeline.finish_gpu_prepare();
    // A long clean interval (64 prepares) restores the recovery allowance.
    for _ in 0..64 {
        assert!(pipeline.begin_gpu_prepare());
        pipeline.finish_gpu_prepare();
    }
    let _rejected_again = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rejected test allocation"),
        size: device.limits().max_buffer_size + 4,
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    });
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(pipeline.begin_gpu_prepare(), "a new error burst can recover again");
    // The recovery prepare itself is clean; the next error arrives while
    // drawing, after it. That must still count against the one recovery.
    pipeline.finish_gpu_prepare();
    let _rejected_recovery = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rejected test allocation"),
        size: device.limits().max_buffer_size + 4,
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    });
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let _ = take_refused_hatch_notices();
    assert!(!pipeline.begin_gpu_prepare(), "a condemned recovery must stop");
    assert!(!pipeline.begin_gpu_prepare(), "later frames cannot retry again");
    let notices = take_refused_hatch_notices();
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("The graphics device reported repeated errors ("));
    assert!(notices[0].contains("Save your work and restart TYREX CAD."));
    assert!(notices[0].contains(GPU_LAST_ERROR.lock().unwrap().as_deref().unwrap()));
}

mod overlay_cache_tests {
    use super::super::depth_tests::{render_pixels, SIZE};
    use super::*;
    use codec::entities::{
        BoundaryEdge, BoundaryPath, Circle, Hatch, Line, PolylineEdge, ViewportRenderMode,
    };
    use codec::types::{Color, Vector2, Vector3};
    use codec::EntityType;
    use iced::widget::shader::{self, Primitive as _};

    fn pipeline(device: &wgpu::Device, queue: &wgpu::Queue) -> MultiPipeline {
        <MultiPipeline as shader::Pipeline>::new(device, queue, wgpu::TextureFormat::Rgba8Unorm)
    }

    fn rig() -> (wgpu::Device, wgpu::Queue, MultiPipeline, Scene) {
        let (_instance, adapter) = software_adapter();
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .expect("GPU device");
        let pipeline = pipeline(&device, &queue);
        let mut scene = Scene::new();
        // The same [-0.7, 0.7] footprint as the draw-order wipeout regression.
        for (start, end) in [
            (Vector3::new(-0.7, -0.7, 0.0), Vector3::new(0.7, 0.7, 0.0)),
            (Vector3::new(-0.7, 0.7, 0.0), Vector3::new(0.7, -0.7, 0.0)),
        ] {
            scene.add_entity(EntityType::Line(Line::from_points(start, end)));
        }
        let mut hatch = Hatch::solid();
        hatch.common.color = Color::from_rgb(0, u8::MAX, 0);
        let mut boundary = BoundaryPath::external();
        boundary.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(
            vec![
                Vector2::new(-0.7, -0.7),
                Vector2::new(0.7, -0.7),
                Vector2::new(0.7, 0.7),
                Vector2::new(-0.7, 0.7),
            ],
            true,
        )));
        hatch.paths.push(boundary);
        scene.add_entity(EntityType::Hatch(hatch));
        {
            let mut camera = scene.camera.borrow_mut();
            // ortho_size = distance * tan(fov_y / 2); choose half-height 1.
            camera.distance = 1.0 / (camera.fov_y * 0.5).tan();
        }
        (device, queue, pipeline, scene)
    }

    fn preview(y: f64) -> Vec<WireModel> {
        vec![WireModel::solid_f64(
            "preview".into(),
            vec![[-0.7, y, 0.0], [0.7, 0.7, 0.0]],
            [1.0; 4],
            false,
        )]
    }

    fn frame(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &mut MultiPipeline,
        scene: &Scene,
        mode: ViewportRenderMode,
    ) -> (FrameTier, Vec<u8>) {
        let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
        let primitive = scene.build_viewports(bounds, mode, None, false, true, [1.0; 4]);
        frame_primitive(device, queue, pipeline, &primitive)
    }

    fn prepare_frame(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &mut MultiPipeline,
        primitive: &crate::scene::view::render::Primitive,
        bounds: Rectangle,
    ) -> usize {
        assert_eq!(primitive.viewports.len(), 1);
        let viewport = shader::Viewport::with_physical_size(
            Size::new(bounds.width as u32, bounds.height as u32),
            Default::default(),
        );
        primitive.prepare(pipeline, device, queue, &bounds, &viewport);
        pipeline.slot_by_instance[&primitive.viewports[0].instance_id]
    }

    fn frame_primitive(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &mut MultiPipeline,
        primitive: &crate::scene::view::render::Primitive,
    ) -> (FrameTier, Vec<u8>) {
        let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
        let slot = prepare_frame(device, queue, pipeline, primitive, bounds);
        let vp = &primitive.viewports[0];
        let inner = &mut pipeline.inners[slot];
        let tier = inner.frame_tier;
        let bytes = render_pixels(
            device,
            queue,
            inner,
            [!vp.mesh_fill, vp.hidden_line, vp.show_3d_edges],
        );
        (tier, bytes)
    }

    fn assert_matching_pixels(actual: &[u8], expected: &[u8]) {
        assert_eq!(actual.len(), expected.len());
        let max = actual
            .iter()
            .zip(expected)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .expect("frame pixels");
        eprintln!("overlay cache maximum channel difference: {max}/255");
        assert!(max <= 1, "overlay/full maximum channel difference: {max}/255");
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn line_hover_takes_overlay_and_matches_a_fresh_full_render() {
        let (device, queue, mut cached, mut scene) = rig();
        let hatches: Vec<_> = scene.document.entities().filter_map(|entity| {
            matches!(entity, EntityType::Hatch(_)).then_some(entity.common().handle)
        }).collect();
        scene.erase_entities(&hatches);
        let handle = scene.document.entities().find_map(|entity| {
            matches!(entity, EntityType::Line(_)).then_some(entity.common().handle)
        }).expect("line-only drawing");
        let mut fresh = pipeline(&device, &queue);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mode = ViewportRenderMode::Wireframe2D;
        let (tier, before) = frame(&device, &queue, &mut cached, &scene, mode);
        assert_eq!(tier, FrameTier::Full);
        scene.set_hover_highlight(Some(handle));
        let (tier, actual) = frame(&device, &queue, &mut cached, &scene, mode);
        assert_eq!(tier, FrameTier::Overlay);
        assert_ne!(actual, before, "the rollover changes pixels");
        let (tier, expected) = frame(&device, &queue, &mut fresh, &scene, mode);
        assert_eq!(tier, FrameTier::Full);
        assert_matching_pixels(&actual, &expected);
        scene.set_hover_highlight(None);
        let (tier, cleared) = frame(&device, &queue, &mut cached, &scene, mode);
        assert_eq!(tier, FrameTier::Overlay);
        assert_matching_pixels(&cleared, &before);
        assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn preview_changes_restore_scene_samples_and_match_full_render() {
        let (device, queue, mut cached, mut scene) = rig();
        let mut fresh = pipeline(&device, &queue);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mode = ViewportRenderMode::Wireframe2D;
        scene.set_preview_wires(preview(-0.7));
        let (tier, before) = frame(&device, &queue, &mut cached, &scene, mode);
        assert_eq!(tier, FrameTier::Full);
        scene.set_preview_wires(preview(0.7));
        let (tier, actual) = frame(&device, &queue, &mut cached, &scene, mode);
        assert_eq!(tier, FrameTier::Overlay);
        assert_ne!(actual, before, "the moving preview changes pixels");
        let (tier, expected) = frame(&device, &queue, &mut fresh, &scene, mode);
        assert_eq!(tier, FrameTier::Full);
        assert_matching_pixels(&actual, &expected);
        let (tier, repeated) = frame(&device, &queue, &mut cached, &scene, mode);
        assert_eq!(tier, FrameTier::Blit);
        assert_eq!(actual, repeated);
        assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn ending_preview_restores_scene_samples() {
        let (device, queue, mut cached, mut scene) = rig();
        let mut fresh = pipeline(&device, &queue);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mode = ViewportRenderMode::Wireframe2D;
        scene.set_preview_wires(preview(0.7));
        let (tier, before) = frame(&device, &queue, &mut cached, &scene, mode);
        assert_eq!(tier, FrameTier::Full);
        scene.clear_preview_wire();
        let (tier, actual) = frame(&device, &queue, &mut cached, &scene, mode);
        assert_eq!(tier, FrameTier::Overlay);
        assert_ne!(actual, before, "ending the command removes its preview");
        let (tier, expected) = frame(&device, &queue, &mut fresh, &scene, mode);
        assert_eq!(tier, FrameTier::Full);
        assert_matching_pixels(&actual, &expected);
        assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn depth_dependent_previews_take_the_full_path() {
        let (device, queue, mut cached, mut scene) = rig();
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mode = ViewportRenderMode::HiddenLine;
        scene.set_preview_wires(preview(-0.7));
        assert_eq!(
            frame(&device, &queue, &mut cached, &scene, mode).0,
            FrameTier::Full,
        );
        scene.set_preview_wires(preview(0.7));
        assert_eq!(
            frame(&device, &queue, &mut cached, &scene, mode).0,
            FrameTier::Full,
        );
        assert!(cached.inners[0].scene_snapshot.is_none());
        assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn clip_boundary_preview_changes_take_full_without_a_snapshot() {
        let (device, queue, mut cached, mut scene) = rig();
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mode = ViewportRenderMode::Wireframe2D;
        let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
        for y in [-0.7, 0.7] {
            scene.set_preview_wires(preview(y));
            let mut primitive = scene.build_viewports(bounds, mode, None, false, true, [1.0; 4]);
            primitive.viewports[0].clip_boundary_ndc = std::sync::Arc::new(vec![
                [-1.0, -1.0],
                [1.0, -1.0],
                [0.0, 1.0],
            ]);
            assert_eq!(
                frame_primitive(&device, &queue, &mut cached, &primitive).0,
                FrameTier::Full,
            );
            assert!(!cached.inners[0].snapshot_wanted);
            assert!(cached.inners[0].scene_snapshot.is_none());
        }
        // Returning to an unclipped view must first capture the scene samples.
        assert_eq!(
            frame(&device, &queue, &mut cached, &scene, mode).0,
            FrameTier::Full,
        );
        assert!(cached.inners[0].scene_snapshot_ready());
        scene.set_preview_wires(preview(-0.7));
        assert_eq!(
            frame(&device, &queue, &mut cached, &scene, mode).0,
            FrameTier::Overlay,
        );
        assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn analytic_circle_preview_changes_match_full_render() {
        let (device, queue, mut cached, mut scene) = rig();
        let mut fresh = pipeline(&device, &queue);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mode = ViewportRenderMode::Wireframe2D;
        let circle = |x| {
            let mut source = Scene::new();
            let handle = source.add_entity(EntityType::Circle(Circle::from_center_radius(
                Vector3::new(x, 0.0, 0.0),
                0.7,
            )));
            source.wire_models_for(&[handle])
        };
        scene.set_preview_wires(circle(0.0));
        let (tier, before) = frame(&device, &queue, &mut cached, &scene, mode);
        assert_eq!(tier, FrameTier::Full);
        scene.set_preview_wires(circle(0.1));
        let (tier, actual) = frame(&device, &queue, &mut cached, &scene, mode);
        assert_eq!(tier, FrameTier::Overlay);
        assert_ne!(actual, before, "the analytic preview moves");
        assert!(!cached.inners[0].gpu_preview_circles.is_empty());
        assert!(cached.inners[0].gpu_preview_wires.is_empty());
        let (tier, expected) = frame(&device, &queue, &mut fresh, &scene, mode);
        assert_eq!(tier, FrameTier::Full);
        assert_matching_pixels(&actual, &expected);
        assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn preview_text_changes_match_full_render() {
        let (device, queue, mut cached, mut scene) = rig();
        let mut fresh = pipeline(&device, &queue);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mode = ViewportRenderMode::Wireframe2D;
        // Same bundled glyph and height as the XCLIP text regression.
        let (quads, _) = crate::scene::text::glyph_quads::layout_glyph_quads_shared(
            0.5, 0.0, 1.0, 0.0, 1.0, "txt", false, "H",
        );
        let mut verts = Vec::new();
        text_gpu::push_glyph_vertices(
            &mut verts, &quads, [-0.6, -0.25, 0.0], 1.0, [1.0; 4], 0.0,
        );
        scene.set_preview_text(verts.clone());
        let (tier, before) = frame(&device, &queue, &mut cached, &scene, mode);
        assert_eq!(tier, FrameTier::Full);
        scene.set_preview_text(text_gpu::translate_verts(&verts, [0.1, 0.0, 0.0]));
        let (tier, actual) = frame(&device, &queue, &mut cached, &scene, mode);
        assert_eq!(tier, FrameTier::Overlay);
        assert_ne!(actual, before, "the preview glyph moves");
        assert!(!cached.inners[0].text_preview_gpu.is_empty());
        let (tier, expected) = frame(&device, &queue, &mut fresh, &scene, mode);
        assert_eq!(tier, FrameTier::Full);
        assert_matching_pixels(&actual, &expected);
        assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    }

    /// Selecting a line under a live preview changes no fill pixel, so it redraws only the
    /// overlay (S1-U5a), keeps the preview, and matches a full render.
    #[test]
    #[ignore = "requires a GPU adapter"]
    fn selection_change_with_a_live_preview_redraws_the_overlay() {
        let (device, queue, mut cached, mut scene) = rig();
        let mut fresh = pipeline(&device, &queue);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mode = ViewportRenderMode::Wireframe2D;
        let handle = scene
            .document
            .entities()
            .find_map(|entity| match entity {
                EntityType::Line(line) => Some(line.common.handle),
                _ => None,
            })
            .expect("fixture line");
        scene.set_preview_wires(preview(-0.7));
        assert_eq!(
            frame(&device, &queue, &mut cached, &scene, mode).0,
            FrameTier::Full,
        );
        scene.set_preview_wires(preview(0.7));
        assert_eq!(
            frame(&device, &queue, &mut cached, &scene, mode).0,
            FrameTier::Overlay,
        );
        scene.select_entity(handle, true);
        let (tier, actual) = frame(&device, &queue, &mut cached, &scene, mode);
        assert_eq!(tier, FrameTier::Overlay);
        assert!(!cached.inners[0].gpu_preview_wires.is_empty());
        let (tier, expected) = frame(&device, &queue, &mut fresh, &scene, mode);
        assert_eq!(tier, FrameTier::Full);
        assert_matching_pixels(&actual, &expected);
        assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn resize_rebuilds_the_snapshot_before_overlay_frames() {
        let (device, queue, mut cached, mut scene) = rig();
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mode = ViewportRenderMode::Wireframe2D;
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("overlay resize regression"),
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let clip = Rectangle { x: 0, y: 0, width: SIZE, height: SIZE };
        let mut draw = |scene: &Scene, size: u32| {
            let bounds = Rectangle::with_size(Size::new(size as f32, size as f32));
            let primitive = scene.build_viewports(bounds, mode, None, false, true, [1.0; 4]);
            let slot = prepare_frame(&device, &queue, &mut cached, &primitive, bounds);
            let tier = cached.inners[slot].frame_tier;
            let mut encoder = device.create_command_encoder(&Default::default());
            primitive.render(&cached, &mut encoder, &view, &clip);
            queue.submit([encoder.finish()]);
            tier
        };
        scene.set_preview_wires(preview(-0.7));
        assert_eq!(draw(&scene, SIZE), FrameTier::Full);
        // Half the helper's canvas size forces a different target allocation.
        assert_eq!(draw(&scene, SIZE / 2), FrameTier::Full);
        scene.set_preview_wires(preview(0.7));
        assert_eq!(draw(&scene, SIZE / 2), FrameTier::Overlay);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    }

    #[test]
    #[ignore = "requires a GPU adapter"]
    fn gl_slots_never_use_overlays_or_allocate_snapshots() {
        let (device, queue, mut cached, mut scene) = rig();
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        cached.inners[0].snapshot_supported = false;
        let mode = ViewportRenderMode::Wireframe2D;
        for y in [-0.7, 0.7] {
            scene.set_preview_wires(preview(y));
            assert_eq!(
                frame(&device, &queue, &mut cached, &scene, mode).0,
                FrameTier::Full,
            );
            let inner = &cached.inners[0];
            assert!(!inner.snapshot_wanted);
            assert!(inner.scene_snapshot.is_none());
            assert!(!inner.scene_snapshot_ready());
            assert_eq!(
                inner.msaa_texture.usage(),
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            );
        }
        assert!(block_on(validation.pop()).is_none(), "GPU validation failed");
    }
}

#[test]
#[ignore = "requires a GPU adapter"]
fn test_selected_circle_arc_ellipse_highlight_overlay() {
    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb);
    let depth = rustc_hash::FxHashMap::default();

    let mut circle_wire = WireModel::default();
    circle_wire.name = "circle_wire".into();
    circle_wire.tangent_geoms.push(crate::scene::model::wire_model::TangentGeom::PlanarCircle {
        center: [0.0, 0.0, 0.0],
        axis_x: [1.0, 0.0, 0.0],
        axis_y: [0.0, 1.0, 0.0],
        radius: 10.0,
    });

    let handle = codec::Handle::new(100);
    let mut selected_handles = rustc_hash::FxHashSet::default();
    selected_handles.insert(handle);
    let hover_handles = rustc_hash::FxHashSet::default();

    let mut index = rustc_hash::FxHashMap::default();
    index.insert(handle.value(), vec![0]);
    pipeline.wire_handle_index = std::sync::Arc::new(index);

    let wires = vec![circle_wire];
    pipeline.upload_selected_wires(
        &device,
        &queue,
        &crate::scene::resident::ResidentWires::new(std::sync::Arc::new(wires.clone())),
        &selected_handles,
        &hover_handles,
        &[],
        &depth,
        Some([0.0, 1.0, 1.0, 1.0]),
        &mut Default::default(),
    );

    assert_eq!(pipeline.gpu_selected_circles.len(), 1);
    assert_eq!(pipeline.gpu_selected_circles[0].instance_count, 1);
    assert!(pipeline.gpu_selected_wires.is_empty());

    // Verify classic highlight mode (SELECTIONEFFECT 0 / selected_tint: None)
    pipeline.upload_selected_wires(
        &device,
        &queue,
        &crate::scene::resident::ResidentWires::new(std::sync::Arc::new(wires.clone())),
        &selected_handles,
        &hover_handles,
        &[],
        &depth,
        None,
        &mut Default::default(),
    );
    assert_eq!(pipeline.gpu_selected_circles.len(), 1);
    assert_eq!(pipeline.gpu_selected_circles[0].instance_count, 1);

    // Verify hover highlight
    let mut circle_hover = rustc_hash::FxHashSet::default();
    circle_hover.insert(handle);
    let empty_selected = rustc_hash::FxHashSet::default();
    pipeline.upload_selected_wires(
        &device,
        &queue,
        &crate::scene::resident::ResidentWires::new(std::sync::Arc::new(wires.clone())),
        &empty_selected,
        &circle_hover,
        &[],
        &depth,
        None,
        &mut Default::default(),
    );
    assert_eq!(pipeline.gpu_selected_circles.len(), 1);
    assert_eq!(pipeline.gpu_selected_circles[0].instance_count, 1);

    pipeline.ensure_depth_texture(&device, iced::Size::new(512, 512));
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test_target"),
        size: wgpu::Extent3d {
            width: 512,
            height: 512,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let target = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("test_encoder"),
    });
    pipeline.render(
        &mut encoder,
        &target,
        iced::Rectangle::with_size(iced::Size::new(512.0, 512.0)),
        iced::Rectangle { x: 0, y: 0, width: 512, height: 512 },
        iced::Rectangle { x: 0, y: 0, width: 512, height: 512 },
        [0.0, 0.0, 0.0, 1.0],
        false,
        false,
        false,
    );
    queue.submit(Some(encoder.finish()));
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
}

#[test]
#[ignore = "requires a GPU adapter"]
fn test_thick_and_tapered_arc_gpu_rendering() {
    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb);

    // 1. Wide circular arc with pick triangles
    let mut wide_arc = WireModel::default();
    wide_arc.name = "wide_arc".into();
    wide_arc.tangent_geoms.push(crate::scene::model::wire_model::TangentGeom::Arc {
        center: [50.0, 50.0, 0.0],
        axis_x: [1.0, 0.0, 0.0],
        axis_y: [0.0, 1.0, 0.0],
        radius: 30.0,
        start_angle: 0.0,
        end_angle: std::f64::consts::PI,
    });
    wide_arc.world_width = 10.0;
    wide_arc.color = [1.0, 0.2, 0.2, 1.0];
    wide_arc.pick_tris = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    wide_arc.pick_tris_low = vec![[0.0; 3]; 3];

    // 2. Tapered circular arc
    let mut tapered_arc = WireModel::default();
    tapered_arc.name = "tapered_arc".into();
    tapered_arc.tangent_geoms.push(crate::scene::model::wire_model::TangentGeom::Arc {
        center: [150.0, 50.0, 0.0],
        axis_x: [1.0, 0.0, 0.0],
        axis_y: [0.0, 1.0, 0.0],
        radius: 40.0,
        start_angle: 0.2,
        end_angle: 2.8,
    });
    tapered_arc.world_width = 16.0;
    tapered_arc.taper_widths = vec![2.0, 16.0];
    tapered_arc.color = [0.2, 0.8, 1.0, 1.0];

    let wires = vec![wide_arc, tapered_arc];
    let depth_map = rustc_hash::FxHashMap::default();
    let set = crate::scene::resident::ResidentWires::new(std::sync::Arc::new(wires));
    let circles = pipeline.upload_circles(&device, &queue, &set, &depth_map);

    // Both curves must be routed to GPU analytical circle instances!
    assert!(!circles.is_empty(), "analytical circles must be uploaded");
    assert_eq!(circles[0].instance_count, 2);
    pipeline.gpu_circles = std::sync::Arc::new(circles);
    assert_eq!(pipeline.gpu_circles.len(), 1);
    assert_eq!(pipeline.gpu_circles[0].instance_count, 2);

    pipeline.ensure_depth_texture(&device, iced::Size::new(512, 512));
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("thick_arc_target"),
        size: wgpu::Extent3d {
            width: 512,
            height: 512,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let target = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("thick_arc_encoder"),
    });
    pipeline.render(
        &mut encoder,
        &target,
        iced::Rectangle::with_size(iced::Size::new(512.0, 512.0)),
        iced::Rectangle { x: 0, y: 0, width: 512, height: 512 },
        iced::Rectangle { x: 0, y: 0, width: 512, height: 512 },
        [0.0, 0.0, 0.0, 1.0],
        false,
        false,
        false,
    );
    queue.submit(Some(encoder.finish()));
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
}

#[test]
#[ignore = "requires a GPU adapter"]
fn test_tilted_3d_donut_and_thick_arc_gpu_rendering() {
    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb);

    // Setup 3D perspective camera with acute tilt
    let mut camera = crate::scene::view::camera::Camera::default();
    camera.projection = crate::scene::view::camera::Projection::Perspective;
    camera.distance = 200.0;
    camera.target = glam::DVec3::new(50.0, 50.0, 0.0);
    camera.rotation = glam::Quat::from_axis_angle(glam::Vec3::X, 1.1); // ~63 degree tilt (acute perspective)
    let bounds = iced::Rectangle::new(iced::Point::ORIGIN, iced::Size::new(512.0, 512.0));
    let uniforms = Uniforms::new(&camera, bounds, false);
    pipeline.upload_uniforms(&device, &queue, &uniforms);

    // Donut circular arc segments
    let mut donut = WireModel::default();
    donut.name = "donut".into();
    donut.tangent_geoms.push(crate::scene::model::wire_model::TangentGeom::Arc {
        center: [50.0, 50.0, 0.0],
        axis_x: [1.0, 0.0, 0.0],
        axis_y: [0.0, 1.0, 0.0],
        radius: 30.0,
        start_angle: 0.0,
        end_angle: std::f64::consts::PI,
    });
    donut.tangent_geoms.push(crate::scene::model::wire_model::TangentGeom::Arc {
        center: [50.0, 50.0, 0.0],
        axis_x: [1.0, 0.0, 0.0],
        axis_y: [0.0, 1.0, 0.0],
        radius: 30.0,
        start_angle: std::f64::consts::PI,
        end_angle: std::f64::consts::TAU,
    });
    donut.world_width = 12.0;
    donut.color = [0.2, 0.9, 0.3, 1.0];

    let wires = vec![donut];
    let depth_map = rustc_hash::FxHashMap::default();
    let set = crate::scene::resident::ResidentWires::new(std::sync::Arc::new(wires));
    let circles = pipeline.upload_circles(&device, &queue, &set, &depth_map);

    assert_eq!(circles.len(), 1);
    assert_eq!(circles[0].instance_count, 2);
    pipeline.gpu_circles = std::sync::Arc::new(circles);

    // Wide straight polyline segment on the 3D plane
    let mut straight_wide = WireModel::default();
    straight_wide.name = "wide_straight".into();
    straight_wide.points = vec![[0.0, 0.0, 0.0], [50.0, 50.0, 0.0]];
    straight_wide.world_width = 10.0;
    straight_wide.color = [0.9, 0.2, 0.3, 1.0];

    let wide_wires = vec![straight_wide];
    let gpu_wires = wire_gpu::WireGpu::from_run(
        &device,
        &queue,
        &wide_wires,
        &depth_map,
        false,
        pipeline.wire_const_bgl.as_ref(),
    );
    assert!(!gpu_wires.is_empty());
    pipeline.gpu_wires = std::sync::Arc::new(gpu_wires);

    pipeline.ensure_depth_texture(&device, iced::Size::new(512, 512));
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tilted_donut_target"),
        size: wgpu::Extent3d {
            width: 512,
            height: 512,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let target = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tilted_donut_encoder"),
    });
    pipeline.render(
        &mut encoder,
        &target,
        iced::Rectangle::with_size(iced::Size::new(512.0, 512.0)),
        iced::Rectangle { x: 0, y: 0, width: 512, height: 512 },
        iced::Rectangle { x: 0, y: 0, width: 512, height: 512 },
        [0.0, 0.0, 0.0, 1.0],
        false,
        false,
        false,
    );
    queue.submit(Some(encoder.finish()));
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
}

#[test]
#[ignore = "requires a GPU adapter"]
fn test_selected_ellipse_overlay() {
    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb);
    let depth = rustc_hash::FxHashMap::default();

    let mut ellipse_wire = WireModel::default();
    ellipse_wire.name = "ellipse_wire".into();
    ellipse_wire.tangent_geoms.push(crate::scene::model::wire_model::TangentGeom::PlanarEllipse {
        center: [0.0, 0.0, 0.0],
        major_axis: [10.0, 0.0, 0.0],
        normal: [0.0, 0.0, 1.0],
        minor_axis_ratio: 0.5,
        start_param: 0.0,
        end_param: std::f64::consts::TAU,
    });

    let handle = codec::Handle::new(200);
    let mut selected_handles = rustc_hash::FxHashSet::default();
    selected_handles.insert(handle);
    let hover_handles = rustc_hash::FxHashSet::default();

    let mut index = rustc_hash::FxHashMap::default();
    index.insert(handle.value(), vec![0]);
    pipeline.wire_handle_index = std::sync::Arc::new(index);

    let wires = vec![ellipse_wire];
    // Standard tint
    pipeline.upload_selected_wires(
        &device,
        &queue,
        &crate::scene::resident::ResidentWires::new(std::sync::Arc::new(wires.clone())),
        &selected_handles,
        &hover_handles,
        &[],
        &depth,
        Some([0.0, 1.0, 1.0, 1.0]),
        &mut Default::default(),
    );

    assert_eq!(pipeline.gpu_selected_ellipses.len(), 1);
    assert_eq!(pipeline.gpu_selected_ellipses[0].instance_count, 1);
    assert!(pipeline.gpu_selected_wires.is_empty());

    // Classic highlight mode (SELECTIONEFFECT 0 / selected_tint: None)
    pipeline.upload_selected_wires(
        &device,
        &queue,
        &crate::scene::resident::ResidentWires::new(std::sync::Arc::new(wires.clone())),
        &selected_handles,
        &hover_handles,
        &[],
        &depth,
        None,
        &mut Default::default(),
    );
    assert_eq!(pipeline.gpu_selected_ellipses.len(), 1);
    assert_eq!(pipeline.gpu_selected_ellipses[0].instance_count, 1);

    // Hover highlight
    let mut ellipse_hover = rustc_hash::FxHashSet::default();
    ellipse_hover.insert(handle);
    let empty_selected = rustc_hash::FxHashSet::default();
    pipeline.upload_selected_wires(
        &device,
        &queue,
        &crate::scene::resident::ResidentWires::new(std::sync::Arc::new(wires.clone())),
        &empty_selected,
        &ellipse_hover,
        &[],
        &depth,
        None,
        &mut Default::default(),
    );
    assert_eq!(pipeline.gpu_selected_ellipses.len(), 1);
    assert_eq!(pipeline.gpu_selected_ellipses[0].instance_count, 1);

    pipeline.ensure_depth_texture(&device, iced::Size::new(512, 512));
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test_target_ellipse"),
        size: wgpu::Extent3d {
            width: 512,
            height: 512,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let target = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("test_encoder_ellipse"),
    });
    pipeline.render(
        &mut encoder,
        &target,
        iced::Rectangle::with_size(iced::Size::new(512.0, 512.0)),
        iced::Rectangle { x: 0, y: 0, width: 512, height: 512 },
        iced::Rectangle { x: 0, y: 0, width: 512, height: 512 },
        [0.0, 0.0, 0.0, 1.0],
        false,
        false,
        false,
    );
    queue.submit(Some(encoder.finish()));
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
}

#[test]
#[ignore = "requires a GPU adapter"]
fn test_pline_arc_switch_preview_and_render() {
    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb);
    let depth = rustc_hash::FxHashMap::default();
    use crate::command::CadCommand;

    let mut cmd = crate::modules::draw::draw::polyline::PlineCommand::new();
    cmd.on_point(glam::DVec3::new(0.0, 0.0, 0.0));
    let _res = cmd.on_point(glam::DVec3::new(10.0, 0.0, 0.0));
    cmd.set_live_handle(codec::Handle::new(1));
    cmd.on_text_input("A");

    let test_points = [
        glam::DVec3::new(10.0, 0.0, 0.0),
        glam::DVec3::new(10.0000001, 0.0, 0.0),
        glam::DVec3::new(10.0, 0.0000001, 0.0),
        glam::DVec3::new(10.0, -0.0000001, 0.0),
        glam::DVec3::new(9.9999999, 0.0, 0.0),
        glam::DVec3::new(15.0, 5.0, 0.0),
        glam::DVec3::new(10.0, 10.0, 0.0),
        glam::DVec3::new(5.0, 5.0, 0.0),
        glam::DVec3::new(0.0, 0.0, 0.0),
    ];

    pipeline.ensure_depth_texture(&device, iced::Size::new(512, 512));
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test_target"),
        size: wgpu::Extent3d {
            width: 512,
            height: 512,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let target = texture.create_view(&wgpu::TextureViewDescriptor::default());

    for pt in test_points {
        let wire = cmd.on_mouse_move(pt);
        if let Some(w) = wire {
            pipeline.upload_preview_wires(&device, &queue, &[w], &depth);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("test_encoder"),
            });
            pipeline.render(
                &mut encoder,
                &target,
                iced::Rectangle::with_size(iced::Size::new(512.0, 512.0)),
                iced::Rectangle { x: 0, y: 0, width: 512, height: 512 },
                iced::Rectangle { x: 0, y: 0, width: 512, height: 512 },
                [0.0, 0.0, 0.0, 1.0],
                false,
                false,
                false,
            );
            queue.submit(Some(encoder.finish()));
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        }
    }
}

/// PK1-013: text clipped by XCLIP is cut at the boundary on screen. The "H" straddles the
/// cut with its centre inside it, so the old whole-glyph rule would have drawn all of it.
/// The unclipped render is the reference for the part that stays.
#[test]
#[ignore = "requires a GPU adapter"]
fn xclipped_text_is_lit_inside_the_boundary_and_dark_outside() {
    use crate::scene::pick::xclip::{clip_wires, rectangle_corners};
    use crate::scene::view::camera::Camera;

    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);

    // One glyph from the bundled txt font, its box placed at (-0.6, -0.25) in view units.
    let (quads, _) = crate::scene::text::glyph_quads::layout_glyph_quads_shared(
        0.5, 0.0, 1.0, 0.0, 1.0, "txt", false, "H",
    );
    assert_eq!(quads.len(), 1, "H is one inked glyph");
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for corner in quads.iter().flat_map(|q| q.corners) {
        for k in 0..2 {
            lo[k] = lo[k].min(corner[k]);
            hi[k] = hi[k].max(corner[k]);
        }
    }
    let origin = [-0.6 - lo[0] as f64, -0.25 - lo[1] as f64, 0.0];
    // The cut lies 60% across the glyph: its centre is inside, its right stem is outside.
    let cut = -0.6 + 0.6 * (hi[0] - lo[0]) as f64;
    let mut verts = Vec::new();
    text_gpu::push_glyph_vertices(&mut verts, &quads, origin, 1.0, [1.; 4], 0.0);
    let mut wires = vec![WireModel::solid(String::new(), Vec::new(), [1.; 4], false)];
    wires[0].text_verts = verts.clone();
    let boundary = rectangle_corners([-1.0, -1.0], [cut, 1.0]);
    clip_wires(&mut wires, &boundary);
    let clipped: Vec<_> = wires
        .iter()
        .flat_map(|w| w.text_verts.iter().copied())
        .collect();
    assert!(!clipped.is_empty(), "the inside part survives the clip");
    assert_eq!(
        clipped.len() % 6,
        0,
        "the clipped text stays in six-vertex slots"
    );

    let bounds = iced::Rectangle::with_size(iced::Size::new(512.0, 512.0));
    let mut uniforms = Uniforms::new(&Camera::default(), bounds, false);
    uniforms.view_rot = glam::Mat4::IDENTITY;
    uniforms.eye_high = [0.; 3];
    uniforms.eye_low = [0.; 3];
    let depths = rustc_hash::FxHashMap::default();
    let render = |pipeline: &mut Pipeline, text: &[text_gpu::TextVertex]| {
        let no_wires = crate::scene::resident::ResidentWires::new(std::sync::Arc::new(Vec::new()));
        pipeline.upload_text(&device, &queue, text, &no_wires, &depths);
        crate::scene::pipeline::depth_tests::pixels(
            &device,
            &queue,
            pipeline,
            &uniforms,
            &[],
            &depths,
        )
    };
    let whole = render(&mut pipeline, &verts);
    let cut_bytes = render(&mut pipeline, &clipped);

    // Lit pixels (red channel above half) in a band of columns; row order is irrelevant.
    let size = 512usize;
    let split = ((cut as f32 * 0.5 + 0.5) * size as f32) as usize;
    let lit = |bytes: &[u8], cols: std::ops::Range<usize>| -> usize {
        cols.flat_map(|x| (0..size).map(move |y| (x, y)))
            .filter(|&(x, y)| bytes[(y * size + x) * 4] > 128)
            .count()
    };
    // Four columns either side of the cut are left out: the edge is antialiased.
    let inside = 0..split - 4;
    let outside = split + 4..size;
    let lit_inside = lit(&cut_bytes, inside.clone());
    let whole_inside = lit(&whole, inside);
    assert!(
        lit(&whole, outside.clone()) > 0,
        "the unclipped H reaches past the cut at x={cut}"
    );
    assert!(lit_inside > 0, "the inside part of the H is not drawn");
    assert_eq!(
        lit(&cut_bytes, outside),
        0,
        "ink is drawn outside the boundary"
    );
    assert!(
        lit_inside.abs_diff(whole_inside) * 20 <= whole_inside,
        "the visible part changed: {lit_inside} lit pixels inside against {whole_inside} unclipped"
    );
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}

/// PF1-015 (GPU lane): `count` INSERTs of one block of `points` points, expanded by the
/// real block cache and handed to the real block upload. Returns the block geometry's
/// uploaded vertices and bytes, and the instance records written for the INSERTs.
fn block_upload_for_inserts(count: usize, points: usize) -> (u64, u64, u64) {
    use crate::scene::cache::block_cache::{expand_insert, BlockCache};
    use crate::scene::view::render::InheritStyle;
    use codec::entities::{Insert, LwPolyline};
    use codec::tables::BlockRecord;
    use codec::types::{Vector2, Vector3};
    use codec::{CadDocument, EntityType};

    let mut document = CadDocument::new();
    let mut block = BlockRecord::new("BIG");
    block.handle = document.allocate_handle();
    let block_handle = block.handle;
    document.block_records.add(block).unwrap();
    let vertices: Vec<Vector2> = (0..points)
        .map(|k| Vector2::new(k as f64 * 0.5, (k % 7) as f64 * 0.25))
        .collect();
    let mut entity = EntityType::LwPolyline(LwPolyline::from_points(vertices));
    entity.common_mut().owner_handle = block_handle;
    document.add_entity(entity).unwrap();
    let mut inserts = Vec::with_capacity(count);
    for i in 0..count {
        let insert = Insert::new("BIG", Vector3::new(1.0e6 + i as f64 * 25.0, 1.0e6, 0.0));
        let handle = document
            .add_entity(EntityType::Insert(insert.clone()))
            .unwrap();
        inserts.push((insert, handle));
    }
    let depths = rustc_hash::FxHashMap::default();
    let cache = BlockCache::build(
        &document,
        1.0,
        None,
        true,
        [0.0, 0.0, 0.0, 1.0],
        None,
        &depths,
    );
    let mut wires = Vec::new();
    for (insert, handle) in &inserts {
        wires.extend(
            expand_insert(
                &document,
                &cache,
                insert,
                *handle,
                [1.0; 4],
                0,
                0.0,
                [0.0; 8],
                1.0,
                InheritStyle {
                    color: [1.0; 4],
                    pat_len: 0.0,
                    pat: [0.0; 8],
                    lw_px: 1.0,
                },
                0,
                true,
                false,
                1.0,
                None,
                None,
                false,
                [0.0, 0.0, 0.0, 1.0],
                1.0,
                crate::scene::BlockScalePolicy::FromInsert,
                false,
                1.0,
                None,
                None,
            )
            .unwrap(),
        );
    }

    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb);
    let partitioned = wire_arena::partition_wire_slice(&wires, &depths);
    let mut block_geometry = wire_gpu::BlockGeometryCache::default();
    let (batches, _) = pipeline.upload_block_items(
        &device,
        &queue,
        &partitioned.instanced,
        &depths,
        &mut block_geometry,
    );
    let geometry_vertices: u64 = block_geometry
        .values()
        .flat_map(|chunks| chunks.iter())
        .map(|chunk| chunk.vertex_count as u64)
        .sum();
    let geometry_bytes = wire_gpu::block_geometry_bytes(&block_geometry);
    let instance_records: u64 = batches
        .iter()
        .map(|batch| batch.instance_count as u64)
        .sum();
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
    (geometry_vertices, geometry_bytes, instance_records)
}

/// PF1-015 (GPU lane): every INSERT of one repeated block draws the same uploaded
/// geometry, and each INSERT adds one instance record, so geometry does not grow with
/// the INSERT count. A block must be repeated (more than one INSERT) to take the
/// shared-prototype path; a single INSERT keeps its own wires.
#[test]
#[ignore = "requires a GPU adapter"]
fn a_block_inserted_many_times_uploads_one_geometry_and_one_record_per_insert() {
    let (few_vertices, few_bytes, few_records) = block_upload_for_inserts(2, 2_000);
    let (many_vertices, many_bytes, many_records) = block_upload_for_inserts(50, 2_000);
    println!(
        "[pf1-015 gpu] 2 INSERTs: vertices={few_vertices} bytes={few_bytes} records={few_records}; \
         50 INSERTs: vertices={many_vertices} bytes={many_bytes} records={many_records}"
    );
    assert!(few_vertices > 0, "the block has geometry on the device");
    assert_eq!(many_vertices, few_vertices, "the geometry is uploaded once");
    assert_eq!(many_bytes, few_bytes, "the geometry is uploaded once");
    assert_eq!(few_records, 2, "one instance record per INSERT");
    assert_eq!(many_records, 50, "one instance record per INSERT");
}

/// PF1-015 counters (ignored; run in release on a GPU adapter): 10,000 INSERTs of a
/// 64-point block, expanded and uploaded at once, with the time bounded. The 2,000-point
/// block is not uploaded at 10,000 copies here because that holds gigabytes of CPU
/// copies at once; its 10,000-INSERT copy volume is counted in streamed chunks in the
/// block cache tests, and its geometry is checked on the GPU at 2 and 50 INSERTs above.
/// Pixels that are not background (black) in an offscreen frame.
fn lit_pixels(frame: &[u8]) -> usize {
    frame
        .chunks(4)
        .filter(|px| px[0] > 0 || px[1] > 0 || px[2] > 0)
        .count()
}

/// An erase, undo and move of one block entity rewrite only its own slots, and
/// the frame drawn afterwards equals a full upload of the same wires, pixel for
/// pixel. A change that needs a new group is refused and writes nothing.
#[test]
#[ignore = "requires a GPU adapter"]
fn block_slot_patches_match_a_full_upload_pixel_for_pixel() {
    use super::block_slab::{event_counts, reset_event_counts};
    use super::depth_tests::{render_pixels, SIZE};
    use crate::scene::model::instance_model::RenderInstance;
    use crate::scene::view::camera::Camera;

    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut geometry = wire_gpu::BlockGeometryCache::default();
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let mut uniforms = Uniforms::new(&Camera::default(), bounds, false);
    uniforms.view_rot = glam::Mat4::IDENTITY;
    uniforms.eye_high = [0.; 3];
    uniforms.eye_low = [0.; 3];
    pipeline.ensure_depth_texture(&device, Size::new(SIZE, SIZE));
    pipeline.upload_uniforms(&device, &queue, &uniforms);
    // One definition (source 7). Each INSERT's copy has its points at its own x,
    // as a real copy does; the view spans about one world unit each way.
    let placed = |handle: u64, x: f64| WireModel {
        name: handle.to_string(),
        points: vec![[x as f32, -0.5, 0.0], [x as f32, 0.5, 0.0]],
        color: [1.0, 0.0, 0.0, 1.0],
        render_instance: Some(RenderInstance {
            source_id: 7,
            translation: [x, 0.0, 0.0],
        }),
        ..Default::default()
    };
    let depth =
        rustc_hash::FxHashMap::from_iter([(1, [0.1, 0.01]), (2, [0.2, 0.01]), (3, [0.3, 0.01])]);
    let a = placed(1, -0.6);
    let b = placed(2, 0.2);
    let handle = |value: u64| Handle::new(value);

    reset_event_counts();
    let (blocks, mut slabs) =
        pipeline.upload_block_slabs(&device, &queue, &[&a, &b], &depth, &mut geometry);
    let live = std::sync::Arc::new(blocks);
    pipeline.gpu_block_wires = std::sync::Arc::clone(&live);
    let before = render_pixels(&device, &queue, &mut pipeline, [false; 3]);
    assert!(
        lit_pixels(&before) > 0,
        "the block must draw something for the comparison to mean anything"
    );
    assert_eq!(event_counts(), (1, 0), "one full upload, no record writes");

    // Move entity 2 to x = 0.5: one slot rewritten, pixels equal a fresh upload.
    let moved = placed(2, 0.5);
    reset_event_counts();
    assert!(slabs.apply_patch(
        &queue,
        &[handle(2)],
        |h| if h.value() == 2 {
            std::slice::from_ref(&moved)
        } else {
            &[]
        },
        &depth,
    ));
    assert_eq!(
        event_counts(),
        (0, 1),
        "a move rewrites only the moved record"
    );
    let after_move = render_pixels(&device, &queue, &mut pipeline, [false; 3]);
    assert!(
        lit_pixels(&after_move) > 0 && after_move != before,
        "the move must show and change the image"
    );
    let (fresh, _) =
        pipeline.upload_block_slabs(&device, &queue, &[&a, &moved], &depth, &mut geometry);
    pipeline.gpu_block_wires = std::sync::Arc::new(fresh);
    let expected_move = render_pixels(&device, &queue, &mut pipeline, [false; 3]);
    pipeline.gpu_block_wires = std::sync::Arc::clone(&live);
    assert!(
        after_move == expected_move,
        "in-place move differs from a full upload"
    );

    // Erase entity 2: its slot is hidden, and the other slots draw as before.
    reset_event_counts();
    assert!(slabs.apply_patch(&queue, &[handle(2)], |_| &[], &depth));
    assert_eq!(event_counts(), (0, 1), "an erase hides only that record");
    let erased = render_pixels(&device, &queue, &mut pipeline, [false; 3]);
    assert!(
        lit_pixels(&erased) > 0 && erased != after_move,
        "the erase must hide the moved entity and keep the other one"
    );
    let (fresh, _) = pipeline.upload_block_slabs(&device, &queue, &[&a], &depth, &mut geometry);
    pipeline.gpu_block_wires = std::sync::Arc::new(fresh);
    let expected_erase = render_pixels(&device, &queue, &mut pipeline, [false; 3]);
    pipeline.gpu_block_wires = std::sync::Arc::clone(&live);
    assert!(
        erased == expected_erase,
        "in-place erase differs from a full upload"
    );

    // Undo the erase on the same slots: the moved placement comes back.
    reset_event_counts();
    assert!(slabs.apply_patch(
        &queue,
        &[handle(2)],
        |h| if h.value() == 2 {
            std::slice::from_ref(&moved)
        } else {
            &[]
        },
        &depth,
    ));
    assert_eq!(event_counts(), (0, 1));
    let undone = render_pixels(&device, &queue, &mut pipeline, [false; 3]);
    assert!(
        undone != erased,
        "undoing the erase must show the entity again"
    );
    assert!(
        undone == expected_move,
        "undoing an erase must restore the moved frame"
    );

    // A new entity has no slots yet: refused, nothing written.
    let fresh_entity = placed(3, -0.2);
    reset_event_counts();
    assert!(!slabs.apply_patch(
        &queue,
        &[handle(3)],
        |h| if h.value() == 3 {
            std::slice::from_ref(&fresh_entity)
        } else {
            &[]
        },
        &depth,
    ));
    assert_eq!(event_counts(), (0, 0), "a refused patch writes nothing");

    queue.submit([]);
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}

/// Edits made through the scene owner. A move and an erase of one INSERT
/// rewrite only that INSERT's slots, and a rotate (a new prototype) is refused
/// and falls back to a full upload. Each frame equals a fresh full upload.
#[test]
#[ignore = "requires a GPU adapter"]
fn scene_insert_edits_patch_only_their_own_slots() {
    use super::block_slab::{event_counts, reset_event_counts};
    use super::depth_tests::{render_pixels, SIZE};
    use crate::scene::view::camera::Camera;
    use crate::scene::Scene;
    use codec::entities::{Insert, LwPolyline};
    use codec::types::{Vector2, Vector3};
    use codec::EntityType;

    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let mut geometry = wire_gpu::BlockGeometryCache::default();
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let cam = Camera::default();
    let mut uniforms = Uniforms::new(&cam, bounds, false);
    uniforms.view_rot = glam::Mat4::IDENTITY;
    uniforms.eye_high = [0.; 3];
    uniforms.eye_low = [0.; 3];
    pipeline.ensure_depth_texture(&device, Size::new(SIZE, SIZE));
    pipeline.upload_uniforms(&device, &queue, &uniforms);

    let mut scene = Scene::new();
    let mut block = codec::tables::BlockRecord::new("SLAB");
    block.handle = scene.document.allocate_handle();
    let block_handle = block.handle;
    scene.document.block_records.add(block).unwrap();
    let mut outline = EntityType::LwPolyline(LwPolyline::from_points(vec![
        Vector2::new(0.0, -0.4),
        Vector2::new(0.5, 0.4),
        Vector2::new(1.0, -0.4),
    ]));
    outline.common_mut().owner_handle = block_handle;
    scene.document.add_entity(outline).unwrap();
    let inserts: Vec<Handle> = [-0.9, -0.1, 0.7]
        .into_iter()
        .map(|x| {
            scene.add_entity(EntityType::Insert(Insert::new(
                "SLAB",
                Vector3::new(x, 0.0, 0.0),
            )))
        })
        .collect();

    // Slots of one INSERT's instances in a resident list.
    let instances_of = |wires: &crate::scene::resident::ResidentWires, handle: Handle| {
        wires
            .iter()
            .filter(|view| {
                let w = view.metadata();
                view.source_name() == handle.value().to_string()
                    && w.display_visible
                    && w.points.len() >= 2
                    && w.render_instance.is_some()
            })
            .count()
    };
    let full = |pipeline: &mut Pipeline,
                geometry: &mut wire_gpu::BlockGeometryCache,
                wires: &crate::scene::resident::ResidentWires,
                depths: &rustc_hash::FxHashMap<u64, [f32; 2]>| {
        let partitioned = wire_arena::partition_wires(wires, depths);
        pipeline.upload_block_items(&device, &queue, &partitioned.instanced, depths, geometry)
    };

    let wires0 = scene.model_tile_wires_arc(0, &cam, 1.0, 1.0);
    let gen0 = scene.last_model_wire_gen.get();
    let depths0 = scene.draw_depth_map();
    reset_event_counts();
    let (blocks0, mut slabs) = full(&mut pipeline, &mut geometry, &wires0, &depths0);
    assert_eq!(event_counts(), (1, 0));
    let moved_slots = instances_of(&wires0, inserts[1]);
    assert!(moved_slots > 0, "the INSERT has instances to patch");
    // A held Arc keeps the resident entry shared, so each list is released
    // before the next edit lets the scene patch in place.
    drop(wires0);
    let live = std::sync::Arc::new(blocks0);
    pipeline.gpu_block_wires = std::sync::Arc::clone(&live);
    let frame0 = render_pixels(&device, &queue, &mut pipeline, [false; 3]);
    assert!(lit_pixels(&frame0) > 0, "the INSERTs must draw");

    // Move the middle INSERT through the scene.
    let mut moved = match scene.document.get_entity(inserts[1]) {
        Some(EntityType::Insert(insert)) => insert.clone(),
        _ => panic!("the middle INSERT exists"),
    };
    moved.insert_point = Vector3::new(0.3, 0.0, 0.0);
    assert!(scene.update_entity(EntityType::Insert(moved)));
    // The resident list (and its patch) is built when it is next requested.
    let wires1 = scene.model_tile_wires_arc(0, &cam, 1.0, 1.0);
    let gen1 = scene.last_model_wire_gen.get();
    let (base1, patch1) = scene
        .model_wire_patch_for(gen1)
        .expect("a move leaves a patch");
    assert_eq!(
        base1, gen0,
        "the patch starts from the content the slots mirror"
    );
    let depths1 = scene.draw_depth_map();
    let handles1: Vec<Handle> = patch1.changes.iter().map(|(h, _)| *h).collect();
    reset_event_counts();
    assert!(slabs.apply_patch(
        &queue,
        &handles1,
        |h| patch1.runs.get(&h).map_or(&[][..], |run| run.as_slice()),
        &depths1,
    ));
    assert_eq!(
        event_counts(),
        (0, moved_slots),
        "a move rewrites that INSERT's slots and nothing else"
    );
    let moved_frame = render_pixels(&device, &queue, &mut pipeline, [false; 3]);
    assert!(moved_frame != frame0, "the move must change the image");
    let (fresh1, _) = full(&mut pipeline, &mut geometry, &wires1, &depths1);
    pipeline.gpu_block_wires = std::sync::Arc::new(fresh1);
    let expected1 = render_pixels(&device, &queue, &mut pipeline, [false; 3]);
    pipeline.gpu_block_wires = std::sync::Arc::clone(&live);
    let erased_slots = instances_of(&wires1, inserts[2]);
    assert!(erased_slots > 0);
    drop(wires1);
    assert!(
        moved_frame == expected1,
        "the moved frame differs from a full upload"
    );

    // Erase the last INSERT through the scene.
    scene.erase_entities(&[inserts[2]]);
    let wires2 = scene.model_tile_wires_arc(0, &cam, 1.0, 1.0);
    let gen2 = scene.last_model_wire_gen.get();
    let (base2, patch2) = scene
        .model_wire_patch_for(gen2)
        .expect("an erase leaves a patch");
    assert_eq!(base2, gen1);
    let depths2 = scene.draw_depth_map();
    let handles2: Vec<Handle> = patch2.changes.iter().map(|(h, _)| *h).collect();
    reset_event_counts();
    assert!(slabs.apply_patch(
        &queue,
        &handles2,
        |h| patch2.runs.get(&h).map_or(&[][..], |run| run.as_slice()),
        &depths2,
    ));
    assert_eq!(
        event_counts(),
        (0, erased_slots),
        "an erase hides only that INSERT"
    );
    let erased_frame = render_pixels(&device, &queue, &mut pipeline, [false; 3]);
    let (fresh2, _) = full(&mut pipeline, &mut geometry, &wires2, &depths2);
    pipeline.gpu_block_wires = std::sync::Arc::new(fresh2);
    let expected2 = render_pixels(&device, &queue, &mut pipeline, [false; 3]);
    pipeline.gpu_block_wires = std::sync::Arc::clone(&live);
    drop(wires2);
    assert!(
        erased_frame != moved_frame,
        "the erase must change the image"
    );
    assert!(
        erased_frame == expected2,
        "the erased frame differs from a full upload"
    );

    // Rotating an INSERT makes a new prototype: its slots cannot be patched.
    let mut rotated = match scene.document.get_entity(inserts[0]) {
        Some(EntityType::Insert(insert)) => insert.clone(),
        _ => panic!("the first INSERT exists"),
    };
    rotated.rotation = 0.5;
    assert!(scene.update_entity(EntityType::Insert(rotated)));
    let wires3 = scene.model_tile_wires_arc(0, &cam, 1.0, 1.0);
    let gen3 = scene.last_model_wire_gen.get();
    let (_, patch3) = scene
        .model_wire_patch_for(gen3)
        .expect("a rotate leaves a patch");
    let depths3 = scene.draw_depth_map();
    let handles3: Vec<Handle> = patch3.changes.iter().map(|(h, _)| *h).collect();
    reset_event_counts();
    assert!(
        !slabs.apply_patch(
            &queue,
            &handles3,
            |h| patch3.runs.get(&h).map_or(&[][..], |run| run.as_slice()),
            &depths3,
        ),
        "a new prototype needs a new group, so the patch is refused"
    );
    assert_eq!(event_counts(), (0, 0), "a refused patch writes nothing");
    let (rebuilt, mut slabs) = full(&mut pipeline, &mut geometry, &wires3, &depths3);
    assert_eq!(
        event_counts().0,
        1,
        "the refused rotate falls back to one full upload"
    );
    pipeline.gpu_block_wires = std::sync::Arc::new(rebuilt);
    drop(wires3);

    // Colour and layer edits of the middle INSERT, observed.
    for step in ["colour", "layer"] {
        let mut edited = match scene.document.get_entity(inserts[1]) {
            Some(entity @ EntityType::Insert(_)) => entity.clone(),
            _ => panic!("the middle INSERT exists"),
        };
        if step == "colour" {
            edited.common_mut().color = codec::types::Color::Index(1);
        } else {
            edited.common_mut().layer = "SLAB_LAYER".to_string();
        }
        assert!(scene.update_entity(edited));
        let wires4 = scene.model_tile_wires_arc(0, &cam, 1.0, 1.0);
        let gen4 = scene.last_model_wire_gen.get();
        let patch4 = scene.model_wire_patch_for(gen4).map(|(_, patch)| patch);
        let depths4 = scene.draw_depth_map();
        let handles4: Vec<Handle> = patch4.as_ref().map_or_else(Vec::new, |patch| {
            patch.changes.iter().map(|(h, _)| *h).collect()
        });
        reset_event_counts();
        let in_place = patch4.as_ref().is_some_and(|patch| {
            slabs.apply_patch(
                &queue,
                &handles4,
                |h| patch.runs.get(&h).map_or(&[][..], |run| run.as_slice()),
                &depths4,
            )
        });
        assert!(patch4.is_some(), "{step} leaves a patch");
        assert!(
            !in_place,
            "{step} changes the INSERT's prototype, so its slots cannot be patched alone"
        );
        assert_eq!(
            event_counts(),
            (0, 0),
            "{step}: a refused patch writes nothing"
        );
        drop(wires4);
    }

    queue.submit([]);
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}

#[test]
#[ignore = "requires a GPU adapter; run in release"]
fn perf_pf1_015_block_upload_for_10000_inserts() {
    let start = std::time::Instant::now();
    let (vertices, bytes, records) = block_upload_for_inserts(10_000, 64);
    let seconds = start.elapsed().as_secs_f64();
    println!(
        "[pf1-015 gpu] 10000 INSERTs of 64 points: vertices={vertices} bytes={bytes} records={records} \
         instance_bytes={} in {seconds:.2} s",
        records * std::mem::size_of::<wire_gpu::BlockWireInstance>() as u64
    );
    assert_eq!(records, 10_000);
    assert!(seconds < 30.0, "expansion and upload took {seconds:.2} s");
}

// PF1-015 A2: a wire set carried by INSERT records draws the copy path's pixels.

/// A device, a pipeline and default-camera uniforms for the record readback tests.
fn record_rig() -> (wgpu::Device, wgpu::Queue, Pipeline) {
    use super::depth_tests::SIZE;
    use crate::scene::view::camera::Camera;

    let (_instance, adapter) = software_adapter();
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .expect("GPU device");
    let mut pipeline = Pipeline::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let cam = Camera::default();
    let mut uniforms = Uniforms::new(&cam, bounds, false);
    uniforms.view_rot = glam::Mat4::IDENTITY;
    uniforms.eye_high = [0.; 3];
    uniforms.eye_low = [0.; 3];
    pipeline.ensure_depth_texture(&device, Size::new(SIZE, SIZE));
    pipeline.upload_uniforms(&device, &queue, &uniforms);
    (device, queue, pipeline)
}

/// A scene with block "SLAB" (a triangle drawn on `layer`) and one INSERT per entry of
/// `places`, each given as (x, rotation). Returns the scene and the INSERT handles.
fn record_scene(layer: &str, places: &[(f64, f64)]) -> (Scene, Vec<Handle>) {
    use codec::entities::{Insert, LwPolyline};
    use codec::types::{Vector2, Vector3};
    use codec::EntityType;

    let mut scene = Scene::new();
    if layer != "0" {
        let handle = scene.document.allocate_handle();
        let mut record = codec::tables::Layer::new(layer);
        record.handle = handle;
        scene
            .document
            .layers
            .add(record)
            .expect("the layer is added");
    }
    let mut block = codec::tables::BlockRecord::new("SLAB");
    block.handle = scene.document.allocate_handle();
    let block_handle = block.handle;
    scene.document.block_records.add(block).unwrap();
    let mut outline = EntityType::LwPolyline(LwPolyline::from_points(vec![
        Vector2::new(0.0, -0.4),
        Vector2::new(0.5, 0.4),
        Vector2::new(1.0, -0.4),
    ]));
    outline.common_mut().owner_handle = block_handle;
    outline.common_mut().layer = layer.to_string();
    scene.document.add_entity(outline).unwrap();
    let mut inserts = Vec::new();
    for &(x, rotation) in places {
        let mut insert = Insert::new("SLAB", Vector3::new(x, 0.0, 0.0));
        insert.rotation = rotation;
        inserts.push(scene.add_entity(EntityType::Insert(insert)));
    }
    (scene, inserts)
}

/// Checks every copy that `records` covers against the record's own copy of its
/// prototype wire, field by field and bit for bit. Returns how many copies it covered.
fn assert_records_cover_their_copies(
    wires: &[WireModel],
    records: &crate::scene::model::instance_record::WireRecords,
) -> usize {
    let mut covered = 0;
    for wire in wires {
        let (Some(instance), Some(handle)) =
            (wire.render_instance, wire_gpu::fast_parse_u64(&wire.name))
        else {
            continue;
        };
        let Some((record, index)) = records.lookup(handle, instance.source_id) else {
            continue;
        };
        covered += 1;
        let copy = record
            .wire_copy(index)
            .expect("the record's prototype wire");
        // Pen-up gaps are NaN, which only the bit pattern can compare.
        let bits = |points: &[[f32; 3]]| -> Vec<[u32; 3]> {
            points.iter().map(|p| p.map(f32::to_bits)).collect()
        };
        assert_eq!(copy.name, wire.name);
        assert_eq!(bits(&copy.points), bits(&wire.points));
        assert_eq!(bits(&copy.points_low), bits(&wire.points_low));
        assert_eq!(bits(&copy.fill_tris), bits(&wire.fill_tris));
        assert_eq!(bits(&copy.fill_tris_low), bits(&wire.fill_tris_low));
        assert_eq!(bits(&copy.pick_tris), bits(&wire.pick_tris));
        assert_eq!(bits(&copy.pick_tris_low), bits(&wire.pick_tris_low));
        assert_eq!(copy.color.map(f32::to_bits), wire.color.map(f32::to_bits));
        assert_eq!(copy.display_visible, wire.display_visible);
        assert_eq!(copy.fill_is_3d, wire.fill_is_3d);
        assert_eq!(copy.depth_override, wire.depth_override);
        let copy_instance = copy.render_instance.expect("a block wire");
        assert_eq!(copy_instance.source_id, instance.source_id);
        assert_eq!(
            copy_instance.translation.map(f64::to_bits),
            instance.translation.map(f64::to_bits)
        );
    }
    covered
}

/// The block instances of the logical set `wires` drawn alone.
fn draw_block_frame(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &mut Pipeline,
    wires: &crate::scene::resident::ResidentWires,
    depths: &rustc_hash::FxHashMap<u64, [f32; 2]>,
) -> Vec<u8> {
    use super::depth_tests::render_pixels;

    let partitioned = wire_arena::partition_wires(wires, depths);
    let mut geometry = wire_gpu::BlockGeometryCache::default();
    let (blocks, _slabs) = pipeline.upload_block_items(
        device,
        queue,
        &partitioned.instanced,
        depths,
        &mut geometry,
    );
    pipeline.gpu_block_wires = std::sync::Arc::new(blocks);
    render_pixels(device, queue, pipeline, [false; 3])
}

/// The model-space INSERTs read through their records draw the copy path's pixels.
#[test]
#[ignore = "requires a GPU adapter"]
fn block_records_draw_the_copy_path_pixel_for_pixel_in_model_space() {
    use crate::scene::view::camera::Camera;

    let (device, queue, mut pipeline) = record_rig();
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let (scene, _inserts) = record_scene("0", &[(-0.9, 0.0), (-0.1, 0.4), (0.7, -0.6)]);
    let wires = scene.model_tile_wires_arc(0, &Camera::default(), 1.0, 1.0);
    let records = wires.records().expect("the INSERTs keep their records");
    assert!(
        wires.ordinary().len() < wires.len(),
        "the stored set drops the INSERT members it reads through their records"
    );
    let depths = scene.draw_depth_map();
    // The copy path: every member as its own flat wire, with no records.
    let copies = full_copies(&wires);
    let covered = assert_records_cover_their_copies(copies.ordinary(), records);
    assert!(covered > 0, "the records cover the INSERT copies");

    let copy_frame = draw_block_frame(&device, &queue, &mut pipeline, &copies, &depths);
    let record_frame = draw_block_frame(&device, &queue, &mut pipeline, &wires, &depths);
    assert!(lit_pixels(&copy_frame) > 0, "the INSERTs must draw");
    assert!(
        copy_frame == record_frame,
        "the record readback differs from the copy path"
    );
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}

/// In a paper viewport whose VP colour overrides the block's layer, the record readback
/// draws the copy path's pixels, with the override in the styled prototype.
#[test]
#[ignore = "requires a GPU adapter"]
fn block_records_draw_the_copy_path_pixel_for_pixel_in_a_paper_viewport_with_a_vp_colour() {
    use crate::scene::vp_layer::VpLayerValue;
    use codec::types::Color;
    use codec::EntityType;

    let (device, queue, mut pipeline) = record_rig();
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let (mut scene, _inserts) =
        record_scene("SLAB_LAYER", &[(-0.9, 0.0), (-0.1, 0.4), (0.7, -0.6)]);
    let mut viewport = codec::entities::Viewport::new();
    viewport.height = 10.0;
    viewport.view_height = 2.0;
    let vp = scene.add_entity(EntityType::Viewport(viewport));
    scene
        .set_layer_viewport_value("SLAB_LAYER", vp, VpLayerValue::Color(Color::Index(1)))
        .expect("the viewport colour is set");

    let wires = scene.model_wires_for_viewport_arc(vp, 0.0);
    let records = wires.records().expect("the paper viewport keeps its records");
    let red = wires.iter().any(|w| {
        let wire = w.metadata();
        wire.render_instance.is_some() && wire.color[0] > 0.9 && wire.color[1] < 0.1
    });
    assert!(red, "the VP colour reaches the INSERT copies");
    let depths = scene.draw_depth_map();
    let copies = full_copies(&wires);
    let covered = assert_records_cover_their_copies(copies.ordinary(), records);
    assert!(covered > 0, "the records cover the INSERT copies");

    let copy_frame = draw_block_frame(&device, &queue, &mut pipeline, &copies, &depths);
    let record_frame = draw_block_frame(&device, &queue, &mut pipeline, &wires, &depths);
    assert!(lit_pixels(&copy_frame) > 0, "the INSERTs must draw");
    assert!(
        copy_frame == record_frame,
        "the record readback differs from the copy path"
    );
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}

/// In a Face3D split view, the INSERTs that stay in the block set read through their
/// records and draw the copy path's pixels.
#[test]
#[ignore = "requires a GPU adapter"]
fn block_records_draw_the_copy_path_pixel_for_pixel_in_a_face3d_split_view() {
    use crate::scene::view::camera::Camera;
    use crate::scene::view::render::split_face3d_wires_with_handles;
    use codec::types::Vector3;
    use codec::EntityType;

    let (device, queue, mut pipeline) = record_rig();
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let (mut scene, _inserts) = record_scene("0", &[(-0.9, 0.0), (-0.1, 0.4), (0.7, -0.6)]);
    let face = codec::entities::Face3D::new(
        Vector3::new(-1.0, -0.9, 0.0),
        Vector3::new(-0.6, -0.9, 0.0),
        Vector3::new(-0.6, -0.7, 0.0),
        Vector3::new(-1.0, -0.7, 0.0),
    );
    let face_handle = scene.add_entity(EntityType::Face3D(face));
    let wires = scene.model_tile_wires_arc(0, &Camera::default(), 1.0, 1.0);

    let face3d: rustc_hash::FxHashSet<u64> = [face_handle.value()].into_iter().collect();
    let (faces, others) = split_face3d_wires_with_handles(&wires, &face3d);
    assert!(
        !faces.is_empty(),
        "the Face3D is split out of the block set"
    );
    let records = others.records().expect("the INSERTs keep their records");
    let copies = full_copies(&others);
    let covered = assert_records_cover_their_copies(copies.ordinary(), records);
    assert!(
        covered > 0,
        "the records cover the INSERT copies left in the set"
    );

    let depths = scene.draw_depth_map();
    let copy_frame = draw_block_frame(&device, &queue, &mut pipeline, &copies, &depths);
    let record_frame = draw_block_frame(&device, &queue, &mut pipeline, &others, &depths);
    assert!(lit_pixels(&copy_frame) > 0, "the INSERTs must draw");
    assert!(
        copy_frame == record_frame,
        "the record readback differs from the copy path"
    );
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}

/// Four INSERTs of one block style their prototype once per (prototype, style context):
/// the same context is a hit, and another style builds its own.
#[test]
fn styled_prototypes_are_built_once_per_prototype_and_style_context() {
    use crate::scene::view::camera::Camera;
    use rustc_hash::FxHashSet;

    let (scene, _inserts) = record_scene("0", &[(-0.9, 0.0), (-0.5, 0.0), (0.1, 0.3), (0.7, 0.0)]);
    let _wires = scene.model_tile_wires_arc(0, &Camera::default(), 1.0, 1.0);
    let gen = scene.last_model_wire_gen.get();
    let records = scene
        .wire_records_for(gen)
        .expect("the INSERTs keep their records");
    // Expansions run in parallel, so two INSERTs may each seed a prototype; what must
    // hold is that each prototype is styled once, however many INSERTs share it.
    let prototypes: FxHashSet<usize> = records
        .records
        .iter()
        .map(|record| std::sync::Arc::as_ptr(&record.prototype) as usize)
        .collect();
    let distinct = prototypes.len();
    assert!(distinct >= 1 && distinct <= 4);

    let style = crate::io::plot_style::PlotStyleTable::identity("TEST");
    let before = scene.styled_prototype_builds();
    let styled = records.restyled(|prototype| scene.styled_prototype(gen, &style, prototype));
    assert_eq!(styled.records.len(), 4, "every INSERT keeps its record");
    let styled_ptrs: FxHashSet<usize> = styled
        .records
        .iter()
        .map(|record| std::sync::Arc::as_ptr(&record.prototype) as usize)
        .collect();
    assert_eq!(
        styled_ptrs.len(),
        distinct,
        "INSERTs of one prototype share its styled prototype"
    );
    assert_eq!(
        scene.styled_prototype_builds() - before,
        distinct as u64,
        "one styled prototype per prototype, not one per INSERT"
    );
    let _again = records.restyled(|prototype| scene.styled_prototype(gen, &style, prototype));
    assert_eq!(
        scene.styled_prototype_builds() - before,
        distinct as u64,
        "the same style context is a hit"
    );
    let other = crate::io::plot_style::PlotStyleTable::identity("OTHER");
    let _other = records.restyled(|prototype| scene.styled_prototype(gen, &other, prototype));
    assert_eq!(
        scene.styled_prototype_builds() - before,
        2 * distinct as u64,
        "another style context builds its own"
    );
}

/// The layout a full build keeps, taken from its entity runs, is the layout the wire names
/// give: the same entities in the same order, with the same ranges and marker start.
#[test]
fn resident_layout_from_entity_runs_matches_the_wire_scan() {
    use crate::scene::view::camera::Camera;
    use codec::entities::Line;
    use codec::types::Vector3;
    use codec::EntityType;

    let (mut scene, _inserts) = record_scene("0", &[(-0.9, 0.0), (-0.1, 0.4), (0.7, -0.6)]);
    scene.add_entity(EntityType::Line(Line::from_points(
        Vector3::new(-1.0, 0.8, 0.0),
        Vector3::new(1.0, 0.8, 0.0),
    )));
    let wires = scene.model_tile_wires_arc(0, &Camera::default(), 1.0, 1.0);
    let gen = scene.last_model_wire_gen.get();
    let derived = scene
        .resident_wire_sets
        .borrow()
        .values()
        .find(|set| set.gen == gen)
        .and_then(|set| set.layout.clone())
        .expect("the full build keeps a layout");
    // The wire names of every logical wire, copies included: the stored slice drops the members.
    let scanned = Scene::resident_wire_layout(full_copies(&wires).ordinary())
        .expect("the wire names give a layout");
    assert_eq!(derived.order, scanned.order);
    assert_eq!(derived.ranges, scanned.ranges);
    assert_eq!(derived.marker_start, scanned.marker_start);
    assert_eq!(derived.order.len(), 4, "three INSERTs and the line");
}

/// After an INSERT moves, the patched wire set keeps records that follow the move: the
/// readback equals the copy path's, and the moved INSERT's record holds its new place.
#[test]
#[ignore = "requires a GPU adapter"]
fn block_records_follow_an_insert_move_pixel_for_pixel() {
    use crate::scene::view::camera::Camera;
    use codec::types::Vector3;
    use codec::EntityType;

    let (device, queue, mut pipeline) = record_rig();
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let (mut scene, inserts) = record_scene("0", &[(-0.9, 0.0), (-0.1, 0.4), (0.7, -0.6)]);
    let cam = Camera::default();
    let wires0 = scene.model_tile_wires_arc(0, &cam, 1.0, 1.0);
    assert!(scene
        .wire_records_for(scene.last_model_wire_gen.get())
        .is_some());
    drop(wires0);

    let mut moved = match scene.document.get_entity(inserts[1]) {
        Some(EntityType::Insert(insert)) => insert.clone(),
        _ => panic!("the middle INSERT exists"),
    };
    moved.insert_point = Vector3::new(0.3, 0.0, 0.0);
    assert!(scene.update_entity(EntityType::Insert(moved)));

    let wires1 = scene.model_tile_wires_arc(0, &cam, 1.0, 1.0);
    let records1 = wires1.records().expect("the patched set keeps its records");
    let copies = full_copies(&wires1);
    let covered = assert_records_cover_their_copies(copies.ordinary(), records1);
    assert!(covered > 0, "the patched records cover the INSERT copies");

    let depths = scene.draw_depth_map();
    let copy_frame = draw_block_frame(&device, &queue, &mut pipeline, &copies, &depths);
    let record_frame = draw_block_frame(&device, &queue, &mut pipeline, &wires1, &depths);
    assert!(lit_pixels(&copy_frame) > 0, "the INSERTs must draw");
    assert!(
        copy_frame == record_frame,
        "the patched record readback differs from the copy path"
    );
    assert!(
        block_on(validation.pop()).is_none(),
        "GPU validation failed"
    );
}
