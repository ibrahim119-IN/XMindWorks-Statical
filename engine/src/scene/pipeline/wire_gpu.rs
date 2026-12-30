// Wire GPU buffers — instanced quad rendering for thick lines.
//
// Each segment [A→B] is one INSTANCE; the vertex shader expands a 6-vertex
// unit quad whose corners are derived from `@builtin(vertex_index)`. This
// cuts upload bandwidth by ~6.5× versus the old layout (which duplicated
// the segment payload across six vertex records).
//
// NaN sentinel: text glyphs pack multiple disconnected strokes into one
// WireModel, separated by [NaN, NaN, NaN] points. Segments where either
// endpoint contains NaN are silently skipped during emission.
//
// Instance layout (step_mode = Instance):
//   pos_a          [f32; 3]   — segment start (high half, world / offset-relative)
//   pos_a_low      [f32; 3]   — segment start low residual (double-single pair)
//   pos_b          [f32; 3]   — segment end (high)
//   pos_b_low      [f32; 3]   — segment end low residual
//   color          [u8;  4]   — RGBA, Unorm8x4 → vec4<f32> in shader
//   distance_a     f32        — arc-length at endpoint A
//   distance_b     f32        — arc-length at endpoint B
//   half_width     f32        — half line width in pixels
//   pattern_length f32        — dash pattern total length
//   pat0           [f32; 4]   — pattern elements 0-3
//   pat1           [f32; 4]   — pattern elements 4-7
//   draw_depth     f32        — normalized draw-order depth bias
// The high+low pair encodes the f64 source so the relative-to-eye shader
// stays precise at UTM-scale coordinates and after a cross-drawing paste.

use crate::scene::model::instance_record::{InstanceRecord, WireRecords};
use crate::scene::model::instance_model::RenderInstance;
use crate::scene::model::wire_model::WireModel;
use iced::wgpu;
use std::borrow::Cow;

/// One block instance as the upload reads it. A copy gives its own wire and
/// placement. A record gives the prototype wire it draws, and the placement its copy
/// would have. The flags and geometry come from `wire` either way.
#[derive(Clone, Copy)]
pub(crate) struct BlockMember<'a> {
    pub(crate) wire: &'a WireModel,
    pub(crate) handle: Option<u64>,
    pub(crate) translation: [f64; 3],
    pub(crate) record: Option<(&'a InstanceRecord, usize)>,
}

/// One block member of a wire set, in draw (layout) order (PF1-015 F3b b2): a copy the
/// records do not cover, drawn as itself, or member `member` of an INSERT record, drawn
/// through the record's prototype wire.
#[derive(Clone, Copy)]
pub enum BlockItem<'a> {
    Wire(&'a WireModel),
    Member {
        record: &'a InstanceRecord,
        member: usize,
    },
}

impl BlockItem<'_> {
    /// Whether the item is drawn: the visibility its copy has, which an INSERT does not move.
    pub(crate) fn display_visible(&self) -> bool {
        match self {
            BlockItem::Wire(wire) => wire.display_visible,
            BlockItem::Member { record, member } => record
                .prototype
                .wires
                .as_slice()
                .get(*member)
                .is_some_and(|wire| wire.display_visible),
        }
    }

    /// The render instance the item draws through, its translation moved as its copy moves it.
    pub(crate) fn render_instance(
        &self,
    ) -> Option<crate::scene::model::instance_model::RenderInstance> {
        match self {
            BlockItem::Wire(wire) => wire.render_instance,
            BlockItem::Member { record, member } => {
                let instance = record.prototype.wires.as_slice().get(*member)?.render_instance?;
                Some(crate::scene::model::instance_model::RenderInstance {
                    translation: record.render_translation(*member)?,
                    ..instance
                })
            }
        }
    }

    /// The text vertices the item draws, moved as its copy moves them. A wire borrows its own;
    /// a member builds only its text, through its record.
    pub(crate) fn text_verts(
        &self,
    ) -> std::borrow::Cow<'_, [crate::scene::pipeline::text_gpu::TextVertex]> {
        match self {
            BlockItem::Wire(wire) => std::borrow::Cow::Borrowed(wire.text_verts.as_slice()),
            BlockItem::Member { record, member } => match record.text_verts(*member) {
                Some(verts) => std::borrow::Cow::Owned(verts),
                None => std::borrow::Cow::Borrowed(
                    record
                        .prototype
                        .wires
                        .as_slice()
                        .get(*member)
                        .map_or(&[][..], |wire| wire.text_verts.as_slice()),
                ),
            },
        }
    }

    /// The draw depth of the item, as `wire_draw_depth` gives its copy.
    pub(crate) fn draw_depth(&self, depth_map: &rustc_hash::FxHashMap<u64, [f32; 2]>) -> f32 {
        match self {
            BlockItem::Wire(wire) => wire_draw_depth(wire, depth_map),
            BlockItem::Member { record, member } => {
                match record.prototype.wires.as_slice().get(*member) {
                    Some(wire) => draw_depth_of(Some(record.handle.value()), wire, depth_map),
                    None => 0.0,
                }
            }
        }
    }
}

impl<'a> BlockItem<'a> {
    /// The items of block copies `wires`, in their order: each copy a record covers is
    /// its record's member, and the others are drawn as themselves.
    pub(crate) fn from_copies(
        wires: &[&'a WireModel],
        records: Option<&'a WireRecords>,
    ) -> Vec<BlockItem<'a>> {
        wires
            .iter()
            .map(|&wire| {
                let covered = match (records, wire.render_instance, fast_parse_u64(&wire.name)) {
                    (Some(records), Some(instance), Some(handle)) => records
                        .lookup(handle, instance.source_id)
                        .map(|(record, member)| BlockItem::Member { record, member }),
                    _ => None,
                };
                covered.unwrap_or(BlockItem::Wire(wire))
            })
            .collect()
    }
}

/// The block items of a resident set, in logical order: each INSERT member as its record
/// member, and each flat block copy as itself (PF1-015 b4.3). Only block wires are listed.
pub(crate) fn block_items_of(
    set: &crate::scene::resident::ResidentWires,
) -> Vec<BlockItem<'_>> {
    set.iter()
        .filter_map(|view| match view.record_member() {
            Some((record, member)) => Some(BlockItem::Member { record, member }),
            None => {
                let wire = view.metadata();
                wire.render_instance.is_some().then_some(BlockItem::Wire(wire))
            }
        })
        .collect()
}

impl BlockMember<'_> {
    /// The wire a definition group draws from: the copy itself, or the record's copy of
    /// its prototype wire (the same values the copy path would read).
    fn source_wire(&self) -> Cow<'_, WireModel> {
        match self.record {
            Some((record, index)) => Cow::Owned(
                record
                    .wire_copy(index)
                    .unwrap_or_else(|| self.wire.clone()),
            ),
            None => Cow::Borrowed(self.wire),
        }
    }
}

/// Allocate a VERTEX buffer and fill it through the queue.
///
/// This used to map at creation to skip the staging copy. Mapping panics on
/// the invalid buffer an out-of-memory device returns, and that panic aborts
/// the process from inside iced's redraw, so the staging copy is the price of
/// a session that survives a failed allocation. Chunking keeps the transient
/// staging cost bounded. See `super::gpu_upload`.
fn instance_buffer<T: bytemuck::Pod>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    data: &[T],
) -> wgpu::Buffer {
    super::gpu_upload::upload_buffer(device, queue, label, data, wgpu::BufferUsages::VERTEX)
}

// ── Instance layout ───────────────────────────────────────────────────────

// ── Storage path: slim per-segment instance + shared constants ──────────────
//
// Every segment of a wire used to carry the wire's color / line-weight / dash
// pattern / draw-depth (~44 B) on each instance — re-fetched once per segment
// even though it's constant along the wire. On native we hoist those into a
// per-wire `WireConst` storage buffer indexed by `wire_id`, so the instance
// keeps only the per-segment data (endpoints, arc-length distances and the R1-012
// dash-phase fields). Cuts the instance from 104 B to 76 B, with no padding, and
// removes the redundant per-segment re-fetch of the shared constants. WebGL2 has no vertex-stage
// storage buffers, so the compatibility path keeps the self-contained fat
// instance.
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct WireInstance {
    pub pos_a: [f32; 3],
    pub pos_a_low: [f32; 3],
    pub pos_b: [f32; 3],
    pub pos_b_low: [f32; 3],
    pub distance_a: f32,
    pub distance_b: f32,
    /// Piece length and in-period phase offset `r` (R1-012). The piece's start
    /// is `phase_k` whole periods plus `r`; see `SegmentPiece`.
    pub piece: [f32; 2],
    /// Whole pattern periods before the piece start, modulo 2^32 (R1-012).
    pub phase_k: u32,
    /// Index into the per-wire `WireConst` storage buffer (group 1).
    pub wire_id: u32,
    /// Endpoint width / the per-wire maximum width, normalized by the vertex
    /// fetch unit. `[0, 0]` means use the constant width. Ratios retain the
    /// full f32 world-width scale in `WireConst` while keeping every instance
    /// at 76 B with no padding. A constant-width band carries its
    /// joint miters (`band_miters`) here instead.
    pub taper_ratio: [i16; 2],
}

impl WireInstance {
    pub fn layout<'a>() -> wgpu::VertexBufferLayout<'a> {
        // Must match `InstanceIn` in wire_indexed.wgsl.
        const ATTRS: &[wgpu::VertexAttribute] = &[
            wgpu::VertexAttribute { offset: std::mem::offset_of!(WireInstance, pos_a) as u64,      shader_location: 0, format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(WireInstance, pos_b) as u64,      shader_location: 1, format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(WireInstance, pos_a_low) as u64,  shader_location: 2, format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(WireInstance, pos_b_low) as u64,  shader_location: 3, format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(WireInstance, distance_a) as u64, shader_location: 4, format: wgpu::VertexFormat::Float32   },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(WireInstance, distance_b) as u64, shader_location: 5, format: wgpu::VertexFormat::Float32   },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(WireInstance, wire_id) as u64,    shader_location: 6, format: wgpu::VertexFormat::Uint32    },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(WireInstance, taper_ratio) as u64, shader_location: 7, format: wgpu::VertexFormat::Snorm16x2 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(WireInstance, piece) as u64,       shader_location: 8, format: wgpu::VertexFormat::Float32x2 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(WireInstance, phase_k) as u64,     shader_location: 9, format: wgpu::VertexFormat::Uint32    },
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<WireInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRS,
        }
    }
}

/// Per-wire constants shared by every segment of a wire (storage path). std430
/// layout: three vec4, eight scalars, three vec4, then the A-type split
/// (`align_whole` u32, `align_rest` f32) and two padding floats = 144 B, matching
/// `WireConst` in wire_indexed.wgsl and the block shaders. `align_end` /
/// `align_total` carry the "A"-type endpoint alignment (see `wire_distances`); 0.0
/// total = no alignment. `align_whole` / `align_rest` split the total into whole
/// pattern periods (mod 2^32) and the in-period rest (A-type phase, R1-012).
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct WireConst {
    pub color: [f32; 4],
    /// Dash and gap lengths, unscaled, and the period (`pattern_length`), stored as
    /// f32. Each is within 2^-24 (relative) of its f64 value, so a point N whole
    /// periods along the pattern drifts by about N · 2^-24 periods, plus 2^-24
    /// within a period. Linetype dashes are display only: geometry stays f64, and
    /// the pattern is not stored in f64 (R1-012 decision).
    pub pat0: [f32; 4],
    pub pat1: [f32; 4],
    pub half_width: f32,
    pub pattern_length: f32,
    pub draw_depth: f32,
    pub align_end: f32,
    pub align_total: f32,
    /// World-space half-width for a wide-polyline band. `0.0` = a normal wire
    /// (uses `half_width`, screen pixels). Non-zero = the vertex shader expands
    /// the quad by `world_half_width / world_per_pixel` so the band tracks zoom
    /// in drawing units.
    pub world_half_width: f32,
    pub is_tapered: f32,
    /// Non-zero hides every segment of the wire: arena slabs of hidden
    /// entities stay resident and are collapsed by the vertex shader.
    pub hidden: f32,
    /// Point-marker origin as a double-single pair. `marker_normal_scale.w`
    /// stores the viewport-height percentage; zero disables marker scaling.
    pub marker_origin_high: [f32; 4],
    pub marker_origin_low: [f32; 4],
    pub marker_normal_scale: [f32; 4],
    /// Whole pattern periods of the wire's total length, modulo 2^32 (A-type).
    pub align_whole: u32,
    /// In-period rest of the total length, in `[0, pattern_length)` (A-type).
    pub align_rest: f32,
    pub _pad_align: [f32; 2],
}

impl WireConst {
    /// Bind-group layout for the per-wire storage buffer (group 1 of the wire /
    /// xray pipelines). Read-only storage, visible to the vertex stage.
    pub fn bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("wire_const.bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        })
    }
}

// ── Packed compatibility instance (no vertex-stage storage) ────────────────
//
// Selected at runtime for devices whose storage-buffer limits are insufficient,
// or when --compat-renderer is set.
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PackedWireInstance {
    pub pos_a: [f32; 3],
    pub pos_a_low: [f32; 3],
    pub pos_b: [f32; 3],
    pub pos_b_low: [f32; 3],
    /// RGBA packed as `Unorm8x4` — the vertex shader receives a `vec4<f32>`
    /// in [0, 1] after the GPU does the conversion. 8 bits per channel is
    /// indistinguishable from f32 at 8-bit display output.
    pub color: [u8; 4],
    pub distance_a: f32,
    pub distance_b: f32,
    pub half_width: f32,
    pub pattern_length: f32,
    pub pat0: [f32; 4],
    pub pat1: [f32; 4],
    /// Normalized draw-order depth in (0,1); applied as a small clip-z bias
    /// in the shader so this wire orders against other entity types.
    pub draw_depth: f32,
    /// "A"-type endpoint alignment (see `wire_distances`): the end-dash length
    /// and the total wire length. `align_total == 0.0` = not aligned.
    pub align_end: f32,
    pub align_total: f32,
    /// World-space half-width for a wide-polyline band (see `WireConst`). `0.0`
    /// = a normal wire (uses `half_width`, screen pixels).
    pub world_half_width: f32,
    /// Per-endpoint world half-width for a tapered band (0 = use the constant
    /// `world_half_width`). The shader interpolates across the segment.
    pub world_hw_a: f32,
    pub world_hw_b: f32,
    pub marker_origin_high: [f32; 4],
    pub marker_origin_low: [f32; 4],
    pub marker_normal_scale: [f32; 4],
    /// Piece length, in-period phase offset `r` (R1-012), and the wire total's
    /// in-period rest (A-type). Three floats keep the packed path at 15
    /// attributes, under the WebGL2 limit of 16.
    pub piece: [f32; 3],
    /// `[phase_k, align_whole]`: whole pattern periods before the piece start, and
    /// the wire total's whole periods, both modulo 2^32 (R1-012, A-type).
    pub phase: [u32; 2],
}

