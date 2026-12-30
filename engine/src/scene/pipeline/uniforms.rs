use crate::scene::view::camera::Camera;
use iced::Rectangle;

#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct Uniforms {
    pub viewport_size: [f32; 2],
    /// World units per screen pixel at the current zoom. Used by the
    /// hatch shader to substitute solid fill when pattern line spacing
    /// falls below ~2 px (Phase 3.3 LOD).
    pub world_per_pixel: f32,
    /// LWDISPLAY toggle (1.0 = show lineweights, 0.0 = force 1 px).
    /// Read by the wire shader so the toggle does not require a retessellate.
    pub lwdisplay_enable: f32,
    /// 1.0 → mesh fragment shader replaces the interpolated vertex
    /// normal with `normalize(cross(dpdx(pos), dpdy(pos)))` so each
    /// triangle gets a uniform shade (FlatShaded mode); 0.0 → keeps the
    /// per-vertex normal interpolation (GouraudShaded-style).
    pub flat_shade: f32,
    /// Transparency-display toggle (1.0 = honour entity transparency,
    /// 0.0 = force opaque). Read by the wire shader so the toggle does not
    /// require a retessellate.
    pub transparency_enable: f32,
    /// Per-viewport PSLTSCALE factor. Kept in the shared frame uniform so
    /// zooming inside MSPACE changes one scalar instead of re-tessellating and
    /// re-uploading every dashed wire.
    pub linetype_scale: f32,
    /// Positive values scale paper-space lineweights directly. Negative values
    /// carry the model-space preview scale; lineweight shaders then apply the
    /// model preview curve before multiplying by its magnitude.
    pub lineweight_scale: f32,

    // ── Relative-to-eye (double-single) additions ───────────────────────────
    // Appended at the end so existing field offsets are unchanged; shaders that
    // still read only the legacy fields keep working. Pipelines migrate to RTE
    // one at a time. `view_rot` is the rotation-only view-projection; vertices
    // pre-subtract the eye (via `eye_high`/`eye_low`, two f32 emulating f64) so
    // the large eye translation never enters the f32 matrix → no large-coord
    // jitter.
    pub view_rot: glam::Mat4,
    pub eye_high: [f32; 3],
    pub _pad_eh: f32,
    pub eye_low: [f32; 3],
    /// Draw-order strength (`draw_order.wgsl`). 1.0 keeps the order that 2D
    /// wireframe lays objects out by; 0.0 leaves each vertex at its geometric
    /// depth, so shaded styles depth-test lines against faces (R1-014). Takes
    /// the slot that was padding, so every field offset is unchanged.
    pub draw_order_strength: f32,

    // Up to four native AcDbLight/Sun sources. Positions are uploaded relative
    // to the current eye, preserving large-coordinate precision without
    // changing mesh buffers.
    /// xyz = eye-relative source position, w = light type (1 distant, 2 point,
    /// 3 spot).
    pub light_position_type: [[f32; 4]; 4],
    /// xyz = source-to-target direction, w = intensity.
    pub light_direction_intensity: [[f32; 4]; 4],
    /// rgb = source colour, w = cosine of hotspot angle.
    pub light_color_hotspot: [[f32; 4]; 4],
    /// x = attenuation mode, y/z = start/end limits, w = cosine of falloff.
    pub light_attenuation: [[f32; 4]; 4],
    /// x = active light count, yzw = per-viewport ambient-light RGB.
    pub lighting: [f32; 4],
    /// x = viewport face-colour mode, y = viewport face opacity,
    /// z = highlight intensity for faces without an attached material,
    /// w = visual-style brightness.
    pub visual_style: [f32; 4],
    /// Viewport visual-style mono/tint colour.
    pub visual_style_color: [f32; 4],
    /// RGB background selected by the viewport; alpha is one when a drawing
    /// background object, rather than the application canvas, supplies it.
    pub viewport_background: [f32; 4],
    /// x/y = normalized linear brightness/contrast in the documented
    /// -10..10 viewport range; z/w are reserved for exposure controls.
    pub view_tone: [f32; 4],
    pub background_top: [f32; 4],
    pub background_middle: [f32; 4],
    pub background_bottom: [f32; 4],
    pub background_aux0: [f32; 4],
    pub background_aux1: [f32; 4],
    /// x = mode, y = horizon, z = height, w = rotation in radians.
    pub background_params: [f32; 4],
    /// x = fit, y = keep aspect, z = tile, w = decoded image aspect.
    pub background_image_params: [f32; 4],
    /// xy = image offset, zw = image scale.
    pub background_image_transform: [f32; 4],
    /// x = environment enabled, y = rotation, z = diffuse strength,
    /// w = reflection strength.
    pub environment_params: [f32; 4],
    /// View-to-world rotation used to derive environment lookup directions.
    pub environment_view: glam::Mat4,
    /// Eye-relative light projection for the first shadow-casting source.
    pub shadow_view_proj: glam::Mat4,
    /// x = enabled, y = depth bias, z = softness, w = light index.
    pub shadow_params: [f32; 4],
    /// RGB = document render-environment fog colour.
    pub fog_color: [f32; 4],
    /// x = enabled, y = affect background, z/w = near/far density.
    pub fog_params: [f32; 4],
    /// x/y = near/far eye distance used to interpolate the density.
    pub fog_distances: [f32; 4],
    /// Eight normalized vertical-candela samples for each photometric light.
    pub light_web_profile_a: [[f32; 4]; 4],
    pub light_web_profile_b: [[f32; 4]; 4],
    /// xyz = web rotation, w = profile enabled.
    pub light_web_rotation: [[f32; 4]; 4],
    /// `1/λ` for the viewport's linetype scale λ (R1-012). Set with
    /// `set_linetype_scale`; the wire shaders read it for the pattern phase.
    pub inv_lambda: f32,
    /// `round(frac(1/λ) · 2^32)` (R1-012), see `linetype_phase_terms`.
    pub frac_step: u32,
    pub _pad_phase: [u32; 2],
}

