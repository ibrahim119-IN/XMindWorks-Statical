//! The state hatch of a structural object (S1-B): the drawing-only hatch that
//! shows a column's state. Walls reuse it.
//!
//! Patterns, as Ibrahim's drawings show them: continuous ANSI31, stopped
//! ANSI37, planted SOLID, wrapped SQUARE at scale 1.5. His drawings are metric
//! with the imperial pattern definitions, whose spacing is 1/25.4 of the
//! catalogue's metric one. So each pattern is drawn at
//! `his scale x (1 metre in drawing units) / 25.4`, which gives the same
//! physical spacing in metre and millimetre drawings (ANSI31: 0.125 m).

use codec::entities::hatch::{BoundaryEdge, BoundaryPath, BoundaryPathFlags, PolylineEdge};
use codec::entities::{Hatch, HatchPattern, HatchPatternType};
use codec::types::{Vector2, Vector3};

use crate::scene::model::hatch_patterns;

use super::{ColumnState, SlabType, StructError};

/// Millimetres in an inch: the ratio between the metric catalogue's pattern
/// units and the imperial definitions the states were drawn with.
pub(crate) const METRIC_PER_IMPERIAL: f64 = 25.4;

/// The catalogue pattern a state is drawn with, and its scale in the imperial
/// definitions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatePattern {
    pub name: &'static str,
    pub scale: f64,
    pub solid: bool,
}

/// The hatch pattern a column state is drawn with.
pub fn state_pattern(state: ColumnState) -> StatePattern {
    let look = super::style::StructStyle::builtin().hatch(super::style::HatchKind::state(state));
    StatePattern {
        name: &look.pattern,
        scale: look.scale.unwrap_or(1.0),
        solid: look.pattern.eq_ignore_ascii_case("SOLID"),
    }
}

/// The scale a pattern is drawn at in a drawing where one metre is
/// `metre_in_units` drawing units: `imperial_scale` times that, over 25.4.
pub fn drawing_scale(imperial_scale: f64, metre_in_units: f64) -> f64 {
    imperial_scale * metre_in_units / METRIC_PER_IMPERIAL
}

/// The hatch that fills `outline`, a closed loop in the object's own frame
/// (`normal`, `elevation`), with the pattern of `state`. `metre_in_units` is one
/// metre in drawing units. The boundary is not yet linked to its object: the
/// caller attaches it when the object has a handle.
pub fn state_hatch(
    outline: &[Vector2],
    normal: Vector3,
    elevation: f64,
    state: ColumnState,
    metre_in_units: f64,
) -> Result<Hatch, StructError> {
    let pattern = state_pattern(state);
    let mut hatch = Hatch::new();
    hatch.normal = normal;
    hatch.elevation = elevation;
    hatch.is_associative = true;
    hatch.pattern_type = HatchPatternType::Predefined;
    hatch.pattern_angle = 0.0;
    if pattern.solid {
        hatch.is_solid = true;
        hatch.pattern = HatchPattern::solid();
        hatch.pattern_scale = 1.0;
    } else {
        let entry = hatch_patterns::find_builtin(pattern.name)
            .ok_or(StructError::MissingPattern(pattern.name))?;
        let scale = drawing_scale(pattern.scale, metre_in_units);
        let mut lines = hatch_patterns::build_dxf_pattern(entry);
        for line in &mut lines.lines {
            line.base_point = Vector2::new(line.base_point.x * scale, line.base_point.y * scale);
            line.offset = Vector2::new(line.offset.x * scale, line.offset.y * scale);
            for dash in &mut line.dash_lengths {
                *dash *= scale;
            }
        }
        hatch.is_solid = false;
        hatch.pattern = lines;
        hatch.pattern_scale = scale;
    }
    let flags = BoundaryPathFlags::from_bits(crate::scene::loop_path_bits(0, false));
    let mut path = BoundaryPath::with_flags(flags);
    path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(
        outline.to_vec(),
        true,
    )));
    hatch.paths.push(path);
    hatch.seed_points = crate::scene::Scene::hatch_seed_points(&hatch.paths);
    Ok(hatch)
}

