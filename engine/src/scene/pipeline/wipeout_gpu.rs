// Wipeout GPU buffers — the legacy per-primitive fill renderer, now used ONLY
// for wipeout masks (solid fills drawn after wires to hide them). Real hatch
// fills go through the capability-selected `hatch_gpu` renderer.
//
// It retains a general pattern/gradient capability (mode 0/2 below) and the
// `MAX_FAMILIES = 16` cap, but wipeouts are always solid (mode 1, zero pattern
// families), so the cap never truncates anything in practice. The family code
// is kept only as a latent non-batched fallback; do NOT read `MAX_FAMILIES` as
// a limit on visible hatch fills.
//
// Group 1 bindings per fill:
//   binding 0 — HatchUniformData  fill and plane parameters
//   binding 1 — boundary polygon vertices: a storage buffer sized to the real
//               vertex count when the device has fragment storage (R1-002), else
//               BoundaryData (16384 bytes, MAX_HATCH_BOUNDARY_VERTS vertices)
//   binding 2 — FamilyBatchData   (1296 bytes)  up to 16 line families + 128 dash values (unused for wipeouts)

use crate::scene::model::hatch_model::{
    FillPlane, HatchModel, HatchPattern, PatFamily, MAX_HATCH_BOUNDARY_VERTS,
};
use iced::wgpu;

// ── Constants ──────────────────────────────────────────────────────────────

pub const MAX_FAMILIES: usize = 16;
pub const MAX_DASHES: usize = 128;

// ── Vertex ────────────────────────────────────────────────────────────────

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct HatchVertex {
    pub pos: [f32; 3],
    pub _pad: f32,
}

impl HatchVertex {
    pub fn layout<'a>() -> wgpu::VertexBufferLayout<'a> {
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
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct WipeoutPlacement {
    pub translation: [f32; 3],
    pub translation_low: [f32; 3],
    pub draw_depth: f32,
    pub _pad: f32,
}

impl WipeoutPlacement {
    pub fn layout<'a>() -> wgpu::VertexBufferLayout<'a> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute { offset: 0, shader_location: 1, format: wgpu::VertexFormat::Float32x3 },
                wgpu::VertexAttribute { offset: 12, shader_location: 2, format: wgpu::VertexFormat::Float32x3 },
                wgpu::VertexAttribute { offset: 24, shader_location: 3, format: wgpu::VertexFormat::Float32 },
            ],
        }
    }
}

// ── Uniform structs ───────────────────────────────────────────────────────

/// Per-fill parameters (binding 0).
///
/// `mode` encoding:
///   0 → Pattern  (families in FamilyBatchData)
///   1 → Solid
///   2 → Gradient (grad_cos/sin/min/range used)
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct HatchUniformData {
    pub color: [f32; 4],     //  0: primary RGBA / gradient start
    pub color2: [f32; 4],    // 16: gradient end color
    pub mode: u32,           // 32: 0=pattern, 1=solid, 2=gradient
    pub vertex_count: u32,   // 36: boundary vertex count
    pub angle_offset: f32,   // 40: pattern rotation (radians)
    pub scale: f32,          // 44: pattern scale multiplier
    pub grad_cos: f32,       // 48: gradient direction cos
    pub grad_sin: f32,       // 52: gradient direction sin
    pub grad_min: f32,       // 56: gradient proj_min
    pub grad_range: f32,     // 60: gradient proj_range
    pub origin: [f32; 2],     // 64: reserved pattern origin
    pub origin_low: [f32; 2], // 72: reserved low residual
    pub draw_depth: f32,      // 80: signed (-1,1) draw-order bias
    pub boundary_base: u32,   // 84: first boundary vertex in the shared page
    pub _pad: [f32; 2],       // 88..96
    pub plane_origin_high: [f32; 4],
    pub plane_origin_low: [f32; 4],
    pub plane_x: [f32; 4],
    pub plane_y: [f32; 4],
}

/// Boundary polygon (binding 1).  Matches WGSL `Boundary`.
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct BoundaryData {
    pub verts: [[f32; 4]; MAX_HATCH_BOUNDARY_VERTS], // world XY in .xy, .zw unused
}

