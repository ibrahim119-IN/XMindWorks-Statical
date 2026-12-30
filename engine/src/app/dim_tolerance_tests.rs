//! Tolerance text is drawn with the real metrics of the measurement's text style
//! and with AutoCAD's box rules (T4-A). Each form goes through DIMLINEAR with its
//! DIMSTYLE settings. The vertical expectations are AutoCAD 2027's exploded
//! geometry for the same 100-unit dimension (probes T1, T2 and T4).

#[cfg(test)]
use crate::app::test_outcome::succeeds;
use super::OpenCADStudio;
use crate::command::StepInput;
use crate::entities::dimension::{baked_dimension_text_entity, baked_dimension_tolerance_entities};
use crate::entities::text_support::{resolve_text_style, text_local_bounds};
use codec::entities::{Dimension, Text};
use codec::tables::DimStyle;
use codec::types::Handle;
use codec::{CadDocument, EntityType};
use glam::DVec3;

/// AutoCAD's stack pitch in multiples of the half's height (probes T2 and T4).
const STACK_PITCH: f64 = 1.35448;
/// The dimension text point of the 100-unit DIMLINEAR, at the middle of its line.
const CENTRE_X: f64 = 50.0;

fn dimension_handles(app: &OpenCADStudio) -> Vec<Handle> {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Dimension(_) => Some(entity.common().handle),
            _ => None,
        })
        .collect()
}

/// Commit a horizontal 100-unit DIMLINEAR through the command path, with
/// `configure` applied to the current DIMSTYLE first.
fn dimension_with_style(configure: impl FnOnce(&mut DimStyle)) -> (OpenCADStudio, Handle) {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    let mut style = DimStyle::new("Tolerance");
    configure(&mut style);
    app.tabs[i].scene.document.dim_styles.add(style).unwrap();
    app.tabs[i].scene.document.header.current_dimstyle_name = "Tolerance".into();
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMLINEAR"));
    for point in [
        DVec3::ZERO,
        DVec3::new(100.0, 0.0, 0.0),
        DVec3::new(50.0, 20.0, 0.0),
    ] {
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(point)));
    }
    let created: Vec<Handle> = dimension_handles(&app)
        .into_iter()
        .filter(|handle| !before.contains(handle))
        .collect();
    assert_eq!(created.len(), 1, "one dimension committed");
    (app, created[0])
}

fn dimension_entity(app: &OpenCADStudio, dimension: Handle) -> &Dimension {
    match app.tabs[app.active_tab]
        .scene
        .document
        .get_entity(dimension)
    {
        Some(EntityType::Dimension(dimension)) => dimension,
        _ => panic!("dimension expected"),
    }
}

/// The measurement's primary text and its tolerance lines, as the live picture
/// and the exploded geometry both draw them.
fn primary_and_tolerance(app: &OpenCADStudio, dimension: Handle) -> (Text, Vec<Text>) {
    let doc: &CadDocument = &app.tabs[app.active_tab].scene.document;
    let dim = dimension_entity(app, dimension);
    let Some(EntityType::Text(primary)) = baked_dimension_text_entity(dim, doc, 1.0) else {
        panic!("a text measurement expected")
    };
    let tolerance = baked_dimension_tolerance_entities(dim, doc, 1.0)
        .into_iter()
        .map(|entity| match entity {
            EntityType::Text(text) => text,
            _ => panic!("tolerance lines are text"),
        })
        .collect();
    (primary, tolerance)
}

/// Pen advance and ink middle of one line, from the renderer's own metrics.
fn line_metrics(value: &str, height: f64, style: &str, doc: &CadDocument) -> (f64, f64) {
    let font = resolve_text_style(style, doc);
    let bounds = text_local_bounds(
        &font.font_name,
        value,
        height as f32,
        font.width_factor,
        font.oblique_angle,
    )
    .expect("inked text");
    (
        f64::from(bounds.advance),
        f64::from(bounds.ink_min[1] + bounds.ink_max[1]) * 0.5,
    )
}

