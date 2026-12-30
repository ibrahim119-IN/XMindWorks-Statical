//! The database checks AUDIT runs (Q1-010): header values, table records and
//! their names and handles, owner handles, dictionary entries, duplicate handles,
//! block markers, and the entity checks (undefined layers, block references to
//! undefined blocks, non-finite coordinates). A check only reads the drawing and
//! returns its findings. A finding that can be repaired names the repair; the
//! command applies it, one undo step each, only with Fix Yes.

use crate::entities::traits::EntityTypeOps;
use codec::document::HeaderVariables;
use codec::objects::ObjectType;
use codec::tables::{Table, TableEntry};
use codec::{CadDocument, EntityType, Handle};
use std::collections::HashMap;

/// The printed section a finding belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Section {
    Header,
    Tables,
    EntitiesPass1,
    EntitiesPass2,
    Blocks,
}

/// Which table a table-record repair works on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TableKind {
    Layers,
    LineTypes,
    TextStyles,
    DimStyles,
    AppIds,
    Views,
    VPorts,
    Ucss,
    VxTable,
    BlockRecords,
}

/// A repair AUDIT applies with Fix Yes. Each one is a single undo step.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Repair {
    /// Restore a real-valued header variable to its default.
    HeaderReal(&'static str),
    /// Re-key the records of a table that cannot be found by their own name.
    TableResync(TableKind),
    /// Give the first record of this name that has no handle a fresh handle.
    TableHandle { table: TableKind, name: String },
    /// Remove a dictionary entry whose target is not in the drawing.
    DictionaryEntry {
        dictionary: Handle,
        key: String,
        target: Handle,
    },
    /// Give a block record its missing BLOCK (`end` false) or ENDBLK (`end` true) marker.
    BlockMarker { block: String, end: bool },
    /// Move an entity on an undefined layer to layer 0.
    EntityToLayerZero(Handle),
    /// Erase an INSERT whose block is not defined.
    EraseInsert(Handle),
}

/// One problem AUDIT found. `problem` is the plain line printed for it.
pub(super) struct Finding {
    pub(super) section: Section,
    pub(super) problem: String,
    pub(super) repair: Option<Repair>,
}

/// What a handle is held by. Markers are a block record's BLOCK and ENDBLK handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Holder {
    Entity,
    Object,
    BlockRecord,
    TableRecord,
    Marker,
}

impl Holder {
    fn word(self) -> &'static str {
        match self {
            Holder::Entity => "entity",
            Holder::Object => "object",
            Holder::BlockRecord => "block record",
            Holder::TableRecord => "table record",
            Holder::Marker => "block marker",
        }
    }
}

type Holders = HashMap<Handle, Vec<Holder>>;

/// Every check, in one list. The command prints each section's findings in turn.
pub(super) fn run(doc: &CadDocument) -> Vec<Finding> {
    let mut out = Vec::new();
    header_findings(doc, &mut out);
    table_findings(doc, &mut out);
    let holders = holders(doc);
    dictionary_findings(doc, &holders, &mut out);
    object_owner_findings(doc, &holders, &mut out);
    block_marker_findings(doc, &mut out);
    entity_findings(doc, &holders, &mut out);
    duplicate_findings(&holders, &mut out);
    out
}

macro_rules! header_reals {
    ($($field:ident),* $(,)?) => {
        /// Every real-valued header variable, by field name, with its value.
        fn header_real_values(header: &HeaderVariables) -> Vec<(&'static str, f64)> {
            vec![$((stringify!($field), header.$field)),*]
        }

        /// Copy one real-valued header variable's default into the header.
        fn reset_header_real(header: &mut HeaderVariables, name: &str) -> bool {
            let defaults = HeaderVariables::default();
            $(
                if name == stringify!($field) {
                    header.$field = defaults.$field;
                    return true;
                }
            )*
            false
        }
    };
}