/// One line family packed for the shader (48 bytes).
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct LineFamilyGpu {
    pub cos_a: f32,      // cos(angle_rad)
    pub sin_a: f32,      // sin(angle_rad)
    pub x0: f32,         // family origin x
    pub y0: f32,         // family origin y
    pub dx: f32,         // step vector x
    pub dy: f32,         // step vector y
    pub perp_step: f32,  // -dx*sin_a + dy*cos_a  (perpendicular spacing)
    pub along_step: f32, //  dx*cos_a + dy*sin_a  (along-line phase shift per step)
    pub line_width: f32, // |perp_step| * 0.08
    pub period: f32,     // sum of |dash values|  (0 = solid)
    pub n_dashes: u32,   // number of dash entries (0 = solid)
    pub dash_off: u32,   // index into FamilyBatchData::dash_values
}

/// All line families + dash values for one hatch (binding 2).
/// Total size: 16×48 + 32×16 + 4×4 = 768 + 512 + 16 = 1296 bytes.
/// dash_values is [f32; 4]×32 so each element is vec4<f32> (16-byte stride, valid in uniform).
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FamilyBatchData {
    pub families: [LineFamilyGpu; MAX_FAMILIES], // 768 bytes
    pub dash_values: [[f32; 4]; 32],             // 512 bytes (128 f32s as 32×vec4)
    pub n_families: u32,                         //   4 bytes
    pub _pad: [u32; 3],                          //  12 bytes
} // 1296 bytes total

// ── Per-hatch GPU handle ───────────────────────────────────────────────────

/// The group-1 layouts a wipeout can bind. `storage` is `None` on a device with
/// no fragment-stage storage buffers, where only the uniform boundary applies.
pub struct WipeoutBindings<'a> {
    pub storage: Option<&'a wgpu::BindGroupLayout>,
    pub uniform: &'a wgpu::BindGroupLayout,
}

#[derive(Default)]
pub struct WipeoutCache {
    storage: Option<super::gpu_pool::GpuPool>,
    uniform: Option<super::gpu_pool::GpuPool>,
    entries: rustc_hash::FxHashMap<(bool, Vec<u8>), std::sync::Weak<super::gpu_pool::GpuAllocation>>,
}

impl WipeoutCache {
    pub(super) fn gpu_bytes(&self) -> u64 {
        self.storage.iter().chain(self.uniform.iter()).map(|pool| pool.gpu_bytes()).sum()
    }
    pub(super) fn collect_empty_pages(&mut self) {
        self.entries.retain(|_, allocation| allocation.strong_count() > 0);
        for pool in self.storage.iter_mut().chain(self.uniform.iter_mut()) {
            pool.collect_empty_pages();
        }
    }

    #[cfg(test)]
    pub(super) fn groups(&self) -> impl Iterator<Item = &wgpu::BindGroup> {
        self.storage.iter().chain(self.uniform.iter()).flat_map(|pool| pool.groups())
    }
}

pub struct WipeoutGpu {
    pub vertex_buffer: wgpu::Buffer,
    pub instance_buffer: wgpu::Buffer,
    pub instance_count: u32,
    pub bind_group: std::sync::Arc<wgpu::BindGroup>,
    pub offsets: Vec<u32>,
    /// True when the boundary is read from a storage buffer, so the draw uses
    /// the storage pipeline; false for the uniform-block pipeline.
    pub storage: bool,
    /// World-space XY bounding rect [min_x, min_y, max_x, max_y] of the
    /// boundary polygon. Used by the per-frame LOD pass to skip hatches
    /// whose entire footprint projects to less than ~2 px (Phase 3.3).
    pub world_aabb: [f32; 4],
    _allocation: std::sync::Arc<super::gpu_pool::GpuAllocation>,
}

impl WipeoutGpu {
    #[cfg(test)]
    pub(super) fn boundary_base(&self) -> u32 {
        self._allocation.base()
    }
    pub fn from_models(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        models: &[HatchModel],
        bindings: WipeoutBindings<'_>,
        cache: &mut WipeoutCache,
    ) -> Vec<Self> {
        cache.entries.retain(|_, allocation| allocation.strong_count() > 0);
        let errors_before = super::gpu_errors_seen();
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
        let wipeouts = groups
            .into_iter()
            .take_while(|_| super::gpu_errors_seen() == errors_before && !super::gpu_device_lost())
            .filter_map(|group| Self::new(device, queue, &group, &bindings, cache))
            .collect();
        for pool in cache.storage.iter().chain(cache.uniform.iter()) {
            pool.flush(queue);
        }
        wipeouts
    }

