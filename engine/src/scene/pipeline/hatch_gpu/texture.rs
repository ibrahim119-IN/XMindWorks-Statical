// Texture-backed hatch renderer for devices without storage buffers. Boundary
// geometry comes from the same kernel mesh as the storage backend.

use super::PlaneFrame;
use crate::scene::model::hatch_model::{HatchModel, HatchPattern};
use iced::wgpu;

/// Preferred width (in texels) of the RGBA32F data texture. The shader reads
/// texel `i` at `(i % tex_width, i / tex_width)`, so the width can grow when a
/// hatch's data would otherwise need more rows than the device allows.
const DATA_TEX_WIDTH: u32 = 1024;

/// Shape of the data texture that holds `texel_count` texels within a device
/// whose 2D textures are at most `max_dimension` on a side. The preferred
/// width is kept whenever the rows fit; otherwise the row is widened just
/// enough that the height stays within the limit. `None` when even a texture
/// of the full limit cannot hold the data.
fn data_texture_size(texel_count: usize, max_dimension: u32) -> Option<(u32, u32)> {
    let texels = texel_count.max(1) as u64;
    let max = u64::from(max_dimension);
    if max == 0 {
        return None;
    }
    let width = u64::from(DATA_TEX_WIDTH).min(max).max(texels.div_ceil(max));
    if width > max {
        return None;
    }
    let height = texels.div_ceil(width);
    if height > max {
        return None;
    }
    Some((u32::try_from(width).ok()?, u32::try_from(height).ok()?))
}

#[cfg(test)]
mod tests {
    use super::data_texture_size;

    #[test]
    fn small_data_keeps_the_preferred_width() {
        assert_eq!(data_texture_size(1, 8192), Some((1024, 1)));
        assert_eq!(data_texture_size(1024 * 3 + 1, 8192), Some((1024, 4)));
    }

    #[test]
    fn data_past_the_preferred_rows_widens_within_the_device_limit() {
        // One texel more than 8192 full rows of 1024 needs a wider row.
        let count = 8192 * 1024 + 1;
        let (width, height) = data_texture_size(count, 8192).unwrap();
        assert_eq!(width, 1025);
        assert!(width <= 8192 && height <= 8192);
        assert!(width as usize * height as usize >= count);

        // A 2048-texel limit (a downlevel device) holds 3,000,000 texels in 2048 rows.
        let (width, height) = data_texture_size(3_000_000, 2048).unwrap();
        assert!(width <= 2048 && height <= 2048);
        assert!(width as usize * height as usize >= 3_000_000);
    }

    #[test]
    fn no_texel_is_lost_at_any_size_up_to_the_limit() {
        for count in [1usize, 1023, 1024, 1025, 99_999, 2048 * 2048, 8192 * 1024 + 7] {
            let (width, height) = data_texture_size(count, 8192).unwrap();
            assert!(width <= 8192 && height <= 8192, "{count}: {width}x{height}");
            assert!(width as usize * height as usize >= count, "{count}");
        }
    }

    #[test]
    fn data_beyond_the_full_texture_is_refused_not_truncated() {
        assert_eq!(data_texture_size(8192 * 8192, 8192), Some((8192, 8192)));
        assert_eq!(data_texture_size(8192 * 8192 + 1, 8192), None);
        assert_eq!(data_texture_size(2048 * 2048 + 1, 2048), None);
        assert_eq!(data_texture_size(1, 0), None);
    }
}

// ── Vertex ────────────────────────────────────────────────────────────────

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct HatchVertex {
    pos: [f32; 3],
    _pad: f32,
}

pub(super) fn vertex_layout<'a>() -> wgpu::VertexBufferLayout<'a> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<HatchVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[wgpu::VertexAttribute {
            offset: 0,
            shader_location: 0,
            format: wgpu::VertexFormat::Float32x3,
        }],
    }
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct TextureHatchPlacement {
    translation: [f32; 2],
    translation_low: [f32; 2],
    draw_depth: f32,
    /// 1 = draw in the selection tint (`HatchGpu::apply_tint`).
    tint: u32,
    _pad: [f32; 2],
}

