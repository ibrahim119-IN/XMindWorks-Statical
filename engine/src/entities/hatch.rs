use codec::entities::{BoundaryEdge, Hatch};
use kernel::geom2d::{
    Arc as KernelArc, Curve as KernelCurve, Ellipse as KernelEllipse,
    EllipseArc as KernelEllipseArc, Line as KernelLine, NurbsCurve as KernelNurbs,
    Parameterization, Polyline as KernelPolyline, PolylineVertex as KernelVertex,
};
use crate::t;

use crate::command::EntityTransform;
use crate::entities::common::{center_grip, circle_grip, edit_angle_prop as edit_angle, edit_prop as edit, parse_row_number, ro_prop as ro};
use crate::entities::traits::{FallbackTess, Grippable, PropertyEditable, Transformable};
use crate::scene::model::object::{GripApply, GripDef, PropSection, PropValue, Property};
use crate::scene::convert::tess_util::FallbackGeometry;
use crate::scene::model::wire_model::SnapHint;

/// Whether island detection `style` fills a loop `depth` levels deep in its hatch
/// (0 is an outer loop, 1 an island directly inside one, and so on). The hatch
/// keeps every loop; the style decides which of them fill. Normal fills every
/// loop under even-odd, Outer only the outer loops and their direct islands, and
/// Ignore only the outer loops.
pub(crate) fn island_style_fills(
    style: codec::entities::HatchStyleType,
    depth: usize,
) -> bool {
    match style {
        codec::entities::HatchStyleType::Normal => true,
        codec::entities::HatchStyleType::Outer => depth <= 1,
        codec::entities::HatchStyleType::Ignore => depth == 0,
    }
}

/// The area enclosed by the hatch boundary paths, under the hatch's style. `Err` when a
/// boundary curve cannot be drawn to its chord tolerance, so no area is reported for it.
pub(crate) fn boundary_area_checked(
    h: &Hatch,
) -> Result<f64, kernel::tessellation::TessellationLimit<[f64; 2]>> {
    let mut path_areas = Vec::new();
    let mut rings = Vec::new();
    let mut text_boxes = Vec::new();
    for path in &h.paths {
        let mut path_area = 0.0;
        let directions = crate::scene::hatch_path_directions(path)?;
        let curves = path.edges.iter().filter_map(edge_curve);
        for (curve, direction) in curves.zip(directions) {
            path_area += direction * curve.enclosed_area();
        }
        path_areas.push(path_area.abs());
        rings.push(crate::scene::hatch_path_ring(path)?.unwrap_or_default());
        text_boxes.push(path.flags.is_textbox());
    }
    let depths = kernel::geom2d::ring_nesting_depths(&rings);
    // A TEXT island's box is drawn as a gap but does not count in the area, as AutoCAD
    // 2027 reports it (plan/autocad/logs/h3c-i3-text-normal2.log: 6000 with the box kept).
    Ok(path_areas
        .into_iter()
        .zip(depths)
        .zip(text_boxes)
        .filter(|&((_, depth), textbox)| !textbox && island_style_fills(h.style, depth))
        .map(|((area, depth), _)| if depth % 2 == 0 { area } else { -area })
        .sum::<f64>()
        .abs())
}

/// `boundary_area_checked` for tests, where a chord limit is a failed expectation.
#[cfg(test)]
pub(crate) fn boundary_area(h: &Hatch) -> f64 {
    boundary_area_checked(h).expect("the hatch boundary is within its chord limit")
}

/// A hatch boundary edge as a kernel curve in the hatch OCS.
pub(crate) fn edge_curve(edge: &BoundaryEdge) -> Option<KernelCurve> {
    Some(match edge {
        BoundaryEdge::Line(l) => KernelCurve::Line(KernelLine {
            start: [l.start.x, l.start.y],
            end: [l.end.x, l.end.y],
        }),
        BoundaryEdge::CircularArc(a) => {
            let (start, end) = if a.counter_clockwise {
                (a.start_angle, a.end_angle)
            } else {
                (
                    std::f64::consts::TAU - a.end_angle,
                    std::f64::consts::TAU - a.start_angle,
                )
            };
            KernelCurve::Arc(KernelArc {
                centre: [a.center.x, a.center.y],
                radius: a.radius,
                start_angle: start,
                end_angle: end,
            })
        }
        BoundaryEdge::EllipticArc(e) => {
            let major = (e.major_axis_endpoint.x, e.major_axis_endpoint.y);
            let radius = major.0.hypot(major.1);
            if radius < 1e-12 {
                return None;
            }
            let (start, end) = if e.counter_clockwise {
                (e.start_angle, e.end_angle)
            } else {
                (
                    std::f64::consts::TAU - e.end_angle,
                    std::f64::consts::TAU - e.start_angle,
                )
            };
            KernelCurve::Ellipse(KernelEllipseArc {
                ellipse: KernelEllipse {
                    centre: [e.center.x, e.center.y],
                    major_radius: radius,
                    minor_radius: radius * e.minor_axis_ratio,
                    major_axis: [major.0 / radius, major.1 / radius],
                },
                start_parameter: start,
                end_parameter: end,
            })
        }
        BoundaryEdge::Polyline(poly) => {
            let vertices: Vec<KernelVertex> = poly
                .vertices
                .iter()
                .map(|v| KernelVertex {
                    position: [v.x, v.y],
                    // A boundary polyline stores its bulge in the vertex's
                    // third component.
                    bulge: v.z,
                })
                .collect();
            if vertices.len() < 2 {
                return None;
            }
            KernelCurve::Polyline(KernelPolyline {
                vertices,
                closed: poly.is_closed,
            })
        }
        BoundaryEdge::Spline(s) => {
            let control: Vec<[f64; 2]> = s.control_points.iter().map(|p| [p.x, p.y]).collect();
            // A boundary spline's control points carry their weight in the
            // third component; for a polynomial one it is unset and the
            // kernel's own default of all-ones applies.
            let weights = s
                .rational
                .then(|| s.control_points.iter().map(|p| p.z).collect::<Vec<f64>>());
            let curve = KernelNurbs::new(
                s.degree.max(1) as usize,
                control,
                s.knots.clone(),
                weights,
            )
            .or_else(|| {
                // A fit-point boundary spline, interpolated the same way a
                // SPLINE entity's is.
                let fit: Vec<[f64; 2]> = s.fit_points.iter().map(|p| [p.x, p.y]).collect();
                KernelNurbs::interpolate(&fit, None, None, Parameterization::Chord)
            })?;
            KernelCurve::Nurbs(curve)
        }
    })
}