    /// `None` when the boundary fits neither the storage buffer nor the uniform
    /// block; that wipeout is reported on the command line, never drawn cut short.
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        models: &[&HatchModel],
        bindings: &WipeoutBindings<'_>,
        cache: &mut WipeoutCache,
    ) -> Option<Self> {
        let model = models[0];
        // ── Decode pattern mode ──────────────────────────────────────────
        let (mode, color2, grad_cos, grad_sin) = match &model.pattern {
            HatchPattern::Solid => (1u32, [0.0f32; 4], 0.0f32, 0.0f32),
            HatchPattern::Pattern(_) => (0u32, [0.0f32; 4], 0.0f32, 0.0f32),
            HatchPattern::Gradient { angle_deg, color2, .. } => {
                let r = angle_deg.to_radians();
                (2u32, *color2, r.cos(), r.sin())
            }
        };

        // ── Bounding box ─────────────────────────────────────────────────
        let plane = model.fill_plane.unwrap_or(FillPlane {
            origin: [model.world_origin[0], model.world_origin[1], 0.0],
            x_axis: [1.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0],
        });
        let (gpu_boundary_vec, origin_local) = outline_render_frame(
            model.fill_plane_boundary.as_deref().map(Vec::as_slice),
            model.boundary.as_slice(),
            plane,
            mode != 0,
        );
        let gpu_boundary: &[[f32; 2]] = &gpu_boundary_vec;
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
        );
        for &[x, y] in gpu_boundary {
            if !x.is_finite() || !y.is_finite() {
                continue;
            }
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }

        let max_spacing = match &model.pattern {
            HatchPattern::Pattern(families) => families
                .iter()
                .map(|f| perp_spacing(f).abs())
                .fold(0.0f32, f32::max),
            _ => 5.0,
        };
        let diag = ((max_x - min_x).powi(2) + (max_y - min_y).powi(2)).sqrt();
        let pad = if mode == 1 {
            0.0
        } else {
            (diag * 0.8 + max_spacing * 2.0 * model.scale).max(1.0)
        };
        let (x0, x1, y0, y1) = (
            min_x - pad,
            max_x + pad,
            min_y - pad,
            max_y + pad,
        );

        let quad = [
            HatchVertex {
                pos: [x0, y0, 0.0],
                _pad: 0.0,
            },
            HatchVertex {
                pos: [x1, y0, 0.0],
                _pad: 0.0,
            },
            HatchVertex {
                pos: [x1, y1, 0.0],
                _pad: 0.0,
            },
            HatchVertex {
                pos: [x0, y0, 0.0],
                _pad: 0.0,
            },
            HatchVertex {
                pos: [x1, y1, 0.0],
                _pad: 0.0,
            },
            HatchVertex {
                pos: [x0, y1, 0.0],
                _pad: 0.0,
            },
        ];
        let vertex_buffer = super::gpu_upload::upload_buffer(
            device,
            queue,
            "hatch.vbuf",
            &quad,
            wgpu::BufferUsages::VERTEX,
        );

        // ── Gradient: projection range (in snapped-local space) ──────────
        let (grad_min, grad_range) = if mode == 2 {
            let projs: Vec<f32> = gpu_boundary.iter()
                .filter(|v| v[0].is_finite() && v[1].is_finite())
                .map(|&[x, y]| x * grad_cos + y * grad_sin)
                .collect();
            if projs.is_empty() {
                (0.0, 1.0)
            } else {
                let proj_min = projs.iter().cloned().fold(f32::INFINITY, f32::min);
                let proj_max = projs.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
                (proj_min, (proj_max - proj_min).max(1e-4))
            }
        } else {
            (0.0, 1.0)
        };

        // ── HatchUniformData ─────────────────────────────────────────────
        // Every boundary vertex is used (R1-002): the storage buffer is sized to the
        // real count; the uniform block holds MAX_HATCH_BOUNDARY_VERTS and nothing more.
        let n = gpu_boundary.len();
        let storage = match boundary_store(
            n,
            bindings.storage.is_some(),
            device.limits().max_storage_buffer_binding_size as u64,
        ) {
            BoundaryStore::Storage => true,
            BoundaryStore::Uniform => false,
            BoundaryStore::Refused(reason) => {
                model.report_not_drawn(&reason);
                return None;
            }
        };
        let plane_origin_high = origin_local.map(|value| value as f32);
        let plane_origin_low: [f32; 3] = std::array::from_fn(|index| {
            (origin_local[index] - plane_origin_high[index] as f64) as f32
        });
        let mut uniform_data = HatchUniformData {
            color: model.color,
            color2,
            mode,
            vertex_count: n as u32,
            angle_offset: model.angle_offset,
            scale: model.scale,
            grad_cos,
            grad_sin,
            grad_min,
            grad_range,
            origin: [0.0; 2],
            origin_low: [0.0; 2],
            draw_depth: 0.0,
            boundary_base: 0,
            _pad: [0.0; 2],
            plane_origin_high: [
                plane_origin_high[0],
                plane_origin_high[1],
                plane_origin_high[2],
                0.0,
            ],
            plane_origin_low: [
                plane_origin_low[0],
                plane_origin_low[1],
                plane_origin_low[2],
                0.0,
            ],
            plane_x: [
                plane.x_axis[0] as f32,
                plane.x_axis[1] as f32,
                plane.x_axis[2] as f32,
                0.0,
            ],
            plane_y: [
                plane.y_axis[0] as f32,
                plane.y_axis[1] as f32,
                plane.y_axis[2] as f32,
                0.0,
            ],
        };

        // ── Boundary (in snapped-local space), one vec4 per vertex ───────
        let boundary_verts: Vec<[f32; 4]> = gpu_boundary
            .iter()
            .map(|&[x, y]| {
                if x.is_finite() && y.is_finite() {
                    [x, y, 0.0, 0.0]
                } else {
                    let s = crate::scene::model::hatch_model::GPU_BOUNDARY_SEP;
                    [s, s, 0.0, 0.0]
                }
            })
            .collect();

        // ── FamilyBatchData ───────────────────────────────────────────────
        let family_batch = build_family_batch(&model.pattern);

        let mut key = Vec::new();
        key.extend_from_slice(bytemuck::bytes_of(&uniform_data));
        key.extend_from_slice(bytemuck::cast_slice(&boundary_verts));
        key.extend_from_slice(bytemuck::bytes_of(&family_batch));
        let cache_key = (storage, key);
        let allocation = if let Some(allocation) = cache.entries.get(&cache_key).and_then(std::sync::Weak::upgrade) {
            allocation
        } else {
            let errors_before = super::gpu_errors_seen();
            let (pool, layout) = if storage {
                let pool = cache.storage.get_or_insert_with(|| super::gpu_pool::GpuPool::new(
                    device,
                    &[(0, std::mem::size_of::<HatchUniformData>() as u64), (2, std::mem::size_of::<FamilyBatchData>() as u64)],
                    Some((1, std::mem::size_of::<[f32; 4]>() as u64)),
                ));
                (pool, bindings.storage.unwrap_or(bindings.uniform))
            } else {
                let pool = cache.uniform.get_or_insert_with(|| super::gpu_pool::GpuPool::new(
                    device,
                    &[
                        (0, std::mem::size_of::<HatchUniformData>() as u64),
                        (1, std::mem::size_of::<BoundaryData>() as u64),
                        (2, std::mem::size_of::<FamilyBatchData>() as u64),
                    ],
                    None,
                ));
                (pool, bindings.uniform)
            };
            let Some(allocation) = pool.allocate(device, layout, if storage { n as u32 } else { 0 }) else {
                model.report_not_drawn("its boundary or uniform data exceeds the GPU page budget");
                return None;
            };
            uniform_data.boundary_base = allocation.base();
            allocation.write_uniform(0, bytemuck::bytes_of(&uniform_data));
            if storage {
                allocation.write_storage(std::mem::size_of::<[f32; 4]>() as u64, bytemuck::cast_slice(&boundary_verts));
                allocation.write_uniform(1, bytemuck::bytes_of(&family_batch));
            } else {
                let mut boundary_data = BoundaryData { verts: [[0.0; 4]; MAX_HATCH_BOUNDARY_VERTS] };
                boundary_data.verts[..n].copy_from_slice(&boundary_verts);
                allocation.write_uniform(1, bytemuck::bytes_of(&boundary_data));
                allocation.write_uniform(2, bytemuck::bytes_of(&family_batch));
            }
            if super::gpu_errors_seen() == errors_before {
                cache.entries.insert(cache_key, std::sync::Arc::downgrade(&allocation));
            } else {
                return None;
            }
            allocation
        };
        let bind_group = std::sync::Arc::clone(allocation.bind_group());

        // Boundary vertices are stored as f32 offsets from
        // `model.world_origin` (so f32 keeps precision at UTM-scale
        // WCS). The pipeline-level frustum cull (Phase 2.3
        // `aabb_offscreen`) projects through `view_proj`, which expects
        // local-space (world_offset-subtracted) coordinates — the same
        // space as `world_origin`. Add the origin back so `world_aabb`
        // is in that absolute local space rather than relative to the
        // anchor. (Sub-pixel LOD via `aabb_below_pixel` is unaffected:
        // it measures a projected diagonal, invariant under translation.)
        let base = model
            .render_instance
            .map_or([0.0; 3], |instance| instance.translation);
        let placements: Vec<WipeoutPlacement> = models
            .iter()
            .map(|model| {
                let translation = model
                    .render_instance
                    .map_or([0.0; 3], |instance| instance.translation);
                let delta = std::array::from_fn(|index| translation[index] - base[index]);
                let high = delta.map(|value| value as f32);
                WipeoutPlacement {
                    translation: high,
                    translation_low: std::array::from_fn(|index| {
                        (delta[index] - high[index] as f64) as f32
                    }),
                    draw_depth: model.draw_depth,
                    _pad: 0.0,
                }
            })
            .collect();
        let instance_buffer = super::gpu_upload::upload_buffer(
            device,
            queue,
            "wipeout.instances",
            &placements,
            wgpu::BufferUsages::VERTEX,
        );
        let mut world_bounds = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        for &[x, y] in model.boundary.iter() {
            if x.is_finite() && y.is_finite() {
                world_bounds[0] = world_bounds[0].min(x);
                world_bounds[1] = world_bounds[1].min(y);
                world_bounds[2] = world_bounds[2].max(x);
                world_bounds[3] = world_bounds[3].max(y);
            }
        }
        let tilted = plane.origin[2].abs() > f64::EPSILON
            || plane.x_axis[2].abs() > f64::EPSILON
            || plane.y_axis[2].abs() > f64::EPSILON;
        let world_aabb = if tilted {
            [f32::NAN; 4]
        } else if world_bounds[0].is_finite() && world_bounds[1].is_finite() {
            let ox = model.world_origin[0] as f32;
            let oy = model.world_origin[1] as f32;
            let mut aabb = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
            for placement in &placements {
                aabb[0] = aabb[0].min(world_bounds[0] + ox + placement.translation[0]);
                aabb[1] = aabb[1].min(world_bounds[1] + oy + placement.translation[1]);
                aabb[2] = aabb[2].max(world_bounds[2] + ox + placement.translation[0]);
                aabb[3] = aabb[3].max(world_bounds[3] + oy + placement.translation[1]);
            }
            aabb
        } else {
            world_bounds
        };

        Some(Self {
            vertex_buffer,
            instance_buffer,
            instance_count: placements.len() as u32,
            bind_group,
            storage,
            world_aabb,
            offsets: allocation.offsets.clone(),
            _allocation: allocation,
        })
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────