impl PackedWireInstance {
    pub fn layout<'a>() -> wgpu::VertexBufferLayout<'a> {
        // Offsets come from the struct layout (must match the shader location
        // indices in wire.wgsl). Scalars ride in PACKED vec4/vec2 attributes —
        // WebGL2 / WebGPU cap vertex attributes at 16 and the one-scalar-per-
        // location layout had grown to 17, so the pipeline failed to build and
        // the web viewport drew no lines at all (#414). The struct fields are
        // laid out so each packed group is contiguous.
        const ATTRS: &[wgpu::VertexAttribute] = &[
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, pos_a) as u64,          shader_location: 0,  format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, pos_b) as u64,          shader_location: 1,  format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, color) as u64,          shader_location: 2,  format: wgpu::VertexFormat::Unorm8x4  },
            // dists = (distance_a, distance_b, half_width, pattern_length)
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, distance_a) as u64,     shader_location: 3,  format: wgpu::VertexFormat::Float32x4 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, pat0) as u64,           shader_location: 4,  format: wgpu::VertexFormat::Float32x4 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, pat1) as u64,           shader_location: 5,  format: wgpu::VertexFormat::Float32x4 },
            // misc = (draw_depth, align_end, align_total, world_half_width)
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, draw_depth) as u64,     shader_location: 6,  format: wgpu::VertexFormat::Float32x4 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, pos_a_low) as u64,      shader_location: 7,  format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, pos_b_low) as u64,      shader_location: 8,  format: wgpu::VertexFormat::Float32x3 },
            // taper = (world_hw_a, world_hw_b)
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, world_hw_a) as u64,     shader_location: 9,  format: wgpu::VertexFormat::Float32x2 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, marker_origin_high) as u64, shader_location: 10, format: wgpu::VertexFormat::Float32x4 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, marker_origin_low) as u64, shader_location: 11, format: wgpu::VertexFormat::Float32x4 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, marker_normal_scale) as u64, shader_location: 12, format: wgpu::VertexFormat::Float32x4 },
            // piece = (piece length, phase offset r, total rest); phase = (phase_k, total whole) (R1-012)
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, piece) as u64,           shader_location: 13, format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(PackedWireInstance, phase) as u64,           shader_location: 14, format: wgpu::VertexFormat::Uint32x2  },
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<PackedWireInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRS,
        }
    }
}

/// Wire and hatch pipelines switch together: the fast path uses storage
/// buffers; the compatibility path carries wire constants in packed vertex
/// attributes and hatch data in a texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WirePipelineMode {
    IndexedStorage,
    Packed,
}

fn select_pipeline(
    capabilities: super::device_capabilities::DeviceCapabilities,
    forced: bool,
) -> WirePipelineMode {
    if forced || !capabilities.supports_wire_storage() {
        WirePipelineMode::Packed
    } else {
        WirePipelineMode::IndexedStorage
    }
}

impl WirePipelineMode {
    pub fn select(
        capabilities: super::device_capabilities::DeviceCapabilities,
        forced: bool,
    ) -> Self {
        select_pipeline(capabilities, forced)
    }

    pub fn uses_storage(self) -> bool {
        match self {
            Self::IndexedStorage => true,
            Self::Packed => false,
        }
    }

    pub fn layout<'a>(self) -> wgpu::VertexBufferLayout<'a> {
        match self {
            Self::IndexedStorage => WireInstance::layout(),
            Self::Packed => PackedWireInstance::layout(),
        }
    }
}

// ── GPU handle ────────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct WireGpu {
    pub instance_buffer: wgpu::Buffer,
    /// First instance in a shared arena buffer. Standalone buffers start at 0.
    pub first_instance: u32,
    pub instance_count: u32,
    /// `true` when the source `WireModel` also carries `fill_tris`
    /// (i.e. it is a 3D mesh face — PolyfaceMesh / PolygonMesh — whose
    /// outline lives in `points`). The wire pass skips these instances
    /// in shaded modes so the surface reads as a clean solid; pure
    /// wireframe / HiddenLine / *WithEdges modes draw them.
    pub is_3d_mesh_edge: bool,
    /// Per-wire constants for this chunk (group 1); packed instances carry them inline.
    pub const_bind_group: Option<std::sync::Arc<wgpu::BindGroup>>,
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct BlockWireVertex {
    pub pos_a: [f32; 3],
    pub pos_a_low: [f32; 3],
    pub pos_b: [f32; 3],
    pub pos_b_low: [f32; 3],
    pub distances: [f32; 2],
    pub taper_ratio: [i16; 2],
    /// Piece length, in-period phase offset `r`, and whole periods `k` (R1-012).
    /// Scalars, so the WGSL `Segment` struct needs no vector alignment.
    pub piece_len: f32,
    pub phase_r: f32,
    pub phase_k: u32,
}

impl BlockWireVertex {
    pub fn layout<'a>() -> wgpu::VertexBufferLayout<'a> {
        const ATTRS: &[wgpu::VertexAttribute] = &[
            // Locations 9-11 follow the `BlockWireInstance` locations 6-8.
            wgpu::VertexAttribute { offset: std::mem::offset_of!(BlockWireVertex, piece_len) as u64, shader_location: 9, format: wgpu::VertexFormat::Float32 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(BlockWireVertex, phase_r) as u64,   shader_location: 10, format: wgpu::VertexFormat::Float32 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(BlockWireVertex, phase_k) as u64,   shader_location: 11, format: wgpu::VertexFormat::Uint32  },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(BlockWireVertex, pos_a) as u64,       shader_location: 0, format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(BlockWireVertex, pos_b) as u64,       shader_location: 1, format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(BlockWireVertex, pos_a_low) as u64,   shader_location: 2, format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(BlockWireVertex, pos_b_low) as u64,   shader_location: 3, format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(BlockWireVertex, distances) as u64,   shader_location: 4, format: wgpu::VertexFormat::Float32x2 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(BlockWireVertex, taper_ratio) as u64, shader_location: 5, format: wgpu::VertexFormat::Snorm16x2 },
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: ATTRS,
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct BlockWireInstance {
    pub translation: [f32; 3],
    pub translation_low: [f32; 3],
    pub depth: [f32; 2],
}

impl BlockWireInstance {
    pub fn layout<'a>() -> wgpu::VertexBufferLayout<'a> {
        const ATTRS: &[wgpu::VertexAttribute] = &[
            wgpu::VertexAttribute { offset: std::mem::offset_of!(BlockWireInstance, translation) as u64,     shader_location: 6, format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(BlockWireInstance, translation_low) as u64, shader_location: 7, format: wgpu::VertexFormat::Float32x3 },
            wgpu::VertexAttribute { offset: std::mem::offset_of!(BlockWireInstance, depth) as u64,           shader_location: 8, format: wgpu::VertexFormat::Float32x2 },
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRS,
        }
    }
}

#[derive(Clone)]
pub struct BlockWireGpu {
    /// Packed mode only; `None` in storage mode, where the segments reach the
    /// shader through `const_bind_group` instead.
    pub vertex_buffer: Option<wgpu::Buffer>,
    /// Shared by every definition of one upload; this batch's placements
    /// start at `instance_offset` bytes.
    pub instance_buffer: wgpu::Buffer,
    pub instance_offset: u64,
    pub vertex_count: u32,
    pub instance_count: u32,
    pub is_3d_mesh_edge: bool,
    pub const_bind_group: std::sync::Arc<wgpu::BindGroup>,
    pub first_vertex: u32,
    pub const_offset: u32,
    allocation: std::sync::Arc<super::gpu_pool::GpuAllocation>,
    pub(super) cache_key: BlockGeometryKey,
}

/// Binding 0 selects a definition's dynamic uniform slot. Binding 1 carries
/// the shared segment page in storage mode.
pub fn block_const_bind_group_layout(
    device: &wgpu::Device,
    uses_storage: bool,
) -> wgpu::BindGroupLayout {
    let mut entries = vec![wgpu::BindGroupLayoutEntry {
        binding: 0,
        visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: None,
        },
        count: None,
    }];
    if uses_storage {
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        });
    }
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("block_wire_const.bgl"),
        entries: &entries,
    })
}

