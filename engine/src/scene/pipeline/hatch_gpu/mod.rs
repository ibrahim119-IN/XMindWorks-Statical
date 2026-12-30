//! Capability-selected hatch renderer.
//!
//! `Pipeline` sees one [`HatchGpu`]. This module owns the renderer selection,
//! render pipeline, resident/preview uploads, visibility updates, and draw
//! dispatch. The storage and texture transports remain private implementation
//! details because their bind groups and upload layouts are fundamentally
//! different.

mod storage;
mod texture;
pub use texture::TextureSources;

use super::device_capabilities::DeviceCapabilities;
use crate::scene::model::hatch_model::HatchModel;
use iced::wgpu;

use storage::StorageHatchBatch;
use texture::TextureHatch;

/// A hatch fill evaluated on its own plane (R1-001), for a fill that is not the XY
/// fill of its boundary: a tilted plane, or a horizontal plane above z = 0. The
/// render boundary is XY only, so the fill uses the plane-local boundary instead.
///
/// The plane is anchored at its first finite boundary point. The vertices and the
/// pattern (`xz`) are relative to that anchor in plane coordinates, which is the
/// frame the hatch's families are offset in. The GPU places a vertex at
/// `origin + local.x * x_axis + local.y * y_axis` in relative-to-eye form.
pub(super) struct PlaneFrame {
    /// The anchor's point in world space, f64.
    pub(super) origin: [f64; 3],
    pub(super) x_axis: [f32; 3],
    pub(super) y_axis: [f32; 3],
    /// The plane-local boundary relative to the anchor, NaN-separated rings.
    boundary: Vec<[f64; 2]>,
}

impl PlaneFrame {
    /// The frame for `model`, or `None` when its fill is the XY fill of the
    /// boundary: no fill plane, degenerate axes, or the ground plane itself (a
    /// normal of Z at z = 0), which keeps the XY path and its exact output.
    pub(super) fn of(model: &crate::scene::model::hatch_model::HatchModel) -> Option<Self> {
        let plane = model.fill_plane?;
        if !plane.is_drawn_on_plane() {
            return None;
        }
        let boundary = model.fill_plane_boundary.as_deref()?;
        let anchor = boundary
            .iter()
            .copied()
            .find(|point| point[0].is_finite() && point[1].is_finite())?;
        let origin = std::array::from_fn(|axis| {
            plane.origin[axis] + anchor[0] * plane.x_axis[axis] + anchor[1] * plane.y_axis[axis]
        });
        let relative = boundary
            .iter()
            .map(|point| {
                if point[0].is_finite() && point[1].is_finite() {
                    [point[0] - anchor[0], point[1] - anchor[1]]
                } else {
                    *point
                }
            })
            .collect();
        Some(Self {
            origin,
            x_axis: plane.x_axis.map(|value| value as f32),
            y_axis: plane.y_axis.map(|value| value as f32),
            boundary: relative,
        })
    }

    /// The fill's triangles in plane coordinates relative to the anchor, as
    /// `HatchModel::fill_mesh` gives them for the XY boundary. `Err(points)` when
    /// the triangulation has more points than 32-bit indices can name.
    pub(super) fn mesh(&self) -> Result<(Vec<[f32; 2]>, Vec<u32>), usize> {
        let mut rings = Vec::new();
        let mut ring = Vec::new();
        for &[x, y] in &self.boundary {
            if x.is_finite() && y.is_finite() {
                ring.push([x, y]);
            } else if ring.len() >= 3 {
                rings.push(std::mem::take(&mut ring));
            } else {
                ring.clear();
            }
        }
        if ring.len() >= 3 {
            rings.push(ring);
        }
        let (points, triangles) = kernel::geom2d::triangulate_rings(&rings);
        let point_count = points.len();
        let vertices: Vec<[f32; 2]> = points
            .into_iter()
            .map(|[x, y]| [x as f32, y as f32])
            .collect();
        let mut indices = Vec::with_capacity(triangles.len() * 3);
        for triangle in triangles {
            for index in triangle {
                let Ok(index) = u32::try_from(index) else {
                    return Err(point_count);
                };
                indices.push(index);
            }
        }
        Ok((vertices, indices))
    }

