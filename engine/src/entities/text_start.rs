use codec::entities::text::{TextHorizontalAlignment as HA, TextVerticalAlignment as VA};
use codec::entities::{AttributeEntity, EntityType};
use codec::types::Vector3;
use codec::CadDocument;

use crate::entities::text_support::{
    resolve_dxf_special_chars, resolve_text_style, text_local_bounds,
};
use crate::scene::text::{font_face::Face, shx, sysfont};

fn descent(face: &Face) -> Option<f64> {
    match face {
        Face::Ttf { family, .. } => sysfont::with_face_data(family, |data, index| {
            let face = ttf_parser::Face::parse(data, index).ok()?;
            let cap = face
                .glyph_index('H')
                .and_then(|glyph| face.glyph_bounding_box(glyph))
                .map(|bounds| f64::from(bounds.y_max))
                .filter(|top| *top > 0.0)
                .or_else(|| face.capital_height().filter(|cap| *cap > 0).map(f64::from))?;
            Some(f64::from(face.descender()) / cap)
        })
        .flatten(),
        Face::Shx { path, .. } => shx::font_metrics(path).map(|(above, below)| -below / above),
        Face::WithBig { primary, .. } => descent(primary),
        Face::Lff(_) => None,
    }
}

/// Whether `face` is a stroke stand-in for a font that was not found. Its widths
/// are not the real font's, so a start measured with it would not be AutoCAD's.
fn is_stand_in(face: &Face) -> bool {
    match face {
        Face::Lff(_) => true,
        Face::WithBig { primary, .. } => is_stand_in(primary),
        _ => false,
    }
}

/// AutoCAD's stored group 10, measured before oblique shear and then rotated
/// about group 11. Two-point text and Left/Baseline keep their stored start, and
/// so does text whose font is drawn with a stand-in (`Ok(None)`): its widths are
/// not AutoCAD's. ExtremeCAD's own edits use [`measured_text_start`] instead.
#[allow(clippy::too_many_arguments)]
pub(crate) fn text_start(
    font: &str,
    value: &str,
    height: f64,
    width_factor: f64,
    oblique: f64,
    rotation: f64,
    horizontal: i16,
    vertical: i16,
    alignment: Vector3,
) -> Result<Option<Vector3>, &'static str> {
    if is_stand_in(&Face::resolve(font)) {
        return Ok(None);
    }
    measured_text_start(
        font, value, height, width_factor, oblique, rotation, horizontal, vertical, alignment,
    )
}

/// [`text_start`] measured with whatever face draws `font`, a stand-in included,
/// so a justified text edited in ExtremeCAD keeps its start in step with what
/// ExtremeCAD shows.
#[allow(clippy::too_many_arguments)]
pub(crate) fn measured_text_start(
    font: &str,
    value: &str,
    height: f64,
    width_factor: f64,
    oblique: f64,
    rotation: f64,
    horizontal: i16,
    vertical: i16,
    alignment: Vector3,
) -> Result<Option<Vector3>, &'static str> {
    if matches!(horizontal, 3 | 5) || (horizontal == 0 && vertical == 0) {
        return Ok(None);
    }
    if ![
        height,
        width_factor,
        oblique,
        rotation,
        alignment.x,
        alignment.y,
        alignment.z,
    ]
    .iter()
    .all(|value| value.is_finite())
        || height <= 0.0
        || width_factor <= 0.0
    {
        return Err("Invalid input");
    }
    let face = Face::resolve(font);
    let value = resolve_dxf_special_chars(value);
    // Measure at the font's native 9-unit cap height, keeping drawing sizes
    // and coordinates in f64. glyph_extent includes SHX's metric arc box.
    let bounds = text_local_bounds(font, &value, 9.0, 1.0, 0.0).ok_or("Invalid input")?;
    let (mut left, mut right) = (f64::from(bounds.ink_min[0]), f64::from(bounds.ink_max[0]));
    if face.ttf_family().is_some() {
        // Arial AB-12: ink starts at -3 font units, advance = 5692;
        // its centre is (-3 + 5692)/2 = 2844.5, its right anchor is 5692.
        left = left.min(0.0);
        right = right.max(f64::from(bounds.advance));
    }
    // DIN 250 has a 100-unit cap and ink x = 5..225: centre = 115.
    // At h=.151875, wf=.9 these are .157190625 (centre), .307546875 (right).
    let x = match horizontal {
        0 => 0.0,
        1 | 4 => (left + right) * 0.5,
        2 => right,
        _ => return Err("Invalid input"),
    } * (height / 9.0)
        * width_factor;
    let y = if horizontal == 4 {
        (f64::from(bounds.ink_min[1]) + f64::from(bounds.ink_max[1])) * 0.5 * (height / 9.0)
    } else {
        match vertical {
            0 => 0.0,
            1 => descent(&face).ok_or("Invalid input")? * height,
            2 => height * 0.5,
            3 => height,
            _ => return Err("Invalid input"),
        }
    };
    let (sin, cos) = rotation.sin_cos();
    let start = Vector3::new(
        alignment.x - (x * cos - y * sin),
        alignment.y - (x * sin + y * cos),
        alignment.z,
    );
    if ![x, y, start.x, start.y]
        .iter()
        .all(|value| value.is_finite())
    {
        return Err("Invalid input");
    }
    Ok(Some(start))
}