/// Mean of every boundary edge point (OCS) — the centroid used to place the
/// pattern-origin grip on the hatch body. `None` when there are no boundary
/// points.
fn boundary_centroid(h: &Hatch) -> Option<(f64, f64)> {
    let mut sx = 0.0;
    let mut sy = 0.0;
    let mut n = 0.0;
    let mut add = |x: f64, y: f64| {
        sx += x;
        sy += y;
        n += 1.0;
    };
    for path in &h.paths {
        for edge in &path.edges {
            match edge {
                BoundaryEdge::Polyline(p) => {
                    for v in &p.vertices {
                        add(v.x, v.y);
                    }
                }
                BoundaryEdge::Line(l) => {
                    add(l.start.x, l.start.y);
                    add(l.end.x, l.end.y);
                }
                BoundaryEdge::CircularArc(a) => add(a.center.x, a.center.y),
                BoundaryEdge::EllipticArc(e) => add(e.center.x, e.center.y),
                BoundaryEdge::Spline(s) => {
                    if !s.fit_points.is_empty() {
                        for p in &s.fit_points {
                            add(p.x, p.y);
                        }
                    } else {
                        for p in &s.control_points {
                            add(p.x, p.y);
                        }
                    }
                }
            }
        }
    }
    (n > 0.0).then(|| (sx / n, sy / n))
}

/// Most pattern line pieces one EXPLODE of a hatch writes. A pattern past it is refused
/// with the count, not cut short.
pub(crate) const EXPLODE_PIECE_LIMIT: usize = 1_000_000;

/// A piece shorter than this is a touch where a line grazes the boundary, not a piece: AutoCAD
/// writes none for it.
const PIECE_MIN_LENGTH: f64 = 1.0e-9;

/// The pattern of a hatch as EXPLODE writes it: each piece of each pattern line inside the
/// filled loops, in the hatch's own plane (OCS).
///
/// The loops are the exact curves of the boundary paths, so a piece ends on the true curve.
/// The filled loops follow the island style, as the fill does: Normal fills every loop under
/// even-odd, Outer the outer loops and their direct islands, Ignore only the outer loops.
/// A dash is a piece, a gap is none, and the dash sequence starts at each line's base point. A
/// dot (a zero-length dash) is a zero-length piece at its start, as AutoCAD writes it.
///
/// `Err` names why the hatch cannot be exploded: a solid or gradient fill (AutoCAD's own
/// refusal), a pattern with no lines, a boundary edge it cannot read, a pattern made only of
/// dots (no period to walk), or more pieces than [`EXPLODE_PIECE_LIMIT`].
pub(crate) fn exploded_pattern_segments(h: &Hatch) -> Result<Vec<[[f64; 2]; 2]>, String> {
    if h.is_solid || h.gradient_color.enabled {
        return Err(t!("Cannot explode HATCH").into_owned());
    }
    if h.pattern.lines.is_empty() {
        return Err(t!("The hatch has no pattern lines to explode.").into_owned());
    }
    let tolerance = kernel::geom2d::Tolerance::default();

    // One exact loop per boundary path.
    let mut loops: Vec<Vec<KernelCurve>> = Vec::new();
    for path in &h.paths {
        let mut curves = Vec::with_capacity(path.edges.len());
        for edge in &path.edges {
            match edge_curve(edge) {
                Some(curve) => curves.push(curve),
                None => {
                    return Err(t!("The hatch boundary cannot be read for EXPLODE.").into_owned())
                }
            }
        }
        if !curves.is_empty() {
            loops.push(curves);
        }
    }
    // A loop's depth is how many other loops enclose its start.
    let starts: Vec<[f64; 2]> = loops.iter().map(|curves| curves[0].point_at(0.0)).collect();
    let mut boundary: Vec<KernelCurve> = Vec::new();
    for (index, curves) in loops.iter().enumerate() {
        let depth = loops
            .iter()
            .enumerate()
            .filter(|(other, outer)| {
                *other != index && kernel::geom2d::contains(outer, starts[index], tolerance)
            })
            .count();
        if island_style_fills(h.style, depth) {
            boundary.extend(curves.iter().cloned());
        }
    }
    if boundary.is_empty() {
        return Err(t!("The hatch has no area to explode.").into_owned());
    }
    let (low, high) = boundary_box(h);

    let mut segments: Vec<[[f64; 2]; 2]> = Vec::new();
    for line in &h.pattern.lines {
        let (sin, cos) = line.angle.sin_cos();
        let direction = [cos, sin];
        let perpendicular = [-sin, cos];
        let step = [line.offset.x, line.offset.y];
        let base = [line.base_point.x, line.base_point.y];
        let step_across = step[0] * perpendicular[0] + step[1] * perpendicular[1];
        if !step_across.is_finite() || step_across.abs() < 1.0e-9 {
            return Err(t!("A pattern line has no spacing to explode.").into_owned());
        }
        let period: f64 = line.dash_lengths.iter().map(|dash| dash.abs()).sum();
        if !line.dash_lengths.is_empty() && period <= PIECE_MIN_LENGTH {
            // Only dots and no spacing between them: there is no period to walk.
            return Err(t!("EXPLODE of a pattern made only of dots is not supported yet.").into_owned());
        }

        // The lines base + k·step whose offset across the lines reaches the boundary's box.
        let mut across = [f64::INFINITY, f64::NEG_INFINITY];
        for corner in [
            [low[0], low[1]],
            [high[0], low[1]],
            [low[0], high[1]],
            [high[0], high[1]],
        ] {
            let offset = (corner[0] - base[0]) * perpendicular[0]
                + (corner[1] - base[1]) * perpendicular[1];
            across[0] = across[0].min(offset);
            across[1] = across[1].max(offset);
        }
        let first = (across[0] / step_across).floor() - 1.0;
        let last = (across[1] / step_across).ceil() + 1.0;
        if !(first.is_finite() && last.is_finite()) || last - first > EXPLODE_PIECE_LIMIT as f64 {
            return Err(crate::tf!(
                "The pattern is too fine to explode: more than {EXPLODE_PIECE_LIMIT} lines.",
                EXPLODE_PIECE_LIMIT = EXPLODE_PIECE_LIMIT
            )
            .into_owned());
        }
        for k in first as i64..=last as i64 {
            let origin = [base[0] + k as f64 * step[0], base[1] + k as f64 * step[1]];
            let spans = kernel::geom2d::inside_spans(
                &boundary,
                &KernelCurve::XLine(kernel::geom2d::XLine {
                    base: origin,
                    direction,
                }),
                tolerance,
            );
            for [t0, t1] in spans {
                if t1 - t0 <= PIECE_MIN_LENGTH {
                    continue;
                }
                if period <= 0.0 || line.dash_lengths.is_empty() {
                    segments.push([point_on(origin, direction, t0), point_on(origin, direction, t1)]);
                } else {
                    // The dash sequence walked from the line's base, as the fill walks it. A
                    // zero-length entry is a dot: AutoCAD writes it as a LINE of no length at
                    // the dash's start, so it is written here at that point.
                    let mut seg_t = t0 - t0.rem_euclid(period);
                    let mut index = 0usize;
                    let mut walked = 0usize;
                    while seg_t <= t1 + PIECE_MIN_LENGTH {
                        let dash = line.dash_lengths[index];
                        if dash == 0.0 {
                            if seg_t >= t0 - PIECE_MIN_LENGTH {
                                let dot = point_on(origin, direction, seg_t);
                                segments.push([dot, dot]);
                            }
                        } else if dash > 0.0 {
                            let a = seg_t.max(t0);
                            let b = (seg_t + dash).min(t1);
                            if b - a > PIECE_MIN_LENGTH {
                                segments.push([
                                    point_on(origin, direction, a),
                                    point_on(origin, direction, b),
                                ]);
                            }
                        }
                        seg_t += dash.abs();
                        index = (index + 1) % line.dash_lengths.len();
                        walked += 1;
                        if segments.len() > EXPLODE_PIECE_LIMIT || walked > EXPLODE_PIECE_LIMIT {
                            return Err(crate::tf!(
                                "The pattern is too fine to explode: more than {EXPLODE_PIECE_LIMIT} lines.", EXPLODE_PIECE_LIMIT = EXPLODE_PIECE_LIMIT
                            )
                            .into_owned());
                        }
                    }
                }
                if segments.len() > EXPLODE_PIECE_LIMIT {
                    return Err(crate::tf!(
                        "The pattern is too fine to explode: more than {EXPLODE_PIECE_LIMIT} lines.", EXPLODE_PIECE_LIMIT = EXPLODE_PIECE_LIMIT
                    )
                    .into_owned());
                }
            }
        }
    }
    Ok(segments)
}