/// Which store holds a wipeout boundary (R1-002): the storage buffer when the
/// device has one and it fits, else the uniform block when the boundary fits it,
/// else a refusal that names the reason.
#[derive(Debug, PartialEq, Eq)]
enum BoundaryStore {
    Storage,
    Uniform,
    Refused(String),
}

fn boundary_store(
    vertex_count: usize,
    storage_available: bool,
    max_binding_bytes: u64,
) -> BoundaryStore {
    let bytes = (vertex_count * std::mem::size_of::<[f32; 4]>()) as u64;
    if storage_available && bytes <= max_binding_bytes {
        return BoundaryStore::Storage;
    }
    if vertex_count <= MAX_HATCH_BOUNDARY_VERTS {
        return BoundaryStore::Uniform;
    }
    BoundaryStore::Refused(if storage_available {
        format!("its {vertex_count}-vertex boundary exceeds the device storage buffer size")
    } else {
        format!(
            "this device has no storage buffers for its {vertex_count}-vertex boundary, and a uniform block holds {MAX_HATCH_BOUNDARY_VERTS}"
        )
    })
}

#[cfg(test)]
mod boundary_store_tests {
    use super::*;

    const LARGE_BINDING: u64 = 128 * 1024 * 1024;

    // A 1,500-vertex boundary is drawn in full from storage (R1-002): it used to be
    // cut at 1,024 vertices, closing the mask across the cut.
    #[test]
    fn a_long_boundary_is_read_in_full_from_storage() {
        assert_eq!(boundary_store(1_500, true, LARGE_BINDING), BoundaryStore::Storage);
        assert_eq!(boundary_store(MAX_HATCH_BOUNDARY_VERTS, true, LARGE_BINDING), BoundaryStore::Storage);
    }