fn text_alignment(horizontal: HA, vertical: VA) -> (i16, i16) {
    let horizontal = match horizontal {
        HA::Left => 0,
        HA::Center => 1,
        HA::Right => 2,
        HA::Aligned => 3,
        HA::Middle => 4,
        HA::Fit => 5,
    };
    let vertical = match vertical {
        VA::Baseline => 0,
        VA::Bottom => 1,
        VA::Middle => 2,
        VA::Top => 3,
    };
    (horizontal, vertical)
}

pub(crate) fn attribute_text_start(
    attribute: &AttributeEntity,
    font: &str,
) -> Result<Option<Vector3>, &'static str> {
    text_start(
        font,
        &attribute.value,
        attribute.height,
        attribute.width_factor,
        attribute.oblique_angle,
        attribute.rotation,
        attribute.horizontal_alignment.to_value(),
        attribute.vertical_alignment.to_value(),
        attribute.alignment_point,
    )
}

/// Whether the face measured for `style` is its own font file. A missing SHX
/// drawn with FONTALT, or one the font map replaces, is another font's widths,
/// so a start AutoCAD wrote for the real font must stay. A library font found
/// under the style's name (`bundled:`) is that font.
fn measures_own_font(doc: &CadDocument, style: &str) -> bool {
    let Some(entry) = doc.text_styles.iter().find(|entry| {
        entry.name.eq_ignore_ascii_case(style)
            || (style.trim().is_empty() && entry.name.eq_ignore_ascii_case("Standard"))
    }) else {
        return true;
    };
    let file = if entry.true_type_font.trim().is_empty() {
        entry.font_file.trim()
    } else {
        entry.true_type_font.trim()
    };
    if !file.to_ascii_lowercase().ends_with(".shx") {
        return true;
    }
    crate::io::font_repo::font_map_entry(file).is_none()
        && crate::io::font_repo::find_shx_font(
            file,
            crate::entities::text_support::drawing_dir(doc).as_deref(),
        )
        .is_some()
}