fn point_on(origin: [f64; 2], direction: [f64; 2], t: f64) -> [f64; 2] {
    [origin[0] + t * direction[0], origin[1] + t * direction[1]]
}

/// The box of a non-empty list of points.
fn point_box(points: &[[f64; 2]]) -> ([f64; 2], [f64; 2]) {
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    for point in points {
        for axis in 0..2 {
            low[axis] = low[axis].min(point[axis]);
            high[axis] = high[axis].max(point[axis]);
        }
    }
    (low, high)
}

/// A box that certainly holds every boundary path of `h`, in the hatch OCS. It is used only
/// to bound which pattern lines are walked, so it errs on the large side: a curve's own
/// extent, and a bulge's sagitta, are included.
fn boundary_box(h: &Hatch) -> ([f64; 2], [f64; 2]) {
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    let mut add = |x: f64, y: f64| {
        low[0] = low[0].min(x);
        low[1] = low[1].min(y);
        high[0] = high[0].max(x);
        high[1] = high[1].max(y);
    };
    for path in &h.paths {
        for edge in &path.edges {
            match edge {
                BoundaryEdge::Line(l) => {
                    add(l.start.x, l.start.y);
                    add(l.end.x, l.end.y);
                }
                BoundaryEdge::CircularArc(a) => {
                    add(a.center.x - a.radius, a.center.y - a.radius);
                    add(a.center.x + a.radius, a.center.y + a.radius);
                }
                BoundaryEdge::EllipticArc(e) => {
                    let major = e.major_axis_endpoint.x.hypot(e.major_axis_endpoint.y);
                    add(e.center.x - major, e.center.y - major);
                    add(e.center.x + major, e.center.y + major);
                }
                BoundaryEdge::Polyline(p) => {
                    let n = p.vertices.len();
                    for (index, v) in p.vertices.iter().enumerate() {
                        add(v.x, v.y);
                        if p.is_closed || index + 1 < n {
                            let w = &p.vertices[(index + 1) % n];
                            // A bulged segment bows out by at most |bulge| · chord / 2.
                            let chord = (w.x - v.x).hypot(w.y - v.y);
                            let bow = v.z.abs() * chord * 0.5;
                            add(v.x - bow, v.y - bow);
                            add(v.x + bow, v.y + bow);
                        }
                    }
                }
                BoundaryEdge::Spline(s) => {
                    // A spline lies within the hull of its control points. A fit-point
                    // spline is bounded by its fit points with a generous margin.
                    if s.control_points.is_empty() {
                        let fit: Vec<[f64; 2]> = s.fit_points.iter().map(|p| [p.x, p.y]).collect();
                        if !fit.is_empty() {
                            let (fit_low, fit_high) = point_box(&fit);
                            let margin = 0.25
                                * (fit_high[0] - fit_low[0]).abs().max((fit_high[1] - fit_low[1]).abs());
                            add(fit_low[0] - margin, fit_low[1] - margin);
                            add(fit_high[0] + margin, fit_high[1] + margin);
                        }
                    } else {
                        for p in &s.control_points {
                            add(p.x, p.y);
                        }
                    }
                }
            }
        }
    }
    if !low[0].is_finite() {
        return ([0.0; 2], [0.0; 2]);
    }
    (low, high)
}

/// Scale a catalog pattern about its intrinsic coordinate origin.
/// Pattern lines loaded from DXF/DWG are rendered prebaked, so their metadata
/// scale is not applied again by the renderer.
pub(crate) fn scale_pattern_geometry(
    pattern: &mut codec::entities::HatchPattern,
    factor: f64,
) {
    let (origin_x, origin_y) = (0.0, 0.0);
    for line in pattern.lines.iter_mut() {
        line.base_point.x = origin_x + (line.base_point.x - origin_x) * factor;
        line.base_point.y = origin_y + (line.base_point.y - origin_y) * factor;
        line.offset.x *= factor;
        line.offset.y *= factor;
        for dash in line.dash_lengths.iter_mut() {
            *dash *= factor;
        }
    }
}

