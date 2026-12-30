//! Sizes are typed in centimetres; geometry is drawn in the drawing's units.
//!
//! This is the one place centimetres become drawing units. A command that draws
//! keeps the drawing's INSUNITS, not a scale taken at its start, and converts
//! through the `_for` functions when a value is used, so a UNITS change made
//! while the command runs is honoured.

use codec::{CadDocument, EntityType, Handle};

use super::{RecordChange, RecordSource, StructError, StructKind, StructRecord};

/// A typed number, with an expression evaluated and a decimal comma read as a
/// point. `None` when it is not a finite number. The text is read in its normal form
/// ([`super::plan_text::normalize`]: Arabic-Indic digits, the Arabic decimal point and
/// thousands separator), so `٣٠` is 30 wherever a number is typed, as it is in a typed
/// size. The one number reader of the structural prompts, the properties palette and the
/// plan labels: a field that reads a number calls this, never its own parse.
pub fn parse_number(text: &str) -> Option<f64> {
    let typed = super::plan_text::normalize(text).trim().replace(',', ".");
    let value: f64 = crate::app::expr_eval::typed_scalar_text(&typed)
        .trim()
        .parse()
        .ok()?;
    value.is_finite().then_some(value)
}

/// A typed size in centimetres: a finite length from 1 to 1000 cm in whole 0.1 cm
/// ([`super::checked_size`]).
pub(crate) fn parse_cm(name: &'static str, text: &str) -> Result<f64, String> {
    let value = parse_number(text).ok_or_else(|| {
        format!(
            "{name} must be a number in centimetres (got \"{}\").",
            text.trim()
        )
    })?;
    super::checked_size(name, value).map_err(|error| error.to_string())
}

struct UnitSource<'a> {
    scene: &'a crate::scene::Scene,
    document: &'a CadDocument,
}

impl RecordSource for UnitSource<'_> {
    fn structural_document(&self) -> &CadDocument {
        self.document
    }

    fn structural_style(&self) -> Result<super::style::StructStyle, String> {
        self.scene.structural_style()
    }

    fn structural_entity_locked(&self, handle: Handle) -> bool {
        self.scene.is_layer_locked(handle)
    }

    fn structural_record_handles(&self) -> Option<&rustc_hash::FxHashSet<Handle>> {
        None
    }
}

pub(crate) fn change_refusal(kind: &str, handle: Handle, reason: impl std::fmt::Display) -> String {
    format!("The drawing units were not changed: {kind} {handle}: {reason}")
}