/// Expand one `WireModel` into its per-segment instance stream (1 instance per
/// finite segment). Pulled out so both the single-wire and batched paths share
/// the same emission logic, and so the batched path can `par_iter` across
/// wires on cold open.
fn pack_color(color: [f32; 4]) -> [u8; 4] {
    [
        (color[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (color[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (color[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (color[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
    ]
}

/// The `"A"`-type alignment of one wire (see `wire_distances`). `total == 0.0`
/// means not aligned.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct WireAlign {
    /// End-dash length. Zero asks the shader to derive it from the scaled pattern.
    end: f32,
    /// The wire's own total length (unscaled).
    total: f32,
    /// Whole pattern periods of the total, modulo 2^32, and its in-period rest
    /// in `[0, pattern_length)`. Split in f64 so the shader's phase of the total
    /// stays exact on long wires (R1-012, A-type).
    whole: u32,
    rest: f32,
}

impl WireAlign {
    /// Alignment for a run of f64 length `total` over a pattern of period `period`.
    fn aligned(end: f32, total: f64, period: f32) -> Self {
        let (whole, rest) = phase_origin(total, f64::from(period));
        Self {
            end,
            total: total as f32,
            whole,
            rest,
        }
    }
}

/// Cumulative arc-length per point (NaN-break aware) plus the `"A"`-type
/// alignment of the run. Shared by the wasm and native emission paths.
///
/// AutoCAD-style linetypes are implicitly `A` (aligned): a dashed line must
/// begin AND end on a solid dash, keeping the interior dashes at their nominal
/// length and stretching/shrinking only the two end dashes symmetrically to
/// absorb the leftover (so parallel lines share an identical interior). We
/// express that on the GPU by handing the shader the total wire length
/// (`align_total`) and the end-dash length (`align_end`); the pattern walk then
/// forces the two end regions lit and phases the interior to resume right after
/// the first dash. `align_total == 0.0` disables it and the shader falls back to
/// the legacy centred repeating pattern. For a per-wire line `align_end` is zero
/// and the shader derives the end dash from the pattern it draws with.
///
/// Alignment applies only to a single continuous run (`!has_break`) whose
/// pattern begins with a dash. NaN-separated (plinegen=false) polylines and
/// non-dash-first patterns keep the legacy centred phase.
fn wire_distances(wire: &WireModel) -> (Vec<f64>, WireAlign) {
    let n = wire.points.len();
    let pat_len = wire.pattern_length;
    if !(pat_len > 0.0) || n < 2 {
        return (Vec::new(), WireAlign::default());
    }
    let explicit = wire.pattern_stations.len() >= n + 1;
    // Pattern distances stay in f64 (R1-012): the piece phase is taken from them
    // exactly, and only the aligned walk's absolute distances round to f32.
    let (mut dists, has_break, total) = if explicit {
        (
            wire.pattern_stations[..n]
                .iter()
                .map(|&d| f64::from(d))
                .collect::<Vec<f64>>(),
            !wire.plinegen,
            f64::from(wire.pattern_stations[n]),
        )
    } else {
        let mut dists = vec![0.0_f64; n];
        let mut has_break = false;
        // Accumulate arc-length in f64 from double-single deltas (high + low).
        let mut acc = 0.0_f64;
        for i in 1..n {
            let p = wire.points[i - 1];
            let q = wire.points[i];
            if !p[0].is_finite() || !q[0].is_finite() {
                has_break = true;
                if !wire.plinegen && !p[0].is_finite() && q[0].is_finite() {
                    acc = 0.0;
                }
                dists[i] = acc;
            } else {
                let pl = wire.points_low.get(i - 1).copied().unwrap_or([0.0; 3]);
                let ql = wire.points_low.get(i).copied().unwrap_or([0.0; 3]);
                let dx = (q[0] as f64 - p[0] as f64) + (ql[0] as f64 - pl[0] as f64);
                let dy = (q[1] as f64 - p[1] as f64) + (ql[1] as f64 - pl[1] as f64);
                let dz = (q[2] as f64 - p[2] as f64) + (ql[2] as f64 - pl[2] as f64);
                acc += (dx * dx + dy * dy + dz * dz).sqrt();
                dists[i] = acc;
            }
        }
        let total = dists.last().copied().unwrap_or(0.0);
        (dists, has_break, total)
    };

    if has_break {
        return (dists, WireAlign::default());
    }
    if total <= 1e-6 {
        return (dists, WireAlign::default());
    }

    // DGN line styles draw the pattern from the START vertex with continuous
    // phase and are NOT end-aligned. The raw arc-length distances already put
    // dist 0 at the first vertex, so a dash-first pattern begins a dash exactly
    // there. Return before the A-type / centring logic that standard linetypes
    // use (see `WireModel::dash_from_start`).
    if wire.dash_from_start {
        return (dists, WireAlign::default());
    }

    // Shared "A"-type for MLINE elements: the caller fixes the begin/end
    // solid-dash length (`dash_align_end`, derived once from the multiline's
    // centre-line length) so every parallel element runs the SAME interior phase
    // — the shader's interior walk depends on `align_end`, not on the wire's own
    // length — while `align_total` stays this wire's own length, so each element
    // still ends on a dash at its own endpoint.
    if let Some(ae) = wire.dash_align_end {
        if total <= f64::from(pat_len) {
            // Shorter than one full period → solid (matches the per-wire path).
            return (dists, WireAlign::aligned(total as f32, total, pat_len));
        }
        return (
            dists,
            WireAlign::aligned(ae.clamp(1e-4, total as f32 * 0.5), total, pat_len),
        );
    }

    // Align only a proper alternating pattern that BEGINS with a dash followed
    // by a gap — every standard linetype does (DASHED/DASHDOT/CENTER/HIDDEN/…).
    // Gap-first, dot-first, single-element, or consecutive-dash patterns keep
    // the legacy centred phase: the A-type interior-resume assumes the element
    // after the leading dash is a gap, and force-lighting an end dash on a
    // non-dash-start would paint over a leading blank.
    //
    // The end dash is not computed here. It depends on the pattern as drawn, and
    // the linetype scale (a viewport or annotation factor) is applied in the
    // shader after upload. A zero `align_end` tells the shader to derive the end
    // dash from the scaled pattern (`aligned_end_dash` in wire.wgsl), so it scales
    // with the pattern instead of as a multiple of an unscaled end dash (R1-013).
    if wire.pattern[0] > 0.0 && wire.pattern[1] < 0.0 {
        return (dists, WireAlign::aligned(0.0, total, pat_len));
    }

    // Legacy centred phase for non-aligned patterns. The shader reads phase from
    // the pattern distance of each piece, so a constant offset shifts it; place
    // the wire midpoint at the first dash's centre so the two ends stay symmetric.
    let first_dash = wire
        .pattern
        .iter()
        .copied()
        .find(|&v| v > 0.0)
        .unwrap_or_else(|| wire.pattern[0].abs());
    let offset = f64::from(first_dash) * 0.5 + total * 0.5;
    for d in dists.iter_mut() {
        *d += offset;
    }
    (dists, WireAlign::default())
}

/// Longest piece of a segment, in pattern periods (R1-012). A piece's in-piece
/// distance `s` is then at most 2^14 periods, so its f32 error is at most
/// `2^-10 / λ` effective periods (see `linetype_phase_terms` and the wire shaders).
const PIECE_MAX_PERIODS: f64 = 16_384.0;

/// Most pieces one segment may emit (R1-012). A longer segment keeps this many
/// equal pieces, each longer than `PIECE_MAX_PERIODS`, and its phase is then only
/// as exact as the longer piece's f32 distance. `segment_precision_degraded` names
/// the segments whose phase error passes `PHASE_ERROR_LIMIT`.
const PIECE_MAX_COUNT: usize = 1 << 16;

/// Pieces for a segment spanning `span` pattern units of period `period`: equal
/// pieces of at most `PIECE_MAX_PERIODS` periods, at most `PIECE_MAX_COUNT`.
fn piece_count(span: f64, period: f64) -> usize {
    if period > 0.0 && span.is_finite() {
        ((span.abs() / (period * PIECE_MAX_PERIODS)).ceil() as usize).clamp(1, PIECE_MAX_COUNT)
    } else {
        1
    }
}

/// Phase error, in pattern periods at linetype scale 1, above which a segment is
/// reported as reduced-precision (R1-012).
const PHASE_ERROR_LIMIT: f64 = 1e-3;

/// Whether a segment from pattern distance `d_a` to `d_b` has a worst phase error
/// above `PHASE_ERROR_LIMIT` periods (R1-012). Two terms add up, each at its worst:
///
/// * the in-piece f32 distance, `piece · 2^-24 / period`, where `piece` is the
///   length of each emitted piece (at most `PIECE_MAX_PERIODS` periods unless the
///   segment is capped at `PIECE_MAX_COUNT`). It is taken at scale 1; at scale λ it
///   is divided by λ;
/// * the frac_step rounding, `k · 2^-33` periods, where `k` is the whole periods
///   before a piece start, at most `max(|d_a|, |d_b|) / period`. The scale's
///   fraction is stored as 32-bit fixed point, so this is the worst case over
///   every linetype scale.
fn segment_precision_degraded(d_a: f64, d_b: f64, period: f64) -> bool {
    if !(period > 0.0) || !d_a.is_finite() || !d_b.is_finite() {
        return false;
    }
    let span = (d_b - d_a).abs();
    let piece = span / piece_count(span, period) as f64;
    let whole = d_a.abs().max(d_b.abs()) / period;
    piece * 2f64.powi(-24) / period + whole * 2f64.powi(-33) > PHASE_ERROR_LIMIT
}

/// Whole periods `k` (modulo 2^32) and the in-period offset `r` in `[0, period)`
/// of the f64 pattern distance `d` (R1-012). Both are exact to f64 rounding of
/// `d - k·period`. A non-positive period has no phase, so it gives `(0, 0)`.
fn phase_origin(d: f64, period: f64) -> (u32, f32) {
    if !(period > 0.0) || !d.is_finite() {
        return (0, 0.0);
    }
    let mut whole = (d / period).floor();
    let mut rest = d - whole * period;
    if rest < 0.0 {
        whole -= 1.0;
        rest += period;
    }
    if rest >= period {
        whole += 1.0;
        rest -= period;
    }
    (whole.rem_euclid(4_294_967_296.0) as u32, rest as f32)
}

/// Linear interpolation that returns each endpoint exactly at `t <= 0` and
/// `t >= 1`, so neighbouring pieces and segments share their endpoints bit for bit.
fn lerp_exact(t: f64, a: f64, b: f64) -> f64 {
    if t <= 0.0 {
        a
    } else if t >= 1.0 {
        b
    } else {
        a + (b - a) * t
    }
}

/// One piece of a segment, as the instance records carry it (R1-012).
#[derive(Clone, Copy, Debug, PartialEq)]
struct SegmentPiece {
    pos_a: [f32; 3],
    pos_a_low: [f32; 3],
    pos_b: [f32; 3],
    pos_b_low: [f32; 3],
    /// Absolute pattern distance at each end, for the aligned ("A"-type) walk.
    distance_a: f32,
    distance_b: f32,
    /// Pattern distance the piece covers, from the f64 difference of its ends.
    piece_len: f32,
    /// In-period offset of the piece start, in `[0, pattern_length)`.
    phase_r: f32,
    /// Whole periods before the piece start, modulo 2^32.
    phase_k: u32,
    /// Fraction of the segment at the piece's A and B ends. These are exactly
    /// 0 and 1 at the segment's own ends.
    t_a: f64,
    t_b: f64,
}

/// Split the segment `a → b` (double-single endpoints, f64 pattern distances
/// `d_a → d_b`) into equal pieces, each no longer than `PIECE_MAX_PERIODS`
/// periods of `pattern_length` (R1-012). A segment within that limit, or one
/// with no pattern, is a single piece whose endpoints are the segment's own.
fn segment_pieces(
    a: [f32; 3],
    a_low: [f32; 3],
    b: [f32; 3],
    b_low: [f32; 3],
    d_a: f64,
    d_b: f64,
    pattern_length: f32,
) -> Vec<SegmentPiece> {
    let period = f64::from(pattern_length);
    let span = d_b - d_a;
    let count = piece_count(span, period);
    let point_at = |t: f64| -> ([f32; 3], [f32; 3]) {
        if t <= 0.0 {
            return (a, a_low);
        }
        if t >= 1.0 {
            return (b, b_low);
        }
        let mut high = [0.0_f32; 3];
        let mut low = [0.0_f32; 3];
        for c in 0..3 {
            let start = f64::from(a[c]) + f64::from(a_low[c]);
            let end = f64::from(b[c]) + f64::from(b_low[c]);
            let (h, l) = WireModel::split_ds(start + (end - start) * t);
            high[c] = h;
            low[c] = l;
        }
        (high, low)
    };
    let mut pieces = Vec::with_capacity(count);
    for j in 0..count {
        let t_a = j as f64 / count as f64;
        let t_b = (j + 1) as f64 / count as f64;
        let (pos_a, pos_a_low) = point_at(t_a);
        let (pos_b, pos_b_low) = point_at(t_b);
        let dist_a = lerp_exact(t_a, d_a, d_b);
        let dist_b = lerp_exact(t_b, d_a, d_b);
        let (phase_k, phase_r) = phase_origin(dist_a, period);
        pieces.push(SegmentPiece {
            pos_a,
            pos_a_low,
            pos_b,
            pos_b_low,
            distance_a: dist_a as f32,
            distance_b: dist_b as f32,
            piece_len: (dist_b - dist_a) as f32,
            phase_r,
            phase_k,
            t_a,
            t_b,
        });
    }
    pieces
}

#[inline]
fn finite3(p: [f32; 3]) -> bool {
    p[0].is_finite() && p[1].is_finite() && p[2].is_finite()
}

fn marker_metadata(wire: &WireModel) -> ([f32; 4], [f32; 4], [f32; 4]) {
    let Some(marker) = wire.point_marker else {
        for tg in &wire.tangent_geoms {
            match tg {
                crate::scene::model::wire_model::TangentGeom::Arc { axis_x, axis_y, .. }
                | crate::scene::model::wire_model::TangentGeom::PlanarCircle { axis_x, axis_y, .. } => {
                    let ax = glam::DVec3::from_array(*axis_x);
                    let ay = glam::DVec3::from_array(*axis_y);
                    let n = ax.cross(ay).normalize_or(glam::DVec3::Z);
                    return ([0.0; 4], [0.0; 4], [n.x as f32, n.y as f32, n.z as f32, 0.0]);
                }
                crate::scene::model::wire_model::TangentGeom::PlanarEllipse { normal, .. } => {
                    let n = glam::DVec3::from_array(*normal).normalize_or(glam::DVec3::Z);
                    return ([0.0; 4], [0.0; 4], [n.x as f32, n.y as f32, n.z as f32, 0.0]);
                }
                _ => {}
            }
        }
        if wire.points.len() >= 3 {
            let p0 = glam::Vec3::from_array(wire.points[0]);
            for i in 1..wire.points.len() - 1 {
                let v1 = glam::Vec3::from_array(wire.points[i]) - p0;
                let v2 = glam::Vec3::from_array(wire.points[i + 1]) - p0;
                let cross = v1.cross(v2);
                if cross.length_squared() > 1e-6 {
                    let n = cross.normalize();
                    return ([0.0; 4], [0.0; 4], [n.x, n.y, n.z, 0.0]);
                }
            }
        }
        return ([0.0; 4], [0.0; 4], [0.0, 0.0, 1.0, 0.0]);
    };
    let origin = marker.origin;
    let (hx, lx) = WireModel::split_ds(origin.x);
    let (hy, ly) = WireModel::split_ds(origin.y);
    let (hz, lz) = WireModel::split_ds(origin.z);
    let normal = marker.normal.as_vec3().normalize_or(glam::Vec3::Z);
    (
        [hx, hy, hz, 0.0],
        [lx, ly, lz, 0.0],
        [normal.x, normal.y, normal.z, marker.viewport_percent],
    )
}

/// Largest |tan(turn/2)| a band joint is mitered at; sharper turns stay butt
/// ends instead of growing a long spike. Must match `MITER_LIMIT` in the wire
/// shaders, which decode the normalized value back.
pub(crate) const MITER_LIMIT: f64 = 8.0;

/// Per-segment miter factors `[k_a, k_b]` of a constant-width world band,
/// normalized by `MITER_LIMIT`. The shader slides each quad corner by
/// `k·side·half_width` along the segment, so neighbouring segments meet on
/// their joint's bisector instead of leaving a notch at the outer corner.
/// Empty for every other wire.
fn band_miters(wire: &WireModel, normal: [f32; 4]) -> Vec<[f32; 2]> {
    let n = wire.points.len();
    if wire.world_width <= 0.0 || !wire.taper_widths.is_empty() || n < 3 {
        return Vec::new();
    }
    let at = |i: usize| -> Option<glam::DVec3> {
        let h = wire.points[i];
        let l = wire.points_low.get(i).copied().unwrap_or([0.0; 3]);
        finite3(h).then(|| {
            glam::DVec3::new(
                h[0] as f64 + l[0] as f64,
                h[1] as f64 + l[1] as f64,
                h[2] as f64 + l[2] as f64,
            )
        })
    };
    let same = |a: glam::DVec3, b: glam::DVec3| a.distance(b) <= 1e-9 * (1.0 + a.length());
    let first = (0..n).find_map(|i| at(i).map(|p| (i, p)));
    let last = (0..n).rev().find_map(|i| at(i).map(|p| (i, p)));
    let closed = matches!((first, last), (Some((i, a)), Some((j, b))) if i < j && same(a, b));
    // Direction leaving joint `from` (or arriving at it when `step` walks
    // back), skipping duplicate points and NaN breaks whose next run starts
    // at the same joint; a closed wire wraps around once.
    let neighbour = |from: usize, step: isize| -> Option<glam::DVec3> {
        let joint = at(from)?;
        let mut i = from as isize;
        let mut wrapped = false;
        let mut broken = false;
        loop {
            i += step;
            if i < 0 || i >= n as isize {
                if !closed || wrapped {
                    return None;
                }
                wrapped = true;
                i = if step > 0 { first?.0 as isize } else { last?.0 as isize };
                continue;
            }
            let Some(q) = at(i as usize) else {
                broken = true;
                continue;
            };
            if same(q, joint) {
                broken = false;
                continue;
            }
            if broken {
                return None;
            }
            let d = if step > 0 { q - joint } else { joint - q };
            return Some(d.normalize());
        }
    };
    let axis = glam::DVec3::new(normal[0] as f64, normal[1] as f64, normal[2] as f64);
    let axis = if axis.length() > 1e-4 { axis.normalize() } else { glam::DVec3::Z };
    // tan of half the signed turn from `d1` to `d2` about the band normal.
    let half_turn = |d1: glam::DVec3, d2: glam::DVec3| -> f32 {
        let cos = d1.dot(d2);
        if cos <= -1.0 + 1e-9 {
            return 0.0;
        }
        let t = axis.dot(d1.cross(d2)) / (1.0 + cos);
        if t.abs() > MITER_LIMIT { 0.0 } else { (t / MITER_LIMIT) as f32 }
    };
    (0..n - 1)
        .map(|i| {
            let (Some(a), Some(b)) = (at(i), at(i + 1)) else {
                return [0.0; 2];
            };
            if same(a, b) {
                return [0.0; 2];
            }
            let d = (b - a).normalize();
            let k_a = neighbour(i, -1).map_or(0.0, |prev| half_turn(prev, d));
            let k_b = neighbour(i + 1, 1).map_or(0.0, |next| -half_turn(d, next));
            [k_a, k_b]
        })
        .collect()
}

/// Emit packed per-segment instances (each carries the wire's constants).
pub(crate) fn emit_wire_packed(
    wire: &WireModel,
    color: [f32; 4],
    draw_depth: f32,
) -> Vec<PackedWireInstance> {
    let color_u8 = pack_color(color);
    // The pattern goes up as f32; the drift bound is documented on `WireConst::pat0`.
    let pat0 = [wire.pattern[0], wire.pattern[1], wire.pattern[2], wire.pattern[3]];
    let pat1 = [wire.pattern[4], wire.pattern[5], wire.pattern[6], wire.pattern[7]];
    let half_width = crate::scene::view::render::screen_line_px(wire.line_weight_px) * 0.5;
    let n = wire.points.len();
    let seg_count = n.saturating_sub(1);
    if seg_count == 0 {
        return Vec::new();
    }
    let has_pattern = wire.pattern_length > 0.0;
    let (dists, align) = if has_pattern {
        wire_distances(wire)
    } else {
        (Vec::new(), WireAlign::default())
    };
    let (marker_origin_high, marker_origin_low, marker_normal_scale) = marker_metadata(wire);
    let miters = band_miters(wire, marker_normal_scale);
    let low = |i: usize| -> [f32; 3] { wire.points_low.get(i).copied().unwrap_or([0.0; 3]) };
    let is_tapered = !wire.taper_widths.is_empty();
    let tw = |i: usize| -> f32 {
        if is_tapered {
            wire.taper_widths.get(i).copied().unwrap_or(0.0) * 0.5
        } else {
            -1.0
        }
    };
    let period = if has_pattern {
        wire.pattern_length
    } else {
        0.0
    };
    let mut instances: Vec<PackedWireInstance> = Vec::with_capacity(seg_count);
    let mut degraded = 0_usize;
    for i in 0..seg_count {
        let a = wire.points[i];
        let b = wire.points[i + 1];
        if !finite3(a) || !finite3(b) {
            continue;
        }
        let (dist_a, dist_b) = if has_pattern && dists.len() > i + 1 {
            (dists[i], dists[i + 1])
        } else {
            (0.0, 0.0)
        };
        // The origin `w` slots are free: they carry the band miters.
        let (miter_a, miter_b) = miters.get(i).map_or((0.0, 0.0), |k| (k[0], k[1]));
        let (width_a, width_b) = (tw(i), tw(i + 1));
        if segment_precision_degraded(dist_a, dist_b, f64::from(period)) {
            degraded += 1;
        }
        for piece in segment_pieces(a, low(i), b, low(i + 1), dist_a, dist_b, period) {
            // An interior cut of a split segment is flat (miter 0); only the
            // segment's own ends keep their miter.
            let miter_high = if piece.t_a <= 0.0 { miter_a } else { 0.0 };
            let miter_low = if piece.t_b >= 1.0 { miter_b } else { 0.0 };
            // A tapered band's half-widths follow the segment; a constant band
            // keeps the negative marker in both slots.
            let (hw_a, hw_b) = if is_tapered {
                (
                    lerp_exact(piece.t_a, f64::from(width_a), f64::from(width_b)) as f32,
                    lerp_exact(piece.t_b, f64::from(width_a), f64::from(width_b)) as f32,
                )
            } else {
                (width_a, width_b)
            };
            instances.push(PackedWireInstance {
                pos_a: piece.pos_a,
                pos_a_low: piece.pos_a_low,
                pos_b: piece.pos_b,
                pos_b_low: piece.pos_b_low,
                color: color_u8,
                distance_a: piece.distance_a,
                distance_b: piece.distance_b,
                half_width,
                pattern_length: wire.pattern_length,
                pat0,
                pat1,
                draw_depth,
                align_end: align.end,
                align_total: align.total,
                world_half_width: wire.world_width * 0.5,
                world_hw_a: hw_a,
                world_hw_b: hw_b,
                marker_origin_high: {
                    let mut m = marker_origin_high;
                    m[3] = miter_high;
                    m
                },
                marker_origin_low: {
                    let mut m = marker_origin_low;
                    m[3] = miter_low;
                    m
                },
                marker_normal_scale,
                piece: [piece.piece_len, piece.phase_r, align.rest],
                phase: [piece.phase_k, align.whole],
            });
        }
    }
    crate::scene::pipeline::add_linetype_precision_segments(degraded);
    instances
}

/// Storage path: emit slim instances (positions + distances + `wire_id`)
/// plus the one `WireConst` record every segment of this wire shares.
pub(crate) fn emit_wire_native(
    wire: &WireModel,
    wire_id: u32,
    color: [f32; 4],
    draw_depth: f32,
) -> (Vec<WireInstance>, WireConst) {
    let n = wire.points.len();
    let seg_count = n.saturating_sub(1);
    let has_pattern = wire.pattern_length > 0.0 && seg_count > 0;
    let (dists, align) = if has_pattern {
        wire_distances(wire)
    } else {
        (Vec::new(), WireAlign::default())
    };
    let (marker_origin_high, marker_origin_low, marker_normal_scale) = marker_metadata(wire);
    let is_tapered = !wire.taper_widths.is_empty();
    let cst = WireConst {
        color,
        pat0: [wire.pattern[0], wire.pattern[1], wire.pattern[2], wire.pattern[3]],
        pat1: [wire.pattern[4], wire.pattern[5], wire.pattern[6], wire.pattern[7]],
        half_width: crate::scene::view::render::screen_line_px(wire.line_weight_px) * 0.5,
        pattern_length: wire.pattern_length,
        draw_depth,
        align_end: align.end,
        align_total: align.total,
        world_half_width: wire.world_width * 0.5,
        is_tapered: if is_tapered { 1.0 } else { 0.0 },
        hidden: 0.0,
        marker_origin_high,
        marker_origin_low,
        marker_normal_scale,
        align_whole: align.whole,
        align_rest: align.rest,
        _pad_align: [0.0; 2],
    };
    if seg_count == 0 {
        return (Vec::new(), cst);
    }
    let low = |i: usize| -> [f32; 3] { wire.points_low.get(i).copied().unwrap_or([0.0; 3]) };
    let snorm = |v: f32| -> i16 { (v.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16 };
    // Taper half-width ratio at the fraction `t` of segment `i`, interpolated
    // along the segment so a split piece keeps the taper it covers.
    let taper_at = |i: usize, t: f64| -> i16 {
        if !is_tapered || wire.world_width <= 0.0 {
            0
        } else {
            let width_a = f64::from(wire.taper_widths.get(i).copied().unwrap_or(0.0));
            let width_b = f64::from(wire.taper_widths.get(i + 1).copied().unwrap_or(0.0));
            snorm((lerp_exact(t, width_a, width_b) / f64::from(wire.world_width)) as f32)
        }
    };
    // A constant-width band reuses the slot for its joint miters.
    let miters = band_miters(wire, marker_normal_scale);
    let period = if has_pattern {
        wire.pattern_length
    } else {
        0.0
    };
    let mut instances: Vec<WireInstance> = Vec::with_capacity(seg_count);
    let mut degraded = 0_usize;
    for i in 0..seg_count {
        let a = wire.points[i];
        let b = wire.points[i + 1];
        if !finite3(a) || !finite3(b) {
            continue;
        }
        let (dist_a, dist_b) = if has_pattern && dists.len() > i + 1 {
            (dists[i], dists[i + 1])
        } else {
            (0.0, 0.0)
        };
        let miter = miters.get(i).copied();
        if segment_precision_degraded(dist_a, dist_b, f64::from(period)) {
            degraded += 1;
        }
        for piece in segment_pieces(a, low(i), b, low(i + 1), dist_a, dist_b, period) {
            // An interior cut of a split segment is flat (miter 0); only the
            // segment's own ends keep their miter.
            let taper = match miter {
                Some(k) => [
                    snorm(if piece.t_a <= 0.0 { k[0] } else { 0.0 }),
                    snorm(if piece.t_b >= 1.0 { k[1] } else { 0.0 }),
                ],
                None => [taper_at(i, piece.t_a), taper_at(i, piece.t_b)],
            };
            instances.push(WireInstance {
                pos_a: piece.pos_a,
                pos_a_low: piece.pos_a_low,
                pos_b: piece.pos_b,
                pos_b_low: piece.pos_b_low,
                distance_a: piece.distance_a,
                distance_b: piece.distance_b,
                piece: [piece.piece_len, piece.phase_r],
                phase_k: piece.phase_k,
                wire_id,
                taper_ratio: taper,
            });
        }
    }
    crate::scene::pipeline::add_linetype_precision_segments(degraded);
    (instances, cst)
}

/// Fast ASCII decimal parsing for handle IDs, avoiding standard library unicode/formatting overhead.
#[inline]
pub fn fast_parse_u64(s: &str) -> Option<u64> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut val: u64 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val.checked_mul(10)?.checked_add((b - b'0') as u64)?;
    }
    Some(val)
}

/// Looks up a wire's draw-order depth from the per-entity map using the
/// handle encoded in its `name`. Falls back to 0.0 (transient / preview
/// wires that carry no document handle). A wire carrying a block-local
/// `depth_override` (a wide-polyline band inside a block) composes it into
/// the insert's own sub-range so the band orders against its block siblings.
pub(crate) fn wire_draw_depth(
    wire: &WireModel,
    depth_map: &rustc_hash::FxHashMap<u64, [f32; 2]>,
) -> f32 {
    draw_depth_of(fast_parse_u64(&wire.name), wire, depth_map)
}

/// The block members of `items` that the block upload draws, in draw order and grouped by
/// prototype source and mesh-edge flag. A record member takes its placement from the record
/// and its geometry from the record's prototype wire (PF1-015 A2); the main upload and the
/// selection highlight both group through here.
pub(crate) fn block_member_groups<'a>(
    items: &[BlockItem<'a>],
    color_override: Option<[f32; 4]>,
) -> Vec<(bool, Vec<BlockMember<'a>>)> {
    let mut slots: rustc_hash::FxHashMap<(u64, bool), usize> = rustc_hash::FxHashMap::default();
    let mut groups: Vec<(bool, Vec<BlockMember<'a>>)> = Vec::new();
    for &item in items {
        let (source_id, member) = match item {
            BlockItem::Wire(wire) => {
                let Some(instance) = wire.render_instance else {
                    continue;
                };
                let member = BlockMember {
                    wire,
                    handle: fast_parse_u64(&wire.name),
                    translation: instance.translation,
                    record: None,
                };
                (instance.source_id, member)
            }
            BlockItem::Member { record, member } => {
                let Some(wire) = record.prototype.wires.get(member) else {
                    continue;
                };
                let (Some(instance), Some(translation)) =
                    (wire.render_instance, record.render_translation(member))
                else {
                    continue;
                };
                let member = BlockMember {
                    wire,
                    handle: Some(record.handle.value()),
                    translation,
                    record: Some((record, member)),
                };
                (instance.source_id, member)
            }
        };
        if color_override.is_none() && !member.wire.display_visible {
            continue;
        }
        if member.wire.points.len() < 2 {
            continue;
        }
        let mesh_edge = color_override.is_none() && member.wire.fill_is_3d;
        let key = (source_id, mesh_edge);
        let slot = *slots.entry(key).or_insert_with(|| {
            let slot = groups.len();
            groups.push((mesh_edge, Vec::new()));
            slot
        });
        groups[slot].1.push(member);
    }
    groups
}

/// `wire_draw_depth` for the entity `handle` that owns `wire`.
pub(crate) fn draw_depth_of(
    handle: Option<u64>,
    wire: &WireModel,
    depth_map: &rustc_hash::FxHashMap<u64, [f32; 2]>,
) -> f32 {
    let base = handle.and_then(|h| depth_map.get(&h).copied());
    match (base, wire.depth_override) {
        (Some([d, half]), Some(local)) => d + local * half,
        (Some([d, _]), None) => d,
        (None, _) => 0.0,
    }
}

/// Cached block geometry keyed by source, edge mode, colour and base translation.
/// Vertices use the first instance's world coordinates, so changing that base
/// must invalidate the geometry as well as rebuild the relative placements.
#[derive(Default)]
pub struct BlockGeometryCache {
    entries: rustc_hash::FxHashMap<BlockGeometryKey, std::sync::Arc<Vec<BlockGeometryChunk>>>,
    pool: Option<std::sync::Arc<std::sync::Mutex<super::gpu_pool::GpuPool>>>,
    frame_keys: Option<rustc_hash::FxHashSet<BlockGeometryKey>>,
    frame_failed: bool,
}

impl BlockGeometryCache {
    pub(super) fn transient(&mut self, device: &wgpu::Device, target: BlockWireTarget<'_>) -> Self {
        let pool = self.pool.get_or_insert_with(|| std::sync::Arc::new(std::sync::Mutex::new(
            super::gpu_pool::GpuPool::new(
                device, &[(0, std::mem::size_of::<WireConst>() as u64)],
                target.mode.uses_storage().then_some((1, std::mem::size_of::<BlockWireVertex>() as u64)),
            ),
        )));
        Self { pool: Some(std::sync::Arc::clone(pool)), ..Default::default() }
    }

    pub(super) fn begin_frame(&mut self) {
        self.frame_keys = Some(Default::default());
        self.frame_failed = false;
    }

    pub(super) fn finish_frame(&mut self, complete: bool, keys: impl Iterator<Item = BlockGeometryKey>) {
        if let Some(mut live) = self.frame_keys.take() {
            live.extend(keys);
            if complete && !self.frame_failed {
                self.entries.retain(|key, _| live.contains(key));
            }
        }
        self.frame_failed = false;
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.pool = None;
        self.frame_keys = None;
        self.frame_failed = false;
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn values(&self) -> impl Iterator<Item = &std::sync::Arc<Vec<BlockGeometryChunk>>> {
        self.entries.values()
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&BlockGeometryKey, &mut std::sync::Arc<Vec<BlockGeometryChunk>>) -> bool) {
        self.entries.retain(|key, chunks| keep(key, chunks));
    }

    pub(super) fn collect_empty_pages(&mut self) {
        if let Some(pool) = &self.pool {
            pool.lock().unwrap_or_else(|e| e.into_inner()).collect_empty_pages();
        }
    }

    #[cfg(test)]
    pub(super) fn groups(&self) -> Vec<wgpu::BindGroup> {
        self.pool.as_ref().map_or_else(Vec::new, |pool| {
            pool.lock().unwrap_or_else(|e| e.into_inner()).groups().cloned().collect()
        })
    }
}

/// How this device draws block wires. The layout and the mode are decided
/// together when the pipeline is built and are never chosen independently, so
/// they travel as one argument.
#[derive(Clone, Copy)]
pub struct BlockWireTarget<'a> {
    pub const_bgl: &'a wgpu::BindGroupLayout,
    pub mode: WirePipelineMode,
}

/// Device bytes held by a whole block-geometry cache.
pub fn block_geometry_bytes(cache: &BlockGeometryCache) -> u64 {
    cache.pool.as_ref().map_or(0, |pool| pool.lock().unwrap_or_else(|e| e.into_inner()).gpu_bytes())
        + cache
        .values()
        .flat_map(|chunks| chunks.iter())
        .filter_map(|chunk| chunk.vertex_buffer.as_ref())
        .map(wgpu::Buffer::size)
        .sum::<u64>()
}

/// `(source_id, mesh_edge, colour bits, base translation bits)`.
pub type BlockGeometryKey = (u64, bool, [u32; 4], [u64; 3]);

/// One drawable slice of a block definition's geometry.
///
/// The two pipeline modes put the segments in different places, so the chunk
/// carries whichever the mode produced:
///
/// * packed — `vertex_buffer` holds six copies of each segment, one per corner
///   of its quad, and `bind_group` selects the shared uniform pool;
/// * storage — the segments occupy a range in `bind_group`'s storage page,
///   one copy each, and `vertex_buffer` is `None`.
///
/// `vertex_count` is six per segment either way: in storage mode the shader
/// divides `vertex_index` by six to find its segment.
pub struct BlockGeometryChunk {
    pub vertex_buffer: Option<wgpu::Buffer>,
    pub vertex_count: u32,
    pub bind_group: std::sync::Arc<wgpu::BindGroup>,
    /// Device bytes this chunk holds. Recorded at build because in storage mode
    /// the buffer is owned by `bind_group` and cannot be measured from here.
    pub gpu_bytes: u64,
    first_vertex: u32,
    allocation: std::sync::Arc<super::gpu_pool::GpuAllocation>,
}

impl BlockWireGpu {
    /// Identity of the geometry this batch draws, comparable across pipeline
    /// modes.
    ///
    /// The range allocation distinguishes definitions sharing a page and is
    /// retained by every draw, so its identity survives cache eviction until
    /// the last draw releases the range.
    pub fn geometry_id(&self) -> (Option<&wgpu::Buffer>, usize) {
        (self.vertex_buffer.as_ref(), std::sync::Arc::as_ptr(&self.allocation) as usize)
    }

    pub fn from_wires(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        wires: &[&WireModel],
        depth_map: &rustc_hash::FxHashMap<u64, [f32; 2]>,
        color_override: Option<[f32; 4]>,
        target: BlockWireTarget<'_>,
        cache: Option<&mut BlockGeometryCache>,
    ) -> Vec<Self> {
        let items = BlockItem::from_copies(wires, None);
        Self::from_wires_slabbed(
            device,
            queue,
            &items,
            depth_map,
            color_override,
            target,
            cache,
        )
        .0
    }

    /// `from_wires`, also returning the slots each instance now occupies so an
    /// edit can later rewrite them in place. `items` are the block members in draw
    /// order: a record member takes its placement from its record and its geometry from
    /// the record's (styled) prototype wire, whose bits match its copy's.
    pub(crate) fn from_wires_slabbed<'a>(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        items: &[BlockItem<'a>],
        depth_map: &rustc_hash::FxHashMap<u64, [f32; 2]>,
        color_override: Option<[f32; 4]>,
        target: BlockWireTarget<'_>,
        cache: Option<&mut BlockGeometryCache>,
    ) -> (Vec<Self>, super::block_slab::BlockSlabs) {
        let BlockWireTarget { const_bgl, mode } = target;
        let mut temporary = BlockGeometryCache::default();
        let cache = cache.unwrap_or(&mut temporary);
        if cache.pool.is_none() {
            let _ = cache.transient(device, target);
        }
        let mut slabs = super::block_slab::BlockSlabs::new();
        let cap = super::gpu_budget::max_elements::<BlockWireInstance>(device);
        let groups = block_member_groups(items, color_override);

        let mut out = Vec::new();
        let mut live_keys: rustc_hash::FxHashSet<BlockGeometryKey> =
            rustc_hash::FxHashSet::default();
        // Geometry bytes actually sent to the device this call, so the storage
        // path's saving is visible rather than assumed.
        let mut uploaded_bytes = 0usize;
        let mut uploaded_segments = 0usize;
        // Definitions whose upload the device rejected, so they were not cached.
        let mut poisoned = 0usize;
        let errors_at_entry = super::gpu_errors_seen();
        let mut arena = InstanceArena::new(cap);
        let mut placed: Vec<PlacedGroup> = Vec::new();
        // Built this call; their writes reach the device only at the flush.
        let mut built: Vec<BlockGeometryKey> = Vec::new();
        'definitions: for (mesh_edge, group) in groups {
            if super::gpu_errors_seen() != errors_at_entry || super::gpu_device_lost() {
                break;
            }
            let Some(first) = group.first().copied() else {
                continue;
            };
            let source_wire = first.source_wire();
            let source: &WireModel = &source_wire;
            let Some(base) = source.render_instance else {
                continue;
            };
            let handles: Vec<Option<u64>> = group.iter().map(|member| member.handle).collect();
            let color = color_override.unwrap_or(source.color);
            let cache_key = (
                base.source_id,
                mesh_edge,
                color.map(f32::to_bits),
                base.translation.map(f64::to_bits),
            );
            live_keys.insert(cache_key);
            // Reuse this definition's geometry when it is already on the GPU.
            if let Some(chunks) = cache.entries.get(&cache_key).map(std::sync::Arc::clone)
            {
                let instances = block_instances(&group, base, mesh_edge, depth_map);
                placed.push(PlacedGroup {
                    source_id: base.source_id,
                    mesh_edge,
                    base: base.translation,
                    handles,
                    pieces: arena.place(&instances),
                    chunks: Some(chunks),
                    cache_key,
                });
                continue;
            }
            // A failed allocation still produces a `Buffer`; it is simply
            // invalid, and every later use of it reports again. Cached, it
            // freezes the viewport for the rest of the session because the key
            // keeps hitting and nothing ever rebuilds. Watch the device's error
            // count across the build and refuse to cache what it condemns.
            let errors_before = super::gpu_errors_seen();
            let (segments, mut constant) = emit_wire_native(source, 0, color, 0.0);
            if segments.is_empty() {
                // Nothing to draw, but the entities keep their slots for later.
                placed.push(PlacedGroup {
                    source_id: base.source_id,
                    mesh_edge,
                    base: base.translation,
                    handles,
                    pieces: Vec::new(),
                    chunks: None,
                    cache_key,
                });
                continue;
            }
            constant.draw_depth = 0.0;
            let records: Vec<BlockWireVertex> = segments
                .iter()
                .map(|segment| BlockWireVertex {
                    pos_a: segment.pos_a,
                    pos_a_low: segment.pos_a_low,
                    pos_b: segment.pos_b,
                    pos_b_low: segment.pos_b_low,
                    distances: [segment.distance_a, segment.distance_b],
                    taper_ratio: segment.taper_ratio,
                    piece_len: segment.piece[0],
                    phase_r: segment.piece[1],
                    phase_k: segment.phase_k,
                })
                .collect();
            let Some(pool) = cache.pool.as_mut() else {
                continue;
            };
            let mut pool = pool.lock().unwrap_or_else(|e| e.into_inner());
            let mut chunks = Vec::new();
            if mode.uses_storage() {
                let max_records = pool.max_records();
                if max_records == 0 {
                    report_block_not_drawn(source);
                    // Its instances keep slab slots that draw nothing, like an empty definition.
                    placed.push(PlacedGroup {
                        source_id: base.source_id,
                        mesh_edge,
                        base: base.translation,
                        handles,
                        pieces: Vec::new(),
                        chunks: None,
                        cache_key,
                    });
                    continue 'definitions;
                }
                let mut definition_slot = None;
                for records in records.chunks(max_records) {
                    let Some(allocation) = pool.allocate_with_uniform(device, const_bgl, records.len() as u32, definition_slot.as_ref()) else {
                        report_block_not_drawn(source);
                        // Its instances keep slab slots that draw nothing, like an empty definition.
                        placed.push(PlacedGroup {
                            source_id: base.source_id,
                            mesh_edge,
                            base: base.translation,
                            handles,
                            pieces: Vec::new(),
                            chunks: None,
                            cache_key,
                        });
                        continue 'definitions;
                    };
                    if definition_slot.is_none() {
                        allocation.write_uniform(0, bytemuck::bytes_of(&constant));
                        definition_slot = Some(std::sync::Arc::clone(&allocation));
                    }
                    allocation.write_storage(std::mem::size_of::<BlockWireVertex>() as u64, bytemuck::cast_slice(records));
                    chunks.push(BlockGeometryChunk {
                        vertex_buffer: None,
                        vertex_count: records.len() as u32 * 6,
                        first_vertex: allocation.base() * 6,
                        bind_group: std::sync::Arc::clone(allocation.bind_group()),
                        gpu_bytes: std::mem::size_of_val(records) as u64,
                        allocation,
                    });
                }
            } else {
                let Some(allocation) = pool.allocate(device, const_bgl, 0) else {
                    report_block_not_drawn(source);
                    // Its instances keep slab slots that draw nothing, like an empty definition.
                    placed.push(PlacedGroup {
                        source_id: base.source_id,
                        mesh_edge,
                        base: base.translation,
                        handles,
                        pieces: Vec::new(),
                        chunks: None,
                        cache_key,
                    });
                    continue 'definitions;
                };
                allocation.write_uniform(0, bytemuck::bytes_of(&constant));
                let max_records = super::gpu_budget::max_elements_grouped::<BlockWireVertex>(device, 6) / 6;
                for records in records.chunks(max_records) {
                    let mut vertices = Vec::with_capacity(records.len() * 6);
                    for record in records {
                        vertices.extend_from_slice(&[*record; 6]);
                    }
                    chunks.push(BlockGeometryChunk {
                        gpu_bytes: std::mem::size_of_val(vertices.as_slice()) as u64,
                        vertex_buffer: Some(super::gpu_upload::upload_buffer(
                            device, queue, "block_wire.vertices", &vertices, wgpu::BufferUsages::VERTEX,
                        )),
                        vertex_count: vertices.len() as u32,
                        first_vertex: 0,
                        bind_group: std::sync::Arc::clone(allocation.bind_group()),
                        allocation: std::sync::Arc::clone(&allocation),
                    });
                }
            }
            uploaded_segments += records.len();
            uploaded_bytes += records.len()
                * std::mem::size_of::<BlockWireVertex>()
                * if mode.uses_storage() { 1 } else { 6 };
            let chunks = std::sync::Arc::new(chunks);
            let built_clean = super::gpu_errors_seen() == errors_before;
            if built_clean {
                cache.entries.insert(cache_key, std::sync::Arc::clone(&chunks));
                built.push(cache_key);
            } else {
                // The frame owner permits one recovery build, then reports once.
                poisoned += 1;
                break;
            }
            let instances = block_instances(&group, base, mesh_edge, depth_map);
            placed.push(PlacedGroup {
                source_id: base.source_id,
                mesh_edge,
                base: base.translation,
                handles,
                pieces: arena.place(&instances),
                chunks: Some(chunks),
                cache_key,
            });
        }
        let buffers = arena.upload(device, queue);
        for group in placed {
            let pieces: Vec<(wgpu::Buffer, u64, u32)> = group
                .pieces
                .iter()
                .map(|&(buffer, first, count)| {
                    (
                        buffers[buffer].clone(),
                        u64::from(first) * std::mem::size_of::<BlockWireInstance>() as u64,
                        count,
                    )
                })
                .collect();
            for chunk in group.chunks.iter().flat_map(|chunks| chunks.iter()) {
                for (instance_buffer, instance_offset, instance_count) in &pieces {
                    out.push(BlockWireGpu {
                        vertex_buffer: chunk.vertex_buffer.clone(),
                        instance_buffer: instance_buffer.clone(),
                        instance_offset: *instance_offset,
                        vertex_count: chunk.vertex_count,
                        instance_count: *instance_count,
                        is_3d_mesh_edge: group.mesh_edge,
                        const_bind_group: std::sync::Arc::clone(&chunk.bind_group),
                        first_vertex: chunk.first_vertex,
                        const_offset: chunk.allocation.offsets[0],
                        allocation: std::sync::Arc::clone(&chunk.allocation),
                        cache_key: group.cache_key,
                    });
                }
            }
            let slab_pieces = if group.chunks.is_some() {
                pieces.into_iter().map(|(buffer, offset, _)| (buffer, offset)).collect()
            } else {
                Vec::new()
            };
            slabs.record_group(group.source_id, group.mesh_edge, group.base, slab_pieces, cap, &group.handles);
        }
        if let Some(pool) = &cache.pool {
            pool.lock().unwrap_or_else(|e| e.into_inner()).flush(queue);
        }
        let complete = super::gpu_errors_seen() == errors_at_entry && !super::gpu_device_lost();
        if !complete {
            // A write the device refused at the flush condemns what this call
            // built; the next frame rebuilds it instead of drawing it stale.
            for key in &built {
                cache.entries.remove(key);
            }
        }
        if let Some(frame_keys) = &mut cache.frame_keys {
            frame_keys.extend(live_keys.iter().copied());
            cache.frame_failed |= !complete;
        } else if complete {
            cache.retain(|key, _| live_keys.contains(key));
        }
        if crate::perf::enabled() && uploaded_segments > 0 {
            crate::perf_record!(
                "[perf] block-wire-geometry mode={} definitions={} segments={} bytes={} \
bytes_if_packed={} poisoned={}",
                if mode.uses_storage() { "storage" } else { "packed" },
                live_keys.len(),
                uploaded_segments,
                uploaded_bytes,
                uploaded_segments * std::mem::size_of::<BlockWireVertex>() * 6,
                poisoned,
            );
        }
        (out, slabs)
    }
}

fn report_block_not_drawn(source: &WireModel) {
    super::queue_draw_notice(format!(
        "Wire \"{}\" is not drawn: its geometry exceeds the device buffer limits.", source.name,
    ));
}

/// Placements and draw depths relative to the group's first instance.
fn block_instances(
    group: &[BlockMember<'_>],
    base: RenderInstance,
    mesh_edge: bool,
    depth_map: &rustc_hash::FxHashMap<u64, [f32; 2]>,
) -> Vec<BlockWireInstance> {
    group
        .iter()
        .map(|member| {
            block_instance_for(
                member.translation,
                base.translation,
                member.handle,
                member.wire,
                mesh_edge,
                depth_map,
            )
        })
        .collect()
}

/// One placement relative to a group's base translation. The full upload and
/// the in-place slab patch both call this, so they write the same bits.
pub(super) fn block_instance(
    translation: [f64; 3],
    base: [f64; 3],
    wire: &WireModel,
    mesh_edge: bool,
    depth_map: &rustc_hash::FxHashMap<u64, [f32; 2]>,
) -> BlockWireInstance {
    block_instance_for(
        translation,
        base,
        fast_parse_u64(&wire.name),
        wire,
        mesh_edge,
        depth_map,
    )
}

/// `block_instance` for an instance whose owning entity handle is already known.
fn block_instance_for(
    translation: [f64; 3],
    base: [f64; 3],
    handle: Option<u64>,
    wire: &WireModel,
    mesh_edge: bool,
    depth_map: &rustc_hash::FxHashMap<u64, [f32; 2]>,
) -> BlockWireInstance {
    let delta = [
        translation[0] - base[0],
        translation[1] - base[1],
        translation[2] - base[2],
    ];
    let high = delta.map(|value| value as f32);
    BlockWireInstance {
        translation: high,
        translation_low: [
            (delta[0] - high[0] as f64) as f32,
            (delta[1] - high[1] as f64) as f32,
            (delta[2] - high[2] as f64) as f32,
        ],
        depth: [
            if mesh_edge {
                0.0
            } else {
                draw_depth_of(handle, wire, depth_map)
            },
            0.0,
        ],
    }
}

/// One definition group of a block upload, held until the upload's shared
/// instance buffers exist. `chunks` is `None` for a definition with no
/// segments: it draws nothing but keeps its slab slots.
struct PlacedGroup {
    source_id: u64,
    mesh_edge: bool,
    base: [f64; 3],
    handles: Vec<Option<u64>>,
    /// `(arena buffer, first instance, count)` per piece of at most `cap`.
    pieces: Vec<(usize, u32, u32)>,
    chunks: Option<std::sync::Arc<Vec<BlockGeometryChunk>>>,
    cache_key: BlockGeometryKey,
}

/// Every definition's placements of one upload, packed into buffers of at most
/// `cap` instances. A buffer per definition cost an allocation and a staged
/// write per definition on every viewport (3,873 of each per slot on a heavy
/// layout, about 50 µs apiece on DX12).
struct InstanceArena {
    cap: usize,
    buffers: Vec<Vec<BlockWireInstance>>,
}

impl InstanceArena {
    fn new(cap: usize) -> Self {
        Self { cap: cap.max(1), buffers: Vec::new() }
    }

    /// Places `instances` in pieces of at most `cap`, each wholly inside one
    /// buffer, so slot `i` of the group is piece `i / cap`, index `i % cap`.
    fn place(&mut self, instances: &[BlockWireInstance]) -> Vec<(usize, u32, u32)> {
        instances
            .chunks(self.cap)
            .map(|piece| {
                if self.buffers.last().is_none_or(|buffer| buffer.len() + piece.len() > self.cap) {
                    self.buffers.push(Vec::new());
                }
                let index = self.buffers.len() - 1;
                let first = self.buffers[index].len() as u32;
                self.buffers[index].extend_from_slice(piece);
                (index, first, piece.len() as u32)
            })
            .collect()
    }

    fn upload(self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<wgpu::Buffer> {
        self.buffers
            .iter()
            .map(|data| instance_buffer(device, queue, "block_wire.instances", data))
            .collect()
    }
}

/// Upload one constant chunk; its instances use chunk-local wire IDs.
fn build_const_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bgl: &wgpu::BindGroupLayout,
    consts: &[WireConst],
) -> std::sync::Arc<wgpu::BindGroup> {
    // wgpu rejects zero-sized buffers; pad with one zeroed record when empty.
    let one = [<WireConst as bytemuck::Zeroable>::zeroed()];
    let data: &[WireConst] = if consts.is_empty() { &one } else { consts };
    let buf = super::gpu_upload::upload_buffer(
        device,
        queue,
        "wire_const.buf",
        data,
        wgpu::BufferUsages::STORAGE,
    );
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("wire_const.bg"),
        layout: bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buf.as_entire_binding(),
        }],
    });
    std::sync::Arc::new(bg)
}

