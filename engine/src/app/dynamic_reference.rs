//! Dynamic-block references: the link from an anonymous copy back to its
//! definition, the visibility states of a reference, and what RESETBLOCK does
//! to that link.
//!
//! AutoCAD keeps the link as an `AcDbBlockRepresentation` record in the
//! extension dictionary of the reference. The codec reads that record into
//! `block_representations`; this module reads it, drops it, and points the
//! reference at the definition again.

use std::collections::{HashMap, HashSet};

use codec::entities::{Block, BlockEnd};
use codec::objects::{
    block_element_tag, BlockRepresentationData, BlockVisibilityParameter, Dictionary,
    DynamicBlockData, DynamicBlockObject, ObjectType, BLOCK_ELEMENT_TAG_APP,
};
use codec::tables::BlockRecord;
use codec::types::Vector3;
use codec::{CadDocument, EntityType, Handle};

use crate::app::dynamic_eval::REPRESENTATION_KEY;

/// The key AutoCAD uses for the representation record inside the representation dictionary.
const REPRESENTATION_DATA_KEY: &str = "AcDbRepData";

/// The representation record that links an INSERT to its dynamic definition.
/// `None` for a plain reference, including one that names the definition itself.
pub(crate) fn representation_link(doc: &CadDocument, insert: Handle) -> Option<Handle> {
    let Some(EntityType::Insert(ins)) = doc.get_entity(insert) else {
        return None;
    };
    let xdict = ins.common.xdictionary_handle?;
    doc.block_representations
        .keys()
        .copied()
        .find(|rep| doc.owner_chain_reaches(*rep, xdict))
}

/// The one visibility parameter of a definition. More than one is reported
/// rather than chosen between: AutoCAD allows one per block.
pub(crate) fn single_visibility_param(
    doc: &CadDocument,
    definition: Handle,
) -> Result<&BlockVisibilityParameter, String> {
    let count = doc.block_visibility_param_count_for_def(definition);
    if count > 1 {
        return Err(format!(
            "This dynamic block has {count} visibility parameters; AutoCAD allows one, so its states cannot be chosen."
        ));
    }
    doc.block_visibility_param_for_def(definition)
        .ok_or_else(|| "This dynamic block has no visibility parameter.".to_string())
}

/// Per-state visibility of an anonymous copy's members, matched by identity.
pub(crate) struct VisibilityMasks {
    /// Anonymous member handles, in block order.
    pub anon_handles: Vec<Handle>,
    /// For each state (list order): whether each anonymous member is visible.
    pub states: Vec<Vec<bool>>,
}

fn member_tag(doc: &CadDocument, handle: Handle) -> Option<i32> {
    doc.get_entity(handle)
        .and_then(|entity| block_element_tag(&entity.common().extended_data))
}

