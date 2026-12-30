// Wipeout boundary as a read-only storage buffer sized to the real vertex count
// (R1-002). Used when the device has storage buffers in the fragment stage.

@group(1) @binding(1) var<storage, read> b: array<vec4<f32>>;

fn boundary_xy(i: u32) -> vec2<f32> {
    return b[h.boundary_base + i].xy;
}