/// The baseline of a middle-aligned measurement: its anchor less the middle of
/// its inked extent.
fn primary_baseline(primary: &Text, doc: &CadDocument) -> f64 {
    let (_, ink_middle) = line_metrics(&primary.value, primary.height, &primary.style, doc);
    primary.insertion_point.y - ink_middle
}

/// Width of the tolerance block: its widest line.
fn block_width(tolerance: &[Text], doc: &CadDocument) -> f64 {
    tolerance
        .iter()
        .map(|line| line_metrics(&line.value, line.height, &line.style, doc).0)
        .fold(0.0, f64::max)
}

#[test]
fn symmetric_tolerance_is_centred_on_the_measurement_line() {
    // AutoCAD 2027, probe T1: DIMTFAC 0.5, DIMTOLJ 1, DIMTXT 2.5.
    let (app, dimension) = dimension_with_style(|style| {
        style.dimtxt = 2.5;
        style.dimtfac = 0.5;
        style.dimtol = true;
        style.dimlim = false;
        style.dimtp = 0.05;
        style.dimtm = 0.05;
        style.dimtolj = 1;
        style.dimdec = 2;
        style.dimtdec = 2;
        style.dimtzin = 0;
    });
    let doc = &app.tabs[app.active_tab].scene.document;
    let (primary, tolerance) = primary_and_tolerance(&app, dimension);
    assert_eq!(tolerance.len(), 1, "a symmetric tolerance is one line");
    let line = &tolerance[0];
    assert_eq!(line.value, "±0.05");
    assert!((line.height - 1.25).abs() < 1e-12, "half the text height");
    // Middle: the tolerance's box is centred on the measurement's box, which is
    // (2.5 - 1.25) / 2 = 0.625 above the tolerance baseline (AutoCAD: 0.625).
    let offset = line.insertion_point.y - primary_baseline(&primary, doc);
    assert!((offset - 0.625).abs() < 1e-9, "offset {offset}");
    // The measurement and its tolerance form one line, centred on the text point.
    let (primary_advance, _) = line_metrics(&primary.value, primary.height, &primary.style, doc);
    let tolerance_width = block_width(&tolerance, doc);
    assert!(
        (primary.insertion_point.x + tolerance_width * 0.5 - CENTRE_X).abs() < 1e-9,
        "whole line centred on the text point"
    );
    // No gap: the tolerance begins where the measurement's advance ends.
    let tolerance_left = line.insertion_point.x;
    let measurement_left = primary.insertion_point.x - primary_advance * 0.5;
    assert!((tolerance_left - (measurement_left + primary_advance)).abs() < 1e-9);
}

#[test]
fn bottom_aligned_deviation_stacks_its_halves_at_the_stack_pitch() {
    // AutoCAD 2027, probe T2: +0.05 / -0.02, DIMTFAC 1, DIMTOLJ 0 (bottom).
    let (app, dimension) = dimension_with_style(|style| {
        style.dimtxt = 2.5;
        style.dimtfac = 1.0;
        style.dimtol = true;
        style.dimlim = false;
        style.dimtp = 0.05;
        style.dimtm = 0.02;
        style.dimtolj = 0;
        style.dimdec = 2;
        style.dimtdec = 2;
        style.dimtzin = 0;
    });
    let doc = &app.tabs[app.active_tab].scene.document;
    let (primary, tolerance) = primary_and_tolerance(&app, dimension);
    assert_eq!(tolerance.len(), 2, "a deviation is two lines");
    let (upper, lower) = (&tolerance[0], &tolerance[1]);
    assert_eq!(upper.value, "+0.05");
    assert_eq!(lower.value, "-0.02");
    assert!((upper.height - 2.5).abs() < 1e-12 && (lower.height - 2.5).abs() < 1e-12);
    // Bottom: the lower half's baseline is the measurement's baseline (AutoCAD: exact).
    let base = primary_baseline(&primary, doc);
    assert!((lower.insertion_point.y - base).abs() < 1e-9);
    // The upper half sits one stack pitch above it (AutoCAD: 3.38620 at height 2.5).
    let pitch = upper.insertion_point.y - lower.insertion_point.y;
    assert!((pitch - STACK_PITCH * 2.5).abs() < 1e-9, "pitch {pitch}");
    // The whole line stays centred on the text point.
    let tolerance_width = block_width(&tolerance, doc);
    assert!(
        (primary.insertion_point.x + tolerance_width * 0.5 - CENTRE_X).abs() < 1e-9,
        "whole line centred on the text point"
    );
}