impl TextureHatchPlacement {
    pub(super) fn layout<'a>() -> wgpu::VertexBufferLayout<'a> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute { offset: 0, shader_location: 1, format: wgpu::VertexFormat::Float32x2 },
                wgpu::VertexAttribute { offset: 8, shader_location: 2, format: wgpu::VertexFormat::Float32x2 },
                wgpu::VertexAttribute { offset: 16, shader_location: 3, format: wgpu::VertexFormat::Float32 },
                wgpu::VertexAttribute { offset: 20, shader_location: 4, format: wgpu::VertexFormat::Uint32 },
            ],
        }
    }
}

// ── Per-hatch uniform (binding 0) — 160 bytes, matches HatchUniforms in
//    hatch_texture.wgsl. ──────────────────────────────────────────────────────

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct TextureHatchUniform {
    color: [f32; 4],      //  0
    color2: [f32; 4],     // 16
    mode: u32,            // 32
    _reserved: u32,       // 36
    angle_offset: f32,    // 40
    scale: f32,           // 44
    grad_cos: f32,        // 48
    grad_sin: f32,        // 52
    grad_min: f32,        // 56
    grad_range: f32,      // 60
    origin: [f32; 2],     // 64
    origin_low: [f32; 2], // 72
    n_families: u32,      // 80
    fam_off: u32,         // 84: texel offset of the family section
    dash_off: u32,        // 88: texel offset of the dash section
    tex_width: u32,       // 92
    // Fill plane (`PlaneFrame`), 96..160: see hatch_texture.wgsl.
    plane_origin: [f32; 3],     //  96
    plane_mode: u32,            // 108
    plane_origin_low: [f32; 3], // 112
    plane_pad0: u32,            // 124
    plane_x: [f32; 3],          // 128
    plane_pad1: u32,            // 140
    plane_y: [f32; 3],          // 144
    plane_pad2: u32,            // 156
}

const _: () = assert!(std::mem::size_of::<TextureHatchUniform>() == 160);

// ── Per-hatch GPU handle ────────────────────────────────────────────────────

pub(super) struct TextureHatch {
    pub(super) vertex_buffer: wgpu::Buffer,
    pub(super) index_buffer: wgpu::Buffer,
    pub(super) placement_buffer: wgpu::Buffer,
    pub(super) index_count: u32,
    pub(super) instance_count: u32,
    pub(super) bind_group: std::sync::Arc<wgpu::BindGroup>,
    /// CPU mirror of `placement_buffer`, rewritten by `apply_tint`.
    placements: Vec<TextureHatchPlacement>,
    /// The `selection_root` of each placement.
    placement_roots: Vec<Option<codec::Handle>>,
    /// Reserved for per-frame AABB LOD (mirrors `WipeoutGpu`); not yet wired
    /// into the web hatch draw loop — the native batched path doesn't do
    /// per-hatch LOD either.
    #[allow(dead_code)]
    pub world_aabb: [f32; 4],
    _uniform_buf: wgpu::Buffer,
    _data_tex: wgpu::Texture,
}

#[derive(Default)]
pub struct TextureSources {
    entries: rustc_hash::FxHashMap<
        (Vec<u8>, Vec<u8>),
        (std::sync::Arc<wgpu::BindGroup>, wgpu::Buffer, wgpu::Texture),
    >,
}

impl TextureSources {
    pub(crate) fn retain_live_groups(&mut self) {
        self.entries.retain(|_, (group, _, _)| std::sync::Arc::strong_count(group) > 1);
    }

    #[cfg(test)]
    pub(crate) fn groups(&self) -> impl Iterator<Item = &wgpu::BindGroup> {
        self.entries.values().map(|(group, _, _)| group.as_ref())
    }
}