impl WireGpu {
    fn upload_native(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        const_bgl: &wgpu::BindGroupLayout,
        mut instances: Vec<WireInstance>,
        consts: &[WireConst],
        mesh_edge: bool,
        label: &str,
    ) -> Vec<Self> {
        let max_consts = super::gpu_budget::max_storage_elements::<WireConst>(device);
        let max_instances = super::gpu_budget::max_elements::<WireInstance>(device);
        let mut out = Vec::new();
        let mut remaining = instances.as_mut_slice();
        for (group, constants) in consts.chunks(max_consts).enumerate() {
            let base = group * max_consts;
            let count =
                remaining.partition_point(|item| (item.wire_id as usize) < base + constants.len());
            let (items, rest) = remaining.split_at_mut(count);
            remaining = rest;
            if items.is_empty() {
                continue;
            }
            for item in items.iter_mut() {
                item.wire_id -= base as u32;
            }
            debug_assert!(items
                .iter()
                .all(|item| (item.wire_id as usize) < constants.len()));
            let bind_group = build_const_bind_group(device, queue, const_bgl, constants);
            for chunk in items.chunks(max_instances) {
                out.push(Self {
                    instance_buffer: instance_buffer(device, queue, label, chunk),
                    first_instance: 0,
                    instance_count: chunk.len() as u32,
                    is_3d_mesh_edge: mesh_edge,
                    const_bind_group: Some(bind_group.clone()),
                });
            }
        }
        out
    }