#[test]
fn top_aligned_deviation_puts_the_upper_half_on_the_measurement_top() {
    // AutoCAD 2027, probe T4: +0.05 / -0.02, DIMTFAC 0.8, DIMTOLJ 2 (top).
    let (app, dimension) = dimension_with_style(|style| {
        style.dimtxt = 2.5;
        style.dimtfac = 0.8;
        style.dimtol = true;
        style.dimlim = false;
        style.dimtp = 0.05;
        style.dimtm = 0.02;
        style.dimtolj = 2;
        style.dimdec = 2;
        style.dimtdec = 2;
        style.dimtzin = 0;
    });
    let doc = &app.tabs[app.active_tab].scene.document;
    let (primary, tolerance) = primary_and_tolerance(&app, dimension);
    let (upper, lower) = (&tolerance[0], &tolerance[1]);
    assert!((upper.height - 2.0).abs() < 1e-12, "DIMTFAC 0.8 of 2.5");
    // Top: the upper half's box top meets the measurement's top (AutoCAD: exact).
    let base = primary_baseline(&primary, doc);
    let upper_top = upper.insertion_point.y + upper.height;
    assert!((upper_top - (base + primary.height)).abs() < 1e-9);
    // Pitch at height 2.0 (AutoCAD: 2.70896).
    let pitch = upper.insertion_point.y - lower.insertion_point.y;
    assert!((pitch - STACK_PITCH * 2.0).abs() < 1e-9, "pitch {pitch}");
}

#[test]
fn exploded_dimension_keeps_its_tolerance_as_text() {
    let (app, dimension) = dimension_with_style(|style| {
        style.dimtxt = 2.5;
        style.dimtfac = 1.0;
        style.dimtol = true;
        style.dimlim = false;
        style.dimtp = 0.05;
        style.dimtm = 0.02;
        style.dimtolj = 0;
        style.dimdec = 2;
        style.dimzin = 0;
        style.dimtdec = 2;
        style.dimtzin = 0;
    });
    let doc = &app.tabs[app.active_tab].scene.document;
    let entity = doc.get_entity(dimension).expect("dimension").clone();
    let texts: Vec<String> = crate::modules::draw::modify::explode::explode_entity(&entity, doc)
        .into_iter()
        .filter_map(|piece| match piece {
            EntityType::Text(text) => Some(text.value),
            _ => None,
        })
        .collect();
    assert!(
        texts.contains(&"100.00".to_string()),
        "measurement: {texts:?}"
    );
    assert!(texts.contains(&"+0.05".to_string()), "upper: {texts:?}");
    assert!(texts.contains(&"-0.02".to_string()), "lower: {texts:?}");
}

#[test]
fn without_a_tolerance_the_measurement_is_centred_alone() {
    let (app, dimension) = dimension_with_style(|style| {
        style.dimtxt = 2.5;
        style.dimtol = false;
        style.dimlim = false;
        style.dimdec = 2;
    });
    let doc = &app.tabs[app.active_tab].scene.document;
    let (primary, tolerance) = primary_and_tolerance(&app, dimension);
    assert!(tolerance.is_empty());
    let (primary_advance, _) = line_metrics(&primary.value, primary.height, &primary.style, doc);
    assert!((primary.insertion_point.x - CENTRE_X).abs() < 1e-9);
    assert!(primary_advance > 0.0);
}