    /// The gradient frame in the same plane coordinates `xz` is in.
    pub(super) fn gradient_frame(
        &self,
        angle_deg: f32,
        shift: f32,
    ) -> Option<kernel::geom2d::GradientFrame> {
        let boundary: Vec<[f64; 2]> = self
            .boundary
            .iter()
            .copied()
            .filter(|point| point[0].is_finite() && point[1].is_finite())
            .collect();
        kernel::geom2d::gradient_frame(
            &boundary,
            (angle_deg as f64).to_radians(),
            shift as f64,
            kernel::geom2d::Tolerance::default(),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HatchBackendKind {
    Storage,
    Texture,
}

impl HatchBackendKind {
    fn select(capabilities: DeviceCapabilities, force_compatibility: bool) -> Self {
        if !force_compatibility && capabilities.supports_batched_hatch() {
            Self::Storage
        } else {
            Self::Texture
        }
    }
}

enum HatchBackend {
    Storage {
        resident: Vec<StorageHatchBatch>,
        preview: Vec<StorageHatchBatch>,
    },
    Texture {
        resident: Vec<TextureHatch>,
        preview: Vec<TextureHatch>,
    },
}

/// One hatch renderer whose transport is selected from the active device.
pub struct HatchGpu {
    pipeline: wgpu::RenderPipeline,
    preview_pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    backend: HatchBackend,
    pub(super) texture_sources: std::sync::Arc<std::sync::Mutex<TextureSources>>,
}

impl HatchGpu {
    #[cfg(test)]
    pub(super) fn view_slots(&self) -> Vec<(&wgpu::BindGroup, usize)> {
        match &self.backend {
            HatchBackend::Storage { resident, preview } => resident.iter().chain(preview).map(|batch| (&batch.bind_group, 4)).collect(),
            HatchBackend::Texture { resident, preview } => resident.iter().chain(preview).map(|hatch| (hatch.bind_group.as_ref(), 2)).collect(),
        }
    }

    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        frame_bind_group_layout: &wgpu::BindGroupLayout,
        content_stencil: &wgpu::StencilState,
        capabilities: DeviceCapabilities,
        force_compatibility: bool,
    ) -> Self {
        let backend_kind = HatchBackendKind::select(capabilities, force_compatibility);
        let uses_storage = backend_kind == HatchBackendKind::Storage;
        let bind_group_layout = if uses_storage {
            StorageHatchBatch::bind_group_layout(device)
        } else {
            TextureHatch::bind_group_layout(device)
        };
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hatch.pipeline_layout"),
            bind_group_layouts: &[frame_bind_group_layout, &bind_group_layout].map(Some),
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(if uses_storage {
                "hatch.storage.shader"
            } else {
                "hatch.texture.shader"
            }),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(if uses_storage {
                draw_order_shader!("hatch.wgsl")
            } else {
                draw_order_shader!("hatch_texture.wgsl")
            })),
        });
        let vertex_layouts = if uses_storage {
            vec![storage::HatchVertex::layout(), storage::HatchPlacement::layout()]
        } else {
            vec![texture::vertex_layout(), texture::TextureHatchPlacement::layout()]
        };
        let targets = [Some(wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let mut descriptor = wgpu::RenderPipelineDescriptor {
            label: Some(if uses_storage {
                "hatch.storage.pipeline"
            } else {
                "hatch.texture.pipeline"
            }),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &vertex_layouts,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24PlusStencil8,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: content_stencil.clone(),
                bias: wgpu::DepthBiasState {
                    constant: 1,
                    slope_scale: 1.0,
                    clamp: 0.0,
                },
            }),
            multisample: wgpu::MultisampleState {
                count: super::MSAA_SAMPLES,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &targets,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        };
        let pipeline = device.create_render_pipeline(&descriptor);
        if let Some(depth) = &mut descriptor.depth_stencil {
            depth.depth_write_enabled = Some(false);
            depth.depth_compare = Some(wgpu::CompareFunction::Always);
        }
        let preview_pipeline = device.create_render_pipeline(&descriptor);
        let backend = match backend_kind {
            HatchBackendKind::Storage => HatchBackend::Storage {
                resident: Vec::new(),
                preview: Vec::new(),
            },
            HatchBackendKind::Texture => HatchBackend::Texture {
                resident: Vec::new(),
                preview: Vec::new(),
            },
        };
        Self {
            pipeline,
            preview_pipeline,
            bind_group_layout,
            backend,
            texture_sources: Default::default(),
        }
    }

