//! Dash phase of a long wire, read back on the software adapter (R1-012, R1-013).
//! A line is drawn with the camera on a window of it, so every dash edge in view
//! is many periods along the line. Each pixel column of the centre row must match
//! the f64 pattern at that column's arc length, except within one pixel of a dash
//! edge. The aligned (DASHED) line is checked at its far end and its start as well
//! as in the interior, so both end dashes are read back. The 1,000,000-unit line
//! is there because its far-end edges would be about 120 px off if they were
//! measured from an f32 distance. An INSERT's member is read back through the block
//! pipeline (block_wire.wgsl in packed mode, block_wire_storage.wgsl in storage
//! mode, both in every run).
//!
//! Run only these, serially: `--ignored --test-threads=1 dash_phase dashed_aligned`.
use super::depth_tests::{pixels, SIZE};
use super::device_capabilities::DeviceCapabilities;
use super::wire_gpu::{BlockGeometryCache, WirePipelineMode};
use super::*;
use crate::scene::model::instance_model::RenderInstance;
use crate::scene::model::wire_model::WireModel;
use crate::scene::view::camera::{Camera, Projection};
use crate::scene::view::render::software_adapter;
use iced::futures::executor::block_on;
use iced::{Rectangle, Size};

/// Dash 1/256 then gap 1/512 (unscaled), so the period is 3/512. These are exact in
/// f32 and their sum is exact, so the stored period is the f64 period. A decimal
/// period such as 0.005 is stored with a relative error near 6e-8: over 2e8
/// periods that moves the far dash edges by about 4.5 periods (see the report).
const DASH: f64 = 1.0 / 256.0;
const PERIOD: f64 = 3.0 / 512.0;
/// The short line runs from 0 to this many units along +X. Its end dash is not
/// the first dash, so the end-dash rule's fraction is exercised.
const LENGTH: f64 = 10_000.5;
/// The long line, from 0 to this many units.
const LONG: f64 = 1.000_000_5e6;
/// The [5,-5] line (R1-013 at scale 2), from 0 to this many units along +X.
const FIVE_LENGTH: f64 = 103.0;
/// A [5,-5] line at scale 2 whose end dash (12 units) is longer than the pattern's
/// dash (10), so its solid ends light past what the pattern alone would light.
const ENDS_LENGTH: f64 = 94.0;
/// Camera distance giving about 0.0005 units per pixel at this size.
const DISTANCE: f32 = 0.5331;

/// Whether the f64 pattern of the dash-from-start line lights arc length `d` at
/// linetype scale `lambda`, and how far (in world units) `d` is from the nearest
/// dash edge.
fn f64_pattern(d: f64, lambda: f64) -> (bool, f64) {
    let x = (d / lambda).rem_euclid(PERIOD);
    let lit = x < DASH;
    // Dash edges sit at 0 and DASH within each period.
    let gap = [x, (x - DASH).abs()]
        .into_iter()
        .map(|diff| diff.min(PERIOD - diff))
        .fold(f64::INFINITY, f64::min);
    (lit, gap * lambda)
}

/// The end dash of an aligned line of `total` units (R1-013), in f64: the solid
/// length at each end that lets the interior fill whole periods, with round half
/// away from zero. The shader and the emitter follow the same rule.
fn aligned_end_f64(total: f64, a: f64, pat: f64) -> f64 {
    if total <= pat {
        return total;
    }
    let q = (total - a) / pat;
    let mut k = (q + 0.5).floor().max(1.0);
    let mut d = (q - k) * pat * 0.5 + a;
    if d <= 1e-4 {
        k = (k - 1.0).max(0.0);
        d = (q - k) * pat * 0.5 + a;
    }
    d.clamp(1e-4, total * 0.5)
}

/// Whether the f64 pattern of an aligned (DASHED) line of `total` units with dash
/// `dash0` and period `period0` (unscaled) lights arc length `x` at linetype scale
/// `lambda`, and how far (in world units) `x` is from the nearest edge. The end
/// regions are solid; the interior resumes the pattern right after the first dash,
/// so its phase is `(x − end + dash) mod period`.
fn aligned_walk(total: f64, dash0: f64, period0: f64, x: f64, lambda: f64) -> (bool, f64) {
    let (dash, period) = (dash0 * lambda, period0 * lambda);
    let end = aligned_end_f64(total, dash, period);
    let end_edge = (x - end).abs().min((total - end - x).abs());
    if x <= end || x >= total - end {
        return (true, end_edge);
    }
    let d = (x - end + dash).rem_euclid(period);
    let edge = [d, period - d, (d - dash).abs(), period - (d - dash).abs()]
        .into_iter()
        .fold(f64::INFINITY, f64::min);
    (d < dash, edge.min(end_edge))
}