    /// Build a small selection/hover overlay from borrowed resident wires while
    /// overriding their colour. Avoids deep-cloning every point/text/fill array
    /// of a large selected polyline or block before packing the overlay.
    pub fn from_highlight_refs(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        wires: &[&WireModel],
        color: [f32; 4],
        depth_map: &rustc_hash::FxHashMap<u64, [f32; 2]>,
        const_bgl: Option<&wgpu::BindGroupLayout>,
    ) -> Vec<Self> {
        if let Some(const_bgl) = const_bgl {
            use crate::par::prelude::*;
            let per: Vec<(Vec<WireInstance>, WireConst)> = wires
                .par_iter()
                .enumerate()
                .map(|(idx, &wire)| {
                    emit_wire_native(wire, idx as u32, color, wire_draw_depth(wire, depth_map))
                })
                .collect();
            let mut instances =
                Vec::with_capacity(per.iter().map(|(items, _)| items.len()).sum());
            let mut consts = Vec::with_capacity(per.len());
            for (mut items, constant) in per {
                instances.append(&mut items);
                consts.push(constant);
            }
            if instances.is_empty() {
                return Vec::new();
            }
            return Self::upload_native(
                device,
                queue,
                const_bgl,
                instances,
                &consts,
                false,
                "wire.highlight.ibuf",
            );
        }

        let _ = const_bgl;
        let max_packed_instances = super::gpu_budget::max_elements::<PackedWireInstance>(device);
        use crate::par::prelude::*;
        let per: Vec<Vec<PackedWireInstance>> = wires
            .par_iter()
            .map(|wire| {
                emit_wire_packed(wire, color, wire_draw_depth(wire, depth_map))
            })
            .collect();
        let mut instances = Vec::with_capacity(per.iter().map(Vec::len).sum());
        for mut items in per {
            instances.append(&mut items);
        }
        instances
            .chunks(max_packed_instances)
            .map(|chunk| Self {
                instance_buffer: instance_buffer(
                    device,
                    queue,
                    "wire.highlight.compat.ibuf",
                    chunk,
                ),
                first_instance: 0,
                instance_count: chunk.len() as u32,
                is_3d_mesh_edge: false,
                const_bind_group: None,
            })
            .collect()
    }