/// Rotate a catalog pattern about its intrinsic coordinate origin.
/// This keeps the line angle, base point and world-space offset in sync.
pub(crate) fn rotate_pattern_geometry(
    pattern: &mut codec::entities::HatchPattern,
    angle: f64,
) {
    let (sin, cos) = angle.sin_cos();
    let (origin_x, origin_y) = (0.0, 0.0);
    for line in pattern.lines.iter_mut() {
        line.angle += angle;
        let (x, y) = (
            line.base_point.x - origin_x,
            line.base_point.y - origin_y,
        );
        line.base_point.x = origin_x + x * cos - y * sin;
        line.base_point.y = origin_y + x * sin + y * cos;
        let (x, y) = (line.offset.x, line.offset.y);
        line.offset.x = x * cos - y * sin;
        line.offset.y = x * sin + y * cos;
    }
}

/// Move every stored line by the same amount, preserving the pattern phase.
pub(crate) fn translate_pattern_geometry(
    pattern: &mut codec::entities::HatchPattern,
    dx: f64,
    dy: f64,
) {
    for line in pattern.lines.iter_mut() {
        line.base_point.x += dx;
        line.base_point.y += dy;
    }
}

/// Read the hatch background colour from its `HATCHBACKGROUNDCOLOR` extended
/// data (group 1071, packed true colour: high byte = colour method, low three =
/// RGB). `None` when unset or not a true-colour value.
pub fn background_color(h: &Hatch) -> Option<codec::types::Color> {
    let rec = h.common.extended_data.get_record("HATCHBACKGROUNDCOLOR")?;
    let raw = rec.values.iter().find_map(|v| match v {
        codec::xdata::XDataValue::Integer32(n) => Some(*n as u32),
        _ => None,
    })?;
    match (raw >> 24) & 0xFF {
        // Colour-method byte: C0 = ByLayer, C1 = ByBlock, C2 = true colour,
        // C3 = ACI index.
        0xC0 => Some(codec::types::Color::ByLayer),
        0xC1 => Some(codec::types::Color::ByBlock),
        0xC2 => Some(codec::types::Color::Rgb {
            r: ((raw >> 16) & 0xFF) as u8,
            g: ((raw >> 8) & 0xFF) as u8,
            b: (raw & 0xFF) as u8,
        }),
        0xC3 => Some(codec::types::Color::Index((raw & 0xFF) as u8)),
        _ => None,
    }
}

/// Pack an RGB colour into a `HATCHBACKGROUNDCOLOR` group-1071 true-colour word.
pub fn pack_background_color(c: &codec::types::Color) -> i32 {
    use codec::types::Color;
    (match c {
        Color::ByLayer => 0xC0000000u32,
        Color::ByBlock => 0xC1000000u32,
        Color::Index(i) => 0xC3000000u32 | (*i as u8 as u32),
        _ => {
            let (r, g, b) = c.rgb().unwrap_or((255, 255, 255));
            0xC2000000u32 | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
        }
    }) as i32
}

/// Replace (or insert) the hatch's `HATCHBACKGROUNDCOLOR` extended-data record,
/// preserving every other application's records.
pub fn set_background_color(h: &mut Hatch, c: &codec::types::Color) {
    use codec::xdata::{ExtendedDataRecord, XDataValue};
    const APP: &str = "HATCHBACKGROUNDCOLOR";
    let kept: Vec<ExtendedDataRecord> = h
        .common
        .extended_data
        .records()
        .iter()
        .filter(|r| r.application_name != APP)
        .cloned()
        .collect();
    h.common.extended_data.clear();
    for r in kept {
        h.common.extended_data.add_record(r);
    }
    let mut rec = ExtendedDataRecord::new(APP);
    rec.add_value(XDataValue::Integer32(pack_background_color(c)));
    h.common.extended_data.add_record(rec);
}

/// Remove the hatch's `HATCHBACKGROUNDCOLOR` extended-data record (background
/// off), preserving every other application's records.
pub fn clear_background_color(h: &mut Hatch) {
    use codec::xdata::ExtendedDataRecord;
    const APP: &str = "HATCHBACKGROUNDCOLOR";
    let kept: Vec<ExtendedDataRecord> = h
        .common
        .extended_data
        .records()
        .iter()
        .filter(|r| r.application_name != APP)
        .cloned()
        .collect();
    h.common.extended_data.clear();
    for r in kept {
        h.common.extended_data.add_record(r);
    }
}

fn associative_property(h: &Hatch) -> Property {
    if h
        .paths
        .iter()
        .any(|path| !path.boundary_handles.is_empty())
    {
        Property {
            label: t!("Associative").into_owned(),
            field: "associative",
            value: PropValue::BoolToggle {
                field: "associative",
                value: h.is_associative,
            },
        }
    } else {
        ro(
            t!("Associative").as_ref(),
            "associative",
            if h.is_associative {
                t!("Yes").into_owned()
            } else {
                t!("No").into_owned()
            },
        )
    }
}