/// `(1/λ, round(frac(1/λ) · 2^32))` for the wire shaders' pattern phase (R1-012).
///
/// Both are computed in f64 from the f32 λ the shader multiplies the pattern by,
/// so the phase follows the pattern as drawn. A non-positive or non-finite λ
/// gives `(0, 0)`: the shader then reads no phase, because the pattern is zero
/// or negative there.
pub(crate) fn linetype_phase_terms(lambda: f32) -> (f32, u32) {
    let lambda = f64::from(lambda);
    if !(lambda.is_finite() && lambda > 0.0) {
        return (0.0, 0);
    }
    let inverse = 1.0 / lambda;
    let fraction = inverse - inverse.floor();
    let scaled = (fraction * 4_294_967_296.0).round();
    // frac < 1, so the rounded step is at most 2^32, and 2^32 wraps to the same phase as 0.
    let frac_step = if scaled >= 4_294_967_296.0 {
        0
    } else {
        scaled as u32
    };
    (inverse as f32, frac_step)
}

impl Uniforms {
    /// Set the viewport's linetype scale and the phase terms derived from it.
    /// The shader multiplies every pattern element by `lambda`, so this is the
    /// same f32 value the draw uses.
    pub fn set_linetype_scale(&mut self, lambda: f32) {
        let (inv_lambda, frac_step) = linetype_phase_terms(lambda);
        self.linetype_scale = lambda;
        self.inv_lambda = inv_lambda;
        self.frac_step = frac_step;
    }