fn aligned_pattern_of(total: f64, x: f64, lambda: f64) -> (bool, f64) {
    aligned_walk(total, DASH, PERIOD, x, lambda)
}

fn aligned_pattern_short(x: f64, lambda: f64) -> (bool, f64) {
    aligned_pattern_of(LENGTH, x, lambda)
}

fn aligned_pattern_long(x: f64, lambda: f64) -> (bool, f64) {
    aligned_pattern_of(LONG, x, lambda)
}

/// The aligned walk of the [5,-5] line (dash 5, period 10, unscaled).
fn five_five_walk(x: f64, lambda: f64) -> (bool, f64) {
    aligned_walk(FIVE_LENGTH, 5.0, 10.0, x, lambda)
}

/// The aligned walk of the 94-unit [5,-5] line (end dash 12 at scale 2).
fn ends_walk(x: f64, lambda: f64) -> (bool, f64) {
    aligned_walk(ENDS_LENGTH, 5.0, 10.0, x, lambda)
}

/// A line of `total` units from the origin along +X, with the unscaled pattern
/// `dash`, `-gap`, drawn as the aligned (DASHED) walk.
fn pattern_line(total: f64, dash: f32, gap: f32) -> WireModel {
    let mut wire = WireModel::solid(
        "1".into(),
        vec![[0.0, 0.0, 0.0], [total as f32, 0.0, 0.0]],
        [1.0, 1.0, 1.0, 1.0],
        false,
    );
    wire.pattern = [dash, -gap, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    wire.pattern_length = dash + gap;
    wire.dash_from_start = false;
    wire.line_weight_px = 4.0;
    wire
}

/// A line of `total` units from the origin along +X: the dash-from-start walk
/// (R1-012), or the aligned DASHED walk with solid ends (R1-013).
fn line(total: f64, aligned: bool) -> WireModel {
    let mut wire = pattern_line(total, DASH as f32, (PERIOD - DASH) as f32);
    wire.dash_from_start = !aligned;
    wire
}

/// What the readback draws: a wire of the scene, or the member of an INSERT, which
/// is drawn through the block pipeline at the origin of its definition.
#[derive(Clone, Copy)]
enum Draw {
    Wire,
    Block,
}

/// Mismatched columns of the centre row, as messages, for one device and pipeline
/// mode, with the camera at `distance` centred on arc length `target` of a line of
/// `total` units.
#[allow(clippy::too_many_arguments)]
fn readback_failures(
    adapter: &iced::wgpu::Adapter,
    packed: bool,
    lambda: f32,
    distance: f32,
    draw: Draw,
    wire: &WireModel,
    total: f64,
    target: f64,
    expect: fn(f64, f64) -> (bool, f64),
) -> Vec<String> {
    let mut limits = adapter.limits();
    if packed {
        // A device without storage buffers takes the packed (WebGL-style) wire path.
        limits.max_storage_buffers_per_shader_stage = 0;
    }
    let (device, queue) = block_on(adapter.request_device(&iced::wgpu::DeviceDescriptor {
        required_limits: limits,
        ..Default::default()
    }))
    .expect("GPU device");
    let mode = WirePipelineMode::select(DeviceCapabilities::detect(&device), false);
    assert_eq!(
        mode.uses_storage(),
        !packed,
        "the device selects the mode under test"
    );

    let mut pipeline = Pipeline::new(&device, &queue, iced::wgpu::TextureFormat::Rgba8Unorm);
    let camera = Camera {
        distance,
        fov_y: 0.471_089_96,
        rotation: glam::Quat::IDENTITY,
        target: glam::DVec3::new(target, 0.0, 0.0),
        projection: Projection::Orthographic,
        ..Camera::default()
    };
    let bounds = Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32));
    let mut uniforms = Uniforms::new(&camera, bounds, true);
    uniforms.set_linetype_scale(lambda);

    let depths = rustc_hash::FxHashMap::default();
    let bytes = match draw {
        Draw::Wire => {
            let wires = [wire.clone()];
            pixels(&device, &queue, &mut pipeline, &uniforms, &wires, &depths)
        }
        Draw::Block => {
            // The member's definition is the line itself, placed at the origin
            // (source 1, no offset). Its geometry is baked by `emit_wire_native`
            // and drawn by the block shaders.
            let member = WireModel {
                render_instance: Some(RenderInstance {
                    source_id: 1,
                    translation: [0.0; 3],
                }),
                ..wire.clone()
            };
            let block_depths = rustc_hash::FxHashMap::from_iter([(1_u64, [0.1_f32, 0.01])]);
            let mut block_geometry = BlockGeometryCache::default();
            let blocks = pipeline.upload_block_wires(
                &device,
                &queue,
                &[&member],
                &block_depths,
                &mut block_geometry,
            );
            pipeline.gpu_block_wires = std::sync::Arc::new(blocks);
            pixels(&device, &queue, &mut pipeline, &uniforms, &[], &depths)
        }
    };

    let width = SIZE as usize;
    let row = width / 2;
    let wpp = f64::from(uniforms.world_per_pixel);
    let mut failures = Vec::new();
    let mut lit = 0_usize;
    let mut checked = 0_usize;
    for px in 0..width {
        // The line runs toward +X, which is screen-right in the top view.
        let d = target + (px as f64 + 0.5 - width as f64 / 2.0) * wpp;
        // Columns past either end are the line's round caps or empty space.
        if d < 0.0 || d > total {
            continue;
        }
        let (want, gap) = expect(d, f64::from(lambda));
        let got = bytes[(row * width + px) * 4] > 127;
        lit += usize::from(got);
        checked += 1;
        if got != want && gap > wpp {
            failures.push(format!(
                "packed={packed} lambda={lambda} target={target} column {px} (arc {d:.6}): \
                 lit={got}, expected {want}, {:.2} px from the nearest edge",
                gap / wpp
            ));
        }
    }
    // The window must cross both dashes and gaps, or the check proves nothing.
    assert!(
        lit > 0 && lit < checked,
        "the window shows dashes and gaps: {lit} lit of {checked} columns on the line"
    );
    failures
}