fn properties(h: &Hatch) -> Vec<PropSection> {
    let pattern_type = match h.pattern_type {
        codec::entities::HatchPatternType::Predefined => "Predefined",
        codec::entities::HatchPatternType::UserDefined => "User Defined",
        codec::entities::HatchPatternType::Custom => "Custom",
    };
    let style = match h.style {
        codec::entities::HatchStyleType::Normal => "Normal",
        codec::entities::HatchStyleType::Outer => "Outer",
        codec::entities::HatchStyleType::Ignore => "Ignore",
    };
    // A boundary past its chord limit shows the limit in place of the area, not a stale number.
    let area = match boundary_area_checked(h) {
        Ok(area) => crate::entities::common::format_area(area),
        Err(limit) => crate::scene::chord_limit_message("Area", &limit),
    };
    let g = &h.gradient_color;
    let default_col = codec::types::Color::Index(7);
    let grad_c1 = g.colors.first().map(|e| e.color).unwrap_or(default_col);
    let grad_c2 = g.colors.get(1).map(|e| e.color).unwrap_or(default_col);
    let bg_on = background_color(h).is_some();
    let bg_col = background_color(h).unwrap_or(default_col);

    if g.enabled {
        // ── Gradient fill ──────────────────────────────────────────────────
        let grad_type = if g.is_single_color { "One color" } else { "Two color" };
        let (kind, inverted) =
            crate::scene::model::hatch_model::GradientKind::from_name(&g.name);
        let mut pattern_props = vec![
            ro(t!("Type").as_ref(), "fill_kind", t!("Gradient").into_owned()),
            Property {
                label: t!("Color mode").into_owned(),
                field: "fill_type",
                value: PropValue::Choice {
                    selected: grad_type.to_string(),
                    options: vec!["One color".into(), "Two color".into()],
                },
            },
            Property {
                label: t!("Gradient type").into_owned(),
                field: "gradient_type",
                value: PropValue::Choice {
                    selected: kind.choice_label(inverted).to_string(),
                    options: crate::scene::model::hatch_model::GradientKind::CHOICES
                        .iter()
                        .map(|(kind, inverted)| kind.choice_label(*inverted).to_string())
                        .collect(),
                },
            },
            Property {
                label: t!("Color 1").into_owned(),
                field: "gradient_color_1",
                value: PropValue::ColorChoice(grad_c1),
            },
        ];
        if g.is_single_color {
            pattern_props.push(edit(
                t!("Tint/Shade").as_ref(),
                "gradient_tint",
                g.color_tint.clamp(0.0, 1.0),
            ));
        } else {
            pattern_props.push(Property {
                label: t!("Color 2").into_owned(),
                field: "gradient_color_2",
                value: PropValue::ColorChoice(grad_c2),
            });
        }
        pattern_props.push(edit_angle(
            t!("Angle").as_ref(),
            "pattern_angle",
            g.angle.to_degrees(),
        ));
        pattern_props.push(Property {
            label: t!("Centered").into_owned(),
            field: "gradient_centered",
            value: PropValue::BoolToggle {
                field: "gradient_centered",
                value: g.shift < 0.5,
            },
        });

        return vec![
            PropSection {
                title: t!("Pattern").into_owned(),
                props: pattern_props,
            },
            PropSection {
                title: t!("Geometry").into_owned(),
                props: vec![
                    edit(t!("Elevation").as_ref(), "elevation", h.elevation),
                    ro(t!("Area").as_ref(), "area", area.clone()),
                    ro(t!("Cumulative area").as_ref(), "cumulative_area", area.clone()),
                ],
            },
            PropSection {
                title: t!("Misc").into_owned(),
                props: vec![
                    associative_property(h),
                    ro(t!("Annotative").as_ref(), "annotative", String::new()),
                    Property {
                        label: t!("Island detection style").into_owned(),
                        field: "style",
                        value: PropValue::Choice {
                            selected: style.to_string(),
                            options: vec!["Normal".into(), "Outer".into(), "Ignore".into()],
                        },
                    },
                ],
            },
        ];
    }


    // ── Hatch (pattern / solid) ────────────────────────────────────────────
    // Show only controls used by the selected fill type.
    let type_row = if h.is_solid {
        ro(t!("Type").as_ref(), "fill_kind", t!("Solid").into_owned())
    } else {
        Property {
            label: t!("Type").into_owned(),
            field: "pattern_type_label",
            value: PropValue::Choice {
                selected: pattern_type.to_string(),
                options: vec!["Predefined".into(), "User Defined".into(), "Custom".into()],
            },
        }
    };
    let pattern_name_row = Property {
        label: t!("Pattern name").into_owned(),
        field: "pattern_name",
        value: PropValue::HatchPatternChoice(h.pattern.name.clone()),
    };
    let associative_row = associative_property(h);
    let double_row = Property {
        label: t!("Double").into_owned(),
        field: "double",
        value: PropValue::BoolToggle {
            field: "double",
            value: h.is_double,
        },
    };
    let island_row = Property {
        label: t!("Island detection style").into_owned(),
        field: "style",
        value: PropValue::Choice {
            selected: style.to_string(),
            options: vec!["Normal".into(), "Outer".into(), "Ignore".into()],
        },
    };
    let spacing_row = edit(t!("Spacing").as_ref(), "spacing", h.pattern_scale);

    let mut pattern_props = vec![type_row, pattern_name_row];
    pattern_props.push(ro(t!("Annotative").as_ref(), "annotative", String::new()));
    if !h.is_solid {
        pattern_props.push(edit_angle(
            t!("Angle").as_ref(),
            "pattern_angle",
            h.pattern_angle.to_degrees(),
        ));
        if matches!(
            h.pattern_type,
            codec::entities::HatchPatternType::UserDefined
        ) {
            pattern_props.push(spacing_row);
            pattern_props.push(double_row);
        } else {
            pattern_props.push(edit(t!("Scale").as_ref(), "pattern_scale", h.pattern_scale));
            // The hatch origin the pattern is based at: the same point LIST and DXF give.
            let origin = h.pattern_origin();
            pattern_props.push(edit(t!("Origin X").as_ref(), "origin_x", origin.x));
            pattern_props.push(edit(t!("Origin Y").as_ref(), "origin_y", origin.y));
            if h.pattern.name.to_ascii_uppercase().starts_with("ISO") {
                pattern_props.push(edit(
                    t!("ISO pen width").as_ref(),
                    "iso_pen_width",
                    h.pattern_scale,
                ));
            }
        }
    }
    pattern_props.push(associative_row);
    pattern_props.push(island_row);
    pattern_props.push(Property {
        label: t!("Background").into_owned(),
        field: "bg_enabled",
        value: PropValue::BoolToggle {
            field: "bg_enabled",
            value: bg_on,
        },
    });

    let mut sections = vec![
        PropSection {
            title: t!("Pattern").into_owned(),
            props: pattern_props,
        },
        PropSection {
            title: t!("Geometry").into_owned(),
            props: vec![
                edit(t!("Elevation").as_ref(), "elevation", h.elevation),
                ro(t!("Area").as_ref(), "area", area.clone()),
                ro(t!("Cumulative area").as_ref(), "cumulative_area", area.clone()),
            ],
        },
    ];
    if bg_on {
        if let Some(sec) = sections.first_mut() {
            sec.props.push(Property {
                label: t!("Background color").into_owned(),
                field: "background_color",
                value: PropValue::ColorChoice(bg_col),
            });
        }
    }
    sections
}

/// Sets a one-colour gradient's second stop to the shade or tint of its first colour at
/// the gradient's tint, as AutoCAD stores it (the 463 entry at 1.0; 462 is the tint). A
/// two-colour gradient is left as it is.
pub(crate) fn refresh_single_colour_stop(
    gradient: &mut codec::entities::hatch::HatchGradientPattern,
) {
    if !gradient.is_single_color {
        return;
    }
    let Some(first) = gradient.colors.first().map(|entry| entry.color.clone()) else {
        return;
    };
    let base = crate::scene::convert::tess_util::aci_to_rgba(&first);
    let shade = crate::scene::gradient_tint_color(base, gradient.color_tint as f32);
    let channel = |value: f32| (value * 255.0).round().clamp(0.0, 255.0) as u8;
    gradient.colors = vec![
        codec::entities::hatch::GradientColorEntry { value: 0.0, color: first },
        codec::entities::hatch::GradientColorEntry {
            value: 1.0,
            color: codec::types::Color::Rgb {
                r: channel(shade[0]),
                g: channel(shade[1]),
                b: channel(shade[2]),
            },
        },
    ];
}