    pub fn new(camera: &Camera, bounds: Rectangle, lwdisplay_enable: bool) -> Self {
        let half_h = camera.ortho_size();
        let world_per_pixel = if bounds.height > 0.0 {
            (2.0 * half_h) / bounds.height
        } else {
            0.0
        };
        let (eye_high, eye_low) = camera.eye_high_low();
        Self {
            viewport_size: [bounds.width, bounds.height],
            world_per_pixel,
            lwdisplay_enable: if lwdisplay_enable { 1.0 } else { 0.0 },
            flat_shade: 0.0,
            transparency_enable: 1.0,
            linetype_scale: 1.0,
            lineweight_scale: 1.0,
            view_rot: camera.view_proj_rte(bounds),
            eye_high,
            _pad_eh: 0.0,
            eye_low,
            draw_order_strength: 1.0,
            light_position_type: [[0.0; 4]; 4],
            light_direction_intensity: [[0.0; 4]; 4],
            light_color_hotspot: [[0.0; 4]; 4],
            light_attenuation: [[0.0; 4]; 4],
            lighting: [0.0, 0.18, 0.18, 0.18],
            visual_style: [1.0, 1.0, -1.0, 0.0],
            visual_style_color: [1.0, 1.0, 1.0, 1.0],
            viewport_background: [0.0, 0.0, 0.0, 0.0],
            view_tone: [0.0; 4],
            background_top: [0.0; 4],
            background_middle: [0.0; 4],
            background_bottom: [0.0; 4],
            background_aux0: [0.0; 4],
            background_aux1: [0.0; 4],
            background_params: [0.0; 4],
            background_image_params: [0.0; 4],
            background_image_transform: [0.0, 0.0, 1.0, 1.0],
            environment_params: [0.0, 0.0, 0.25, 0.35],
            environment_view: glam::Mat4::IDENTITY,
            shadow_view_proj: glam::Mat4::IDENTITY,
            shadow_params: [0.0, 0.0015, 1.0, 0.0],
            fog_color: [0.0, 0.0, 0.0, 1.0],
            fog_params: [0.0; 4],
            fog_distances: [0.0, 1.0, 0.0, 0.0],
            light_web_profile_a: [[1.0; 4]; 4],
            light_web_profile_b: [[1.0; 4]; 4],
            light_web_rotation: [[0.0; 4]; 4],
            inv_lambda: 1.0,
            frac_step: 0,
            _pad_phase: [0; 2],
        }
    }
}

#[cfg(test)]
mod linetype_phase_tests {
    use super::*;

    /// The wrapped product `k · frac_step` gives `frac(k/λ)` to within
    /// `k · 2^-33` periods, the error of rounding `frac(1/λ)` to 2^-32.
    #[test]
    fn the_frac_step_product_gives_the_fraction_of_k_over_lambda() {
        for lambda in [1.0_f32, 2.5, 0.02, 4.0 / 3.0, 0.375, 7.0] {
            let (inv, step) = linetype_phase_terms(lambda);
            let exact_inverse = 1.0 / f64::from(lambda);
            assert!((f64::from(inv) - exact_inverse).abs() <= exact_inverse * 1e-7);
            for k in [0_u32, 1, 1_000, 2_000_000, 123_456_789] {
                let got = f64::from(k.wrapping_mul(step)) / 4_294_967_296.0;
                let want = (f64::from(k) * exact_inverse).fract();
                let mut gap = (got - want).abs();
                gap = gap.min(1.0 - gap);
                let bound = f64::from(k) * 2f64.powi(-33) + 1e-12;
                assert!(gap <= bound, "lambda {lambda} k {k}: {gap} > {bound}");
            }
        }
    }

    #[test]
    fn a_degenerate_scale_reads_no_phase() {
        for lambda in [0.0_f32, -2.0, f32::NAN, f32::INFINITY] {
            assert_eq!(linetype_phase_terms(lambda), (0.0, 0), "lambda {lambda}");
        }
    }

    #[test]
    fn set_linetype_scale_stores_the_scale_and_its_phase_terms() {
        let mut uniforms: Uniforms = bytemuck::Zeroable::zeroed();
        uniforms.set_linetype_scale(2.5);
        assert_eq!(uniforms.linetype_scale, 2.5);
        assert_eq!(uniforms.inv_lambda, 0.4);
        assert_eq!(uniforms.frac_step, linetype_phase_terms(2.5).1);
    }
}