/// The upper (measurement) and lower (tolerance) halves of a limits pair.
fn limits_halves(app: &OpenCADStudio, dimension: Handle) -> (Text, Text) {
    let (primary, tolerance) = primary_and_tolerance(app, dimension);
    assert_eq!(
        tolerance.len(),
        1,
        "a limits pair's lower limit is one text"
    );
    (primary, tolerance.into_iter().next().unwrap())
}

/// DIMLIM 1 with DIMTP 0.05 and DIMTM 0.02 on a 100-unit DIMLINEAR.
fn limits_style(tfac: f64, tolj: i16) -> impl FnOnce(&mut DimStyle) {
    move |style| {
        style.dimtxt = 2.5;
        style.dimtfac = tfac;
        style.dimtad = 0;
        style.dimtol = false;
        style.dimlim = true;
        style.dimtp = 0.05;
        style.dimtm = 0.02;
        style.dimtolj = tolj;
        style.dimdec = 2;
        style.dimtdec = 2;
        style.dimtzin = 0;
        style.dimzin = 0;
    }
}

#[test]
fn limits_halves_match_autocad_middle_and_bottom_alignment() {
    // AutoCAD 2027, probes L1 (DIMTFAC 0.5, DIMTOLJ 1), L5 (DIMTFAC 0.5, DIMTOLJ 0),
    // L2 and L4 (DIMTFAC 1, DIMTOLJ 0 and 1): the middle and bottom stacks coincide.
    for (tfac, tolj, upper_y, lower_y, height) in [
        (0.5, 1, 20.208333, 18.515234, 1.25),
        (0.5, 0, 20.208333, 18.515234, 1.25),
        (1.0, 0, 20.416667, 17.030468, 2.5),
        (1.0, 1, 20.416667, 17.030468, 2.5),
    ] {
        let (app, dimension) = dimension_with_style(limits_style(tfac, tolj));
        let (upper, lower) = limits_halves(&app, dimension);
        assert_eq!(upper.value, "100.05");
        assert_eq!(lower.value, "99.98");
        assert!(
            (upper.height - height).abs() < 1e-12,
            "half height at DIMTFAC {tfac}"
        );
        assert!(
            (lower.height - height).abs() < 1e-12,
            "half height at DIMTFAC {tfac}"
        );
        assert!(
            (upper.insertion_point.y - upper_y).abs() < 1e-5,
            "upper at DIMTFAC {tfac} DIMTOLJ {tolj}: {}",
            upper.insertion_point.y
        );
        assert!(
            (lower.insertion_point.y - lower_y).abs() < 1e-5,
            "lower at DIMTFAC {tfac} DIMTOLJ {tolj}: {}",
            lower.insertion_point.y
        );
    }
}

#[test]
fn limits_halves_match_autocad_top_alignment() {
    // AutoCAD 2027, probes L3 (DIMTFAC 0.8) and L6 (DIMTFAC 1), DIMTOLJ 2.
    for (tfac, upper_y, lower_y, height) in [
        (0.8, 20.375625, 17.666667, 2.0),
        (1.0, 20.469532, 17.083333, 2.5),
    ] {
        let (app, dimension) = dimension_with_style(limits_style(tfac, 2));
        let (upper, lower) = limits_halves(&app, dimension);
        assert!((upper.height - height).abs() < 1e-12);
        assert!(
            (upper.insertion_point.y - upper_y).abs() < 1e-5,
            "upper at DIMTFAC {tfac}: {}",
            upper.insertion_point.y
        );
        assert!(
            (lower.insertion_point.y - lower_y).abs() < 1e-5,
            "lower at DIMTFAC {tfac}: {}",
            lower.insertion_point.y
        );
    }
}