header_reals! {
    linetype_scale, text_height, trace_width, sketch_increment, sketch_tolerance,
    thickness, point_display_size, polyline_width, current_entity_linetype_scale,
    view_twist, fillet_radius, chamfer_distance_a, chamfer_distance_b, chamfer_length,
    chamfer_angle, angle_base, elevation, paper_elevation, facet_resolution,
    multiline_scale, user_real1, user_real2, user_real3, user_real4, user_real5,
    viewport_scale_factor, annotation_scale_value, shadow_plane_location, loft_angle1,
    loft_angle2, loft_magnitude1, loft_magnitude2, latitude, longitude, north_direction,
    steps_per_second, step_size, lens_length, camera_height, dim_scale, dim_arrow_size,
    dim_ext_line_offset, dim_line_increment, dim_ext_line_extension, dim_rounding,
    dim_line_extension, dim_tolerance_plus, dim_tolerance_minus, dim_text_height,
    dim_center_mark, dim_tick_size, dim_alt_scale, dim_linear_scale,
    dim_text_vertical_pos, dim_tolerance_scale, dim_line_gap, dim_alt_rounding,
    create_date_julian, update_date_julian, universal_create_date_julian,
    universal_update_date_julian, total_editing_time, user_elapsed_time,
}

/// Header values must be finite. Two of them divide or repeat drawing geometry and
/// must also be above zero: LTSCALE and TEXTSIZE.
fn header_findings(doc: &CadDocument, out: &mut Vec<Finding>) {
    for (name, value) in header_real_values(&doc.header) {
        let positive_only = matches!(name, "linetype_scale" | "text_height");
        let problem = if !value.is_finite() {
            format!("Header variable {name} is {value}, which is not a finite number.")
        } else if positive_only && value <= 0.0 {
            format!("Header variable {name} is {value}, which must be above zero.")
        } else {
            continue;
        };
        out.push(Finding {
            section: Section::Header,
            problem,
            repair: Some(Repair::HeaderReal(name)),
        });
    }
}

/// Table records: names must be non-empty without control characters, and each
/// record must have a handle. A record stored under a key other than its own name
/// cannot be found by name, so the table is re-keyed as one repair.
fn table_findings(doc: &CadDocument, out: &mut Vec<Finding>) {
    check_table(&doc.layers, TableKind::Layers, "Layer", |_| false, out);
    check_table(
        &doc.line_types,
        TableKind::LineTypes,
        "Linetype",
        |_| false,
        out,
    );
    // A shape-file text style is stored with an empty name, as shape files are.
    check_table(
        &doc.text_styles,
        TableKind::TextStyles,
        "Text style",
        |style| style.is_shape_file,
        out,
    );
    check_table(
        &doc.dim_styles,
        TableKind::DimStyles,
        "Dimension style",
        |_| false,
        out,
    );
    check_table(
        &doc.app_ids,
        TableKind::AppIds,
        "Application ID",
        |_| false,
        out,
    );
    check_table(&doc.views, TableKind::Views, "View", |_| false, out);
    check_table(&doc.vports, TableKind::VPorts, "Viewport", |_| false, out);
    check_table(&doc.ucss, TableKind::Ucss, "UCS", |_| false, out);
    check_table(&doc.vx_table, TableKind::VxTable, "VX", |_| false, out);
    check_table(
        &doc.block_records,
        TableKind::BlockRecords,
        "Block record",
        |_| false,
        out,
    );
}

/// `empty_name_ok` says which records may carry an empty name.
fn check_table<T: TableEntry + Clone>(
    table: &Table<T>,
    kind: TableKind,
    label: &str,
    empty_name_ok: impl Fn(&T) -> bool,
    out: &mut Vec<Finding>,
) {
    if table.has_stale_keys() {
        let mut rekeyed = table.clone();
        let count = rekeyed.resync_keys().len();
        out.push(Finding {
            section: Section::Tables,
            problem: format!("{label} table: {count} record(s) cannot be found by their own name."),
            repair: Some(Repair::TableResync(kind)),
        });
    }
    for record in table.iter() {
        let name = record.name();
        let handle = record.handle();
        if name.trim().is_empty() {
            if !empty_name_ok(record) {
                out.push(Finding {
                    section: Section::Tables,
                    problem: format!("{label} {:X} has an empty name.", handle.value()),
                    repair: None,
                });
            }
        } else if name.chars().any(char::is_control) {
            out.push(Finding {
                section: Section::Tables,
                problem: format!("{label} {name:?} has a control character in its name."),
                repair: None,
            });
        }
        if handle.is_null() {
            out.push(Finding {
                section: Section::Tables,
                problem: format!("{label} {name} has no handle."),
                repair: Some(Repair::TableHandle {
                    table: kind,
                    name: name.to_string(),
                }),
            });
        }
    }
}

