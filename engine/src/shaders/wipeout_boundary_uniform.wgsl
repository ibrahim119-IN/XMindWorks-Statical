// Wipeout boundary as a uniform block for devices without fragment-stage storage
// buffers (R1-002). Its size is fixed, so the Rust side refuses a longer boundary
// with a notice instead of cutting it.

struct Boundary {
    verts: array<vec4<f32>, 1024>,
}
@group(1) @binding(1) var<uniform> b: Boundary;

fn boundary_xy(i: u32) -> vec2<f32> {
    return b.verts[i].xy;
}
