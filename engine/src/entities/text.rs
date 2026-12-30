use codec::entities::{Text, TextHorizontalAlignment as HA, TextVerticalAlignment as VA};

use crate::command::EntityTransform;
use crate::entities::common::{
    edit_angle_prop as edit_angle, edit_prop as edit, num_prop as num_row, parse_row_number, ro_prop as ro, square_grip,
};
use crate::entities::text_support::{resolve_text_style, text_local_bounds};
use crate::entities::traits::{Grippable, PropertyEditable, Transformable, RenderConvertible};
use crate::scene::convert::acad_to_render::{GlyphRun, TextStroke, RenderEntity, RenderObject};
use crate::scene::text::font_face::Face;
use crate::scene::text::lff;
use crate::scene::model::object::{GripApply, GripDef, PropSection, PropValue, Property};
use crate::scene::model::wire_model::SnapHint;
use crate::t;

/// Combined single-line-text justification (horizontal × vertical) shown as one
/// dropdown value. Horizontal-only modes (Aligned/Middle/Fit) ignore the
/// vertical component the way the underlying alignment does.
fn text_justify_str(h: &HA, v: &VA) -> &'static str {
    match (h, v) {
        (HA::Aligned, _) => "Aligned",
        (HA::Fit, _) => "Fit",
        (HA::Middle, _) => "Middle",
        (HA::Left, VA::Baseline) => "Left",
        (HA::Center, VA::Baseline) => "Center",
        (HA::Right, VA::Baseline) => "Right",
        (HA::Left, VA::Top) => "Top left",
        (HA::Center, VA::Top) => "Top center",
        (HA::Right, VA::Top) => "Top right",
        (HA::Left, VA::Middle) => "Middle left",
        (HA::Center, VA::Middle) => "Middle center",
        (HA::Right, VA::Middle) => "Middle right",
        (HA::Left, VA::Bottom) => "Bottom left",
        (HA::Center, VA::Bottom) => "Bottom center",
        (HA::Right, VA::Bottom) => "Bottom right",
    }
}

pub(crate) fn sync_text_alignment_point(t: &mut Text) {
    let needs_alignment_point = !matches!(
        (t.horizontal_alignment, t.vertical_alignment),
        (HA::Left, VA::Baseline)
    );
    if needs_alignment_point {
        if matches!(t.horizontal_alignment, HA::Aligned | HA::Fit) {
            let point = t.alignment_point.unwrap_or(t.insertion_point);
            let dx = point.x - t.insertion_point.x;
            let dy = point.y - t.insertion_point.y;
            if dx.hypot(dy) <= 1.0e-9 {
                let span = t.height.max(1.0e-6)
                    * t.width_factor.abs().max(0.01)
                    * t.value.chars().count().max(1) as f64
                    * 0.6;
                t.alignment_point = Some(codec::types::Vector3::new(
                    t.insertion_point.x + t.rotation.cos() * span,
                    t.insertion_point.y + t.rotation.sin() * span,
                    t.insertion_point.z,
                ));
            } else {
                t.alignment_point = Some(point);
            }
        } else if t.alignment_point.is_none() {
            t.alignment_point = Some(t.insertion_point);
        }
    } else {
        t.alignment_point = None;
    }
}

fn two_point_span(t: &Text) -> Option<(f64, f64)> {
    if !matches!(t.horizontal_alignment, HA::Aligned | HA::Fit) {
        return None;
    }
    let point = t.alignment_point?;
    let dx = point.x - t.insertion_point.x;
    let dy = point.y - t.insertion_point.y;
    let distance = dx.hypot(dy);
    (distance > 1.0e-9).then(|| (distance, dy.atan2(dx)))
}

fn displayed_rotation(t: &Text) -> f64 {
    two_point_span(t).map_or(t.rotation, |(_, angle)| angle)
}

/// Resolved placement of a TEXT run: the baseline-anchored run origin (WCS xy)
/// plus every parameter needed to lay the glyphs out. Shared by `to_render` (the
/// stroke path) and the SDF-quad text collector so both place text identically.
pub struct TextPlacement {
    /// Run-local origin (glyph space `[0,0]` maps here), WCS xy, kept f64.
    pub origin: [f64; 2],
    pub height: f32,
    pub rotation: f32,
    pub width_factor: f32,
    pub oblique_angle: f32,
    pub font: String,
    /// Raw entity value (as passed to the tessellator).
    pub value: String,
    /// Full WCS insertion point, for the Insertion snap.
    pub wcs_insertion: [f64; 3],
}

/// Parse a TEXT value's `%%` control codes through opencadcodec's `parse_plain_text`
/// (the same parser MTEXT uses), then re-encode into the stroke tessellator's
/// inline grammar: specials arrive resolved to Unicode, and `%%u`/`%%o`
/// underline/overline become `\L…\l` / `\O…\o` decoration markers. A backslash
/// in the value is a character of its own in TEXT, so it is written as the
/// escape `\\`, which the tokenizer reads as one backslash. This keeps TEXT
/// parsing in opencadcodec rather than OCS's own tokenizer.
pub(crate) fn acad_text_encode(value: &str) -> String {
    use codec::entities::mtext_format::parse_plain_text;
    let doc = parse_plain_text(value);
    let mut out = String::new();
    for para in &doc.paragraphs {
        for span in &para.spans {
            let (u, o) = (span.properties.underline(), span.properties.overline());
            if u {
                out.push_str("\\L");
            }
            if o {
                out.push_str("\\O");
            }
            for ch in span.text.chars() {
                if ch == '\\' {
                    out.push_str("\\\\");
                } else {
                    out.push(ch);
                }
            }
            if o {
                out.push_str("\\o");
            }
            if u {
                out.push_str("\\l");
            }
        }
    }
    out
}