    /// Upload borrowed wires when a partition exceeds the arena budget.
    pub fn from_run_refs(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        wires: &[&WireModel],
        depth_map: &rustc_hash::FxHashMap<u64, [f32; 2]>,
        mesh_edge: bool,
        const_bgl: Option<&wgpu::BindGroupLayout>,
    ) -> Vec<Self> {
        let Some(const_bgl) = const_bgl else {
            let max_instances = super::gpu_budget::max_elements::<PackedWireInstance>(device);
            use crate::par::prelude::*;
            let per: Vec<Vec<PackedWireInstance>> = wires
                .par_iter()
                .map(|&wire| {
                    let depth = if mesh_edge {
                        0.0
                    } else {
                        wire_draw_depth(wire, depth_map)
                    };
                    emit_wire_packed(wire, wire.color, depth)
                })
                .collect();
            let mut instances =
                Vec::with_capacity(per.iter().map(Vec::len).sum());
            for mut items in per {
                instances.append(&mut items);
            }
            return instances
                .chunks(max_instances)
                .map(|chunk| Self {
                    instance_buffer: instance_buffer(
                        device,
                        queue,
                        "wire.run.hybrid.compat.ibuf",
                        chunk,
                    ),
                    first_instance: 0,
                    instance_count: chunk.len() as u32,
                    is_3d_mesh_edge: mesh_edge,
                    const_bind_group: None,
                })
                .collect();
        };
        use crate::par::prelude::*;
        let per: Vec<(Vec<WireInstance>, WireConst)> = wires
            .par_iter()
            .enumerate()
            .map(|(idx, &wire)| {
                let depth = if mesh_edge {
                    0.0
                } else {
                    wire_draw_depth(wire, depth_map)
                };
                emit_wire_native(wire, idx as u32, wire.color, depth)
            })
            .collect();
        let mut instances: Vec<WireInstance> =
            Vec::with_capacity(per.iter().map(|(items, _)| items.len()).sum());
        let mut consts = Vec::with_capacity(per.len());
        for (mut items, constant) in per {
            instances.append(&mut items);
            consts.push(constant);
        }
        if instances.is_empty() {
            return Vec::new();
        }
        Self::upload_native(
            device,
            queue,
            const_bgl,
            instances,
            &consts,
            mesh_edge,
            "wire.run.hybrid.ibuf",
        )
    }

    /// Upload a run of wires in submission order, within the buffer budget.
    ///
    /// Unlike [`from_batch`], instance order is **guaranteed** to follow wire
    /// order (parallel `collect` is index-ordered; the flatten is sequential).
    /// The main wire pass depends on that — depth-biased overlap *and* alpha
    /// blending both resolve in submission order, so a reorder would change the
    /// image for transparent / coincident wires.
    pub fn from_run(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        wires: &[WireModel],
        depth_map: &rustc_hash::FxHashMap<u64, [f32; 2]>,
        mesh_edge: bool,
        const_bgl: Option<&wgpu::BindGroupLayout>,
    ) -> Vec<Self> {
        if let Some(const_bgl) = const_bgl {
            use crate::par::prelude::*;
            // Indexed collection preserves transparent and coincident wire order.
            let per: Vec<(Vec<WireInstance>, WireConst)> = wires
                .par_iter()
                .enumerate()
                .map(|(idx, w)| {
                    // 3D mesh outline edges are real geometry occluded by true
                    // depth — they must NOT take the draw-order z-bias (which
                    // pulls 2D wires toward the camera), or the hidden edges of a
                    // small / distant mesh peek through its own shaded fill.
                    let dd = if mesh_edge { 0.0 } else { wire_draw_depth(w, depth_map) };
                    emit_wire_native(w, idx as u32, w.color, dd)
                })
                .collect();
            let mut instances: Vec<WireInstance> =
                Vec::with_capacity(per.iter().map(|(v, _)| v.len()).sum());
            let mut consts: Vec<WireConst> = Vec::with_capacity(per.len());
            for (mut v, c) in per {
                instances.append(&mut v);
                consts.push(c);
            }
            if instances.is_empty() {
                return vec![];
            }
            return Self::upload_native(
                device,
                queue,
                const_bgl,
                instances,
                &consts,
                mesh_edge,
                "wire.run.ibuf",
            );
        }

        let _ = const_bgl;
        let max_packed_instances = super::gpu_budget::max_elements::<PackedWireInstance>(device);
        let per: Vec<Vec<PackedWireInstance>> = wires
            .iter()
            .map(|w| {
                let dd = if mesh_edge { 0.0 } else { wire_draw_depth(w, depth_map) };
                emit_wire_packed(w, w.color, dd)
            })
            .collect();
        let mut instances: Vec<PackedWireInstance> =
            Vec::with_capacity(per.iter().map(Vec::len).sum());
        for mut v in per {
            instances.append(&mut v);
        }
        if instances.is_empty() {
            return vec![];
        }
        instances
            .chunks(max_packed_instances)
            .map(|chunk| {
                let buf = instance_buffer(device, queue, "wire.run.compat.ibuf", chunk);
                Self {
                    instance_buffer: buf,
                    first_instance: 0,
                    instance_count: chunk.len() as u32,
                    is_3d_mesh_edge: mesh_edge,
                    const_bind_group: None,
                }
            })
            .collect()
    }