fn apply_geom_prop(h: &mut Hatch, field: &str, value: &str) {
    use codec::entities::{HatchPatternType, HatchStyleType};
    // Non-numeric fields (bool toggles / enum choices) — handled before the
    // f64 parse below, which would otherwise reject their string values.
    match field {
        // Background on/off (#415): off removes the HATCHBACKGROUNDCOLOR
        // record entirely (no background), on seeds a white one for the
        // colour picker to change.
        "bg_enabled" => {
            if background_color(h).is_some() {
                clear_background_color(h);
            } else {
                set_background_color(h, &codec::types::Color::ByLayer);
            }
            return;
        }
        "double" => {
            h.is_double = if value == "toggle" {
                !h.is_double
            } else {
                value == "true"
            };
            return;
        }
        "associative" => {
            let requested = if value == "toggle" {
                !h.is_associative
            } else {
                value == "true"
            };
            // An associative flag without source handles is inert and cannot
            // update from boundary edits. Only enable it when a real
            // relationship is available; disabling retains the handles so the
            // user can turn it back on later.
            if !requested
                || h.paths
                    .iter()
                    .any(|path| !path.boundary_handles.is_empty())
            {
                h.is_associative = requested;
            }
            return;
        }
        "pattern_type_label" => {
            let requested = match value {
                "Predefined" => HatchPatternType::Predefined,
                "User Defined" => HatchPatternType::UserDefined,
                "Custom" => HatchPatternType::Custom,
                _ => h.pattern_type,
            };
            if requested != h.pattern_type {
                let old_origin = h.pattern_origin();
                h.pattern_type = requested;
                h.is_solid = false;
                match requested {
                    HatchPatternType::UserDefined => {
                        // Rebuild user-defined geometry from its parameters.
                        h.pattern = codec::entities::HatchPattern::new("_USER");
                    }
                    HatchPatternType::Predefined => {
                        if let Some(entry) =
                            crate::scene::model::hatch_patterns::find("ANSI31")
                        {
                            let mut pattern =
                                crate::scene::model::hatch_patterns::build_dxf_pattern(entry);
                            scale_pattern_geometry(&mut pattern, h.pattern_scale);
                            rotate_pattern_geometry(&mut pattern, h.pattern_angle);
                            translate_pattern_geometry(&mut pattern, old_origin.x, old_origin.y);
                            h.pattern = pattern;
                        }
                    }
                    HatchPatternType::Custom => {}
                }
            }
            return;
        }
        "style" => {
            h.style = match value {
                "Normal" => HatchStyleType::Normal,
                "Outer" => HatchStyleType::Outer,
                "Ignore" => HatchStyleType::Ignore,
                _ => h.style,
            };
            return;
        }
        "fill_type" => {
            let one_color = value == "One color";
            if one_color && !h.gradient_color.is_single_color {
                h.gradient_color.color_tint = 1.0;
            }
            h.gradient_color.is_single_color = one_color;
            refresh_single_colour_stop(&mut h.gradient_color);
            return;
        }
        "gradient_type" => {
            use crate::scene::model::hatch_model::GradientKind;
            if let Some((kind, invert)) = GradientKind::from_choice_label(value) {
                h.gradient_color.name = kind.dxf_name(invert).to_string();
            }
            return;
        }
        "gradient_centered" => {
            let centered = if value == "toggle" {
                h.gradient_color.shift >= 0.5
            } else {
                value == "true"
            };
            h.gradient_color.shift = if centered { 0.0 } else { 1.0 };
            return;
        }
        _ => {}
    }
    let Some(v) = parse_row_number(field, value) else {
        return;
    };
    match field {
        "pattern_angle" if h.gradient_color.enabled => {
            h.gradient_color.angle = v.to_radians();
            h.pattern_angle = v.to_radians();
        }
        "gradient_tint" if h.gradient_color.enabled => {
            h.gradient_color.color_tint = v.clamp(0.0, 1.0);
            refresh_single_colour_stop(&mut h.gradient_color);
        }
        "pattern_angle" => {
            let angle = v.to_radians();
            let delta = angle - h.pattern_angle;
            h.rotate_pattern_about_origin(delta);
            h.pattern_angle = angle;
        }
        // The stored pattern lines are the FINAL rendered geometry (offsets,
        // base points and dashes in world units — see the prebaked path in
        // hatch_model_from_dxf), so changing the scale must rescale them by
        // the ratio or the edit has no visible effect (#415).
        "pattern_scale" if v > 0.0 => {
            let old = h.pattern_scale;
            if old > 1e-12 {
                let k = v / old;
                h.scale_pattern_about_origin(k);
            }
            h.pattern_scale = v;
        }
        // Scale every pattern line's offset so the first line's spacing = v,
        // preserving the relative spacing between lines.
        "spacing" if v > 0.0 => {
            h.pattern_scale = v;
            if matches!(
                h.pattern_type,
                codec::entities::HatchPatternType::UserDefined
            ) {
                h.pattern.lines.clear();
                h.pattern.name = "_USER".to_string();
            }
        }
        // Origin rows are the hatch origin itself; set_pattern_origin moves the pattern
        // lines with it, so the origin and the pattern stay one owner's state.
        "origin_x" => {
            let origin = h.pattern_origin();
            h.set_pattern_origin(codec::types::Vector2::new(v, origin.y));
        }
        "origin_y" => {
            let origin = h.pattern_origin();
            h.set_pattern_origin(codec::types::Vector2::new(origin.x, v));
        }
        "iso_pen_width" if v > 0.0 => {
            let old = h.pattern_scale;
            if old > 1e-12 {
                h.scale_pattern_about_origin(v / old);
            }
            h.pattern_scale = v;
        }
        "elevation" => h.elevation = v,
        _ => {}
    }
}

fn apply_transform(h: &mut Hatch, t: &EntityTransform) {
    crate::scene::view::transform::apply_standard_entity_transform(h, t, |entity, p1, p2| {
        // Keep boundary directions, angles, and sweeps consistent.
        let t = crate::scene::view::transform::reflection_about_xy_line(p1, p2);
        codec::entities::Entity::apply_transform(entity, &t);
    });
}