/// The solid fill that fills `outline`, one outer ring of a slab, as the slab's pick area. It is
/// not associative: it is bound to no outline, so editing the slab never leaves it half
/// attached; the caller adds the rings of the openings as islands. `normal` and `elevation` are
/// the slab's own frame.
pub fn area_hatch(outline: &[Vector2], normal: Vector3, elevation: f64) -> Hatch {
    let mut hatch = Hatch::new();
    hatch.normal = normal;
    hatch.elevation = elevation;
    hatch.is_associative = false;
    hatch.pattern_type = HatchPatternType::Predefined;
    hatch.pattern_angle = 0.0;
    hatch.is_solid = true;
    hatch.pattern = HatchPattern::solid();
    hatch.pattern_scale = 1.0;
    let flags = BoundaryPathFlags::from_bits(crate::scene::loop_path_bits(0, false));
    let mut path = BoundaryPath::with_flags(flags);
    path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(
        outline.to_vec(),
        true,
    )));
    hatch.paths.push(path);
    hatch.seed_points = crate::scene::Scene::hatch_seed_points(&hatch.paths);
    hatch
}

/// The pattern the hatch of a sunk slab (a solid or flat slab with a level) is drawn with: the
/// style's own, at scale 1.5 and no turn unless the drawing's style says otherwise.
pub fn sunk_pattern() -> RibPattern {
    use super::style::{HatchKind, StructStyle};
    let kind = HatchKind::SlabSunk;
    let look = StructStyle::builtin().hatch(kind);
    RibPattern {
        name: &look.pattern,
        angle_deg: kind.angle_deg(),
        scale: look.scale.unwrap_or(1.0),
    }
}

/// The pattern a hollow-block slab's ribs are drawn with: a catalogue pattern,
/// its angle in degrees and its scale in the imperial definitions, as the state
/// patterns are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RibPattern {
    pub name: &'static str,
    pub angle_deg: f64,
    pub scale: f64,
}

/// The rib pattern of a hollow-block slab, as Ibrahim's drawings show it at
/// scale 1.5: X ribs ANSI32 at 315 degrees, Y ribs ANSI32 at 45 degrees, and the
/// two-way XY slab SQUARE. A solid or flat slab has no ribs.
pub fn rib_pattern(slab_type: SlabType) -> Option<RibPattern> {
    use super::style::{HatchKind, StructStyle};
    let kind = match slab_type {
        SlabType::HollowX => HatchKind::RibsX,
        SlabType::HollowY => HatchKind::RibsY,
        SlabType::HollowXY => HatchKind::RibsXY,
        SlabType::Solid | SlabType::Flat => return None,
    };
    let look = StructStyle::builtin().hatch(kind);
    Some(RibPattern {
        name: &look.pattern,
        angle_deg: kind.angle_deg(),
        scale: look.scale.unwrap_or(1.0),
    })
}

/// The rib hatch that fills `outline`, the inner ring of a solid band, with
/// `pattern`. The stored lines are turned by the pattern angle, as the hatch
/// editor turns a catalogue pattern: the renderer and the DXF/DWG writers read
/// the stored lines, so the turn must be in them. The pattern angle is kept as
/// the hatch's metadata. `metre_in_units` is one metre in drawing units. The
/// boundary is not yet linked to its band: the caller attaches it once the band
/// has a handle.
pub fn rib_hatch(
    outline: &[Vector2],
    normal: Vector3,
    elevation: f64,
    pattern: RibPattern,
    metre_in_units: f64,
) -> Result<Hatch, StructError> {
    let entry = hatch_patterns::find_builtin(pattern.name)
        .ok_or(StructError::MissingPattern(pattern.name))?;
    let scale = drawing_scale(pattern.scale, metre_in_units);
    let mut lines = hatch_patterns::build_dxf_pattern(entry);
    for line in &mut lines.lines {
        line.base_point = Vector2::new(line.base_point.x * scale, line.base_point.y * scale);
        line.offset = Vector2::new(line.offset.x * scale, line.offset.y * scale);
        for dash in &mut line.dash_lengths {
            *dash *= scale;
        }
    }
    let angle = pattern.angle_deg.to_radians();
    crate::entities::hatch::rotate_pattern_geometry(&mut lines, angle);
    let mut hatch = Hatch::new();
    hatch.normal = normal;
    hatch.elevation = elevation;
    hatch.is_associative = true;
    hatch.pattern_type = HatchPatternType::Predefined;
    hatch.pattern_angle = angle;
    hatch.is_solid = false;
    hatch.pattern = lines;
    hatch.pattern_scale = scale;
    let flags = BoundaryPathFlags::from_bits(crate::scene::loop_path_bits(0, false));
    let mut path = BoundaryPath::with_flags(flags);
    path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(
        outline.to_vec(),
        true,
    )));
    hatch.paths.push(path);
    hatch.seed_points = crate::scene::Scene::hatch_seed_points(&hatch.paths);
    Ok(hatch)
}