#[test]
fn limits_halves_are_one_stack_pitch_apart_and_centred_on_the_text_point() {
    let (app, dimension) = dimension_with_style(limits_style(0.5, 1));
    let doc = &app.tabs[app.active_tab].scene.document;
    let (upper, lower) = limits_halves(&app, dimension);
    let pitch = upper.insertion_point.y - lower.insertion_point.y;
    assert!((pitch - 1.35448 * 1.25).abs() < 1e-5, "pitch {pitch}");
    for half in [&upper, &lower] {
        let (advance, _) = line_metrics(&half.value, half.height, &half.style, doc);
        assert!(
            (half.insertion_point.x + advance * 0.5 - CENTRE_X).abs() < 1e-9,
            "{} centred on the text point",
            half.value
        );
    }
}

#[test]
fn exploded_limits_keep_both_halves_as_text() {
    let (app, dimension) = dimension_with_style(limits_style(0.5, 1));
    let doc = &app.tabs[app.active_tab].scene.document;
    let entity = doc.get_entity(dimension).expect("dimension").clone();
    let texts: Vec<String> = crate::modules::draw::modify::explode::explode_entity(&entity, doc)
        .into_iter()
        .filter_map(|piece| match piece {
            EntityType::Text(text) => Some(text.value),
            _ => None,
        })
        .collect();
    assert!(texts.contains(&"100.05".to_string()), "{texts:?}");
    assert!(texts.contains(&"99.98".to_string()), "{texts:?}");
}

#[test]
fn deviation_middle_stack_sits_the_centre_offset_below_the_centred_pitch() {
    // AutoCAD 2027 probes T5 and D2: the lower half sits half a stack pitch below
    // the measurement's middle baseline, less 0.0105728 x the half height.
    let (app, dimension) = dimension_with_style(|style| {
        style.dimtxt = 2.5;
        style.dimtfac = 1.0;
        style.dimtol = true;
        style.dimlim = false;
        style.dimtp = 0.05;
        style.dimtm = 0.02;
        style.dimtolj = 1;
        style.dimdec = 2;
        style.dimtdec = 2;
        style.dimtzin = 0;
    });
    let doc = &app.tabs[app.active_tab].scene.document;
    let (primary, tolerance) = primary_and_tolerance(&app, dimension);
    let base = primary_baseline(&primary, doc);
    let (upper, lower) = (&tolerance[0], &tolerance[1]);
    let expected_lower = base - (1.35448 * 2.5) / 2.0 - 0.0105728 * 2.5;
    assert!(
        (lower.insertion_point.y - expected_lower).abs() < 1e-9,
        "lower {} vs {expected_lower}",
        lower.insertion_point.y
    );
    let pitch = upper.insertion_point.y - lower.insertion_point.y;
    assert!((pitch - 1.35448 * 2.5).abs() < 1e-9, "pitch {pitch}");
}

// The Properties palette shows one Measurement row, and it is the value the
// text reports: a 100 unit dimension at DIMLFAC 2.5 reads 250.0000 (AutoCAD
// writes the same DIMLFAC-applied value to DXF group 42).
#[test]
fn properties_show_one_measurement_with_dimlfac_applied() {
    use crate::scene::model::object::PropValue;
    let (app, dimension) = dimension_with_style(|style| {
        style.dimlfac = 2.5;
    });
    let i = app.active_tab;
    let entity = app.tabs[i]
        .scene
        .document
        .get_entity(dimension)
        .expect("dimension")
        .clone();
    let (sections, _) = app.entity_property_sections(i, dimension, &entity, &Vec::new(), None, 0);
    let rows: Vec<String> = sections
        .iter()
        .flat_map(|section| section.props.iter())
        .filter(|prop| prop.field == "measurement")
        .map(|prop| match &prop.value {
            PropValue::ReadOnly(value) => value.clone(),
            _ => String::from("<not read-only>"),
        })
        .collect();
    assert_eq!(rows, vec!["250.0000".to_string()], "Measurement rows: {rows:?}");
}