impl PropertyEditable for Hatch {
    fn geometry_properties(&self, _text_style_names: &[String]) -> Vec<PropSection> {
        properties(self)
    }

    fn apply_geom_prop(&mut self, field: &str, value: &str) {
        apply_geom_prop(self, field, value);
    }
}

#[cfg(test)]
mod grip_precision_tests {
    use super::*;
    use codec::entities::hatch::{BoundaryEdge, BoundaryPath, LineEdge};
    use codec::types::Vector2;

    /// Dragging a boundary vertex moves it by exactly the delta from its f64
    /// position, even at survey coordinates where f32 spacing is 0.03.
    #[test]
    fn boundary_grip_drag_keeps_the_f64_position() {
        let mut hatch = Hatch::default();
        let mut path = BoundaryPath::new();
        path.edges.push(BoundaryEdge::Line(LineEdge {
            start: Vector2::new(500000.1, 0.0),
            end: Vector2::new(500010.0, 0.0),
        }));
        hatch.paths.push(path);
        hatch.apply_grip(0, GripApply::Translate(glam::DVec3::new(0.001, 0.0, 0.0)));
        let BoundaryEdge::Line(line) = &hatch.paths[0].edges[0] else {
            panic!("expected a line edge");
        };
        assert!((line.start.x - 500000.101).abs() < 1e-9, "{}", line.start.x);
    }
}

impl Transformable for Hatch {
    fn apply_transform(&mut self, t: &EntityTransform) {
        apply_transform(self, t);
    }
}

// ── Grip editing ───────────────────────────────────────────────────────────

/// Assign sequential grip IDs across all boundary paths and edges.
/// Exposed control points per edge type:
///   Polyline       → each vertex (x, y)
///   Line           → start, end
///   CircularArc    → center
///   EllipticArc    → center
///   Spline         → fit points if present, else control points (x, y)
impl Grippable for Hatch {
    fn grips(&self) -> Vec<GripDef> {
        let elev = self.elevation;
        let mut out = Vec::new();
        let mut id = 0usize;
        // Grip 0 = pattern-origin handle, shown at the hatch centroid (only when a
        // pattern exists). Dragging it moves the pattern tiling origin; boundary
        // grips follow from the next id.
        if let Some(l0) = self.pattern.lines.first() {
            let (gx, gy) =
                boundary_centroid(self).unwrap_or((l0.base_point.x, l0.base_point.y));
            out.push(circle_grip(id, glam::DVec3::new(gx, gy, elev)));
            id += 1;
        } else if self.is_associative {
            if let Some((gx, gy)) = boundary_centroid(self) {
                out.push(circle_grip(id, glam::DVec3::new(gx, gy, elev)));
                id += 1;
            }
        }
        // Edit associative boundaries through their source objects.
        if self.is_associative {
            return out;
        }
        for path in &self.paths {
            for edge in &path.edges {
                match edge {
                    BoundaryEdge::Polyline(p) => {
                        for v in &p.vertices {
                            out.push(center_grip(id, glam::DVec3::new(v.x, v.y, elev)));
                            id += 1;
                        }
                    }
                    BoundaryEdge::Line(l) => {
                        out.push(center_grip(
                            id,
                            glam::DVec3::new(l.start.x, l.start.y, elev),
                        ));
                        id += 1;
                        out.push(center_grip(id, glam::DVec3::new(l.end.x, l.end.y, elev)));
                        id += 1;
                    }
                    BoundaryEdge::CircularArc(a) => {
                        out.push(center_grip(
                            id,
                            glam::DVec3::new(a.center.x, a.center.y, elev),
                        ));
                        id += 1;
                    }
                    BoundaryEdge::EllipticArc(e) => {
                        out.push(center_grip(
                            id,
                            glam::DVec3::new(e.center.x, e.center.y, elev),
                        ));
                        id += 1;
                    }
                    BoundaryEdge::Spline(s) => {
                        let pts: Vec<[f64; 2]> = if !s.fit_points.is_empty() {
                            s.fit_points.iter().map(|p| [p.x, p.y]).collect()
                        } else {
                            s.control_points.iter().map(|p| [p.x, p.y]).collect()
                        };
                        for [x, y] in pts {
                            out.push(center_grip(id, glam::DVec3::new(x, y, elev)));
                            id += 1;
                        }
                    }
                }
            }
        }
        out
    }

