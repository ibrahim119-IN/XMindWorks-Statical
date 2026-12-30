//! AutoCAD's raster image adjustment: IMAGE brightness (DXF 281), contrast (282)
//! and fade (283), each 0-100. The neutral settings are 50, 50 and 0.
//!
//! Each 8-bit colour channel is mapped in three steps, in this order, on
//! `x = v / 255`:
//! 1. Brightness: `x1 = a + (1 - a) * x^g`, with `g = BRIGHTNESS_GAMMA[b]` and
//!    `a = BRIGHTNESS_BLACK[b] / 255`. Brightness above 50 darkens less, and above
//!    60 also lifts the black level; brightness 0 is black.
//! 2. Contrast about mid-grey: `x2 = 0.5 +- 0.5 * (2 |x1 - 0.5|)^g_c`, with
//!    `g_c = CONTRAST_GAMMA[c]` and the sign of `x1 - 0.5`. Contrast 0 is flat
//!    mid-grey and contrast 100 is a step.
//! 3. Fade toward white, the plot background: `x3 = x2 * (1 - f) + f`.
//!
//! The tables are measured, not derived. Every integer setting was plotted by
//! headless AutoCAD 2027 to a lossless PNG from a 32-level block ramp, and each
//! setting's exponent (and brightness black level) was fitted to its output.
//! The fitted chain reproduces all measured curves to within 4 of 255 (1 for most
//! settings). The alpha channel is never changed.

use std::sync::Arc;

/// Brightness exponent per setting (index 0-100). Setting 0 is black and 100 is
/// white by rule, so their entries are unused.
const BRIGHTNESS_GAMMA: [f64; 101] = [
    0.000000, 68.704375, 34.885979, 22.657331, 16.757333, 13.783669, 11.283664, 9.622059, 8.253036,
    7.353551, 6.628672, 6.008200, 5.478793, 5.011254, 4.607412, 4.299939, 3.958547, 3.674259,
    3.519533, 3.299234, 3.104602, 2.941493, 2.750179, 2.655472, 2.558382, 2.402401, 2.310038,
    2.183599, 2.118675, 2.037232, 1.941616, 1.874447, 1.788289, 1.728957, 1.692563, 1.612369,
    1.559823, 1.500168, 1.432959, 1.405274, 1.367163, 1.305949, 1.272226, 1.227631, 1.198853,
    1.155127, 1.127510, 1.092034, 1.063030, 1.031566, 1.000000, 0.970773, 0.942473, 0.915935,
    0.888655, 0.866290, 0.842025, 0.820551, 0.798846, 0.777461, 0.755902, 0.736057, 0.726108,
    0.703740, 0.686129, 0.666613, 0.647738, 0.631812, 0.613928, 0.601087, 0.584435, 0.568585,
    0.552307, 0.541595, 0.527224, 0.515588, 0.499408, 0.489654, 0.475296, 0.462932, 0.448467,
    0.438262, 0.426465, 0.414993, 0.402909, 0.392191, 0.383195, 0.370441, 0.361782, 0.348462,
    0.337578, 0.327986, 0.315972, 0.307173, 0.294685, 0.282902, 0.272245, 0.257970, 0.243669,
    0.225555, 0.000000,
];

/// Brightness black level per setting, as an 8-bit value (index 0-100).
const BRIGHTNESS_BLACK: [u8; 101] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1,
    1, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 8, 9, 10, 11, 13, 14, 16, 17, 19, 22, 24,
    28, 31, 35, 41, 47, 56, 71, 255,
];

/// Contrast exponent per setting (index 0-100). Setting 0 is flat mid-grey and
/// 100 is a step, by rule.
const CONTRAST_GAMMA: [f64; 101] = [
    0.000000, 68.704375, 34.651650, 23.381079, 16.784910, 13.638572, 11.125601, 9.529710, 8.229665,
    7.306777, 6.575404, 5.915309, 5.441041, 4.948515, 4.615228, 4.276615, 3.909506, 3.684992,
    3.486224, 3.271241, 3.083205, 2.942768, 2.761701, 2.674479, 2.533395, 2.425999, 2.287479,
    2.213944, 2.107784, 2.020044, 1.961246, 1.864507, 1.805302, 1.724680, 1.658903, 1.615163,
    1.547902, 1.492182, 1.441227, 1.411457, 1.359837, 1.319603, 1.276563, 1.228363, 1.190206,
    1.158656, 1.121876, 1.091786, 1.058451, 1.024564, 1.000000, 0.976246, 0.945695, 0.918462,
    0.897190, 0.865023, 0.844196, 0.820312, 0.801513, 0.779244, 0.756807, 0.734733, 0.716003,
    0.698601, 0.679551, 0.659896, 0.642800, 0.626897, 0.608996, 0.590834, 0.576067, 0.560154,
    0.543356, 0.530991, 0.516761, 0.496668, 0.485844, 0.473829, 0.456783, 0.444129, 0.429712,
    0.417152, 0.406305, 0.391051, 0.378536, 0.365998, 0.354280, 0.340325, 0.324439, 0.314679,
    0.299521, 0.287964, 0.273059, 0.259959, 0.246024, 0.230711, 0.214523, 0.197370, 0.176338,
    0.150829, 0.000000,
];