    #[test]
    fn without_storage_the_uniform_block_holds_the_boundary_or_refuses_it() {
        assert_eq!(boundary_store(MAX_HATCH_BOUNDARY_VERTS, false, LARGE_BINDING), BoundaryStore::Uniform);
        match boundary_store(1_500, false, LARGE_BINDING) {
            BoundaryStore::Refused(reason) => assert!(reason.contains("no storage buffers"), "{reason}"),
            other => panic!("a 1,500-vertex boundary has no uniform store, got {other:?}"),
        }
    }

    #[test]
    fn a_boundary_larger_than_the_storage_binding_is_refused_with_a_reason() {
        let binding = 16 * 1024;
        match boundary_store(1_500, true, binding) {
            BoundaryStore::Refused(reason) => {
                assert!(reason.contains("storage buffer size"), "{reason}")
            }
            other => panic!("a boundary over the binding must be refused, got {other:?}"),
        }
    }
}

/// Perpendicular spacing between adjacent parallel lines.
/// Pattern spacing perpendicular to adjacent parallel lines.
fn perp_spacing(f: &PatFamily) -> f32 {
    f.dy as f32
}

/// The render frame of a hatch outline. The outline is taken in f64 and, when
/// `anchored`, expressed relative to its first finite vertex so the f32 vertices
/// stay small at large coordinates; the returned plane origin is moved to that
/// anchor in f64, so `origin + x * axis_x + y * axis_y` still lands on the true
/// outline. Without `anchored` the frame stays the absolute plane-local one.
fn outline_render_frame(
    plane_outline: Option<&[[f64; 2]]>,
    render_outline: &[[f32; 2]],
    plane: FillPlane,
    anchored: bool,
) -> (Vec<[f32; 2]>, [f64; 3]) {
    let outline: Vec<[f64; 2]> = match plane_outline {
        Some(outline) => outline.to_vec(),
        None => render_outline
            .iter()
            .map(|&[x, y]| [x as f64, y as f64])
            .collect(),
    };
    let anchor = if anchored {
        outline
            .iter()
            .copied()
            .find(|point| point[0].is_finite() && point[1].is_finite())
            .unwrap_or([0.0, 0.0])
    } else {
        [0.0, 0.0]
    };
    let vertices = outline
        .iter()
        .map(|&[x, y]| [(x - anchor[0]) as f32, (y - anchor[1]) as f32])
        .collect();
    let origin = std::array::from_fn(|axis| {
        plane.origin[axis] + anchor[0] * plane.x_axis[axis] + anchor[1] * plane.y_axis[axis]
    });
    (vertices, origin)
}