    fn apply_grip(&mut self, grip_id: usize, apply: GripApply) {
        let elev = self.elevation;

        // A drag moves the vertex from its stored f64 position, so repeated
        // drag events never re-round it to the f32 grid.
        fn resolve(apply: &GripApply, cur: glam::DVec3) -> (f64, f64) {
            let p = match apply {
                GripApply::Absolute(p) => *p,
                GripApply::Translate(d) => cur + *d,
            };
            (p.x, p.y)
        }

        let mut id = 0usize;
        // Grip 0 = pattern origin: shift every line's base point by the delta,
        // preserving relative offsets (mirrors the origin_x / origin_y edits).
        if let Some((ox, oy)) = self
            .pattern
            .lines
            .first()
            .map(|l| (l.base_point.x, l.base_point.y))
        {
            if grip_id == id {
                let (gx, gy) = boundary_centroid(self).unwrap_or((ox, oy));
                let (dx, dy) = match apply {
                    GripApply::Absolute(point) => (point.x - gx, point.y - gy),
                    GripApply::Translate(delta) => (delta.x, delta.y),
                };
                let origin = self.pattern_origin();
                self.set_pattern_origin(codec::types::Vector2::new(origin.x + dx, origin.y + dy));
                return;
            }
            id += 1;
        }

        'outer: for path in &mut self.paths {
            for edge in &mut path.edges {
                match edge {
                    BoundaryEdge::Polyline(p) => {
                        for v in &mut p.vertices {
                            if id == grip_id {
                                let (nx, ny) =
                                    resolve(&apply, glam::DVec3::new(v.x, v.y, elev));
                                v.x = nx;
                                v.y = ny;
                                break 'outer;
                            }
                            id += 1;
                        }
                    }
                    BoundaryEdge::Line(l) => {
                        if id == grip_id {
                            let (nx, ny) = resolve(
                                &apply,
                                glam::DVec3::new(l.start.x, l.start.y, elev),
                            );
                            l.start.x = nx;
                            l.start.y = ny;
                            break 'outer;
                        }
                        id += 1;
                        if id == grip_id {
                            let (nx, ny) =
                                resolve(&apply, glam::DVec3::new(l.end.x, l.end.y, elev));
                            l.end.x = nx;
                            l.end.y = ny;
                            break 'outer;
                        }
                        id += 1;
                    }
                    BoundaryEdge::CircularArc(a) => {
                        if id == grip_id {
                            let (nx, ny) = resolve(
                                &apply,
                                glam::DVec3::new(a.center.x, a.center.y, elev),
                            );
                            a.center.x = nx;
                            a.center.y = ny;
                            break 'outer;
                        }
                        id += 1;
                    }
                    BoundaryEdge::EllipticArc(e) => {
                        if id == grip_id {
                            let (nx, ny) = resolve(
                                &apply,
                                glam::DVec3::new(e.center.x, e.center.y, elev),
                            );
                            e.center.x = nx;
                            e.center.y = ny;
                            break 'outer;
                        }
                        id += 1;
                    }
                    BoundaryEdge::Spline(s) => {
                        if !s.fit_points.is_empty() {
                            for fp in &mut s.fit_points {
                                if id == grip_id {
                                    let (nx, ny) =
                                        resolve(&apply, glam::DVec3::new(fp.x, fp.y, elev));
                                    fp.x = nx;
                                    fp.y = ny;
                                    break 'outer;
                                }
                                id += 1;
                            }
                        } else {
                            for cp in &mut s.control_points {
                                if id == grip_id {
                                    let (nx, ny) =
                                        resolve(&apply, glam::DVec3::new(cp.x, cp.y, elev));
                                    cp.x = nx;
                                    cp.y = ny;
                                    break 'outer;
                                }
                                id += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    fn grip_menu(&self, grip_id: usize) -> Vec<crate::scene::model::object::GripMenuItem> {
        use crate::scene::model::object::{GripMenuAction, GripMenuItem};
        if self.pattern.lines.is_empty() || grip_id != 0 {
            return vec![GripMenuItem {
                label: "Stretch",
                action: GripMenuAction::Stretch,
            }];
        }
        vec![
            GripMenuItem {
                label: "Stretch",
                action: GripMenuAction::Stretch,
            },
            GripMenuItem {
                label: "Origin Point",
                action: GripMenuAction::OriginPoint,
            },
            GripMenuItem {
                label: "Hatch Angle",
                action: GripMenuAction::HatchAngle,
            },
            GripMenuItem {
                label: "Hatch Scale",
                action: GripMenuAction::HatchScale,
            },
        ]
    }

    fn apply_grip_menu(&mut self, grip_id: usize, action: crate::scene::model::object::GripMenuAction) {
        use crate::scene::model::object::GripMenuAction as A;
        if grip_id == 0 && matches!(action, A::OriginPoint) {
            if let (Some((gx, gy)), Some((_ox, _oy))) = (
                boundary_centroid(self),
                self.pattern.lines.first().map(|line| (line.base_point.x, line.base_point.y)),
            ) {
                self.set_pattern_origin(codec::types::Vector2::new(gx, gy));
            }
        }
    }

    fn grip_menu_value_prompt(
        &self,
        _grip_id: usize,
        action: crate::scene::model::object::GripMenuAction,
    ) -> Option<&'static str> {
        use crate::scene::model::object::GripMenuAction as A;
        match action {
            A::HatchAngle => Some("Angle (deg)"),
            A::HatchScale => Some("Scale"),
            _ => None,
        }
    }

    fn apply_grip_menu_value(
        &mut self,
        _grip_id: usize,
        action: crate::scene::model::object::GripMenuAction,
        value: f64,
    ) {
        use crate::scene::model::object::GripMenuAction as A;
        match action {
            A::HatchAngle => {
                let angle = value.to_radians();
                let delta = angle - self.pattern_angle;
                self.rotate_pattern_about_origin(delta);
                self.pattern_angle = angle;
            }
            A::HatchScale => {
                if value > 0.0 {
                    if self.pattern_scale > 1e-12 {
                        let factor = value / self.pattern_scale;
                        self.scale_pattern_about_origin(factor);
                    }
                    self.pattern_scale = value;
                }
            }
            _ => {}
        }
    }
}

impl FallbackTess for Hatch {
    fn fallback_geometry(&self) -> FallbackGeometry {
        let normal = (self.normal.x, self.normal.y, self.normal.z);
        // Convert a 2D OCS hatch boundary point to absolute WCS.
        let to_wcs = |x: f64, y: f64| -> [f64; 3] {
            let (wx, wy, wz) =
                crate::scene::view::transform::ocs_point_to_wcs((x, y, self.elevation), normal);
            [wx, wy, wz]
        };
        // Snap candidates stay in the f64 world position of their source curve.
        let snap_at = |w: [f64; 3]| glam::DVec3::from_array(w);
        let mut pts: Vec<[f64; 3]> = Vec::new();
        let mut key_verts: Vec<[f64; 3]> = Vec::new();
        let mut snap_pts: Vec<(glam::DVec3, SnapHint)> = Vec::new();
        for path in &self.paths {
            for edge in &path.edges {
                let Some(curve) = edge_curve(edge) else {
                    continue;
                };
                let local = curve
                    .tessellate_angle(kernel::tessellation::DEFAULT_ANGLE);
                if local.len() < 2 {
                    continue;
                }
                if !pts.is_empty() {
                    pts.push([f64::NAN; 3]);
                }
                let world: Vec<[f64; 3]> = local
                    .into_iter()
                    .map(|point| to_wcs(point[0], point[1]))
                    .collect();
                match edge {
                    BoundaryEdge::Polyline(poly) => key_verts.extend(
                        poly.vertices
                            .iter()
                            .map(|point| to_wcs(point.x, point.y)),
                    ),
                    _ => key_verts.extend([world[0], *world.last().unwrap()]),
                }
                match edge {
                    BoundaryEdge::CircularArc(arc) => snap_pts.push((
                        snap_at(to_wcs(arc.center.x, arc.center.y)),
                        SnapHint::Center,
                    )),
                    BoundaryEdge::EllipticArc(ellipse) => snap_pts.push((
                        snap_at(to_wcs(ellipse.center.x, ellipse.center.y)),
                        SnapHint::Center,
                    )),
                    _ => {}
                }
                pts.extend(world);
            }
        }
        if pts.is_empty() {
            pts = vec![[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]];
        }
        (pts, snap_pts, vec![], key_verts)
    }
}