/// Every handle the drawing holds, with what holds it. Null handles are not held.
fn holders(doc: &CadDocument) -> Holders {
    let mut map: Holders = HashMap::new();
    for entity in doc.entities() {
        hold(&mut map, entity.common().handle, Holder::Entity);
    }
    for handle in doc.objects.keys() {
        hold(&mut map, *handle, Holder::Object);
    }
    for record in doc.block_records.iter() {
        hold(&mut map, record.handle, Holder::BlockRecord);
        hold(&mut map, record.block_entity_handle, Holder::Marker);
        hold(&mut map, record.block_end_handle, Holder::Marker);
    }
    hold_table(&mut map, &doc.layers);
    hold_table(&mut map, &doc.line_types);
    hold_table(&mut map, &doc.text_styles);
    hold_table(&mut map, &doc.dim_styles);
    hold_table(&mut map, &doc.app_ids);
    hold_table(&mut map, &doc.views);
    hold_table(&mut map, &doc.vports);
    hold_table(&mut map, &doc.ucss);
    hold_table(&mut map, &doc.vx_table);
    map
}

fn hold(map: &mut Holders, handle: Handle, who: Holder) {
    if !handle.is_null() {
        map.entry(handle).or_default().push(who);
    }
}

fn hold_table<T: TableEntry>(map: &mut Holders, table: &Table<T>) {
    for record in table.iter() {
        hold(map, record.handle(), Holder::TableRecord);
    }
}

/// Whether `handle` is held by something a dictionary entry or an owner may name.
fn names_anything(holders: &Holders, handle: Handle) -> bool {
    holders
        .get(&handle)
        .is_some_and(|who| who.iter().any(|w| *w != Holder::Marker))
}

/// Whether `handle` is held by something an entity may be owned by: a block
/// record, an object, or an entity (an attribute belongs to its INSERT).
fn names_entity_owner(holders: &Holders, handle: Handle) -> bool {
    holders.get(&handle).is_some_and(|who| {
        who.iter()
            .any(|w| matches!(w, Holder::BlockRecord | Holder::Object | Holder::Entity))
    })
}

fn sorted_handles<'a>(handles: impl Iterator<Item = &'a Handle>) -> Vec<Handle> {
    let mut sorted: Vec<Handle> = handles.copied().collect();
    sorted.sort_by_key(|handle| handle.value());
    sorted
}

/// Dictionary entries must name something in the drawing. A dangling entry is
/// removed by Fix Yes.
fn dictionary_findings(doc: &CadDocument, holders: &Holders, out: &mut Vec<Finding>) {
    for handle in sorted_handles(doc.objects.keys()) {
        let Some(ObjectType::Dictionary(dictionary)) = doc.objects.get(&handle) else {
            continue;
        };
        for (key, target) in &dictionary.entries {
            if names_anything(holders, *target) {
                continue;
            }
            out.push(Finding {
                section: Section::Tables,
                problem: format!(
                    "Dictionary {:X} entry '{key}' points to {:X}, which is not in the drawing.",
                    handle.value(),
                    target.value()
                ),
                repair: Some(Repair::DictionaryEntry {
                    dictionary: handle,
                    key: key.clone(),
                    target: *target,
                }),
            });
        }
    }
}

/// A non-entity object's owner must be something in the drawing. A null owner
/// is the root of the object tree and is not reported.
fn object_owner_findings(doc: &CadDocument, holders: &Holders, out: &mut Vec<Finding>) {
    for handle in sorted_handles(doc.objects.keys()) {
        let Some(object) = doc.objects.get(&handle) else {
            continue;
        };
        let Some(owner) = CadDocument::object_owner_of(object) else {
            continue;
        };
        if owner.is_null() || names_anything(holders, owner) {
            continue;
        }
        out.push(Finding {
            section: Section::Tables,
            problem: format!(
                "Object {:X} has owner {:X}, which is not in the drawing.",
                handle.value(),
                owner.value()
            ),
            repair: None,
        });
    }
}