/// Checks a line of `total` units at each window `target` on both pipeline modes,
/// with the camera at `distance`, and fails with every mismatched column.
fn check_windows(
    lambda: f32,
    distance: f32,
    draw: Draw,
    wire: &WireModel,
    total: f64,
    targets: &[f64],
    expect: fn(f64, f64) -> (bool, f64),
) {
    let (_instance, adapter) = software_adapter();
    let mut failures = Vec::new();
    for &target in targets {
        failures.extend(readback_failures(
            &adapter, false, lambda, distance, draw, wire, total, target, expect,
        ));
        failures.extend(readback_failures(
            &adapter, true, lambda, distance, draw, wire, total, target, expect,
        ));
    }
    assert!(
        failures.is_empty(),
        "{} columns off the f64 pattern:\n{}",
        failures.len(),
        failures
            .iter()
            .take(12)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
#[ignore = "requires a GPU adapter"]
fn dash_phase_far_from_the_start_matches_the_f64_pattern_at_scale_one() {
    check_windows(
        1.0,
        DISTANCE,
        Draw::Wire,
        &line(LENGTH, false),
        LENGTH,
        &[9_995.0],
        f64_pattern,
    );
}

#[test]
#[ignore = "requires a GPU adapter"]
fn dash_phase_far_from_the_start_matches_the_f64_pattern_at_scale_two_and_a_half() {
    check_windows(
        2.5,
        DISTANCE,
        Draw::Wire,
        &line(LENGTH, false),
        LENGTH,
        &[9_995.0],
        f64_pattern,
    );
}

/// The aligned DASHED line far from its start (R1-012, R1-013): the interior window,
/// the far end, and the start, so both end dashes are read back.
#[test]
#[ignore = "requires a GPU adapter"]
fn dashed_aligned_line_matches_the_f64_pattern_at_both_ends_at_scale_one() {
    check_windows(
        1.0,
        DISTANCE,
        Draw::Wire,
        &line(LENGTH, true),
        LENGTH,
        &[9_995.0, LENGTH - 0.1, 0.1],
        aligned_pattern_short,
    );
}

#[test]
#[ignore = "requires a GPU adapter"]
fn dashed_aligned_line_matches_the_f64_pattern_at_both_ends_at_scale_two_and_a_half() {
    check_windows(
        2.5,
        DISTANCE,
        Draw::Wire,
        &line(LENGTH, true),
        LENGTH,
        &[9_995.0, LENGTH - 0.1, 0.1],
        aligned_pattern_short,
    );
}

/// A 1,000,000-unit aligned line: its far end sits 2^28 periods from the start, so
/// the far-end dash edges must come from the split total, not from an f32 distance.
#[test]
#[ignore = "requires a GPU adapter"]
fn dashed_aligned_line_a_million_units_long_matches_at_both_ends_at_scale_one() {
    check_windows(
        1.0,
        DISTANCE,
        Draw::Wire,
        &line(LONG, true),
        LONG,
        &[LONG - 5.0, LONG - 0.1, 0.1],
        aligned_pattern_long,
    );
}

#[test]
#[ignore = "requires a GPU adapter"]
fn dashed_aligned_line_a_million_units_long_matches_at_both_ends_at_scale_two_and_a_half() {
    check_windows(
        2.5,
        DISTANCE,
        Draw::Wire,
        &line(LONG, true),
        LONG,
        &[LONG - 5.0, LONG - 0.1, 0.1],
        aligned_pattern_long,
    );
}

/// The [5,-5] aligned line at scale 2 (R1-013): 6.5-unit end dashes at both ends,
/// so the first and last gaps are equal. The camera is at about 0.25 units per
/// pixel, so the 128-unit window covers the whole line and both ends are read back.
#[test]
#[ignore = "requires a GPU adapter"]
fn dashed_aligned_five_five_line_at_scale_two_has_equal_end_gaps() {
    check_windows(
        2.0,
        DISTANCE * 500.0,
        Draw::Wire,
        &pattern_line(FIVE_LENGTH, 5.0, 5.0),
        FIVE_LENGTH,
        &[51.5],
        five_five_walk,
    );
}

/// The 94-unit [5,-5] line as the member of an INSERT, drawn through the block
/// pipeline (R1-013) at scale 2. Both solid ends are 12 units, past the pattern's
/// dash of 10, so the forced-lit end regions are read back as well as the edges.
/// Packed mode runs through block_wire.wgsl, storage mode through
/// block_wire_storage.wgsl; both ends are in one window.
#[test]
#[ignore = "requires a GPU adapter"]
fn dashed_aligned_insert_member_at_scale_two_lights_both_forced_end_dashes() {
    check_windows(
        2.0,
        DISTANCE * 500.0,
        Draw::Block,
        &pattern_line(ENDS_LENGTH, 5.0, 5.0),
        ENDS_LENGTH,
        &[47.0],
        ends_walk,
    );
}

#[test]
fn the_f64_reference_lights_the_dash_and_measures_its_edges() {
    let (lit, gap) = f64_pattern(0.001, 1.0);
    assert!(lit);
    assert!((gap - 0.001).abs() < 1e-12, "gap {gap}");
    // 0.0045 lies in the gap, just past the dash's end at DASH.
    let (lit, gap) = f64_pattern(0.0045, 1.0);
    assert!(!lit);
    assert!((gap - (0.0045 - DASH)).abs() < 1e-12, "gap {gap}");
    // At scale 2.5 the pattern is 2.5 times longer: 0.0025 is 0.001 into its dash,
    // and 0.01125 is 0.0045 into its gap.
    assert!(f64_pattern(0.0025, 2.5).0);
    assert!(!f64_pattern(0.01125, 2.5).0);
}

#[test]
fn the_aligned_reference_has_solid_ends_and_resumes_after_the_first_dash() {
    // The end dash of this line is 5/1024 at scale 1: q = (L − 1/256)/(3/512) has
    // fraction 1/3, so the end dash is 1/3 of a half period more than the first dash.
    assert!((aligned_end_f64(LENGTH, DASH, PERIOD) - 5.0 / 1024.0).abs() < 1e-12);
    assert!(aligned_pattern_short(0.004, 1.0).0, "inside the start dash");
    assert!(
        !aligned_pattern_short(0.0055, 1.0).0,
        "the first gap after the start dash"
    );
    assert!(
        aligned_pattern_short(LENGTH - 0.002, 1.0).0,
        "inside the far-end dash"
    );
}

#[test]
fn the_five_five_reference_has_equal_end_gaps_at_scale_two() {
    // At scale 2 the pattern is 10 units dash and 10 units gap. The end dash is 6.5
    // units at each end, so the interior is solid to 6.5 and from 96.5 on.
    assert!((aligned_end_f64(FIVE_LENGTH, 10.0, 20.0) - 6.5).abs() < 1e-12);
    let cases = [
        (6.4, true),
        (6.6, false),
        (16.4, false),
        (16.6, true),
        (86.4, true),
        (86.6, false),
        (96.4, false),
        (96.6, true),
    ];
    for (x, lit) in cases {
        assert_eq!(five_five_walk(x, 2.0).0, lit, "arc length {x}");
    }
}

#[test]
fn the_long_end_reference_lights_past_the_pattern_at_scale_two() {
    // The end dash is 12 units at scale 2. At 93 the pattern alone is in a gap (the
    // interior walk is at 11 of its 20-unit period), but the solid end lights it.
    assert!((aligned_end_f64(ENDS_LENGTH, 10.0, 20.0) - 12.0).abs() < 1e-12);
    assert!(ends_walk(93.0, 2.0).0, "inside the forced far-end dash");
    assert!(ends_walk(1.0, 2.0).0, "inside the forced start dash");
}