    pub fn backend_name(&self) -> &'static str {
        match self.backend {
            HatchBackend::Storage { .. } => "storage",
            HatchBackend::Texture { .. } => "texture",
        }
    }

    pub(super) fn clear(&mut self) {
        match &mut self.backend {
            HatchBackend::Storage { resident, preview } => {
                resident.clear();
                preview.clear();
            }
            HatchBackend::Texture { resident, preview } => {
                resident.clear();
                preview.clear();
            }
        }
    }

    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, hatches: &[HatchModel]) {
        match &mut self.backend {
            HatchBackend::Storage { resident, .. } => {
                let renderable: Vec<HatchModel> = hatches
                    .iter()
                    .filter(|hatch| hatch.boundary.len() >= 3)
                    .cloned()
                    .collect();
                *resident = StorageHatchBatch::build(device, queue, &self.bind_group_layout, &renderable);
            }
            HatchBackend::Texture { resident, .. } => {
                let renderable: Vec<HatchModel> = hatches
                    .iter()
                    .filter(|hatch| hatch.boundary.len() >= 3)
                    .cloned()
                    .collect();
                *resident = TextureHatch::from_models(
                    device,
                    queue,
                    &renderable,
                    &self.bind_group_layout,
                    &mut self.texture_sources.lock().unwrap_or_else(|e| e.into_inner()),
                );
            }
        }
    }

    pub fn upload_preview(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        hatches: &[HatchModel],
    ) {
        match &mut self.backend {
            HatchBackend::Storage { preview, .. } => {
                let renderable: Vec<HatchModel> = hatches
                    .iter()
                    .filter(|hatch| hatch.boundary.len() >= 3)
                    .cloned()
                    .collect();
                *preview = StorageHatchBatch::build(device, queue, &self.bind_group_layout, &renderable);
            }
            HatchBackend::Texture { preview, .. } => {
                let renderable: Vec<HatchModel> = hatches
                    .iter()
                    .filter(|hatch| hatch.boundary.len() >= 3)
                    .cloned()
                    .collect();
                *preview = TextureHatch::from_models(
                    device,
                    queue,
                    &renderable,
                    &self.bind_group_layout,
                    &mut self.texture_sources.lock().unwrap_or_else(|e| e.into_inner()),
                );
            }
        }
    }

    /// Refresh resident hatch visibility. Texture hatches retain their existing
    /// per-draw behavior and return zero because they have no visibility buffer.
    pub fn update_visibility(
        &mut self,
        queue: &wgpu::Queue,
        mut is_visible: impl FnMut([f32; 4]) -> bool,
    ) -> usize {
        let HatchBackend::Storage { resident, .. } = &mut self.backend
        else {
            return 0;
        };
        let mut updated = 0;
        // Bit 1 (the selection tint, `apply_tint`) is kept.
        for batch in resident {
            for index in 0..batch.unique_source_count {
                batch.source_visibility[index] = (batch.source_visibility[index] & 2)
                    | u32::from(is_visible(batch.source_aabbs[index]));
            }
            for index in batch.unique_source_count..batch.source_visibility.len() {
                batch.source_visibility[index] = (batch.source_visibility[index] & 2) | 1;
            }
            for (index, aabb) in batch.instance_aabbs.iter().copied().enumerate() {
                let visible = if index == 0 && batch.unique_source_count > 0 {
                    1
                } else {
                    u32::from(is_visible(aabb))
                };
                batch.placements[index].visible = (batch.placements[index].visible & 2) | visible;
            }
            batch.upload_visibility(queue);
            updated += batch.instance_aabbs.len() + batch.unique_source_count;
        }
        updated
    }

    /// Draws the resident fills whose `HatchModel::selection_root` is in
    /// `selected` in the selection tint, and the others in their own colour,
    /// by rewriting only the per-fill flags: no batch is rebuilt.
    pub fn apply_tint(
        &mut self,
        queue: &wgpu::Queue,
        selected: &rustc_hash::FxHashSet<codec::Handle>,
    ) {
        let tint = |root: &Option<codec::Handle>| {
            u32::from(root.is_some_and(|root| selected.contains(&root))) << 1
        };
        match &mut self.backend {
            HatchBackend::Storage { resident, .. } => {
                for batch in resident {
                    let mut changed = false;
                    for (flags, root) in batch.source_visibility.iter_mut().zip(&batch.source_roots) {
                        let next = (*flags & !2) | tint(root);
                        changed |= next != *flags;
                        *flags = next;
                    }
                    for (placement, root) in
                        batch.placements.iter_mut().zip(&batch.placement_roots)
                    {
                        let next = (placement.visible & !2) | tint(root);
                        changed |= next != placement.visible;
                        placement.visible = next;
                    }
                    if changed {
                        batch.upload_visibility(queue);
                    }
                }
            }
            HatchBackend::Texture { resident, .. } => {
                for hatch in resident {
                    hatch.apply_tint(queue, |root| tint(root) != 0);
                }
            }
        }
    }

    pub fn draw<'pass>(
        &'pass self,
        pass: &mut wgpu::RenderPass<'pass>,
        frame_bind_group: &'pass wgpu::BindGroup,
        stencil_reference: u32,
        preview_only: bool,
    ) {
        pass.set_pipeline(if preview_only {
            &self.preview_pipeline
        } else {
            &self.pipeline
        });
        pass.set_bind_group(0, frame_bind_group, &[]);
        pass.set_stencil_reference(stencil_reference);
        match &self.backend {
            HatchBackend::Storage { resident, preview } => {
                for batch in if preview_only { preview } else { resident } {
                    pass.set_bind_group(1, &batch.bind_group, &[]);
                    pass.set_vertex_buffer(0, batch.vertex_buffer.slice(..));
                    pass.set_vertex_buffer(1, batch.placement_buffer.slice(..));
                    pass.set_index_buffer(batch.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    for (indices, instances) in &batch.draws {
                        pass.draw_indexed(indices.clone(), 0, instances.clone());
                    }
                }
            }
            HatchBackend::Texture { resident, preview } => {
                for hatch in if preview_only { preview } else { resident } {
                    pass.set_bind_group(1, hatch.bind_group.as_ref(), &[]);
                    pass.set_vertex_buffer(0, hatch.vertex_buffer.slice(..));
                    pass.set_vertex_buffer(1, hatch.placement_buffer.slice(..));
                    pass.set_index_buffer(hatch.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..hatch.index_count, 0, 0..hatch.instance_count);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DeviceCapabilities, HatchBackendKind};

    fn capabilities(storage_bindings: u32) -> DeviceCapabilities {
        DeviceCapabilities {
            max_storage_buffers_per_shader_stage: storage_bindings,
            max_inter_stage_shader_components: 31,
            max_vertex_attributes: 16,
        }
    }

    #[test]
    fn selects_backend_from_device_limits() {
        assert_eq!(
            HatchBackendKind::select(capabilities(4), false),
            HatchBackendKind::Storage
        );
        assert_eq!(
            HatchBackendKind::select(capabilities(3), false),
            HatchBackendKind::Texture
        );
    }

    #[test]
    fn compatibility_override_selects_texture_backend() {
        assert_eq!(
            HatchBackendKind::select(capabilities(8), true),
            HatchBackendKind::Texture
        );
    }
}