/// A block record must name its BLOCK and ENDBLK markers. A missing one is given a
/// fresh handle by Fix Yes.
fn block_marker_findings(doc: &CadDocument, out: &mut Vec<Finding>) {
    for record in doc.block_records.iter() {
        if record.block_entity_handle.is_null() {
            out.push(Finding {
                section: Section::Blocks,
                problem: format!("Block {} has no BLOCK marker handle.", record.name),
                repair: Some(Repair::BlockMarker {
                    block: record.name.clone(),
                    end: false,
                }),
            });
        }
        if record.block_end_handle.is_null() {
            out.push(Finding {
                section: Section::Blocks,
                problem: format!("Block {} has no ENDBLK marker handle.", record.name),
                repair: Some(Repair::BlockMarker {
                    block: record.name.clone(),
                    end: true,
                }),
            });
        }
    }
}

/// Entity checks: the handle, the layer, the coordinates and the owner of each
/// entity (pass 1 and pass 2), and an INSERT whose block is not defined.
fn entity_findings(doc: &CadDocument, holders: &Holders, out: &mut Vec<Finding>) {
    for entity in doc.entities() {
        let common = entity.common();
        let handle = common.handle;
        let who = format!(
            "{} {:X}",
            crate::entities::names::dxf_name(entity),
            handle.value()
        );
        if handle.is_null() {
            out.push(Finding {
                section: Section::EntitiesPass1,
                problem: format!("{who} has no handle."),
                repair: None,
            });
        }
        if !common.layer.is_empty() && doc.layers.get(&common.layer).is_none() {
            out.push(Finding {
                section: Section::EntitiesPass1,
                problem: format!("{who} is on layer {}, which is not defined.", common.layer),
                repair: Some(Repair::EntityToLayerZero(handle)),
            });
        }
        // A grip at a NaN or infinite coordinate is geometry the drawing cannot
        // place. It is reported, never repaired (Q1-010).
        if entity.grips().iter().any(|grip| !grip.world.is_finite()) {
            out.push(Finding {
                section: Section::EntitiesPass1,
                problem: format!("{who} has a coordinate that is not a finite number."),
                repair: None,
            });
        }
        if let EntityType::Insert(insert) = entity {
            if doc.block_records.get(&insert.block_name).is_none() {
                out.push(Finding {
                    section: Section::EntitiesPass2,
                    problem: format!(
                        "{who} refers to block {}, which is not defined.",
                        insert.block_name
                    ),
                    repair: Some(Repair::EraseInsert(handle)),
                });
            }
        }
        let owner = common.owner_handle;
        if owner.is_null() {
            out.push(Finding {
                section: Section::EntitiesPass2,
                problem: format!("{who} has no owner."),
                repair: None,
            });
        } else if !names_entity_owner(holders, owner) {
            out.push(Finding {
                section: Section::EntitiesPass2,
                problem: format!(
                    "{who} has owner {:X}, which is not a block record, object or entity in the drawing.",
                    owner.value()
                ),
                repair: None,
            });
        }
    }
}

/// A handle held by two or more things is a duplicate. Which holder is right is
/// not known, so it is reported and left as it is.
fn duplicate_findings(holders: &Holders, out: &mut Vec<Finding>) {
    let mut handles: Vec<Handle> = holders
        .iter()
        .filter(|(_, who)| who.len() > 1)
        .map(|(handle, _)| *handle)
        .collect();
    handles.sort_by_key(|handle| handle.value());
    for handle in handles {
        let words: Vec<&str> = holders[&handle].iter().map(|w| w.word()).collect();
        out.push(Finding {
            section: Section::EntitiesPass1,
            problem: format!(
                "Handle {:X} is used by more than one object ({}).",
                handle.value(),
                words.join(", ")
            ),
            repair: None,
        });
    }
}