/// Plan against the new units without touching the live drawing. Slabs see the
/// rebuilt supports; the scene writes these plans inside the caller's UNITS step.
pub(crate) fn plan_change(
    scene: &crate::scene::Scene,
    insunits: i16,
) -> Result<
    (
        bool,
        Vec<(Handle, &'static str, RecordChange)>,
        Vec<(Handle, EntityType)>,
    ),
    String,
> {
    use crate::modules::structure::{beam, column, slab};
    let mut document = scene.document.clone();
    document.header.insertion_units = insunits;
    let group_members = scene.document.model_space_entities()
        .filter_map(|entity| {
            if !matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Object(StructKind::ColumnGroup)))
            ) {
                return None;
            }
            let EntityType::Insert(insert) = entity else {
                return None;
            };
            Some(scene.document.entities_in_block(&insert.block_name))
        })
        .flatten()
        .map(|member| member.common().handle)
        .collect::<std::collections::HashSet<_>>();
    let mut objects = Vec::new();
    let mut groups = Vec::new();
    let mut structural = false;
    for entity in scene.structural_entities() {
        if !super::carries_record(entity.common(), &scene.document) {
            continue;
        }
        let handle = entity.common().handle;
        let label = StructRecord::kind_label(&entity.common().extended_data);
        let record = StructRecord::read(&scene.document, handle)
            .map_err(|reason| change_refusal(label, handle, reason))?
            .ok_or_else(|| change_refusal(label, handle, StructError::Malformed))?;
        let StructRecord::Object(kind) = &record else {
            continue;
        };
        structural = true;
        let label = match kind {
            StructKind::Column { .. } => "Column",
            StructKind::ColumnGroup => "Column group",
            StructKind::Beam { .. } => "Beam",
            StructKind::Wall { .. } => "Wall",
            StructKind::Slab { .. } => "Slab",
            StructKind::Opening => continue,
            // Its outline and pieces are rebuilt from its record in the new units.
            StructKind::Footing { .. } => "Footing",
        };
        if scene.is_layer_locked(handle) {
            return Err(change_refusal(
                label,
                handle,
                format!("Layer \"{}\" is locked.", entity.common().layer),
            ));
        }
        let unsupported = match (kind, entity) {
            (StructKind::Beam { .. }, EntityType::MLine(_))
            | (StructKind::Wall { .. }, EntityType::Line(_) | EntityType::LwPolyline(_))
            | (StructKind::Column { .. }, EntityType::Insert(_))
            | (StructKind::ColumnGroup, EntityType::Insert(_))
            | (StructKind::Footing { .. }, EntityType::LwPolyline(_))
            | (StructKind::Slab { .. }, EntityType::LwPolyline(_)) => false,
            _ => true,
        };
        if unsupported {
            return Err(change_refusal(label, handle, StructError::Malformed));
        }
        if matches!(kind, StructKind::ColumnGroup) {
            groups.push((handle, record.clone()));
        }
        // Groups and their members keep their full poses; only the shared
        // column definitions rebuild.
        if !matches!(kind, StructKind::ColumnGroup)
            && !(matches!(kind, StructKind::Column { .. })
                && group_members.contains(&handle))
        {
            objects.push((handle, label, record));
        }
    }
    // Damaged records are named first; then the column definitions are rebuilt.
    let definitions = column::plan_definitions(&scene.document, insunits, &scene.structural_style()?)
        .map_err(|error| error.to_string())?;
    for (handle, entity) in &definitions {
        if let Some(current) = document.get_entity_mut(*handle) {
            *current = entity.clone();
        }
    }
    objects.sort_by_key(|(handle, label, _)| (*label == "Slab", handle.value()));
    let mut changes = Vec::new();
    for (handle, label, record) in &objects {
        if *label == "Slab" {
            continue;
        }
        let source = UnitSource {
            scene,
            document: &document,
        };
        let change = super::plan_record_change(&source, *handle, record)
            .map_err(|reason| change_refusal(label, *handle, reason))?;
        for (replaced, entity) in &change.regenerated {
            if let Some(current) = document.get_entity_mut(*replaced) {
                *current = entity.clone();
            }
        }
        changes.push((*handle, *label, change));
    }
    // A group's outlines were rebuilt with its definitions: its labels follow them, in the new
    // units' height, offset and place.
    for (handle, record) in &groups {
        let source = UnitSource {
            scene,
            document: &document,
        };
        if let Some(change) = super::plan_labels_only(&source, *handle, record)
            .map_err(|reason| change_refusal("Column group", *handle, reason))?
        {
            changes.push((*handle, "Column group", change));
        }
    }
    let targets = beam::cut_targets(&document).map_err(|error| error.to_string())?;
    for (handle, label, change) in &mut changes {
        if *label != "Beam" {
            continue;
        }
        let tolerance = cm_to_drawing_for(insunits, slab::TOLERANCE_CM)
            .map_err(|reason| change_refusal(label, *handle, reason))?;
        for (_, entity) in &mut change.regenerated {
            if let EntityType::MLine(mline) = entity {
                let owner = beam::space_of(&document, mline.common.owner_handle);
                beam::regenerate_cuts(
                    mline,
                    targets.get(&owner).unwrap_or(&Default::default()),
                    tolerance,
                )
                .map_err(|reason| change_refusal(label, *handle, reason))?;
            }
        }
    }
    for (handle, label, record) in objects {
        if label != "Slab" {
            continue;
        }
        let source = UnitSource {
            scene,
            document: &document,
        };
        let change = super::plan_record_change(&source, handle, &record)
            .map_err(|reason| change_refusal(label, handle, reason))?;
        changes.push((handle, label, change));
    }
    Ok((structural || !definitions.is_empty(), changes, definitions))
}

/// Millimetres per drawing unit for an INSUNITS code. A unitless drawing has no
/// length scale, so structural sizes cannot be placed in it.
pub fn mm_per_unit(insunits: i16) -> Result<f64, StructError> {
    crate::app::insunits_to_mm(insunits).ok_or(StructError::UnitlessDrawing)
}

/// A converted value, refused when it is not finite: a size that is finite in
/// centimetres can still overflow once it is in drawing units.
fn finite(converted: f64, given: f64) -> Result<f64, StructError> {
    if converted.is_finite() {
        Ok(converted)
    } else {
        Err(StructError::InvalidSize {
            name: "Size",
            value: given,
        })
    }
}

/// `cm` centimetres in drawing units, for a drawing whose INSUNITS is `insunits`.
pub fn cm_to_drawing_for(insunits: i16, cm: f64) -> Result<f64, StructError> {
    finite(cm * 10.0 / mm_per_unit(insunits)?, cm)
}