/// The 256-entry map one colour channel takes under the adjustment.
pub fn channel_map(brightness: u8, contrast: u8, fade: u8) -> [u8; 256] {
    let b = usize::from(brightness.min(100));
    let c = usize::from(contrast.min(100));
    let f = f64::from(fade.min(100)) / 100.0;
    let mut map = [0u8; 256];
    for (v, slot) in map.iter_mut().enumerate() {
        let x = v as f64 / 255.0;
        let x1 = if b == 0 {
            0.0
        } else {
            let black = f64::from(BRIGHTNESS_BLACK[b]) / 255.0;
            black + (1.0 - black) * x.powf(BRIGHTNESS_GAMMA[b])
        };
        let x2 = if c == 0 {
            0.5
        } else {
            let d = x1 - 0.5;
            if d == 0.0 {
                0.5
            } else {
                0.5 + d.signum() * 0.5 * (2.0 * d.abs()).powf(CONTRAST_GAMMA[c])
            }
        };
        let x3 = x2 * (1.0 - f) + f;
        *slot = (x3 * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    map
}

/// The RGBA pixels with the adjustment applied to their red, green and blue; the
/// alpha channel is kept. The neutral settings return the same allocation.
pub fn adjusted_rgba(
    pixels: &Arc<Vec<u8>>,
    brightness: u8,
    contrast: u8,
    fade: u8,
) -> Arc<Vec<u8>> {
    if brightness.min(100) == 50 && contrast.min(100) == 50 && fade.min(100) == 0 {
        return Arc::clone(pixels);
    }
    let map = channel_map(brightness, contrast, fade);
    let mut out = pixels.as_ref().clone();
    for px in out.chunks_exact_mut(4) {
        px[0] = map[usize::from(px[0])];
        px[1] = map[usize::from(px[1])];
        px[2] = map[usize::from(px[2])];
    }
    Arc::new(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The plotted level of an input level under the adjustment.
    fn plotted(input: u8, brightness: u8, contrast: u8, fade: u8) -> u8 {
        channel_map(brightness, contrast, fade)[usize::from(input)]
    }

    fn assert_near(actual: u8, expected: u8, what: &str) {
        assert!(
            (i32::from(actual) - i32::from(expected)).abs() <= 2,
            "{what}: got {actual}, AutoCAD plots {expected}"
        );
    }

    #[test]
    fn neutral_settings_map_every_level_to_itself() {
        for v in 0..=255u8 {
            assert_eq!(plotted(v, 50, 50, 0), v);
        }
    }

    #[test]
    fn brightness_follows_the_measured_curves() {
        assert_near(plotted(66, 75, 50, 0), 130, "brightness 75");
        assert_near(plotted(132, 75, 50, 0), 183, "brightness 75");
        assert_near(plotted(197, 75, 50, 0), 224, "brightness 75");
        assert_near(plotted(66, 25, 50, 0), 10, "brightness 25");
        assert_near(plotted(132, 25, 50, 0), 52, "brightness 25");
        assert_near(plotted(197, 25, 50, 0), 137, "brightness 25");
        assert_near(plotted(0, 95, 50, 0), 35, "brightness 95 black level");
    }

    #[test]
    fn brightness_0_is_black_and_100_is_white() {
        assert!((0..=255u8).all(|v| plotted(v, 0, 50, 0) == 0));
        assert!((0..=255u8).all(|v| plotted(v, 100, 50, 0) == 255));
    }

    #[test]
    fn contrast_follows_the_measured_curves() {
        assert_near(plotted(66, 50, 25, 0), 106, "contrast 25");
        assert_near(plotted(197, 50, 25, 0), 157, "contrast 25");
        assert_near(plotted(66, 50, 75, 0), 39, "contrast 75");
        assert_near(plotted(132, 50, 75, 0), 151, "contrast 75");
        assert_near(plotted(33, 50, 10, 0), 110, "contrast 10");
        assert_near(plotted(230, 50, 10, 0), 158, "contrast 10");
    }

    #[test]
    fn contrast_0_is_flat_grey_and_100_is_a_step() {
        assert!((0..=255u8).all(|v| plotted(v, 50, 0, 0) == 128));
        assert_eq!(plotted(123, 50, 100, 0), 0);
        assert_eq!(plotted(132, 50, 100, 0), 255);
    }

    #[test]
    fn fade_blends_toward_white_as_plotted() {
        assert_near(plotted(0, 50, 50, 50), 128, "fade 50");
        assert_near(plotted(66, 50, 50, 50), 161, "fade 50");
        assert_near(plotted(255, 50, 50, 50), 255, "fade 50");
        assert!((0..=255u8).all(|v| plotted(v, 50, 50, 100) == 255));
    }

    #[test]
    fn combined_settings_apply_brightness_then_contrast_then_fade() {
        assert_near(plotted(0, 60, 60, 20), 51, "60/60/20");
        assert_near(plotted(66, 60, 60, 20), 114, "60/60/20");
        assert_near(plotted(132, 60, 60, 20), 185, "60/60/20");
    }

    #[test]
    fn neutral_settings_share_the_pixels_and_others_keep_alpha() {
        let pixels = Arc::new(vec![10u8, 20, 30, 40, 200, 210, 220, 7]);
        let same = adjusted_rgba(&pixels, 50, 50, 0);
        assert!(Arc::ptr_eq(&same, &pixels));
        let changed = adjusted_rgba(&pixels, 75, 50, 0);
        assert_eq!(changed[3], 40, "alpha of the first pixel is kept");
        assert_eq!(changed[7], 7, "alpha of the second pixel is kept");
        assert_eq!(changed[0], plotted(10, 75, 50, 0), "red");
        assert_eq!(changed[4], plotted(200, 75, 50, 0), "red of pixel two");
    }
}