/// The start AutoCAD stores for a single-line text in `style`, when it differs
/// from `stored` by more than rounding. `None` keeps the stored start: mirrored
/// text (backward or upside down, not modelled), a font drawn with a stand-in,
/// and a text that cannot be measured. A save never fails over a group 10.
fn corrected_start(
    doc: &CadDocument,
    style: &str,
    generation_flags: i16,
    stored: Vector3,
    height: f64,
    start: impl FnOnce(&str) -> Result<Option<Vector3>, &'static str>,
) -> Option<Vector3> {
    let resolved = resolve_text_style(style, doc);
    if resolved.is_backward
        || resolved.is_upside_down
        || generation_flags & 0x6 != 0
        || !measures_own_font(doc, style)
    {
        return None;
    }
    let start = start(&resolved.font_name).ok().flatten()?;
    // Above the f32 noise of the measurement (about 1e-8 of the height), far
    // below any visible shift, so a start AutoCAD wrote is not rewritten.
    let tolerance = 1.0e-6 * height.abs().max(1.0);
    ((start.x - stored.x).abs() > tolerance
        || (start.y - stored.y).abs() > tolerance
        || (start.z - stored.z).abs() > tolerance)
        .then_some(start)
}

/// Compute first and detach only entities whose stored text start changes.
/// The document's entity store includes block definitions and paperspace.
pub(crate) fn store_text_starts_for_save(doc: &mut CadDocument) -> Result<(), String> {
    let mut changes = Vec::new();
    for entity in doc.entities() {
        let mut starts = Vec::new();
        match entity {
            EntityType::Text(text) => {
                if let Some(alignment) = text.alignment_point {
                    let (horizontal, vertical) =
                        text_alignment(text.horizontal_alignment, text.vertical_alignment);
                    if let Some(start) = corrected_start(
                        doc,
                        &text.style,
                        text.generation_flags,
                        text.insertion_point,
                        text.height,
                        |font| {
                            text_start(
                                font,
                                &text.value,
                                text.height,
                                text.width_factor,
                                text.oblique_angle,
                                text.rotation,
                                horizontal,
                                vertical,
                                alignment,
                            )
                        },
                    ) {
                        starts.push((0, start));
                    }
                }
            }
            EntityType::AttributeEntity(attribute) if !attribute.is_multiline => {
                if let Some(start) = corrected_start(
                    doc,
                    &attribute.text_style,
                    attribute.text_generation_flags,
                    attribute.insertion_point,
                    attribute.height,
                    |font| attribute_text_start(attribute, font),
                ) {
                    starts.push((0, start));
                }
            }
            EntityType::AttributeDefinition(definition) if !definition.is_multiline => {
                if let Some(start) = corrected_start(
                    doc,
                    &definition.text_style,
                    definition.text_generation_flags,
                    definition.insertion_point,
                    definition.height,
                    |font| {
                        text_start(
                            font,
                            &definition.tag,
                            definition.height,
                            definition.width_factor,
                            definition.oblique_angle,
                            definition.rotation,
                            definition.horizontal_alignment.to_value(),
                            definition.vertical_alignment.to_value(),
                            definition.alignment_point,
                        )
                    },
                ) {
                    starts.push((0, start));
                }
            }
            EntityType::Insert(insert) => {
                for (index, attribute) in insert.attributes.iter().enumerate() {
                    if attribute.is_multiline {
                        continue;
                    }
                    if let Some(start) = corrected_start(
                        doc,
                        &attribute.text_style,
                        attribute.text_generation_flags,
                        attribute.insertion_point,
                        attribute.height,
                        |font| attribute_text_start(attribute, font),
                    ) {
                        starts.push((index, start));
                    }
                }
            }
            _ => {}
        }
        if !starts.is_empty() {
            changes.push((entity.common().handle, starts));
        }
    }
    for (handle, starts) in changes {
        if let Some(entity) = doc.get_entity_mut(handle) {
            for (index, start) in starts {
                match entity {
                    EntityType::Text(text) => text.insertion_point = start,
                    EntityType::AttributeEntity(attribute) => attribute.insertion_point = start,
                    EntityType::AttributeDefinition(definition) => {
                        definition.insertion_point = start
                    }
                    EntityType::Insert(insert) => {
                        if let Some(attribute) = insert.attributes.get_mut(index) {
                            attribute.insertion_point = start;
                            attribute.common.raw_record = None;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}