impl TextureHatch {
    pub(super) fn from_models(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        models: &[HatchModel],
        bgl1: &wgpu::BindGroupLayout,
        sources: &mut TextureSources,
    ) -> Vec<Self> {
        let mut slots = rustc_hash::FxHashMap::default();
        let mut groups: Vec<Vec<&HatchModel>> = Vec::new();
        for (index, model) in models.iter().enumerate() {
            let key = model
                .render_instance
                .map(|instance| (true, instance.source_id))
                .unwrap_or((false, index as u64));
            let slot = *slots.entry(key).or_insert_with(|| {
                let slot = groups.len();
                groups.push(Vec::new());
                slot
            });
            groups[slot].push(model);
        }
        groups
            .into_iter()
            .filter_map(|group| Self::new(device, queue, &group, bgl1, sources))
            .collect()
    }

    /// Group-1 layout: uniform header (binding 0) + non-filterable float data
    /// texture (binding 1).
    pub(super) fn bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hatch.texture.bgl1"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        })
    }

    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        models: &[&HatchModel],
        bgl1: &wgpu::BindGroupLayout,
        sources: &mut TextureSources,
    ) -> Option<Self> {
        let model = models[0];
        // ── Decode pattern mode (mirrors WipeoutGpu::new) ─────────────────
        // The gradient shape (kind + invert bit) rides in the mode's high
        // bits — the 96-byte uniform has no spare slot.
        let (mode, color2, grad_cos, grad_sin) = match &model.pattern {
            HatchPattern::Solid => (1u32, [0.0f32; 4], 0.0f32, 0.0f32),
            HatchPattern::Pattern(_) => (0u32, [0.0f32; 4], 0.0f32, 0.0f32),
            HatchPattern::Gradient { angle_deg, color2, kind, invert, .. } => {
                let gk = (kind.shader_kind() | if *invert { 16 } else { 0 }) << 8;
                if kind.radial() {
                    // Radial: centre is the local origin; grad_cos/sin unused.
                    (3u32 | gk, *color2, 0.0, 0.0)
                } else {
                    let r = angle_deg.to_radians();
                    (2u32 | gk, *color2, r.cos(), r.sin())
                }
            }
        };

        // ── Bounding box ─────────────────────────────────────────────────
        let (mut min_x, mut max_x, mut min_y, mut max_y) =
            (f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::NEG_INFINITY);
        for &[x, y] in model.boundary.iter() {
            if !x.is_finite() || !y.is_finite() {
                continue;
            }
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }

        let origin = model.world_origin;
        let plane = PlaneFrame::of(model);
        let mesh = match &plane {
            Some(plane) => plane.mesh(),
            None => model.fill_mesh(),
        };
        let (mesh_points, indices) = match mesh {
            Ok(mesh) => mesh,
            Err(points) => {
                model.report_not_drawn(&format!("its mesh has {points} points, more than a 32-bit index can name"));
                return None;
            }
        };
        if mesh_points.is_empty() || indices.is_empty() {
            return None;
        }
        let vertices: Vec<HatchVertex> = mesh_points
            .into_iter()
            .map(|[x, y]| HatchVertex { pos: [x, y, 0.0], _pad: 0.0 })
            .collect();
        let vertex_buffer = crate::scene::pipeline::gpu_upload::upload_buffer(
            device,
            queue,
            "hatch.texture.vbuf",
            &vertices,
            wgpu::BufferUsages::VERTEX,
        );
        let index_buffer = crate::scene::pipeline::gpu_upload::upload_buffer(
            device,
            queue,
            "hatch.texture.ibuf",
            &indices,
            wgpu::BufferUsages::INDEX,
        );
        let base = model
            .render_instance
            .map_or([0.0; 3], |instance| instance.translation);
        let placements: Vec<TextureHatchPlacement> = models
            .iter()
            .map(|model| {
                let translation = model
                    .render_instance
                    .map_or([0.0; 3], |instance| instance.translation);
                let delta = [translation[0] - base[0], translation[1] - base[1]];
                let high = [delta[0] as f32, delta[1] as f32];
                TextureHatchPlacement {
                    translation: high,
                    translation_low: [
                        (delta[0] - high[0] as f64) as f32,
                        (delta[1] - high[1] as f64) as f32,
                    ],
                    draw_depth: model.draw_depth,
                    tint: 0,
                    _pad: [0.0; 2],
                }
            })
            .collect();
        let placement_roots = models.iter().map(|model| model.selection_root).collect();
        let placement_buffer = crate::scene::pipeline::gpu_upload::upload_buffer(
            device,
            queue,
            "hatch.texture.placements",
            &placements,
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        );

        // ── Gradient projection range (snapped-local space) ───────────────
        let base_mode = mode & 0xFF;
        let frame = match &model.pattern {
            HatchPattern::Gradient {
                angle_deg, shift, ..
            } => match &plane {
                Some(plane) => plane.gradient_frame(*angle_deg, *shift),
                None => model.gradient_frame(*angle_deg, *shift),
            },
            _ => None,
        };
        let (grad_min, grad_range, radial_center) = if base_mode == 2 {
            frame.map_or((0.0, 1.0, [0.0, 0.0]), |frame| {
                (
                    frame.projection_min as f32,
                    frame.projection_span as f32,
                    [0.0, 0.0],
                )
            })
        } else if base_mode == 3 {
            frame.map_or((0.0, 1.0, [0.0, 0.0]), |frame| {
                (
                    0.0,
                    frame.radius as f32,
                    [frame.center[0] as f32, frame.center[1] as f32],
                )
            })
        } else {
            (0.0, 1.0, [0.0, 0.0])
        };

        // ── Pack the data texture: families | dashes ─────────────────────
        let mut texels: Vec<[f32; 4]> = Vec::new();
        // Family section (3 texels each) + a flat dash pool.
        let fam_off = texels.len() as u32;
        let mut n_families = 0u32;
        let mut dash_pool: Vec<f32> = Vec::new();
        if let HatchPattern::Pattern(families) = &model.pattern {
            for fam in families.iter() {
                let dash_rel = dash_pool.len() as u32;
                dash_pool.extend(fam.dashes.iter().map(|&d| d as f32));
                let n_dashes = fam.dashes.len() as u32;
                let period: f32 = if n_dashes > 0 {
                    fam.dashes.iter().map(|d| d.abs() as f32).sum()
                } else {
                    0.0
                };
                let angle_r = fam.angle_deg.to_radians();
                // PAT local frame: perpendicular spacing and along-line phase.
                texels.push([
                    angle_r.cos() as f32,
                    angle_r.sin() as f32,
                    fam.x0 as f32,
                    fam.y0 as f32,
                ]);
                texels.push([fam.dx as f32, fam.dy as f32, fam.dy as f32, fam.dx as f32]);
                // Counts as exact f32 (small integers → no denormal/bitcast risk).
                texels.push([
                    model.line_weight_px.max(1.0),
                    period,
                    n_dashes as f32,
                    dash_rel as f32,
                ]);
                n_families += 1;
            }
        }

        // Dash section (4 values per texel).
        let dash_off = texels.len() as u32;
        let mut i = 0usize;
        while i < dash_pool.len() {
            let mut t = [0.0f32; 4];
            for (c, slot) in t.iter_mut().enumerate() {
                if let Some(&d) = dash_pool.get(i + c) {
                    *slot = d;
                }
            }
            texels.push(t);
            i += 4;
        }

        // Upload the texture (min 1 texel; pad the last row).
        if texels.is_empty() {
            texels.push([0.0; 4]);
        }
        let max_dimension = device.limits().max_texture_dimension_2d;
        let Some((width, height)) = data_texture_size(texels.len(), max_dimension) else {
            model.report_not_drawn(&format!(
                "its {} pattern texels do not fit a {max_dimension} x {max_dimension} texture",
                texels.len()
            ));
            return None;
        };
        texels.resize((width as usize) * (height as usize), [0.0; 4]);
        // ── Uniform header ────────────────────────────────────────────────
        let (plane_mode, plane_origin, plane_origin_low, plane_x, plane_y) = match &plane {
            Some(plane) => {
                let high = plane.origin.map(|value| value as f32);
                let low =
                    std::array::from_fn(|axis| (plane.origin[axis] - high[axis] as f64) as f32);
                (1u32, high, low, plane.x_axis, plane.y_axis)
            }
            None => (0u32, [0.0; 3], [0.0; 3], [0.0; 3], [0.0; 3]),
        };
        let uniform_data = TextureHatchUniform {
            color: model.color,
            color2,
            mode,
            _reserved: 0,
            angle_offset: model.angle_offset,
            // Clamp like the desktop renderer so scale==0 can't make perp_step 0
            // → round(perp/0)=NaN → an invisible hatch.
            scale: model.scale.max(1e-6),
            grad_cos: if base_mode == 3 { radial_center[0] } else { grad_cos },
            grad_sin: if base_mode == 3 { radial_center[1] } else { grad_sin },
            grad_min,
            grad_range,
            origin: [origin[0] as f32, origin[1] as f32],
            origin_low: [
                (origin[0] - origin[0] as f32 as f64) as f32,
                (origin[1] - origin[1] as f32 as f64) as f32,
            ],
            n_families,
            fam_off,
            dash_off,
            tex_width: width,
            plane_origin,
            plane_mode,
            plane_origin_low,
            plane_pad0: 0,
            plane_x,
            plane_pad1: 0,
            plane_y,
            plane_pad2: 0,
        };
        let key = (bytemuck::bytes_of(&uniform_data).to_vec(), bytemuck::cast_slice(&texels).to_vec());
        let (bind_group, _uniform_buf, data_tex) = if let Some((group, uniform, texture)) = sources.entries.get(&key) {
            (std::sync::Arc::clone(group), uniform.clone(), texture.clone())
        } else {
            let errors_before = crate::scene::pipeline::gpu_errors_seen();
            let data_tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("hatch.texture.data_tex"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            queue.write_texture(
                data_tex.as_image_copy(),
                bytemuck::cast_slice(&texels),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 16),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            let tex_view = data_tex.create_view(&wgpu::TextureViewDescriptor::default());

            let _uniform_buf = crate::scene::pipeline::gpu_upload::upload_buffer(
                device,
                queue,
                "hatch.texture.uniform",
                std::slice::from_ref(&uniform_data),
                wgpu::BufferUsages::UNIFORM,
            );

            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("hatch.texture.bind_group1"),
                layout: bgl1,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: _uniform_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&tex_view),
                    },
                ],
            });

            let bind_group = std::sync::Arc::new(bind_group);
            if crate::scene::pipeline::gpu_errors_seen() == errors_before {
                sources.entries.insert(key, (std::sync::Arc::clone(&bind_group), _uniform_buf.clone(), data_tex.clone()));
            }
            (bind_group, _uniform_buf, data_tex)
        };

        let ox = model.world_origin[0] as f32;
        let oy = model.world_origin[1] as f32;
        let world_aabb = if min_x.is_finite() && min_y.is_finite() {
            [min_x + ox, min_y + oy, max_x + ox, max_y + oy]
        } else {
            [min_x, min_y, max_x, max_y]
        };

        Some(Self {
            vertex_buffer,
            index_buffer,
            placement_buffer,
            index_count: indices.len() as u32,
            instance_count: placements.len() as u32,
            bind_group,
            placements,
            placement_roots,
            world_aabb,
            _uniform_buf,
            _data_tex: data_tex,
        })
    }

    /// Sets each placement's tint flag from `tinted(selection_root)`, writing the
    /// placement buffer only when a flag changes.
    pub(super) fn apply_tint(
        &mut self,
        queue: &wgpu::Queue,
        tinted: impl Fn(&Option<codec::Handle>) -> bool,
    ) {
        let mut changed = false;
        for (placement, root) in self.placements.iter_mut().zip(&self.placement_roots) {
            let next = u32::from(tinted(root));
            changed |= next != placement.tint;
            placement.tint = next;
        }
        if changed {
            queue.write_buffer(&self.placement_buffer, 0, bytemuck::cast_slice(&self.placements));
        }
    }
}