/// Match the members of `anon_name` (a copy of `definition`) to the
/// definition's members by identity tag, and compute each state's visibility
/// over the copy's members. Any mismatch is an error: nothing is guessed from
/// positions.
pub(crate) fn visibility_masks(
    doc: &CadDocument,
    definition: Handle,
    anon_name: &str,
    param: &BlockVisibilityParameter,
) -> Result<VisibilityMasks, String> {
    let def = doc
        .block_records
        .iter()
        .find(|b| b.handle == definition)
        .ok_or_else(|| "The dynamic definition of this block is missing.".to_string())?;
    let anon = doc
        .block_records
        .get(anon_name)
        .ok_or_else(|| format!("Anonymous block \"{anon_name}\" is missing."))?;

    let mut def_tag_of: HashMap<Handle, i32> = HashMap::new();
    let mut def_by_tag: HashMap<i32, Handle> = HashMap::new();
    for handle in &def.entity_handles {
        let tag = member_tag(doc, *handle).ok_or_else(|| {
            format!(
                "Definition member {:X} has no {BLOCK_ELEMENT_TAG_APP} identity tag.",
                handle.value()
            )
        })?;
        if def_by_tag.insert(tag, *handle).is_some() {
            return Err(format!(
                "Definition \"{}\" has two members with identity tag {tag}.",
                def.name
            ));
        }
        def_tag_of.insert(*handle, tag);
    }

    let mut anon_handles = Vec::with_capacity(anon.entity_handles.len());
    let mut anon_tags = Vec::with_capacity(anon.entity_handles.len());
    let mut seen = HashSet::new();
    let array = super::dynamic_eval::array_member_handles(doc, definition);
    for handle in &anon.entity_handles {
        let tag = member_tag(doc, *handle).ok_or_else(|| {
            format!(
                "Member {:X} of \"{anon_name}\" has no {BLOCK_ELEMENT_TAG_APP} identity tag.",
                handle.value()
            )
        })?;
        if !def_by_tag.contains_key(&tag) {
            return Err(format!(
                "Member {:X} of \"{anon_name}\" matches no member of its definition.",
                handle.value()
            ));
        }
        if !seen.insert(tag)
            && !def_by_tag
                .get(&tag)
                .is_some_and(|handle| array.contains(handle))
        {
            return Err(format!(
                "\"{anon_name}\" has two members with identity tag {tag}."
            ));
        }
        anon_handles.push(*handle);
        anon_tags.push(tag);
    }
    if def_by_tag
        .iter()
        .any(|(tag, handle)| !seen.contains(tag) && !array.contains(handle))
    {
        return Err(format!(
            "\"{anon_name}\" holds {} members; its definition has {}.",
            anon_handles.len(),
            def_by_tag.len()
        ));
    }

    let mut states = Vec::with_capacity(param.states.len());
    for state in &param.states {
        let mut visible_tags = HashSet::new();
        for handle in &state.visible_blocks {
            let tag = def_tag_of.get(handle).copied().ok_or_else(|| {
                format!(
                    "State \"{}\" lists member {:X}, which is not in its definition.",
                    state.name,
                    handle.value()
                )
            })?;
            visible_tags.insert(tag);
        }
        states.push(
            anon_tags
                .iter()
                .map(|tag| visible_tags.contains(tag))
                .collect(),
        );
    }
    Ok(VisibilityMasks {
        anon_handles,
        states,
    })
}