    /// Upload wires in chunks that retain each wire’s color and pattern.
    pub fn from_batch(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        wires: &[WireModel],
        depth_map: &rustc_hash::FxHashMap<u64, [f32; 2]>,
        const_bgl: Option<&wgpu::BindGroupLayout>,
    ) -> Vec<Self> {
        let total_segs: usize = wires.iter().map(|w| w.points.len().saturating_sub(1)).sum();
        if total_segs == 0 {
            return vec![];
        }
        if let Some(const_bgl) = const_bgl {
            use crate::par::prelude::*;
            // `block_cache` groups wires by style upstream; order within a batch
            // doesn't affect correctness, but indexed `collect` gives each wire a
            // stable `wire_id` into the shared WireConst buffer.
            let per: Vec<(Vec<WireInstance>, WireConst)> = wires
                .par_iter()
                .enumerate()
                .map(|(idx, w)| {
                    emit_wire_native(w, idx as u32, w.color, wire_draw_depth(w, depth_map))
                })
                .collect();
            let mut instances: Vec<WireInstance> =
                Vec::with_capacity(per.iter().map(|(v, _)| v.len()).sum());
            let mut consts: Vec<WireConst> = Vec::with_capacity(per.len());
            for (mut v, c) in per {
                instances.append(&mut v);
                consts.push(c);
            }
            if instances.is_empty() {
                return vec![];
            }
            return Self::upload_native(
                device,
                queue,
                const_bgl,
                instances,
                &consts,
                false,
                "wire.batch.ibuf",
            );
        }

        let _ = const_bgl;
        let max_packed_instances = super::gpu_budget::max_elements::<PackedWireInstance>(device);
        let instances: Vec<PackedWireInstance> = wires
            .iter()
            .flat_map(|w| emit_wire_packed(w, w.color, wire_draw_depth(w, depth_map)))
            .collect();
        if instances.is_empty() {
            return vec![];
        }
        instances
            .chunks(max_packed_instances)
            .enumerate()
            .map(|(i, chunk)| {
                let label = format!("wire.batch.compat.ibuf.{i}");
                let instance_buffer = instance_buffer(device, queue, &label, chunk);
                Self {
                    instance_buffer,
                    first_instance: 0,
                    instance_count: chunk.len() as u32,
                    is_3d_mesh_edge: false,
                    const_bind_group: None,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod instance_arena_tests {
    use super::{BlockWireInstance, InstanceArena};

    fn instances(tag: f32, count: usize) -> Vec<BlockWireInstance> {
        (0..count)
            .map(|index| BlockWireInstance {
                translation: [tag, index as f32, 0.0],
                translation_low: [0.0; 3],
                depth: [0.0; 2],
            })
            .collect()
    }

    /// Slot `i` of a group is piece `i / cap` at index `i % cap`, every piece
    /// sits wholly in one buffer, and each placement lands where it says.
    #[test]
    fn groups_pack_into_shared_buffers_by_cap_sized_pieces() {
        let mut arena = InstanceArena::new(3);
        let a = arena.place(&instances(1.0, 2));
        let b = arena.place(&instances(2.0, 7));
        let c = arena.place(&instances(3.0, 1));
        assert_eq!(a, vec![(0, 0, 2)]);
        assert_eq!(b, vec![(1, 0, 3), (2, 0, 3), (3, 0, 1)]);
        assert_eq!(c, vec![(3, 1, 1)]);
        for (tag, pieces) in [(2.0, &b), (3.0, &c)] {
            for (piece, &(buffer, first, count)) in pieces.iter().enumerate() {
                for index in 0..count as usize {
                    let value = arena.buffers[buffer][first as usize + index];
                    assert_eq!(value.translation, [tag, (piece * 3 + index) as f32, 0.0]);
                }
            }
        }
        assert!(arena.buffers.iter().all(|buffer| buffer.len() <= 3));
    }
}

#[cfg(test)]
mod block_wire_storage_tests {
    use super::BlockWireVertex;

    fn module(source: &str) -> naga::Module {
        naga::front::wgsl::parse_str(source).expect("shader parses")
    }

    fn validate(module: &naga::Module) -> naga::valid::ModuleInfo {
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(module)
        .expect("shader validates")
    }

    /// A layout mismatch here is invisible until a block draws as garbage on a
    /// real device, so the stride is checked against the Rust record instead.
    #[test]
    fn segment_struct_matches_the_rust_record() {
        let module = module(draw_order_shader!("block_wire_storage.wgsl"));
        validate(&module);
        let mut layouter = naga::proc::Layouter::default();
        layouter
            .update(module.to_ctx())
            .expect("layouts are computable");
        let (handle, _) = module
            .types
            .iter()
            .find(|(_, ty)| ty.name.as_deref() == Some("Segment"))
            .expect("Segment is declared");
        assert_eq!(
            layouter[handle].size as usize,
            std::mem::size_of::<BlockWireVertex>(),
            "WGSL Segment and Rust BlockWireVertex must agree byte for byte; \
             a vec3 member would pad to 16 and break this",
        );
        assert_eq!(layouter[handle].alignment * 1u32, 4);
    }

    /// The per-wire `WireConst` record that the storage wire shader and the two
    /// block shaders read must match `WireConst` byte for byte, A-type split included.
    #[test]
    fn wire_const_struct_matches_the_rust_record_in_every_shader_that_reads_it() {
        for source in [
            draw_order_shader!("wire_indexed.wgsl"),
            draw_order_shader!("block_wire.wgsl"),
            draw_order_shader!("block_wire_storage.wgsl"),
        ] {
            let module = module(source);
            validate(&module);
            let mut layouter = naga::proc::Layouter::default();
            layouter
                .update(module.to_ctx())
                .expect("layouts are computable");
            let (handle, _) = module
                .types
                .iter()
                .find(|(_, ty)| ty.name.as_deref() == Some("WireConst"))
                .expect("WireConst is declared");
            assert_eq!(
                layouter[handle].size as usize,
                std::mem::size_of::<crate::scene::pipeline::wire_gpu::WireConst>(),
                "WGSL WireConst and Rust WireConst must agree byte for byte"
            );
            let naga::TypeInner::Struct { members, .. } = &module.types[handle].inner else {
                panic!("WireConst is a struct");
            };
            let offset = |name: &str| {
                members
                    .iter()
                    .find(|m| m.name.as_deref() == Some(name))
                    .unwrap_or_else(|| panic!("WireConst has {name}"))
                    .offset as usize
            };
            assert_eq!(
                offset("align_whole"),
                std::mem::offset_of!(crate::scene::pipeline::wire_gpu::WireConst, align_whole)
            );
            assert_eq!(
                offset("align_rest"),
                std::mem::offset_of!(crate::scene::pipeline::wire_gpu::WireConst, align_rest)
            );
        }
    }

    /// The two shaders must stay interchangeable: same entry points, same
    /// fragment behaviour. Only the geometry source differs.
    #[test]
    fn both_block_wire_shaders_expose_the_same_entry_points() {
        let packed = module(draw_order_shader!("block_wire.wgsl"));
        let storage = module(draw_order_shader!("block_wire_storage.wgsl"));
        validate(&packed);
        let names = |m: &naga::Module| {
            let mut n: Vec<String> = m.entry_points.iter().map(|e| e.name.clone()).collect();
            n.sort();
            n
        };
        assert_eq!(names(&packed), names(&storage));
    }

    #[test]
    fn both_block_wire_shaders_honor_fixed_screen_width() {
        for source in [
            draw_order_shader!("block_wire.wgsl"),
            draw_order_shader!("block_wire_storage.wgsl"),
        ] {
            assert!(source.contains("if world_hw < 0.0"));
            assert!(source.contains(
                "resolve_hw(0.0, wire_const.world_half_width, wire_const.half_width)"
            ));
        }
    }

    /// The four wire shaders read the viewport phase where `Uniforms` writes it
    /// (R1-012), so the padding block in each shader must land exactly there.
    #[test]
    fn the_wire_shaders_read_the_viewport_phase_where_uniforms_writes_it() {
        use crate::scene::pipeline::uniforms::Uniforms;
        let want_inv = std::mem::offset_of!(Uniforms, inv_lambda) as u32;
        let want_step = std::mem::offset_of!(Uniforms, frac_step) as u32;
        for source in [
            draw_order_shader!("wire.wgsl"),
            draw_order_shader!("wire_indexed.wgsl"),
            draw_order_shader!("block_wire.wgsl"),
            draw_order_shader!("block_wire_storage.wgsl"),
        ] {
            let parsed = module(source);
            let (_, ty) = parsed
                .types
                .iter()
                .find(|(_, ty)| ty.name.as_deref() == Some("Uniforms"))
                .expect("Uniforms is declared");
            let naga::TypeInner::Struct { members, .. } = &ty.inner else {
                panic!("Uniforms is a struct");
            };
            let offset = |name: &str| {
                members
                    .iter()
                    .find(|m| m.name.as_deref() == Some(name))
                    .unwrap_or_else(|| panic!("{name} is declared"))
                    .offset
            };
            assert_eq!(offset("inv_lambda"), want_inv);
            assert_eq!(offset("frac_step"), want_step);
        }
    }

    #[test]
    fn wire_shader_validates_with_naga() {
        let source = draw_order_shader!("wire.wgsl");
        let module = naga::front::wgsl::parse_str(source).expect("wire.wgsl parses cleanly");
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .expect("wire.wgsl validates cleanly with naga");
    }

    #[test]
    fn wire_indexed_shader_validates_with_naga() {
        let source = draw_order_shader!("wire_indexed.wgsl");
        let module = naga::front::wgsl::parse_str(source).expect("wire_indexed.wgsl parses cleanly");
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .expect("wire_indexed.wgsl validates cleanly with naga");
    }
}

/// The end dash of a per-wire "A"-type line (R1-013). The shader evaluates
/// `aligned_end_dash` (wire.wgsl) from the pattern it draws with; the rule is
/// mirrored here in f64 so its scale behaviour is checked without a device.
#[cfg(test)]
mod aligned_dash_tests {
    use super::*;

    fn end_dash(total: f64, a: f64, pat_len: f64) -> f64 {
        if total <= pat_len {
            return total;
        }
        let q = (total - a) / pat_len;
        let mut k = (q + 0.5).floor().max(1.0);
        let mut d = (q - k) * pat_len * 0.5 + a;
        if d <= 1e-4 {
            k = (k - 1.0).max(0.0);
            d = (q - k) * pat_len * 0.5 + a;
        }
        d.clamp(1e-4, total * 0.5)
    }

    fn dashed(dash: f32, gap: f32, total: f32) -> WireModel {
        let mut wire = WireModel::solid(
            "1".into(),
            vec![[0.0, 0.0, 0.0], [total, 0.0, 0.0]],
            [1.0; 4],
            false,
        );
        wire.pattern = [dash, -gap, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        wire.pattern_length = dash + gap;
        wire
    }

    /// Scaling the pattern by s scales the end dash the same way: the answer at
    /// scale s is s times the unscaled answer for total / s. The interior holds
    /// whole periods at both scales (R1-013).
    #[test]
    fn the_end_dash_follows_the_pattern_at_scale_1_and_4() {
        let (a, p) = (0.5_f64, 0.75_f64);
        for total in [10.0_f64, 37.3, 100.0, 1234.5] {
            for s in [1.0_f64, 4.0] {
                let scaled = end_dash(total, a * s, p * s);
                let expected = s * end_dash(total / s, a, p);
                assert!(
                    (scaled - expected).abs() < 1e-9,
                    "total={total} scale={s}: {scaled} vs {expected}"
                );
                let periods = (total - 2.0 * scaled + a * s) / (p * s);
                assert!(
                    (periods - periods.round()).abs() < 1e-6,
                    "total={total} scale={s}: {periods} periods"
                );
            }
        }
    }

    /// A per-wire line uploads a zero end dash and its own total at every
    /// linetype scale, so the shader can derive the end dash from the scaled
    /// pattern. A shared MLINE end dash still uploads as it is.
    #[test]
    fn a_per_wire_line_uploads_a_zero_end_dash_and_an_mline_keeps_its_shared_one() {
        for s in [1.0_f32, 4.0] {
            let wire = dashed(0.5 * s, 0.25 * s, 37.3);
            let (dists, align) = wire_distances(&wire);
            let (align_end, align_total) = (align.end, align.total);
            assert_eq!(align_end, 0.0, "scale {s}: the shader derives the end dash");
            assert_eq!(align_total, 37.3, "scale {s}: the wire's own length");
            assert_eq!(dists.len(), 2);
        }
        let mut shared = dashed(0.5, 0.25, 37.3);
        shared.dash_align_end = Some(0.5);
        let (_, align) = wire_distances(&shared);
        let (align_end, align_total) = (align.end, align.total);
        assert_eq!(
            align_end, 0.5,
            "the MLINE end dash is the caller's shared value"
        );
        assert_eq!(align_total, 37.3);
    }

    /// R1-013 at scale 2: a [5, -5] wire of length 103 emits its own total with a
    /// zero end dash on both emission paths, so the shader's end dash at scale 2
    /// leaves the interior on whole periods with equal gaps at both ends.
    #[test]
    fn a_five_five_wire_at_scale_two_has_equal_end_gaps_on_whole_periods() {
        let s = 2.0_f64;
        let wire = dashed(5.0, 5.0, 103.0);
        let packed = emit_wire_packed(&wire, wire.color, 0.0);
        let (_, native) = emit_wire_native(&wire, 0, wire.color, 0.0);
        for (align_total, align_end) in [
            (packed[0].align_total, packed[0].align_end),
            (native.align_total, native.align_end),
        ] {
            assert_eq!(align_total, 103.0, "the wire's own total");
            assert_eq!(
                align_end, 0.0,
                "the shader derives the end dash at this scale"
            );
            let end = end_dash(103.0, 5.0 * s, 10.0 * s);
            assert!(end > 0.0 && end <= 103.0 * 0.5, "end dash {end}");
            let periods = (103.0 - 2.0 * end + 5.0 * s) / (10.0 * s);
            assert!(
                (periods - periods.round()).abs() < 1e-6,
                "scale {s}: {periods} whole periods expected"
            );
        }
    }
}

/// Pattern-phase checks through the real emitters (R1-012): each piece's own
/// phase origin must equal the f64 pattern distance where it starts, on both the
/// packed and the storage path, and no piece may exceed the piece limit.
#[cfg(test)]
mod piece_phase_tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    struct Piece {
        start: [f64; 3],
        piece_len: f32,
        phase_r: f32,
        phase_k: u32,
    }

    fn double(high: [f32; 3], low: [f32; 3]) -> [f64; 3] {
        [0, 1, 2].map(|c| f64::from(high[c]) + f64::from(low[c]))
    }

    fn packed_pieces(wire: &WireModel) -> Vec<Piece> {
        emit_wire_packed(wire, wire.color, 0.0)
            .iter()
            .map(|i| Piece {
                start: double(i.pos_a, i.pos_a_low),
                piece_len: i.piece[0],
                phase_r: i.piece[1],
                phase_k: i.phase[0],
            })
            .collect()
    }

    fn native_pieces(wire: &WireModel) -> Vec<Piece> {
        emit_wire_native(wire, 0, wire.color, 0.0)
            .0
            .iter()
            .map(|i| Piece {
                start: double(i.pos_a, i.pos_a_low),
                piece_len: i.piece[0],
                phase_r: i.piece[1],
                phase_k: i.phase_k,
            })
            .collect()
    }

    /// A dash of 0.003 and a gap of 0.002, so the period is 0.005; read from the start.
    fn dashed_from_start(points: Vec<[f32; 3]>) -> WireModel {
        let mut wire = WireModel::solid("1".into(), points, [1.0; 4], false);
        wire.pattern = [0.003, -0.002, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        wire.pattern_length = 0.005;
        wire.dash_from_start = true;
        wire
    }

    /// Ten 1,000-unit legs, each turning by 0.3 rad: 10,000 units of arc.
    fn zigzag_polyline() -> Vec<[f32; 3]> {
        let mut points = vec![[0.0_f32, 0.0, 0.0]];
        let (mut x, mut y, mut heading) = (0.0_f64, 0.0_f64, 0.0_f64);
        for _ in 0..10 {
            heading += 0.3;
            x += 1000.0 * heading.cos();
            y += 1000.0 * heading.sin();
            points.push([x as f32, y as f32, 0.0]);
        }
        points
    }

    /// Arc length from the first point of `points` to `point`, which lies on it.
    fn arc_at(points: &[[f64; 3]], point: [f64; 3]) -> f64 {
        let mut cumulative = 0.0;
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            let rel = [point[0] - a[0], point[1] - a[1], point[2] - a[2]];
            let t = (rel[0] * d[0] + rel[1] * d[1] + rel[2] * d[2]) / (len * len);
            let off = [rel[0] - t * d[0], rel[1] - t * d[1], rel[2] - t * d[2]];
            let perp = (off[0] * off[0] + off[1] * off[1] + off[2] * off[2]).sqrt();
            if perp < 1e-6 && (-1e-9..=1.0 + 1e-9).contains(&t) {
                return cumulative + t * len;
            }
            cumulative += len;
        }
        panic!("{point:?} is not on the polyline");
    }

    fn phase_of(piece: &Piece, period: f64) -> f64 {
        f64::from(piece.phase_k) * period + f64::from(piece.phase_r)
    }

    /// Every piece starts at its f64 arc length (mod the period, whole periods
    /// included) and is no longer than the piece limit.
    fn check_against_arc(wire: &WireModel, pieces: &[Piece]) {
        let period = f64::from(wire.pattern_length);
        let limit = period * PIECE_MAX_PERIODS;
        let points: Vec<[f64; 3]> = wire.points.iter().map(|p| p.map(f64::from)).collect();
        for piece in pieces {
            assert!(
                f64::from(piece.piece_len) <= limit * (1.0 + 1e-6),
                "a piece of {} exceeds the limit {limit}",
                piece.piece_len
            );
            let arc = arc_at(&points, piece.start);
            let phase = phase_of(piece, period);
            assert!(
                (phase - arc).abs() < 1e-9,
                "a piece at arc {arc} has phase origin {phase}"
            );
        }
    }

    #[test]
    fn a_ten_thousand_unit_polyline_pieces_carry_their_f64_arc_length_phase() {
        let wire = dashed_from_start(zigzag_polyline());
        let packed = packed_pieces(&wire);
        let native = native_pieces(&wire);
        assert_eq!(packed, native, "both emission paths split and phase alike");
        check_against_arc(&wire, &native);
        check_against_arc(&wire, &packed);
        // Each 1,000-unit leg is 1000 / (P * 2^14) = 12.2 limits, so 13 pieces.
        let limit = f64::from(wire.pattern_length) * PIECE_MAX_PERIODS;
        assert_eq!(native.len(), 10 * (1000.0_f64 / limit).ceil() as usize);
    }

    #[test]
    fn a_ten_thousand_unit_line_splits_into_equal_pieces_with_continuous_phase() {
        let wire = dashed_from_start(vec![[0.0, 0.0, 0.0], [10_000.0, 0.0, 0.0]]);
        let period = f64::from(wire.pattern_length);
        let limit = period * PIECE_MAX_PERIODS;
        let count = (10_000.0 / limit).ceil() as usize;
        let step = 10_000.0 / count as f64;
        for pieces in [native_pieces(&wire), packed_pieces(&wire)] {
            assert_eq!(pieces.len(), count, "pieces of at most {limit}");
            check_against_arc(&wire, &pieces);
            for (j, piece) in pieces.iter().enumerate() {
                let start = phase_of(piece, period);
                assert!(
                    (start - j as f64 * step).abs() < 1e-9,
                    "piece {j} starts at {start}"
                );
                // The piece's own f32 length meets the next piece's start to f32 precision.
                let end = start + f64::from(piece.piece_len);
                assert!(
                    (end - (j + 1) as f64 * step).abs() < 1e-5,
                    "piece {j} ends at {end}"
                );
            }
        }
    }

    /// A band's joint miters belong to the segment's own ends only: an interior
    /// cut of a split segment is flat, so pieces meet without a gap or an overlap.
    #[test]
    fn an_interior_cut_of_a_split_band_is_flat_and_the_ends_keep_their_miters() {
        let mut wire = dashed_from_start(vec![
            [0.0, 0.0, 0.0],
            [1000.0, 0.0, 0.0],
            [1000.0, 1000.0, 0.0],
        ]);
        wire.world_width = 2.0;
        let normal = marker_metadata(&wire).2;
        let miters = band_miters(&wire, normal);
        assert!(miters[0][1].abs() > 0.0, "a 90 degree joint has a miter");
        let pieces = emit_wire_packed(&wire, wire.color, 0.0);
        let per_leg =
            (1000.0_f64 / (f64::from(wire.pattern_length) * PIECE_MAX_PERIODS)).ceil() as usize;
        assert_eq!(pieces.len(), 2 * per_leg);
        let leg0 = &pieces[..per_leg];
        let leg1 = &pieces[per_leg..];
        assert_eq!(
            leg0[0].marker_origin_high[3], miters[0][0],
            "leg 0 keeps its A miter"
        );
        assert_eq!(
            leg0[per_leg - 1].marker_origin_low[3],
            miters[0][1],
            "leg 0 keeps its joint miter"
        );
        assert_eq!(
            leg1[0].marker_origin_high[3], miters[1][0],
            "leg 1 keeps its joint miter"
        );
        assert_eq!(
            leg1[per_leg - 1].marker_origin_low[3],
            miters[1][1],
            "leg 1 keeps its B miter"
        );
        for piece in leg0.iter().chain(leg1.iter()) {
            let interior_a = piece.pos_a != leg0[0].pos_a && piece.pos_a != leg1[0].pos_a;
            let interior_b =
                piece.pos_b != leg0[per_leg - 1].pos_b && piece.pos_b != leg1[per_leg - 1].pos_b;
            if interior_a {
                assert_eq!(
                    piece.marker_origin_high[3], 0.0,
                    "an interior A end is flat"
                );
            }
            if interior_b {
                assert_eq!(piece.marker_origin_low[3], 0.0, "an interior B end is flat");
            }
        }
    }
}

/// The A-type split of a wire's total (R1-013 far end), and the piece cap of a
/// very long wire (R1-012): at most `PIECE_MAX_COUNT` pieces, reported once.
#[cfg(test)]
mod align_split_tests {
    use super::*;

    /// A straight aligned wire of `total` units: a dash, then a gap.
    fn aligned_line(total: f32, dash: f32, gap: f32) -> WireModel {
        let mut wire = WireModel::solid(
            "1".into(),
            vec![[0.0, 0.0, 0.0], [total, 0.0, 0.0]],
            [1.0; 4],
            false,
        );
        wire.pattern = [dash, -gap, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        wire.pattern_length = dash + gap;
        wire
    }

    fn is_precision_notice(notice: &str) -> bool {
        notice.starts_with("Linetype dash precision")
    }

    #[test]
    fn the_split_total_recovers_the_length_in_f64_and_reaches_both_emitters() {
        let wire = aligned_line(10_000.0, 0.003, 0.002);
        let (_, align) = wire_distances(&wire);
        let period = f64::from(wire.pattern_length);
        assert!(align.total > 0.0, "an aligned wire has a total");
        assert!(
            f64::from(align.rest) >= 0.0 && f64::from(align.rest) < period,
            "rest {} lies in one period {period}",
            align.rest
        );
        let back = f64::from(align.whole) * period + f64::from(align.rest);
        assert!(
            (back - 10_000.0).abs() < 1e-6,
            "whole {} rest {}: {back}",
            align.whole,
            align.rest
        );
        let (_, native) = emit_wire_native(&wire, 0, wire.color, 0.0);
        assert_eq!(
            (native.align_whole, native.align_rest),
            (align.whole, align.rest)
        );
        let packed = emit_wire_packed(&wire, wire.color, 0.0);
        assert_eq!(packed[0].phase[1], align.whole);
        assert_eq!(packed[0].piece[2], align.rest);
    }

    /// A 1e6-unit line at a 1e-6 pattern would need about 6e7 pieces. It is capped
    /// at `PIECE_MAX_COUNT`, keeps covering the whole line, and reports one segment.
    #[test]
    fn a_1e6_unit_line_at_a_1e6_pattern_emits_at_most_2_16_pieces_and_reports_one_segment() {
        let _ = crate::scene::pipeline::take_refused_hatch_notices();
        let wire = aligned_line(1.0e6, 5.0e-7, 5.0e-7);
        let pieces = emit_wire_packed(&wire, wire.color, 0.0);
        assert!(pieces.len() <= 1 << 16, "{} pieces", pieces.len());
        assert_eq!(pieces.len(), PIECE_MAX_COUNT, "the piece count is capped");
        let last = pieces.last().expect("pieces");
        let far_end = [0, 1, 2].map(|c| f64::from(last.pos_b[c]) + f64::from(last.pos_b_low[c]));
        assert!(
            (far_end[0] - 1.0e6).abs() < 1e-3,
            "the last piece ends at the line's far end: {far_end:?}"
        );
        let covered: f64 = pieces.iter().map(|p| f64::from(p.piece[0])).sum();
        assert!(
            (covered - 1.0e6).abs() < 1.0,
            "the pieces cover the line: {covered}"
        );
        let notices: Vec<String> = crate::scene::pipeline::take_refused_hatch_notices()
            .into_iter()
            .filter(|n| is_precision_notice(n))
            .collect();
        assert_eq!(
            notices,
            vec![
                "Linetype dash precision reduced on 1 segment(s): the pattern is too fine for the segment length."
                    .to_string()
            ],
            "one notice, for the one segment"
        );
    }

    /// A line within the bound is not reported: 10,000 units at pattern 1.0 is one
    /// piece with an in-piece error of 6e-4 periods and 1e4 whole periods. (The
    /// same length at 0.005 is 2e6 periods and is reported, see below.)
    #[test]
    fn a_wire_within_the_bound_reports_nothing() {
        let _ = crate::scene::pipeline::take_refused_hatch_notices();
        let wire = aligned_line(10_000.0, 0.5, 0.5);
        let _ = emit_wire_native(&wire, 0, wire.color, 0.0);
        let _ = emit_wire_packed(&wire, wire.color, 0.0);
        assert!(
            crate::scene::pipeline::take_refused_hatch_notices()
                .iter()
                .all(|n| !is_precision_notice(n)),
            "no reduced-precision notice within the bound"
        );
    }

    /// A two-point dash-first line (period 1.0) whose first distance is `start`
    /// periods, 10 periods long. Its in-piece error is 10 · 2^-24 periods, so only
    /// the frac_step term (whole periods · 2^-33) can take it past the bound.
    fn short_segment_at(start: f32) -> WireModel {
        let mut wire = WireModel::solid(
            "1".into(),
            vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]],
            [1.0; 4],
            false,
        );
        wire.pattern = [0.5, -0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        wire.pattern_length = 1.0;
        wire.dash_from_start = true;
        wire.pattern_stations = vec![start, start + 10.0, start + 10.0];
        wire
    }

    /// The frac_step term (R1-012): a piece's phase error is about whole periods ·
    /// 2^-33 periods, so 1e-3 is passed at about 8.59e6 periods. 8.6e6 periods is
    /// just past the bound and is reported; 8.5e6 is just below it.
    #[test]
    fn a_short_segment_just_past_the_frac_bound_is_reported_and_one_below_is_not() {
        let _ = crate::scene::pipeline::take_refused_hatch_notices();
        let below = short_segment_at(8.5e6);
        let _ = emit_wire_packed(&below, below.color, 0.0);
        assert!(
            crate::scene::pipeline::take_refused_hatch_notices()
                .iter()
                .all(|n| !is_precision_notice(n)),
            "8.5e6 periods: the phase error is below 1e-3, so nothing is reported"
        );
        let past = short_segment_at(8.6e6);
        let _ = emit_wire_native(&past, 0, past.color, 0.0);
        let notices: Vec<String> = crate::scene::pipeline::take_refused_hatch_notices()
            .into_iter()
            .filter(|n| is_precision_notice(n))
            .collect();
        assert_eq!(
            notices,
            vec![
                "Linetype dash precision reduced on 1 segment(s): the pattern is too fine for the segment length."
                    .to_string()
            ],
            "8.6e6 periods is past the bound: the one segment is reported"
        );
    }

    /// The phase of an aligned run is continuous across its vertices (R1-012): each
    /// piece starts at the run's own arc length from its first vertex, so the piece
    /// after a vertex starts where the piece before it ends.
    #[test]
    fn the_phase_of_an_aligned_run_is_continuous_across_its_vertices() {
        // Segments of 3, 4 and 5 units: arc length 0, 3, 7 and 12 at the vertices.
        let mut wire = WireModel::solid(
            "1".into(),
            vec![
                [0.0, 0.0, 0.0],
                [3.0, 0.0, 0.0],
                [3.0, 4.0, 0.0],
                [6.0, 8.0, 0.0],
            ],
            [1.0; 4],
            false,
        );
        wire.pattern = [0.5, -0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        wire.pattern_length = 0.75;
        let period = f64::from(wire.pattern_length);
        let pieces = emit_wire_packed(&wire, wire.color, 0.0);
        assert_eq!(pieces.len(), 3, "one piece per segment");
        // Where each piece starts in arc length, rebuilt from its phase: whole
        // periods plus the in-period rest.
        let starts: Vec<f64> = pieces
            .iter()
            .map(|p| f64::from(p.phase[0]) * period + f64::from(p.piece[1]))
            .collect();
        let lengths: Vec<f64> = pieces.iter().map(|p| f64::from(p.piece[0])).collect();
        let tolerance = 1e-6 * period;
        for (start, want) in starts.iter().zip([0.0, 3.0, 7.0]) {
            assert!(
                (start - want).abs() < tolerance,
                "a piece starts at {start}, the run's arc length there is {want}"
            );
        }
        for i in 0..2 {
            assert!(
                (starts[i] + lengths[i] - starts[i + 1]).abs() < tolerance,
                "the piece before vertex {} ends where the next one starts",
                i + 1
            );
        }
    }
}