/// Change only the pattern; paths and their associative boundary handles stay put.
pub(crate) fn apply_style(
    hatch: &mut Hatch,
    look: &super::style::HatchStyle,
    angle_deg: f64,
    metre: f64,
) -> Result<(), String> {
    hatch.pattern_type = HatchPatternType::Predefined;
    hatch.pattern_angle = angle_deg.to_radians();
    if look.pattern.eq_ignore_ascii_case("SOLID") {
        hatch.is_solid = true;
        hatch.pattern = HatchPattern::solid();
        hatch.pattern_scale = 1.0;
        return Ok(());
    }
    let entry = hatch_patterns::resolve(&look.pattern)
        .map_err(|error| error.describe())?
        .ok_or_else(|| format!("Unknown hatch pattern \"{}\".", look.pattern))?;
    let imperial = look
        .scale
        .ok_or_else(|| "Scale must be greater than zero.".to_owned())?;
    if !imperial.is_finite() || !metre.is_finite() {
        return Err("Scale must be a finite number.".to_owned());
    }
    let scale = drawing_scale(imperial, metre);
    if !scale.is_finite() {
        return Err("Scale must be a finite number.".to_owned());
    }
    if imperial <= 0.0 || scale <= 0.0 {
        return Err("Scale must be greater than zero.".to_owned());
    }
    let mut pattern = hatch_patterns::build_dxf_pattern(&entry);
    for line in &mut pattern.lines {
        line.base_point = Vector2::new(line.base_point.x * scale, line.base_point.y * scale);
        line.offset = Vector2::new(line.offset.x * scale, line.offset.y * scale);
        for dash in &mut line.dash_lengths {
            *dash *= scale;
        }
    }
    crate::entities::hatch::rotate_pattern_geometry(&mut pattern, hatch.pattern_angle);
    if pattern.lines.iter().any(|line| {
        !line.angle.is_finite()
            || !line.base_point.x.is_finite()
            || !line.base_point.y.is_finite()
            || !line.offset.x.is_finite()
            || !line.offset.y.is_finite()
            || line.dash_lengths.iter().any(|dash| !dash.is_finite())
    }) {
        return Err("Scale must be a finite number.".to_owned());
    }
    hatch.is_solid = false;
    hatch.pattern = pattern;
    hatch.pattern_scale = scale;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The distance between neighbouring lines of one family, as the column
    /// hatch test reads it: the offset across the line's own direction.
    fn spacing(line: &codec::entities::HatchPatternLine) -> f64 {
        let (sin, cos) = line.angle.sin_cos();
        (line.offset.x * -sin + line.offset.y * cos).abs()
    }

    fn square(size: f64) -> Vec<Vector2> {
        [(0.0, 0.0), (size, 0.0), (size, size), (0.0, size)]
            .into_iter()
            .map(|(x, y)| Vector2::new(x, y))
            .collect()
    }

    #[test]
    fn structural_hatch_paths_are_external_and_not_derived() {
        let outline = square(4.0);
        let normal = Vector3::new(0.0, 0.0, 1.0);
        let rib = rib_pattern(SlabType::HollowX).expect("ribs");
        for hatch in [
            state_hatch(&outline, normal, 0.0, ColumnState::Continuous, 1.0).unwrap(),
            rib_hatch(&outline, normal, 0.0, rib, 1.0).unwrap(),
        ] {
            assert_eq!(hatch.paths.len(), 1);
            assert!(hatch.paths[0].flags.is_external());
            assert!(!hatch.paths[0].flags.is_derived());
        }
    }

    #[test]
    fn rib_patterns_follow_the_slab_type() {
        assert_eq!(
            rib_pattern(SlabType::HollowX),
            Some(RibPattern {
                name: "ANSI32",
                angle_deg: 315.0,
                scale: 1.5,
            })
        );
        assert_eq!(
            rib_pattern(SlabType::HollowY).map(|p| (p.name, p.angle_deg)),
            Some(("ANSI32", 45.0))
        );
        assert_eq!(
            rib_pattern(SlabType::HollowXY).map(|p| (p.name, p.angle_deg)),
            Some(("SQUARE", 0.0))
        );
        assert_eq!(rib_pattern(SlabType::Solid), None);
        assert_eq!(rib_pattern(SlabType::Flat), None);
    }

    #[test]
    fn the_sunk_slab_hatch_is_ansi37_at_scale_one_and_a_half_and_follows_the_drawing_unit() {
        let sunk = sunk_pattern();
        assert_eq!((sunk.name, sunk.angle_deg, sunk.scale), ("ANSI37", 0.0, 1.5));
        let normal = Vector3::new(0.0, 0.0, 1.0);
        let in_metres = rib_hatch(&square(4.0), normal, 0.0, sunk, 1.0).unwrap();
        let in_millimetres = rib_hatch(&square(4000.0), normal, 0.0, sunk, 1000.0).unwrap();
        for hatch in [&in_metres, &in_millimetres] {
            assert_eq!(hatch.pattern.name, "ANSI37");
            assert!(!hatch.is_solid);
            assert_eq!(hatch.paths.len(), 1);
            assert!(hatch.paths[0].flags.is_external());
        }
        assert_eq!(in_metres.pattern.lines.len(), in_millimetres.pattern.lines.len());
        for (metre_line, millimetre_line) in in_metres
            .pattern
            .lines
            .iter()
            .zip(&in_millimetres.pattern.lines)
        {
            let (a, b) = (spacing(metre_line), spacing(millimetre_line));
            assert!(a > 0.0 && (b - 1000.0 * a).abs() <= 1.0e-9 * b, "{a} {b}");
        }
    }

    #[test]
    fn ansi32_at_scale_one_and_a_half_is_point_five_six_two_five_metres_apart() {
        // ANSI32 is 0.375 in apart in the imperial definition: 0.375 x 1.5
        // imperial = 0.5625 m in a metre drawing, and 562.5 mm in a mm one.
        for (metre, pattern) in [
            (1.0, SlabType::HollowX),
            (1000.0, SlabType::HollowX),
            (1.0, SlabType::HollowY),
        ] {
            let rib = rib_pattern(pattern).expect("a hollow slab has ribs");
            let hatch =
                rib_hatch(&square(4.0), Vector3::new(0.0, 0.0, 1.0), 0.0, rib, metre).unwrap();
            assert_eq!(hatch.pattern.name, "ANSI32");
            assert!(!hatch.is_solid);
            assert!(hatch.is_associative);
            for line in &hatch.pattern.lines {
                let actual = spacing(line);
                let expected = 0.5625 * metre;
                assert!(
                    (actual - expected).abs() <= 1.0e-9 * expected,
                    "spacing {actual} != {expected} (unit {metre})"
                );
            }
        }
    }

    #[test]
    fn x_ribs_are_stored_parallel_to_x_and_y_ribs_parallel_to_y() {
        // The stored lines are the rib directions: the renderer and the DXF/DWG
        // writers read them, not the pattern angle. Lines are parallel to an axis
        // when their angle is that axis's angle modulo a half turn.
        let stored = |slab: SlabType| {
            let rib = rib_pattern(slab).expect("ribs");
            let hatch =
                rib_hatch(&square(4.0), Vector3::new(0.0, 0.0, 1.0), 0.0, rib, 1.0).unwrap();
            assert!((hatch.pattern_angle - rib.angle_deg.to_radians()).abs() < 1e-12);
            hatch
                .pattern
                .lines
                .iter()
                .map(|line| line.angle)
                .collect::<Vec<_>>()
        };
        let parallel = |angle: f64, axis: f64| {
            let turn = (angle - axis).rem_euclid(std::f64::consts::PI);
            turn < 1e-9 || std::f64::consts::PI - turn < 1e-9
        };
        let x_lines = stored(SlabType::HollowX);
        assert!(!x_lines.is_empty());
        for angle in x_lines {
            assert!(
                parallel(angle, 0.0),
                "X rib stored at {}°",
                angle.to_degrees()
            );
        }
        let y_lines = stored(SlabType::HollowY);
        assert!(!y_lines.is_empty());
        for angle in y_lines {
            assert!(
                parallel(angle, std::f64::consts::FRAC_PI_2),
                "Y rib stored at {}°",
                angle.to_degrees()
            );
        }
    }

    #[test]
    fn two_way_ribs_are_square_at_their_own_spacing() {
        let rib = rib_pattern(SlabType::HollowXY).expect("ribs");
        let hatch = rib_hatch(&square(4.0), Vector3::new(0.0, 0.0, 1.0), 0.0, rib, 1.0).unwrap();
        assert_eq!(hatch.pattern.name, "SQUARE");
        assert!(hatch.pattern.lines.len() >= 2);
        // SQUARE is 0.125 in apart in the imperial definition: 0.1875 m at scale 1.5.
        for line in &hatch.pattern.lines {
            assert!(
                (spacing(line) - 0.1875).abs() < 1e-9,
                "spacing {}",
                spacing(line)
            );
        }
    }
}