/// The state whose mask equals the copy's current visibility, when exactly one
/// does. Several identical states cannot be told apart from the geometry, so
/// none is reported as current.
pub(crate) fn current_visibility_state(
    doc: &CadDocument,
    masks: &VisibilityMasks,
) -> Option<usize> {
    let current: Vec<bool> = masks
        .anon_handles
        .iter()
        .map(|h| {
            doc.get_entity(*h)
                .map(|e| !e.common().invisible)
                .unwrap_or(false)
        })
        .collect();
    let mut matches = masks
        .states
        .iter()
        .enumerate()
        .filter(|(_, mask)| **mask == current)
        .map(|(index, _)| index);
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

/// The visibility state a reference shows, as an index into the parameter's
/// states, when it can be told from the geometry. For a reference to the
/// definition itself the members are the definition's own.
pub(crate) fn reference_visibility_state(doc: &CadDocument, insert: Handle) -> Option<usize> {
    let Some(EntityType::Insert(ins)) = doc.get_entity(insert) else {
        return None;
    };
    let (definition, param) = doc.dynamic_visibility_for_insert(insert)?;
    if doc.block_visibility_param_count_for_def(definition) > 1 {
        return None;
    }
    let masks = visibility_masks(doc, definition, &ins.block_name, param).ok()?;
    current_visibility_state(doc, &masks)
}

/// RESETBLOCK for one reference. An anonymous dynamic copy is pointed back at
/// its definition and its representation record is removed. The copy's block
/// record and members go too, once no other INSERT names it (B1-018). Returns
/// `false`, changing nothing, for a reference without that link.
pub(crate) fn reset_to_definition(doc: &mut CadDocument, insert: Handle) -> bool {
    let Some(rep) = representation_link(doc, insert) else {
        return false;
    };
    let Some(definition) = doc.block_representations.get(&rep).copied() else {
        return false;
    };
    let Some(definition_name) = doc
        .block_records
        .iter()
        .find(|b| b.handle == definition)
        .map(|b| b.name.clone())
    else {
        return false;
    };
    let (xdict, copy_name) = match doc.get_entity_mut(insert) {
        Some(EntityType::Insert(ins)) => {
            let copy_name = std::mem::replace(&mut ins.block_name, definition_name);
            (ins.common.xdictionary_handle, copy_name)
        }
        _ => return false,
    };
    if let Some(xdict) = xdict {
        let repdict = match doc.objects.get_mut(&xdict) {
            Some(ObjectType::Dictionary(dict)) => {
                let repdict = dict
                    .entries
                    .iter()
                    .find(|(key, _)| key == REPRESENTATION_KEY)
                    .map(|(_, handle)| *handle);
                dict.entries.retain(|(key, _)| key != REPRESENTATION_KEY);
                dict.hard_owner_entries
                    .retain(|key| key != REPRESENTATION_KEY);
                repdict
            }
            _ => None,
        };
        if let Some(repdict) = repdict {
            remove_object_tree(doc, repdict);
        }
    }
    doc.objects.remove(&rep);
    doc.block_representations.remove(&rep);
    remove_unused_anonymous_block(doc, &copy_name);
    true
}

/// Erases an anonymous block's members and markers and its block record, when no
/// INSERT names it any more. A named block, or one still in use, is left alone.
fn remove_unused_anonymous_block(doc: &mut CadDocument, name: &str) {
    if !name.starts_with("*U") {
        return;
    }
    let in_use = doc
        .entities()
        .any(|entity| matches!(entity, EntityType::Insert(ins) if ins.block_name.eq_ignore_ascii_case(name)));
    if in_use {
        return;
    }
    let Some(owner) = doc.block_records.get(name).map(|record| record.handle) else {
        return;
    };
    let victims: Vec<Handle> = doc
        .entities()
        .filter(|entity| entity.common().owner_handle == owner)
        .map(|entity| entity.common().handle)
        .collect();
    for handle in victims {
        doc.remove_entity(handle);
    }
    doc.remove_block_definition(name);
}

/// Removes an object and, when it is a dictionary, everything it holds.
fn remove_object_tree(doc: &mut CadDocument, handle: Handle) {
    match doc.objects.remove(&handle) {
        Some(ObjectType::Dictionary(dict)) => {
            for (_, child) in dict.entries {
                remove_object_tree(doc, child);
            }
        }
        _ => {}
    }
}

pub(crate) fn copy_is_shared(doc: &CadDocument, insert: Handle, name: &str) -> bool {
    doc.entities().any(|entity| {
        matches!(entity, EntityType::Insert(reference)
        if reference.common.handle != insert && reference.block_name.eq_ignore_ascii_case(name))
    })
}

/// AutoCAD's anonymous copy of a definition, made for the first dynamic change
/// or when another reference shares the current copy. A new anonymous
/// block holds copies of the definition's members (with their identity tags),
/// the reference is linked to the definition by a representation record in its
/// extension dictionary, and the reference is pointed at the new block. Returns
/// the new block's name; an existing representation link is retained.
pub(crate) fn make_anonymous_copy(doc: &mut CadDocument, insert: Handle) -> Result<String, String> {
    let (block_name, xdict) = match doc.get_entity(insert) {
        Some(EntityType::Insert(ins)) => (ins.block_name.clone(), ins.common.xdictionary_handle),
        _ => return Err("The selected object is not a block reference.".to_string()),
    };
    let (definition, template) = {
        let def = doc
            .block_records
            .get(&block_name)
            .ok_or_else(|| format!("Block \"{block_name}\" is missing."))?;
        (
            def.handle,
            (
                def.entity_handles.clone(),
                def.units,
                def.explodable,
                def.scale_uniformly,
            ),
        )
    };
    let (members, units, explodable, scale_uniformly) = template;
    let mut sources = Vec::with_capacity(members.len());
    for handle in &members {
        let source = doc
            .get_entity(*handle)
            .cloned()
            .ok_or_else(|| format!("Definition member {:X} is missing.", handle.value()))?;
        sources.push(source);
    }

    // The copies carry their identity tags as extended data; the application must
    // be in the APPID table for the tags to be written to a DWG.
    if !doc.app_ids.contains(BLOCK_ELEMENT_TAG_APP) {
        let mut app_id = codec::tables::AppId::new(BLOCK_ELEMENT_TAG_APP);
        app_id.handle = doc.allocate_handle();
        let _ = doc.app_ids.add(app_id);
    }
    let name = next_anonymous_name(doc);
    let anonymous = doc.allocate_handle();
    let block_handle = doc.allocate_handle();
    let end_handle = doc.allocate_handle();
    let mut record = BlockRecord::new(name.clone());
    record.handle = anonymous;
    record.block_entity_handle = block_handle;
    record.block_end_handle = end_handle;
    record.units = units;
    record.explodable = explodable;
    record.scale_uniformly = scale_uniformly;
    doc.block_records.add(record).map_err(|e| e.to_string())?;
    let mut block = Block::new(name.clone(), Vector3::ZERO);
    block.common.handle = block_handle;
    block.common.owner_handle = anonymous;
    doc.add_entity(EntityType::Block(block))
        .map_err(|e| e.to_string())?;
    let mut block_end = BlockEnd::new();
    block_end.common.handle = end_handle;
    block_end.common.owner_handle = anonymous;
    doc.add_entity(EntityType::BlockEnd(block_end))
        .map_err(|e| e.to_string())?;

    // Copies keep their tags and their current visibility; they share nothing
    // with the definition's extension dictionaries.
    for mut copy in sources {
        let handle = doc.allocate_handle();
        let common = copy.common_mut();
        common.handle = handle;
        common.owner_handle = anonymous;
        common.xdictionary_handle = None;
        common.reactors.clear();
        doc.add_entity(copy).map_err(|e| e.to_string())?;
    }

    if representation_link(doc, insert).is_some() {
        if let Some(EntityType::Insert(reference)) = doc.get_entity_mut(insert) {
            reference.block_name = name.clone();
        }
        return Ok(name);
    }

    // The link, as AutoCAD writes it: the reference's extension dictionary holds
    // a representation dictionary under AcDbBlockRepresentation, and that holds
    // the representation record (AcDbRepData). The representation dictionary
    // also carries the reference's cached values (see dynamic_eval). The
    // extension dictionary is created when the reference has none.
    let representation = doc.allocate_handle();
    let repdict = doc.allocate_handle();
    let dictionary = match xdict {
        Some(dictionary) => dictionary,
        None => {
            let dictionary = doc.allocate_handle();
            let mut dict = Dictionary::new();
            dict.handle = dictionary;
            dict.owner = insert;
            doc.objects.insert(dictionary, ObjectType::Dictionary(dict));
            dictionary
        }
    };
    match doc.objects.get_mut(&dictionary) {
        Some(ObjectType::Dictionary(dict)) => {
            dict.entries.push((REPRESENTATION_KEY.to_string(), repdict));
            dict.hard_owner_entries.push(REPRESENTATION_KEY.to_string());
        }
        _ => return Err("The reference's extension dictionary cannot be read.".to_string()),
    }
    let mut repdict_object = Dictionary::new();
    repdict_object.handle = repdict;
    repdict_object.owner = dictionary;
    repdict_object.entries = vec![(REPRESENTATION_DATA_KEY.to_string(), representation)];
    repdict_object.hard_owner_entries = vec![REPRESENTATION_DATA_KEY.to_string()];
    doc.objects
        .insert(repdict, ObjectType::Dictionary(repdict_object));
    doc.objects.insert(
        representation,
        ObjectType::DynamicBlock(DynamicBlockObject {
            handle: representation,
            owner: repdict,
            reactors: Vec::new(),
            xdictionary_handle: None,
            dxf_name: "ACDB_BLOCKREPRESENTATION_DATA".to_string(),
            cpp_class_name: "AcDbBlockRepresentationData".to_string(),
            data: DynamicBlockData::Representation(BlockRepresentationData {
                flags: 1,
                block: definition,
            }),
        }),
    );
    doc.block_representations.insert(representation, definition);

    if let Some(EntityType::Insert(ins)) = doc.get_entity_mut(insert) {
        ins.block_name = name.clone();
        ins.common.xdictionary_handle = Some(dictionary);
    }
    Ok(name)
}

/// The next free anonymous block name, `*U<n>`.
fn next_anonymous_name(doc: &CadDocument) -> String {
    let highest = doc
        .block_records
        .iter()
        .filter_map(|record| record.name.strip_prefix("*U")?.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    format!("*U{}", highest + 1)
}