/// The island box a TEXT entity leaves in a hatch: `text_box_local` turned with the text about its
/// origin. Corners in WCS XY, from the text frame's bottom-left, counter-clockwise.
pub(crate) fn text_island_box(
    t: &Text,
    document: &codec::CadDocument,
    annotation_scale: f32,
) -> Option<[[f64; 2]; 4]> {
    let p = text_run_placement_at_scale(t, document, annotation_scale);
    let value = acad_text_encode(&p.value);
    let [x0, y0, x1, y1] =
        text_box_local(&p.font, &value, p.height, p.width_factor, p.oblique_angle)?;
    let (sin, cos) = f64::from(p.rotation).sin_cos();
    let origin = p.origin;
    Some(
        [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
            .map(|[x, y]| [origin[0] + x * cos - y * sin, origin[1] + x * sin + y * cos]),
    )
}

/// AutoCAD 2027's TEXT box of `value` in the text's own frame, origin at [0, 0] and baseline along +x
/// (before the run's rotation). Measured in plan/autocad/logs (kn1-051-text.log: ABCD at height 5;
/// kn1-051-attdef.log: TAG1; h3c-c2-a-wg.dxf: Wg with Arial, height 10):
/// - horizontally the box runs from the origin to the end of the line, grown on each side by a quarter
///   of the ink height;
/// - the line's end is the sum of its glyph advances, except that a stroke face (SHX, or the builtin
///   LFF) ends at its last glyph's ink, without the letter spacing after it: ABCD ends at 18.3333 where
///   its advances sum to 20, and a TrueType line ends at its last advance (Wg ends at the advance of g,
///   not its ink);
/// - vertically the box runs over the ink, from the lowest to the highest point, grown by the same
///   quarter.
/// A backward run (negative width factor) extends left of the origin. `None` when the text is blank.
pub(crate) fn text_box_local(
    font: &str,
    value: &str,
    height: f32,
    width_factor: f32,
    oblique: f32,
) -> Option<[f64; 4]> {
    if value.chars().all(char::is_whitespace) {
        return None;
    }
    let bounds = text_local_bounds(font, value, height, width_factor, oblique)?;
    let end = f64::from(bounds.advance) - stroke_line_trail(font, value, height, width_factor);
    let end = if width_factor < 0.0 { -end } else { end };
    let (ink_low, ink_high) = (f64::from(bounds.ink_min[1]), f64::from(bounds.ink_max[1]));
    let grow = (ink_high - ink_low) / 4.0;
    Some([
        end.min(0.0) - grow,
        ink_low - grow,
        end.max(0.0) + grow,
        ink_high + grow,
    ])
}

/// What a stroke face's line leaves out past its last glyph, in the run's own units: the last glyph's
/// advance past its ink, and the letter spacing its face adds after it. AutoCAD ends a TEXT line at
/// the last glyph's ink (see [`text_box_local`]). A stroke face is an SHX font or the builtin LFF
/// stroke font; a TrueType line keeps its last advance. Zero for a space.
fn stroke_line_trail(font: &str, value: &str, height: f32, width_factor: f32) -> f64 {
    let face = Face::resolve(font);
    let Some(ch) = value.chars().last().filter(|c| !c.is_whitespace()) else {
        return 0.0;
    };
    if matches!(face, Face::Ttf { .. }) {
        return 0.0;
    }
    let Some(glyph) = lff::char_glyph(&face, font, ch) else {
        return 0.0;
    };
    // An SHX glyph's measured extent (it can reach past its strokes); a stroke glyph's own strokes.
    let ink_right = match face.glyph_extent(ch) {
        Some([_, _, x1, _]) => x1,
        None => glyph
            .strokes
            .iter()
            .flatten()
            .map(|p| p[0])
            .fold(f32::NEG_INFINITY, f32::max),
    };
    let bearing = if ink_right.is_finite() {
        (glyph.advance - ink_right).max(0.0)
    } else {
        0.0
    };
    let wf = f64::from(width_factor.abs().clamp(0.01, 100.0));
    f64::from(bearing + face.spacing_after(ch)) * f64::from(height) / 9.0 * wf
}

pub(crate) fn to_render_at_scale(
    t: &Text,
    document: &codec::CadDocument,
    annotation_scale: f32,
) -> RenderEntity {
    let p = text_run_placement_at_scale(t, document, annotation_scale);
    let snap_pt = glam::DVec3::new(p.wcs_insertion[0], p.wcs_insertion[1], p.wcs_insertion[2]);
    // Parse `%%` codes via opencadcodec, re-encoded for the stroke tessellator.
    let value = acad_text_encode(&p.value);
    // Strokes are in glyph-local space (origin = [0,0]).
    let (strokes, fill_tris) = lff::tessellate_text_ex(
        [0.0, 0.0],
        p.height,
        p.rotation,
        p.width_factor,
        p.oblique_angle,
        &p.font,
        &value,
    );
    RenderEntity {
        pick_tris: Vec::new(),
        object: RenderObject::Text(vec![TextStroke {
            strokes,
            origin: p.origin,
            color: None,
            fill_tris,
            plane: None,
            run: Some(GlyphRun {
                text: value,
                font: p.font.clone(),
                height: p.height,
                rotation: p.rotation,
                width_factor: p.width_factor,
                oblique: p.oblique_angle,
                tracking: 1.0,
                bold: false,
            }),
        }]),
        snap_pts: vec![(snap_pt, SnapHint::Insertion)],
        tangent_geoms: vec![],
        key_vertices: vec![],
        fill_tris: vec![],
    }
}

/// Compute a TEXT entity's run placement (origin + layout params). Extracted
/// from `to_render` verbatim so the stroke and SDF-quad paths agree exactly.
pub fn text_run_placement_at_scale(
    t: &Text,
    document: &codec::CadDocument,
    annotation_scale: f32,
) -> TextPlacement {
    let annotation_scale = if annotation_scale.is_finite() && annotation_scale > 1.0e-9 {
        annotation_scale
    } else {
        1.0
    };
    let normal = (t.normal.x, t.normal.y, t.normal.z);
    let (wsx, wsy, wsz) = crate::scene::view::transform::ocs_point_to_wcs(
        (
            t.insertion_point.x,
            t.insertion_point.y,
            t.insertion_point.z,
        ),
        normal,
    );
    let resolved_style = resolve_text_style(&t.style, document);
    let font_name = resolved_style.font_name;
    // The entity stores the final width factor and oblique angle copied from
    // its style at creation. Only fall back to the style when an omitted field
    // was read as zero.
    let base_wf = if t.width_factor.abs() > 1e-9 {
        (t.width_factor as f32).clamp(0.01, 100.0)
    } else {
        resolved_style.width_factor.max(0.01)
    };
    // Backward mirrors text left-right (negative width factor); upside-down
    // rotates 180° about the anchor. The effective state is the TextStyle flag
    // XOR the entity's own generation flags (DXF group 71: bit 2 = backward,
    // bit 4 = upside-down). A MIRROR toggles the entity bit for a true glyph
    // mirror, and XOR keeps a double mirror an involution.
    let eff_backward = resolved_style.is_backward ^ (t.generation_flags & 0x2 != 0);
    let eff_upside = resolved_style.is_upside_down ^ (t.generation_flags & 0x4 != 0);
    let mut width_factor = if eff_backward { -base_wf } else { base_wf };
    let oblique_angle = if t.oblique_angle.abs() > 1e-9 {
        t.oblique_angle as f32
    } else {
        resolved_style.oblique_angle
    };
    // The bounds come from the string the stroke path draws, so the alignment
    // measures the same glyphs (diameter sign, stacked escapes, decorations).
    let value_for_bounds = acad_text_encode(&t.value);
    let mut height = t.height.max(1.0e-9) as f32;
    let mut base_rotation = t.rotation as f32;

    // Aligned and Fit are true two-point modes. Both derive their baseline
    // direction from the endpoints. Aligned scales height uniformly; Fit keeps
    // the height and changes only the horizontal factor.
    if let Some((span, angle)) = two_point_span(t) {
        base_rotation = angle as f32;
        if let Some(base_bounds) = text_local_bounds(
            &font_name,
            &value_for_bounds,
            height,
            width_factor,
            oblique_angle,
        ) {
            if base_bounds.advance > 1.0e-6 {
                let scale =
                    (span as f32 / annotation_scale / base_bounds.advance).max(1.0e-6);
                if matches!(t.horizontal_alignment, HA::Aligned) {
                    height *= scale;
                } else {
                    width_factor *= scale;
                }
            }
        }
    }
    let rotation = if eff_upside {
        base_rotation + std::f32::consts::PI
    } else {
        base_rotation
    };
    // Anchor stays f64: large coordinates (UTM etc.) lose ~0.5 units of
    // precision when cast to f32, which snaps text baselines onto a coarse
    // grid and makes adjacent rows collide. Only the small local offsets
    // below are computed in f32.
    let anchor: [f64; 2] = match (
        &t.horizontal_alignment,
        &t.vertical_alignment,
        &t.alignment_point,
    ) {
        (HA::Aligned | HA::Fit, _, _) => [t.insertion_point.x, t.insertion_point.y],
        (HA::Middle, _, Some(a)) => [a.x, a.y],
        (HA::Center | HA::Right, _, Some(a)) => [a.x, a.y],
        (_, VA::Bottom | VA::Middle | VA::Top, Some(a)) => [a.x, a.y],
        _ => [t.insertion_point.x, t.insertion_point.y],
    };
    let bounds = text_local_bounds(
        &font_name,
        &value_for_bounds,
        height,
        width_factor,
        oblique_angle,
    );
    let (anchor_local_x, anchor_local_y) = if let Some(b) = bounds {
        // Horizontal anchor uses the pen advance box [0, advance] so leading /
        // trailing spaces keep their width instead of snapping to the inked
        // glyphs. Signed by the width factor: backward text grows in −x, so its
        // Center/Right offset flips sign too, otherwise the anchor pushes the
        // box one way while the strokes run the other (the bounds advance is
        // always positive — it uses |width_factor|). Left keeps its 0 reference.
        let sign = width_factor.signum();
        // A centred run is centred on the middle of its first ink and its line end: its advance for a
        // TrueType face, its last ink for a stroke face (the box rule, see `text_box_local`). AutoCAD 2027
        // puts ABCD's centre at 50 with ink from -0.0102 to an advance end of 19.4065 (Arial) and romans'
        // ink from 0.2381 to 18.5714, which is where the origin lands. Right keeps the advance.
        // Left / right alignment do not depend on the text's script: the
        // reference lays a line that starts with Hebrew or Arabic out from its
        // left end like any other.
        let line_end = b.advance
            - stroke_line_trail(&font_name, &value_for_bounds, height, width_factor) as f32;
        let ax = match t.horizontal_alignment {
            HA::Left => 0.0,
            HA::Center | HA::Middle => sign * (b.ink_min[0] + line_end) * 0.5,
            HA::Right => b.advance * sign,
            HA::Aligned | HA::Fit => 0.0,
        };
        // Vertical anchor uses the inked extent (cap / baseline geometry).
        // `Middle` (72 = 4) centres on half the text height whatever its
        // vertical code says; its baseline sits h/2 below the point. (#767)
        let ay = match t.vertical_alignment {
            _ if matches!(t.horizontal_alignment, HA::Middle) => height * 0.5,
            VA::Baseline => 0.0,
            VA::Bottom => b.ink_min[1],
            VA::Middle => (b.ink_min[1] + b.ink_max[1]) * 0.5,
            VA::Top => b.ink_max[1],
        };
        (ax, ay)
    } else {
        (0.0, 0.0)
    };
    let (cos_r, sin_r) = (rotation.cos() as f64, rotation.sin() as f64);
    // Keep origin as f64 — large coordinates (UTM etc.) must not be cast to
    // f32 here; world_offset subtraction happens later in tessellate.rs.
    let anchor_f64 = anchor;
    let origin: [f64; 2] = [
        anchor_f64[0] - (anchor_local_x as f64 * cos_r - anchor_local_y as f64 * sin_r),
        anchor_f64[1] - (anchor_local_x as f64 * sin_r + anchor_local_y as f64 * cos_r),
    ];
    TextPlacement {
        origin,
        height,
        rotation,
        width_factor,
        oblique_angle,
        font: font_name,
        value: t.value.clone(),
        wcs_insertion: [wsx, wsy, wsz],
    }
}

fn grips(t: &Text) -> Vec<GripDef> {
    let insertion = glam::DVec3::new(
        t.insertion_point.x,
        t.insertion_point.y,
        t.insertion_point.z,
    );
    let mut grips = vec![square_grip(0, insertion)];
    if let Some(point) = t.alignment_point {
        grips.push(square_grip(
            1,
            glam::DVec3::new(point.x, point.y, point.z),
        ));
    }
    grips
}

fn properties(t: &Text, text_style_names: &[String]) -> Vec<PropSection> {
    // Which geometry rows are live depends on justification. Plain Left text is
    // anchored by the insertion point and has no second alignment point; every
    // other justification anchors on the alignment point (and recomputes the
    // insertion point), except Aligned/Fit which are true two-point spans where
    // both points are live.
    let is_plain_left = matches!(t.horizontal_alignment, HA::Left)
        && matches!(t.vertical_alignment, VA::Baseline);
    let is_aligned = matches!(t.horizontal_alignment, HA::Aligned);
    let is_two_point = matches!(t.horizontal_alignment, HA::Aligned | HA::Fit);
    // The visible Properties palette exposes Text alignment as calculated
    // coordinates and Position as the editable placement point. For aligned
    // and fit text Position targets the first endpoint; for every other
    // non-left mode it targets the alignment anchor that actually places the
    // glyph run.
    let position_uses_alignment = !is_plain_left && !is_two_point;
    let ap = t.alignment_point.unwrap_or(t.insertion_point);
    // The stored points are OCS; the rows show the world point the grip sits on.
    let normal = (t.normal.x, t.normal.y, t.normal.z);
    let to_world = |p: codec::types::Vector3| {
        crate::scene::view::transform::ocs_point_to_wcs((p.x, p.y, p.z), normal)
    };
    let (ax, ay, az) = if !is_plain_left {
        to_world(ap)
    } else {
        (0.0, 0.0, 0.0)
    };
    let position = if position_uses_alignment {
        ap
    } else {
        t.insertion_point
    };
    let (px, py, pz) = to_world(position);
    vec![
        PropSection {
            title: t!("Text").into_owned(),
            props: vec![
                Property {
                    label: t!("Contents").into_owned(),
                    field: "content",
                    value: PropValue::PlainText(t.value.clone()),
                },
                Property {
                    label: t!("Style").into_owned(),
                    field: "style",
                    value: PropValue::Choice {
                        selected: if t.style.trim().is_empty() {
                            "Standard".into()
                        } else {
                            t.style.clone()
                        },
                        options: text_style_names.to_vec(),
                    },
                },
                ro(t!("Annotative").as_ref(), "annotative", "No"),
                Property {
                    label: t!("Justify").into_owned(),
                    field: "justify",
                    value: PropValue::Choice {
                        selected: text_justify_str(
                            &t.horizontal_alignment,
                            &t.vertical_alignment,
                        )
                        .to_string(),
                        options: [
                            "Left",
                            "Center",
                            "Right",
                            "Aligned",
                            "Middle",
                            "Fit",
                            "Top left",
                            "Top center",
                            "Top right",
                            "Middle left",
                            "Middle center",
                            "Middle right",
                            "Bottom left",
                            "Bottom center",
                            "Bottom right",
                        ]
                        .into_iter()
                        .map(str::to_string)
                        .collect(),
                    },
                },
                // A style that fixes its height fixes this text's too, so the
                // value shows but cannot be changed here.
                crate::entities::common::num_prop(
                    t!("Height").as_ref(),
                    "height",
                    t.height,
                    !is_aligned
                        && crate::entities::common::style_fixed_height(&t.style).is_none(),
                ),
                if is_two_point {
                    ro(
                        t!("Rotation").as_ref(),
                        "rotation",
                        crate::entities::common::format_direction(displayed_rotation(t)),
                    )
                } else {
                    Property {
                        label: t!("Rotation").into_owned(),
                        field: "rotation",
                        value: PropValue::EditText(crate::entities::common::format_direction(
                            t.rotation,
                        )),
                    }
                },
                edit(t!("Width factor").as_ref(), "width_factor", t.width_factor),
                edit_angle(t!("Obliquing").as_ref(), "oblique_angle", t.oblique_angle.to_degrees()),
                num_row(t!("Text alignment X").as_ref(), "align_x", ax, false),
                num_row(t!("Text alignment Y").as_ref(), "align_y", ay, false),
                num_row(t!("Text alignment Z").as_ref(), "align_z", az, false),
            ],
        },
        PropSection {
            title: t!("Geometry").into_owned(),
            props: vec![
                num_row(t!("Position X").as_ref(), "ins_x", px, true),
                num_row(t!("Position Y").as_ref(), "ins_y", py, true),
                num_row(t!("Position Z").as_ref(), "ins_z", pz, true),
            ],
        },
        PropSection {
            title: t!("Misc").into_owned(),
            props: vec![
                Property {
                    label: t!("Upside down").into_owned(),
                    field: "upside_down",
                    value: PropValue::BoolToggle {
                        field: "upside_down",
                        value: t.generation_flags & 0x4 != 0,
                    },
                },
                Property {
                    label: t!("Backward").into_owned(),
                    field: "backward",
                    value: PropValue::BoolToggle {
                        field: "backward",
                        value: t.generation_flags & 0x2 != 0,
                    },
                },
            ],
        },
    ]
}

fn apply_geom_prop(t: &mut Text, field: &str, value: &str) {
    match field {
        "content" => {
            t.value = value.to_string();
            return;
        }
        "style" => {
            t.style = value.to_string();
            return;
        }
        "justify" => {
            let (h, v) = match value {
                "Left" => (HA::Left, VA::Baseline),
                "Center" => (HA::Center, VA::Baseline),
                "Right" => (HA::Right, VA::Baseline),
                "Aligned" => (HA::Aligned, VA::Baseline),
                "Middle" => (HA::Middle, VA::Baseline),
                "Fit" => (HA::Fit, VA::Baseline),
                "Top left" => (HA::Left, VA::Top),
                "Top center" => (HA::Center, VA::Top),
                "Top right" => (HA::Right, VA::Top),
                "Middle left" => (HA::Left, VA::Middle),
                "Middle center" => (HA::Center, VA::Middle),
                "Middle right" => (HA::Right, VA::Middle),
                "Bottom left" => (HA::Left, VA::Bottom),
                "Bottom center" => (HA::Center, VA::Bottom),
                "Bottom right" => (HA::Right, VA::Bottom),
                _ => return,
            };
            t.horizontal_alignment = h;
            t.vertical_alignment = v;
            sync_text_alignment_point(t);
            return;
        }
        "upside_down" => {
            let set = if value == "toggle" {
                t.generation_flags & 0x4 == 0
            } else {
                value == "true"
            };
            if set {
                t.generation_flags |= 0x4;
            } else {
                t.generation_flags &= !0x4;
            }
            return;
        }
        "backward" => {
            let set = if value == "toggle" {
                t.generation_flags & 0x2 == 0
            } else {
                value == "true"
            };
            if set {
                t.generation_flags |= 0x2;
            } else {
                t.generation_flags &= !0x2;
            }
            return;
        }
        _ => {}
    }
    // The rotation is an absolute direction, typed the way the drawing counts
    // them. Aligned and fit text takes its rotation from the two points.
    if field == "rotation" {
        if !matches!(t.horizontal_alignment, HA::Aligned | HA::Fit) {
            if let Some(world) = crate::entities::common::parse_direction(value) {
                t.rotation = world;
            }
        }
        return;
    }
    let Some(v) = parse_row_number(field, value) else {
        return;
    };
    match field {
        "ins_x" | "ins_y" | "ins_z" => {
            let plain_left = matches!(t.horizontal_alignment, HA::Left)
                && matches!(t.vertical_alignment, VA::Baseline);
            let two_point = matches!(t.horizontal_alignment, HA::Aligned | HA::Fit);
            let normal = (t.normal.x, t.normal.y, t.normal.z);
            let target = if !plain_left && !two_point {
                let insertion = t.insertion_point;
                t.alignment_point.get_or_insert(insertion)
            } else {
                &mut t.insertion_point
            };
            // The typed coordinate is a world value, as the Position row shows
            // it: edit the world point and store it back in the OCS.
            let (mut x, mut y, mut z) = crate::scene::view::transform::ocs_point_to_wcs(
                (target.x, target.y, target.z),
                normal,
            );
            match field {
                "ins_x" => x = v,
                "ins_y" => y = v,
                _ => z = v,
            }
            let (ox, oy, oz) = crate::scene::view::transform::wcs_point_to_ocs((x, y, z), normal);
            target.x = ox;
            target.y = oy;
            target.z = oz;
        }
        "align_x" | "align_y" | "align_z" => {
            // Calculated display rows are intentionally not writable.
            return;
        }
        "height"
            if v > 0.0 && !matches!(t.horizontal_alignment, HA::Aligned) =>
        {
            t.height = v
        }
        "width_factor" if v > 0.0 => t.width_factor = v,
        "oblique_angle" if (-85.0..=85.0).contains(&v) => {
            t.oblique_angle = v.to_radians()
        }
        _ => {}
    }
}

fn apply_grip(t: &mut Text, grip_id: usize, apply: GripApply) {
    match apply {
        GripApply::Absolute(p) => {
            let target = if grip_id == 1 {
                let insertion = t.insertion_point;
                t.alignment_point.get_or_insert(insertion)
            } else {
                &mut t.insertion_point
            };
            target.x = p.x;
            target.y = p.y;
            target.z = p.z;
        }
        GripApply::Translate(d) => {
            t.insertion_point.x += d.x;
            t.insertion_point.y += d.y;
            t.insertion_point.z += d.z;
            if let Some(point) = t.alignment_point.as_mut() {
                point.x += d.x;
                point.y += d.y;
                point.z += d.z;
            }
        }
    }
}

fn apply_transform(t: &mut Text, tr: &EntityTransform) {
    // The codec maps the insertion and alignment points through the text's
    // extrusion frame, carries the stored rotation and flips the oblique.
    crate::scene::view::transform::apply_standard_entity_transform(t, tr, |entity, p1, p2| {
        codec::Entity::apply_mirror(
            entity,
            &crate::scene::view::transform::reflection_about_xy_line(p1, p2),
        );
    });
}

impl RenderConvertible for Text {
    fn to_render(&self, document: &codec::CadDocument) -> Option<RenderEntity> {
        Some(to_render_at_scale(self, document, 1.0))
    }
}

impl Grippable for Text {
    fn grips(&self) -> Vec<GripDef> {
        grips(self)
    }

    fn apply_grip(&mut self, grip_id: usize, apply: GripApply) {
        apply_grip(self, grip_id, apply);
    }

    fn grip_menu(&self, _grip_id: usize) -> Vec<crate::scene::model::object::GripMenuItem> {
        use crate::scene::model::object::{GripMenuAction, GripMenuItem};
        vec![
            GripMenuItem {
                label: "Stretch",
                action: GripMenuAction::Stretch,
            },
            GripMenuItem {
                label: "Move with Text",
                action: GripMenuAction::MoveWithText,
            },
            GripMenuItem {
                label: "Rotate",
                action: GripMenuAction::RotateText,
            },
        ]
    }

    fn apply_grip_menu(&mut self, _grip_id: usize, _action: crate::scene::model::object::GripMenuAction) {
        // Move-with-Text falls through to Stretch (single grip moves
        // the whole text); Rotate needs a follow-up angle handled by
        // `apply_grip_menu_value`.
    }

    fn grip_menu_value_prompt(
        &self,
        _grip_id: usize,
        action: crate::scene::model::object::GripMenuAction,
    ) -> Option<&'static str> {
        use crate::scene::model::object::GripMenuAction as A;
        match action {
            A::RotateText => Some("Rotation (deg)"),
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
        if matches!(action, A::RotateText)
            && !matches!(self.horizontal_alignment, HA::Aligned | HA::Fit)
        {
            self.rotation = value.to_radians();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A backslash in a TEXT value is a character: it is drawn, and it does not
    /// start a decoration or swallow the letter after it (A2-003).
    #[test]
    fn a_text_backslash_is_drawn_and_not_read_as_a_decoration() {
        use crate::scene::text::lff::{tokenize_run, Tok};
        let encoded = acad_text_encode("A\\Lb");
        let toks = tokenize_run(&encoded);
        let glyphs: Vec<char> = toks
            .iter()
            .filter_map(|t| match t {
                Tok::Glyph(c) => Some(*c),
                _ => None,
            })
            .collect();
        assert_eq!(glyphs, vec!['A', '\\', 'L', 'b']);
        assert!(!toks.iter().any(|t| matches!(t, Tok::Deco(..))));
    }

    /// A right-aligned TEXT is anchored by the width of the string it draws, so
    /// the diameter sign's advance is the one the anchor uses (A2-004).
    #[test]
    fn right_alignment_measures_the_string_that_is_drawn() {
        let mut t = codec::entities::Text::new();
        t.value = "%%c25".into();
        t.height = 10.0;
        t.horizontal_alignment = HA::Right;
        t.insertion_point = codec::types::Vector3::new(100.0, 0.0, 0.0);
        t.alignment_point = Some(codec::types::Vector3::new(100.0, 0.0, 0.0));
        let document = codec::CadDocument::new();
        let p = text_run_placement_at_scale(&t, &document, 1.0);
        let drawn = acad_text_encode(&t.value);
        let advance = text_local_bounds(&p.font, &drawn, p.height, p.width_factor, p.oblique_angle)
            .expect("bounds")
            .advance;
        assert!(
            (p.origin[0] + advance as f64 - 100.0).abs() < 1e-3,
            "origin {} + advance {advance} should end at the anchor",
            p.origin[0]
        );
    }

    /// The text rotation is a direction: its row shows it the way LIST does
    /// under ANGBASE, a typed value is read back in that same convention, and
    /// float noise just below zero reads as zero.
    #[test]
    fn rotation_row_shows_and_takes_a_direction() {
        use crate::entities::common::{set_unit_context, unit_context};
        use crate::scene::model::object::PropValue;
        let row = |t: &Text| -> Option<String> {
            properties(t, &[])
                .iter()
                .flat_map(|section| section.props.iter())
                .find(|property| property.field == "rotation")
                .and_then(|property| match &property.value {
                    PropValue::EditText(text) => Some(text.clone()),
                    _ => None,
                })
        };
        let original = unit_context();
        let mut ctx = original;
        ctx.angbase = std::f64::consts::FRAC_PI_2;
        set_unit_context(ctx);
        let mut t = Text::default();
        t.rotation = 0.0;
        assert_eq!(row(&t).as_deref(), Some("270"));
        t.rotation = std::f64::consts::FRAC_PI_2 - 1e-15;
        assert_eq!(row(&t).as_deref(), Some("0"));
        t.rotation = 0.0;
        apply_geom_prop(&mut t, "rotation", "45");
        set_unit_context(original);
        assert!(
            (t.rotation - 3.0 * std::f64::consts::FRAC_PI_4).abs() < 1e-9,
            "{}",
            t.rotation
        );
    }

    #[test]
    fn test_arabic_text_placement() {
        let mut t = Text::default();
        t.value = "بسم الله".to_string();
        t.height = 2.5;
        t.insertion_point = codec::types::Vector3::new(10.0, 20.0, 0.0);
        t.horizontal_alignment = HA::Left;

        let doc = codec::CadDocument::default();
        let placement = text_run_placement_at_scale(&t, &doc, 1.0);

        // Left alignment does not depend on the script: Arabic text starts
        // at the insertion point like any other.
        assert!(
            (placement.origin[0] - 10.0).abs() < 1e-9,
            "Left-aligned Arabic text starts at the insertion point: origin_x={}",
            placement.origin[0]
        );
    }

    /// MIRROR of a text whose normal is -Z lands its insertion point on the WCS
    /// image: OCS (5,0,0) is WCS (-5,0,0), which mirrors about y=x to (0,-5,0).
    #[test]
    fn mirror_of_text_with_negative_normal_is_the_wcs_image() {
        use crate::command::EntityTransform;
        let mut t = Text::default();
        t.normal = codec::types::Vector3::new(0.0, 0.0, -1.0);
        t.insertion_point = codec::types::Vector3::new(5.0, 0.0, 0.0);
        let mirror = EntityTransform::Mirror {
            p1: glam::DVec3::ZERO,
            p2: glam::DVec3::new(1.0, 1.0, 0.0),
            working_normal: glam::DVec3::Z,
        };
        apply_transform(&mut t, &mirror);
        let p = t.insertion_point;
        let (x, y, z) = crate::scene::view::transform::ocs_point_to_wcs(
            (p.x, p.y, p.z),
            (t.normal.x, t.normal.y, t.normal.z),
        );
        assert!(
            glam::DVec3::new(x, y, z).abs_diff_eq(glam::DVec3::new(0.0, -5.0, 0.0), 1e-9),
            "{x} {y} {z}"
        );
    }

    /// Position X is the WCS coordinate the grip shows: for a -Z text at OCS
    /// (5,0,0) it reads -5, and typing 10 puts the WCS insertion at x = 10.
    #[test]
    fn position_row_is_wcs_for_a_negative_normal() {
        use crate::scene::model::object::PropValue;
        let mut t = Text::default();
        t.normal = codec::types::Vector3::new(0.0, 0.0, -1.0);
        t.insertion_point = codec::types::Vector3::new(5.0, 0.0, 0.0);
        let read_x = |t: &Text| -> Option<f64> {
            properties(t, &[])
                .iter()
                .flat_map(|section| section.props.iter())
                .find(|property| property.field == "ins_x")
                .and_then(|property| match &property.value {
                    PropValue::EditText(text) => crate::entities::common::parse_f64(text),
                    _ => None,
                })
        };
        assert!((read_x(&t).expect("Position X") - (-5.0)).abs() < 1e-9);

        t.apply_geom_prop("ins_x", "10");
        let p = t.insertion_point;
        let (x, _, _) = crate::scene::view::transform::ocs_point_to_wcs(
            (p.x, p.y, p.z),
            (t.normal.x, t.normal.y, t.normal.z),
        );
        assert!((x - 10.0).abs() < 1e-9, "{x}");
    }
}

impl PropertyEditable for Text {
    fn geometry_properties(&self, text_style_names: &[String]) -> Vec<PropSection> {
        properties(self, text_style_names)
    }

    fn apply_geom_prop(&mut self, field: &str, value: &str) {
        apply_geom_prop(self, field, value);
    }
}

impl Transformable for Text {
    fn apply_transform(&mut self, t: &EntityTransform) {
        apply_transform(self, t);
    }
}

impl crate::entities::traits::TextContent for codec::entities::Text {
    fn text_content(&self) -> Option<String> {
        Some(self.value.clone())
    }
    fn replace_text(&mut self, search: &str, rep: &str) {
        let search_lc = search.to_lowercase();
        if self.value.to_lowercase().contains(&search_lc) {
            self.value = self.value.replace(search, rep);
        }
    }
}

#[cfg(test)]
mod box_rule_tests {
    use super::*;
    use crate::entities::mtext::mtext_island_box;
    use crate::scene::text::sysfont;
    use codec::CadDocument;
    use codec::entities::AttachmentPoint;

    /// A glyph 6 units wide and 9 high with an advance of 9: the pen goes up 9, right 6, lifts,
    /// comes back down 9 and moves right 3 more.
    const BOX_GLYPH: [u8; 6] = [0x94, 0x60, 0x02, 0x9C, 0x30, 0x00];

    /// Writes an `AutoCAD-86 shapes` font with a cap of 9 units holding `shapes` into its own temp
    /// folder. The folder lives as long as the returned guard.
    fn synthetic_shx(name: &str, shapes: &[(u8, &[u8])]) -> (crate::test_temp::TempPath, String) {
        let mut all: Vec<(u16, Vec<u8>)> = vec![(0, vec![9, 0, 0, 0])];
        for (code, spec) in shapes {
            all.push((u16::from(*code), spec.to_vec()));
        }
        let blobs: Vec<(u16, Vec<u8>)> = all
            .into_iter()
            .map(|(num, spec)| {
                let mut blob = vec![0u8];
                blob.extend_from_slice(&spec);
                (num, blob)
            })
            .collect();
        let mut body = Vec::new();
        let first = blobs.first().map_or(0, |(n, _)| *n);
        let last = blobs.last().map_or(0, |(n, _)| *n);
        body.extend_from_slice(&first.to_le_bytes());
        body.extend_from_slice(&last.to_le_bytes());
        body.extend_from_slice(&(blobs.len() as u16).to_le_bytes());
        for (num, blob) in &blobs {
            body.extend_from_slice(&num.to_le_bytes());
            body.extend_from_slice(&(blob.len() as u16).to_le_bytes());
        }
        for (_, blob) in &blobs {
            body.extend_from_slice(blob);
        }
        let mut bytes = b"AutoCAD-86 shapes 1.0\r\n\x1a".to_vec();
        bytes.extend_from_slice(&body);
        let dir = crate::test_temp::TempPath::new(&format!("ocs_text_box_rule-{name}"));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        (dir, path.to_string_lossy().into_owned())
    }

    /// The font of `ABCD`: four glyphs of the same box.
    fn abcd_font() -> (crate::test_temp::TempPath, String) {
        let shapes: Vec<(u8, &[u8])> = [b'A', b'B', b'C', b'D']
            .iter()
            .map(|&code| (code, &BOX_GLYPH[..]))
            .collect();
        synthetic_shx("box-abcd.shx", &shapes)
    }

    fn style_doc(name: &str, font: &str) -> CadDocument {
        let mut doc = CadDocument::new();
        let mut style = codec::TextStyle::new(name);
        style.font_file = font.into();
        let _ = doc.text_styles.add(style);
        doc
    }

    fn assert_close(actual: &[f64], expected: &[f64], tolerance: f64) {
        assert_eq!(actual.len(), expected.len());
        for (a, e) in actual.iter().zip(expected) {
            assert!(
                (a - e).abs() <= tolerance,
                "{actual:?} is not {expected:?} within {tolerance}"
            );
        }
    }

    #[test]
    fn a_shx_line_ends_at_its_last_glyphs_ink() {
        // Advances 9 9 9 9 at height 5 would end at 20; D's three units past its ink are not counted.
        let (_folder, font) = abcd_font();
        let [x0, y0, x1, y1] = text_box_local(&font, "ABCD", 5.0, 1.0, 0.0).expect("a box");
        assert_close(
            &[x0, y0, x1, y1],
            &[-1.25, -1.25, 55.0 / 3.0 + 1.25, 5.0 + 1.25],
            1e-9,
        );
    }

    #[test]
    fn a_backward_shx_line_extends_left_of_its_origin() {
        let (_folder, font) = abcd_font();
        let [x0, _, x1, _] = text_box_local(&font, "ABCD", 5.0, -1.0, 0.0).expect("a box");
        assert_close(&[x0, x1], &[-55.0 / 3.0 - 1.25, 1.25], 1e-9);
    }

    #[test]
    fn a_truetype_line_ends_at_its_last_advance_as_autocad_draws_wg() {
        // AutoCAD 2027 with Arial, height 10, Wg at (30, 15): plan/autocad/ref/h3c-c2-a-wg.dxf.
        // Its box runs past the ink of g to g's advance, and is grown by a quarter of the ink height.
        // The box is f32, so it agrees to f32 rounding at coordinates near 54 (1e-5), not better.
        assert!(sysfont::has_family("Arial"), "Arial is needed for the Wg box");
        let [x0, y0, x1, y1] = text_box_local("Arial", "Wg", 10.0, 1.0, 0.0).expect("a box");
        assert_close(
            &[x0 + 30.0, y0 + 15.0, x1 + 30.0, y1 + 15.0],
            &[
                26.7650068212824,
                8.825034106412005,
                54.1899727148704,
                28.2349931787176,
            ],
            1e-5,
        );
    }

    #[test]
    fn a_two_line_mtext_box_takes_its_pitch_and_the_cap_ascent() {
        // Two lines of "A" at (30, 40), height 5: the top is a quarter height above the insertion, and the
        // bottom is the second baseline (5/3 height lower) less a quarter height. Each line ends at its
        // last ink, which is 6 units of 9.
        let (_folder, font) = abcd_font();
        let doc = style_doc("BOX_RULE_MTEXT", &font);
        let mut mtext = codec::entities::MText::new();
        mtext.value = "A\\PA".into();
        mtext.style = "BOX_RULE_MTEXT".into();
        mtext.insertion_point = codec::types::Vector3::new(30.0, 40.0, 0.0);
        mtext.height = 5.0;
        mtext.rectangle_width = 100.0;
        mtext.attachment_point = AttachmentPoint::TopLeft;
        let corners = mtext_island_box(&mtext, &doc).expect("a box");
        let xs: Vec<f64> = corners.iter().map(|p| p[0]).collect();
        let ys: Vec<f64> = corners.iter().map(|p| p[1]).collect();
        let (min_x, max_x) = (
            xs.iter().copied().fold(f64::INFINITY, f64::min),
            xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        let (min_y, max_y) = (
            ys.iter().copied().fold(f64::INFINITY, f64::min),
            ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        assert_close(
            &[min_x, max_x, min_y, max_y],
            &[28.75, 30.0 + 10.0 / 3.0 + 1.25, 40.0 - 5.0 - 25.0 / 3.0 - 1.25, 41.25],
            1e-5,
        );
    }

    /// AutoCAD's TEXT box for the real txt.shx (kn1-051-text.log): ABCD at (40, 30), height 5.
    #[test]
    #[ignore = "needs AutoCAD's txt.shx"]
    fn autocad_txt_shx_text_box_matches_the_logged_abcd() {
        let font = r"L:\Autodesk\Autocad2027\AutoCAD 2027\Fonts\txt.shx";
        let [x0, y0, x1, y1] = text_box_local(font, "ABCD", 5.0, 1.0, 0.0).expect("a box");
        assert_close(
            &[x0 + 40.0, y0 + 30.0, x1 + 40.0, y1 + 30.0],
            &[38.75, 28.75, 59.5833, 36.25],
            1e-4,
        );
    }

    /// AutoCAD's MTEXT box for the real txt.shx (kn1-051-mtext2.log): LINE ONE / LINE TWO at (30, 40).
    #[test]
    #[ignore = "needs AutoCAD's txt.shx"]
    fn autocad_txt_shx_mtext_box_matches_the_logged_two_lines() {
        let font = r"L:\Autodesk\Autocad2027\AutoCAD 2027\Fonts\txt.shx";
        let doc = style_doc("BOX_RULE_TXT", font);
        let mut mtext = codec::entities::MText::new();
        mtext.value = "LINE ONE\\PLINE TWO".into();
        mtext.style = "BOX_RULE_TXT".into();
        mtext.insertion_point = codec::types::Vector3::new(30.0, 40.0, 0.0);
        mtext.height = 5.0;
        mtext.rectangle_width = 100.0;
        mtext.attachment_point = AttachmentPoint::TopLeft;
        let corners = mtext_island_box(&mtext, &doc).expect("a box");
        let xs: Vec<f64> = corners.iter().map(|p| p[0]).collect();
        let ys: Vec<f64> = corners.iter().map(|p| p[1]).collect();
        let (min_x, max_x) = (
            xs.iter().copied().fold(f64::INFINITY, f64::min),
            xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        let (min_y, max_y) = (
            ys.iter().copied().fold(f64::INFINITY, f64::min),
            ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        assert_close(
            &[min_x, max_x, min_y, max_y],
            &[28.75, 69.5833, 25.4167, 41.25],
            1e-4,
        );
    }

    /// The baselines (in the layout's own v) of `value` laid out as MTEXT at the origin, top-anchored.
    fn top_baselines(font: &str, value: &str, height: f32) -> Vec<f64> {
        use crate::entities::text_support::{MTextRenderOpts, MTextVAnchor, ResolvedTextStyle, layout_mtext};
        let style = ResolvedTextStyle {
            font_name: font.to_string(),
            width_factor: 1.0,
            oblique_angle: 0.0,
            is_backward: false,
            is_upside_down: false,
            is_vertical: false,
            drawing_dir: None,
        };
        layout_mtext(&MTextRenderOpts {
            columns: Default::default(),
            value,
            insertion: [0.0, 0.0, 0.0],
            height,
            rect_w: 0.0,
            rotation: 0.0,
            style: &style,
            attach_h_anchor: 0.0,
            v_anchor: MTextVAnchor::Top,
            line_spacing_factor: 1.0,
            exact_line_spacing: false,
            rectangle_height: 0.0,
            vertical_text: false,
            want_glyph_boxes: false,
        })
        .line_baselines
        .iter()
        .map(|&b| f64::from(b))
        .collect()
    }

    #[test]
    fn mtext_shx_lines_step_five_thirds_of_the_height_exactly() {
        // BOX_GLYPH stays inside the 9-unit cap, so no line rises and every step is 5/3 of the height.
        let (_folder, font) = abcd_font();
        let baselines = top_baselines(&font, "A\\PA\\PA", 5.0);
        assert_close(
            &baselines,
            &[-5.0, -5.0 - 25.0 / 3.0, -5.0 - 50.0 / 3.0],
            1e-4,
        );
    }

    #[test]
    fn arial_mtext_lines_keep_the_measured_baselines() {
        // AutoCAD 2027, arial.ttf, h 5, LINE ONE / LINE TWO / LINE THREE with the top at (0, 100): baselines
        // 94.911323 / 86.489313 / 78.155980 (plan/autocad/logs/a1-mtext-pitch.log). The O of LINE ONE
        // overshoots the cap by 0.088677 and sets the top; the O of LINE TWO adds that to the second step.
        // LINE THREE has no overshoot, so the third step is exactly 5/3 h.
        assert!(sysfont::has_family("Arial"), "Arial is needed for the measured baselines");
        let baselines = top_baselines("Arial", "LINE ONE\\PLINE TWO\\PLINE THREE", 5.0);
        assert_close(&baselines, &[-5.088677, -13.510687, -21.844020], 1e-4);
    }

    /// AutoCAD's MTEXT steps for the real romans.shx (a1-mtext-pitch.log): LINE ONE / LINE TWO / LINE
    /// THREE at h 5 sit at 95, 86.666667 and 78.333333 from a top at 100.
    #[test]
    #[ignore = "needs AutoCAD's romans.shx"]
    fn autocad_romans_shx_mtext_steps_five_thirds_of_the_height() {
        let font = r"L:\Autodesk\Autocad2027\AutoCAD 2027\Fonts\romans.shx";
        let baselines = top_baselines(font, "LINE ONE\\PLINE TWO\\PLINE THREE", 5.0);
        assert_close(&baselines, &[-5.0, -13.333333, -21.666667], 1e-4);
    }

    /// The origin a TEXT entity of `value` at height 5 gets for `horizontal` and `vertical`, with its
    /// alignment point at `point`.
    fn justified_origin(
        font: &str,
        value: &str,
        horizontal: HA,
        vertical: VA,
        point: [f64; 2],
    ) -> [f64; 2] {
        let doc = style_doc("JUSTIFY_STYLE", font);
        let mut text = codec::entities::Text::new();
        text.value = value.into();
        text.style = "JUSTIFY_STYLE".into();
        text.height = 5.0;
        text.horizontal_alignment = horizontal;
        text.vertical_alignment = vertical;
        text.insertion_point = codec::types::Vector3::new(point[0], point[1], 0.0);
        text.alignment_point = Some(codec::types::Vector3::new(point[0], point[1], 0.0));
        text_run_placement_at_scale(&text, &doc, 1.0).origin
    }

    #[test]
    fn arial_text_centre_is_the_middle_of_its_ink_and_advance() {
        // AutoCAD 2027, style Standard (Arial), height 5, ABCD at (50, 30) (plan/autocad/logs/
        // a1-mtext-pitch.log): _C puts the origin at (40.3018, 30) and _MC at (40.3018, 27.5), the
        // middle of its ink (27.5 is 30 less half the height).
        assert!(sysfont::has_family("Arial"), "Arial is needed for the measured justification");
        let centre = justified_origin("Arial", "ABCD", HA::Center, VA::Baseline, [50.0, 30.0]);
        assert_close(&centre, &[40.3018, 30.0], 1e-4);
        let middle = justified_origin("Arial", "ABCD", HA::Center, VA::Middle, [50.0, 30.0]);
        assert_close(&middle, &[40.3018, 27.5], 1e-4);
    }

    #[test]
    fn arial_text_right_ends_its_advance_at_the_point() {
        // The same log: _R at (50, 30) puts the origin at (30.5935, 30), 19.4065 (the advance) to its left.
        assert!(sysfont::has_family("Arial"), "Arial is needed for the measured justification");
        let right = justified_origin("Arial", "ABCD", HA::Right, VA::Baseline, [50.0, 30.0]);
        assert_close(&right, &[30.5935, 30.0], 1e-4);
    }

    /// The box of an MTEXT of `value` at (20, 50), height 5, in `font`, with two static columns of width 28
    /// and gutter 4, each 20 high: the layout of kn1-051-cols.log.
    fn two_column_box(font: &str, value: &str) -> [[f64; 2]; 4] {
        let doc = style_doc("BOX_RULE_COLUMNS", font);
        let mut mtext = codec::entities::MText::new();
        mtext.value = value.into();
        mtext.style = "BOX_RULE_COLUMNS".into();
        mtext.insertion_point = codec::types::Vector3::new(20.0, 50.0, 0.0);
        mtext.height = 5.0;
        mtext.attachment_point = AttachmentPoint::TopLeft;
        mtext.column_data.column_type = 1;
        mtext.column_data.column_count = 2;
        mtext.column_data.width = 28.0;
        mtext.column_data.gutter = 4.0;
        mtext.column_data.heights = vec![20.0, 20.0];
        mtext_island_box(&mtext, &doc).expect("a box")
    }

    #[test]
    fn a_two_column_mtext_box_is_one_box_around_both_columns() {
        // Two columns of AAAA..FFFF: column 1 takes AAAA and BBBB, column 2 CCCC..FFFF, which reaches the
        // lowest baseline. The box runs from the first column's left edge to the end of column 2's lines.
        // The synthetic glyphs measure what txt.shx measures (cap 9, advance 9, ink 0 .. 6 units).
        let (_folder, font) = abcd_font();
        let corners = two_column_box(&font, "AAAA\\PBBBB\\PCCCC\\PDDDD\\PEEEE\\PFFFF");
        let xs: Vec<f64> = corners.iter().map(|p| p[0]).collect();
        let ys: Vec<f64> = corners.iter().map(|p| p[1]).collect();
        let (min_x, max_x) = (
            xs.iter().copied().fold(f64::INFINITY, f64::min),
            xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        let (min_y, max_y) = (
            ys.iter().copied().fold(f64::INFINITY, f64::min),
            ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        assert_close(
            &[min_x, max_x, min_y, max_y],
            &[18.75, 71.5833, 18.75, 51.25],
            1e-4,
        );
    }

    #[test]
    #[ignore = "needs AutoCAD's txt.shx"]
    fn autocad_txt_shx_two_column_mtext_box_matches_the_logged_box() {
        // AutoCAD 2027, txt.shx, kn1-051-cols.log: the box is 18.75 .. 71.5833 by 18.75 .. 51.25.
        let font = r"L:\Autodesk\Autocad2027\AutoCAD 2027\Fonts\txt.shx";
        let corners = two_column_box(font, "AAAA\\PBBBB\\PCCCC\\PDDDD\\PEEEE\\PFFFF");
        let xs: Vec<f64> = corners.iter().map(|p| p[0]).collect();
        let ys: Vec<f64> = corners.iter().map(|p| p[1]).collect();
        let (min_x, max_x) = (
            xs.iter().copied().fold(f64::INFINITY, f64::min),
            xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        let (min_y, max_y) = (
            ys.iter().copied().fold(f64::INFINITY, f64::min),
            ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        assert_close(
            &[min_x, max_x, min_y, max_y],
            &[18.75, 71.5833, 18.75, 51.25],
            1e-4,
        );
    }

    #[test]
    #[ignore = "needs AutoCAD's romans.shx"]
    fn autocad_romans_shx_centre_is_the_middle_of_its_ink_and_line_end() {
        // SROMANS (romans.shx) _C at (50, 30): the origin is (40.5952, 30) (a1-mtext-pitch.log). Its
        // ink runs 0.2381 .. 18.5714, and its line end is the last ink, not a trailing advance.
        let font = r"L:\Autodesk\Autocad2027\AutoCAD 2027\Fonts\romans.shx";
        let centre = justified_origin(font, "ABCD", HA::Center, VA::Baseline, [50.0, 30.0]);
        assert_close(&centre, &[40.5952, 30.0], 1e-4);
    }
}