/// `value` drawing units in centimetres, for a drawing whose INSUNITS is `insunits`.
pub fn drawing_to_cm_for(insunits: i16, value: f64) -> Result<f64, StructError> {
    finite(value * mm_per_unit(insunits)? / 10.0, value)
}

/// One metre in drawing units, for a drawing whose INSUNITS is `insunits`.
pub fn metre_for(insunits: i16) -> Result<f64, StructError> {
    cm_to_drawing_for(insunits, 100.0)
}

/// Millimetres per drawing unit of `doc`.
pub(crate) fn drawing_unit_mm(doc: &CadDocument) -> Result<f64, StructError> {
    mm_per_unit(doc.header.insertion_units)
}

/// `cm` centimetres in drawing units.
pub fn cm_to_drawing(doc: &CadDocument, cm: f64) -> Result<f64, StructError> {
    cm_to_drawing_for(doc.header.insertion_units, cm)
}

/// `value` drawing units in metres, the unit of the ETABS DXF.
pub fn drawing_to_metres(doc: &CadDocument, value: f64) -> Result<f64, StructError> {
    finite(metres_of(value, drawing_unit_mm(doc)?), value)
}

/// A drawing coordinate in metres, `value * mm / 1000` where `mm` is one drawing
/// unit in millimetres. Computed as a product then a quotient, so 700 mm is
/// exactly 0.7 m. A metre drawing (`mm` = 1000) is already in metres and passes
/// through unchanged: the product and quotient would round it.
pub fn metres_of(value: f64, mm: f64) -> f64 {
    if mm == 1000.0 {
        value
    } else {
        value * mm / 1000.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(units: i16) -> CadDocument {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = units;
        doc
    }

    #[test]
    fn centimetres_become_drawing_units() {
        assert_eq!(cm_to_drawing(&doc(6), 30.0), Ok(0.3));
        assert_eq!(cm_to_drawing(&doc(5), 30.0), Ok(30.0));
        assert_eq!(cm_to_drawing(&doc(4), 30.0), Ok(300.0));
        assert_eq!(drawing_to_metres(&doc(4), 2500.0), Ok(2.5));
        assert_eq!(drawing_to_metres(&doc(6), 2.5), Ok(2.5));
    }

    #[test]
    fn millimetres_convert_exactly_to_metres() {
        // x * mm / 1000: 700 mm is exactly 0.7 m, where x * (mm / 1000) is not.
        assert_eq!(drawing_to_metres(&doc(4), 700.0), Ok(0.7));
        assert_eq!(drawing_to_metres(&doc(4), 300.0), Ok(0.3));
    }

    #[test]
    fn a_metre_drawing_keeps_its_coordinates_bit_for_bit() {
        // Multiplying by 1000 and dividing again would round these; a metre drawing does not.
        for value in [-2.099_999_999_757_813, 17.400_000_048_329_73, 0.1 + 0.2] {
            assert_eq!(metres_of(value, 1000.0).to_bits(), value.to_bits());
        }
    }

    #[test]
    fn the_conversions_have_literal_values_in_each_unit() {
        // A millimetre drawing has 1 mm to a unit, a metre drawing 1 m.
        assert_eq!(cm_to_drawing_for(4, 40.0), Ok(400.0));
        assert_eq!(cm_to_drawing_for(6, 40.0), Ok(0.4));
        assert_eq!(drawing_to_cm_for(4, 400.0), Ok(40.0));
        assert_eq!(drawing_to_cm_for(6, 2.5), Ok(250.0));
        assert_eq!(metre_for(4), Ok(1000.0));
        assert_eq!(metre_for(6), Ok(1.0));
    }

    #[test]
    fn a_size_the_drawing_cannot_hold_is_refused_in_both_directions() {
        // 1e308 cm is a finite size, but its drawing length overflows.
        assert!(matches!(
            cm_to_drawing_for(6, 1e308),
            Err(StructError::InvalidSize { .. })
        ));
        assert!(matches!(
            cm_to_drawing_for(4, 1e308),
            Err(StructError::InvalidSize { .. })
        ));
        assert!(matches!(
            drawing_to_cm_for(6, 1e308),
            Err(StructError::InvalidSize { .. })
        ));
        assert!(drawing_to_cm_for(4, 1e308).is_ok_and(|value| value.is_finite()));
    }

    #[test]
    fn a_unitless_drawing_is_refused() {
        assert_eq!(
            cm_to_drawing(&doc(0), 30.0),
            Err(StructError::UnitlessDrawing)
        );
        assert_eq!(
            drawing_to_metres(&doc(0), 1.0),
            Err(StructError::UnitlessDrawing)
        );
        assert_eq!(metre_for(0), Err(StructError::UnitlessDrawing));
    }
}