/// Pack pattern families into the GPU batch struct.
fn build_family_batch(pattern: &HatchPattern) -> FamilyBatchData {
    let mut batch = FamilyBatchData {
        families: [LineFamilyGpu {
            cos_a: 0.0,
            sin_a: 0.0,
            x0: 0.0,
            y0: 0.0,
            dx: 0.0,
            dy: 0.0,
            perp_step: 0.0,
            along_step: 0.0,
            line_width: 0.0,
            period: 0.0,
            n_dashes: 0,
            dash_off: 0,
        }; MAX_FAMILIES],
        dash_values: [[0.0; 4]; 32],
        n_families: 0,
        _pad: [0; 3],
    };

    let HatchPattern::Pattern(families) = pattern else {
        return batch;
    };

    let mut dash_cursor: usize = 0;

    for (fi, family) in families.iter().take(MAX_FAMILIES).enumerate() {
        let angle_r = family.angle_deg.to_radians();
        let cos_a = angle_r.cos() as f32;
        let sin_a = angle_r.sin() as f32;
        // Pattern offsets are stored in the line-local frame.
        let perp_step = family.dy as f32;
        let along_step = family.dx as f32;
        let line_width = 0.0_f32; // unused: shader uses screen-space derivative for 1px lines

        // Dash pattern: collect up to available space.
        let n_avail = MAX_DASHES.saturating_sub(dash_cursor);
        let n_dashes = family.dashes.len().min(n_avail);
        let period: f32 = family.dashes[..n_dashes].iter().map(|d| d.abs() as f32).sum();

        let dash_off = dash_cursor as u32;
        for &d in &family.dashes[..n_dashes] {
            batch.dash_values[dash_cursor / 4][dash_cursor % 4] = d as f32;
            dash_cursor += 1;
        }

        batch.families[fi] = LineFamilyGpu {
            cos_a,
            sin_a,
            x0: family.x0 as f32,
            y0: family.y0 as f32,
            dx: family.dx as f32,
            dy: family.dy as f32,
            perp_step,
            along_step,
            line_width,
            period: if n_dashes > 0 { period } else { 0.0 },
            n_dashes: n_dashes as u32,
            dash_off,
        };
        batch.n_families += 1;

        if dash_cursor >= MAX_DASHES {
            break;
        }
    }

    batch
}

