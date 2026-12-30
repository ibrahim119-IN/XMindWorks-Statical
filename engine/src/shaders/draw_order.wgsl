// Positive order draws in front; zero retains geometric depth. Each order unit
// is DRAW_ORDER_NDC_PER_UNIT of NDC depth away from the clipping planes, but is
// reduced near either plane: perspective depth can be much closer to 1 than this
// fixed offset. The constant is read by the Rust tests (depth_tests.rs), so a
// drawing of 200,000 labels keeps neighbours several 24-bit depth steps apart
// (R1-009).
//
// Using order / (1 + abs(order)) for the limited region keeps ordering monotonic
// (including the paper background's -2). Less than half the remaining depth is
// consumed, so valid vertices stay valid. Out-of-range/behind-eye vertices get
// no offset and remain subject to the real near/far clipping planes.
const DRAW_ORDER_NDC_PER_UNIT: f32 = 0.02;

// Callers pass the object's order multiplied by Uniforms.draw_order_strength
// (render.rs). 2D wireframe uses 1.0, so draw order lays objects out. Every other
// style uses a tie-break of 2^-16 (TIE_BREAK_DRAW_ORDER_STRENGTH): depth places
// the geometry and draw order only decides coplanar pairs, so a line behind a
// face stays hidden and a line on a solid's plane is drawn over it (R1-014).
//
// Tie-break sizing against the 24-bit depth buffer (one step = 2^-24 = 6.0e-8 NDC):
// - Labels map to order as label * 2^-30. A seeded label reaches about 0.75 and an
//   inserted one about 0.93 (1e9 labels). A hatch adds an instance and a vertex
//   order, so its sum can reach about 1.86.
// - One full order unit moves 0.02 * 2^-16 = 3.05e-7 NDC, about 5.1 steps. The
//   largest single label moves 2.84e-7 NDC (4.8 steps); the largest hatch sum,
//   5.7e-7 NDC (9.5 steps).
// - In world units that is NDC * (far - near): for a typical 3000-unit ortho range,
//   the largest single-label move is 8.5e-4 units, against a depth step of 1.8e-4.
// - Coplanar entities change order only when their orders differ by at least
//   2^-24 / (0.02 * 2^-16) = 0.195 units. Adjacent labels in a 200,000-label drawing
//   sit 7.5e-6 units apart (2.3e-12 NDC) and do not separate at this strength, so a
//   coplanar tie between such neighbours still falls to pass order. Only 2D wireframe
//   (strength 1.0) keeps them apart.
// Orthographic clip.w is 1; the 0.02 is an NDC step at any w.
fn apply_draw_order(clip: vec4<f32>, order: f32) -> vec4<f32> {
    let room = 0.5 * max(0.0, min(clip.z, clip.w - clip.z));
    let scale = min(DRAW_ORDER_NDC_PER_UNIT * max(clip.w, 0.0), room / (1.0 + abs(order)));
    return vec4<f32>(clip.xy, clip.z - order * scale, clip.w);
}