/// Apply a document-level repair. Returns false when it had nothing to act on.
/// Layer and INSERT repairs need the scene, so the command applies those.
pub(super) fn apply(doc: &mut CadDocument, repair: &Repair) -> bool {
    match repair {
        Repair::HeaderReal(name) => reset_header_real(&mut doc.header, name),
        Repair::TableResync(kind) => match kind {
            TableKind::Layers => !doc.layers.resync_keys().is_empty(),
            TableKind::LineTypes => !doc.line_types.resync_keys().is_empty(),
            TableKind::TextStyles => !doc.text_styles.resync_keys().is_empty(),
            TableKind::DimStyles => !doc.dim_styles.resync_keys().is_empty(),
            TableKind::AppIds => !doc.app_ids.resync_keys().is_empty(),
            TableKind::Views => !doc.views.resync_keys().is_empty(),
            TableKind::VPorts => !doc.vports.resync_keys().is_empty(),
            TableKind::Ucss => !doc.ucss.resync_keys().is_empty(),
            TableKind::VxTable => !doc.vx_table.resync_keys().is_empty(),
            TableKind::BlockRecords => !doc.block_records.resync_keys().is_empty(),
        },
        Repair::TableHandle { table, name } => {
            let fresh = doc.allocate_handle();
            match table {
                TableKind::Layers => set_missing_handle(&mut doc.layers, name, fresh),
                TableKind::LineTypes => set_missing_handle(&mut doc.line_types, name, fresh),
                TableKind::TextStyles => set_missing_handle(&mut doc.text_styles, name, fresh),
                TableKind::DimStyles => set_missing_handle(&mut doc.dim_styles, name, fresh),
                TableKind::AppIds => set_missing_handle(&mut doc.app_ids, name, fresh),
                TableKind::Views => set_missing_handle(&mut doc.views, name, fresh),
                TableKind::VPorts => set_missing_handle(&mut doc.vports, name, fresh),
                TableKind::Ucss => set_missing_handle(&mut doc.ucss, name, fresh),
                TableKind::VxTable => set_missing_handle(&mut doc.vx_table, name, fresh),
                TableKind::BlockRecords => set_missing_handle(&mut doc.block_records, name, fresh),
            }
        }
        Repair::DictionaryEntry {
            dictionary,
            key,
            target,
        } => match doc.objects.get_mut(dictionary) {
            Some(ObjectType::Dictionary(dict)) => {
                match dict
                    .entries
                    .iter()
                    .position(|(k, h)| k == key && h == target)
                {
                    Some(position) => {
                        dict.entries.remove(position);
                        true
                    }
                    None => false,
                }
            }
            _ => false,
        },
        Repair::BlockMarker { block, end } => {
            let fresh = doc.allocate_handle();
            match doc.block_records.get_mut(block) {
                Some(record) if *end && record.block_end_handle.is_null() => {
                    record.block_end_handle = fresh;
                    true
                }
                Some(record) if !*end && record.block_entity_handle.is_null() => {
                    record.block_entity_handle = fresh;
                    true
                }
                _ => false,
            }
        }
        Repair::EntityToLayerZero(_) | Repair::EraseInsert(_) => false,
    }
}

/// Give the first record named `name` that has no handle the handle `fresh`.
fn set_missing_handle<T: TableEntry>(table: &mut Table<T>, name: &str, fresh: Handle) -> bool {
    for record in table.iter_mut() {
        if record.handle().is_null() && record.name() == name {
            record.set_handle(fresh);
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::header_real_values;
    use codec::document::HeaderVariables;
    use std::collections::BTreeSet;

    /// The hand list in `header_reals!` must name every real-valued header variable
    /// of the codec. The codec's serde form writes a real field as a float and an
    /// integer or flag field as an integer or a boolean, so a new real field that the
    /// list misses fails this test with its name.
    #[test]
    fn every_real_header_variable_is_checked_by_audit() {
        let serde_json::Value::Object(fields) =
            serde_json::to_value(HeaderVariables::default()).expect("header serializes")
        else {
            panic!("the header serializes as an object");
        };
        let real: BTreeSet<String> = fields
            .iter()
            .filter(|(_, value)| matches!(value, serde_json::Value::Number(n) if n.is_f64()))
            .map(|(name, _)| name.clone())
            .collect();
        let listed: BTreeSet<String> = header_real_values(&HeaderVariables::default())
            .into_iter()
            .map(|(name, _)| name.to_string())
            .collect();

        let missing: Vec<&String> = real.difference(&listed).collect();
        let extra: Vec<&String> = listed.difference(&real).collect();
        assert!(
            missing.is_empty(),
            "real header variables AUDIT does not check: {missing:?}"
        );
        assert!(
            extra.is_empty(),
            "AUDIT checks names that are not real header variables: {extra:?}"
        );
    }
}