#[cfg(test)]
mod outline_frame_tests {
    use super::*;

    fn plane_at(origin: [f64; 3]) -> FillPlane {
        FillPlane {
            origin,
            x_axis: [1.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0],
        }
    }

    // The anchored frame reproduces every outline vertex at full precision at a
    // large plane origin: origin_high + origin_low + f32 offset lands on the true
    // coordinate to far better than the f32 spacing of the magnitude (0.5 here).
    #[test]
    fn anchored_frame_keeps_large_outline_coordinates_exact() {
        let outline = [
            [5.0e6 + 0.3, 5.0e6 + 0.7],
            [5.0e6 + 100.3, 5.0e6 + 0.7],
            [5.0e6 + 100.3, 5.0e6 + 100.7],
            [5.0e6 + 0.3, 5.0e6 + 100.7],
        ];
        let plane = plane_at([0.0, 0.0, 0.0]);
        let (vertices, origin) = outline_render_frame(Some(&outline), &[], plane, true);
        let high = origin.map(|value| value as f32);
        let low: [f32; 3] = std::array::from_fn(|axis| (origin[axis] - high[axis] as f64) as f32);
        for (vertex, expected) in vertices.iter().zip(outline) {
            let x = high[0] as f64 + low[0] as f64 + vertex[0] as f64;
            let y = high[1] as f64 + low[1] as f64 + vertex[1] as f64;
            assert!(
                (x - expected[0]).abs() < 1.0e-6 && (y - expected[1]).abs() < 1.0e-6,
                "vertex {vertex:?} reads back as ({x}, {y}), expected {expected:?}"
            );
        }
    }

    // Mode 0 (pattern fills) keeps the absolute frame their families use.
    #[test]
    fn absolute_frame_is_unchanged() {
        let outline = [[5.0, 6.0], [7.0, 6.0]];
        let plane = plane_at([1.0, 2.0, 0.0]);
        let (vertices, origin) = outline_render_frame(Some(&outline), &[], plane, false);
        assert_eq!(origin, [1.0, 2.0, 0.0]);
        assert_eq!(vertices, vec![[5.0, 6.0], [7.0, 6.0]]);
    }
}
