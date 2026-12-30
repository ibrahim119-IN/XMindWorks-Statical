//! Save-time removal of objects a save cannot write faithfully.
//!
//! A DWG `ACDBASSOC2DCONSTRAINTGROUP` is read with its geometry dependencies,
//! but its node registry is not decoded yet, so a re-save of it is refused by
//! AutoCAD. AutoCAD's RECOVER removes such a network from the same drawings,
//! together with the objects that depend on it.
//!
//! A save writes a copy without these objects and without every object that
//! depends on them. The open drawing is not changed: the caller prunes a
//! snapshot it is about to write.
//!
//! The dependency cascade is `remove_with_dependents`. Unused dynamic copies
//! (`prune_unused_dynamic_copies`) are removed through the same cascade.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::CadDocument;
use crate::objects::{AssociativeData, DynamicBlockData, ObjectType};
use crate::types::Handle;

/// What a save removed from its copy of a drawing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConstraintNetworkPrune {
    /// Lossy constraint networks removed from the copy.
    pub networks: usize,
    /// Other objects removed because they depend on a removed object.
    pub dependents: usize,
    /// The dependent objects by type name, as `(name, count)`, sorted by name.
    pub dependent_types: Vec<(String, usize)>,
}

impl ConstraintNetworkPrune {
    /// The notice a save shows for what it removed, or `None` when nothing was removed.
    pub fn notice(&self) -> Option<String> {
        if self.networks == 0 {
            return None;
        }
        let subject = if self.networks == 1 {
            "1 geometric constraint network".to_string()
        } else {
            format!("{} geometric constraint networks", self.networks)
        };
        let verb = if self.networks == 1 {
            "could not be preserved and was"
        } else {
            "could not be preserved and were"
        };
        let dependents = if self.dependents == 0 {
            String::new()
        } else {
            let noun = match self.dependents {
                1 => "1 dependent object".to_string(),
                count => format!("{count} dependent objects"),
            };
            if self.dependent_types.is_empty() {
                format!(" with {noun}")
            } else {
                let types: Vec<String> = self
                    .dependent_types
                    .iter()
                    .map(|(name, count)| format!("{name} {count}"))
                    .collect();
                format!(" with {noun} ({})", types.join(", "))
            }
        };
        Some(format!(
            "{subject} {verb} removed from the saved file{dependents}; geometry is unchanged."
        ))
    }
}

impl CadDocument {
    /// Remove what a save of this format cannot write faithfully, the objects
    /// that depend on it, and every reference to the removed objects, from this
    /// document. Call it on a copy that is about to be written; the open drawing
    /// keeps everything.
    pub fn prune_for_save(&mut self) -> ConstraintNetworkPrune {
        let mut networks: Vec<Handle> = Vec::new();
        for handle in std::mem::take(&mut self.lossy_constraint_networks) {
            if self.is_constraint_network(handle) && !networks.contains(&handle) {
                networks.push(handle);
            }
        }
        if networks.is_empty() {
            return ConstraintNetworkPrune::default();
        }

        // The type names are read before the cascade removes the objects.
        let type_names: HashMap<Handle, String> = self
            .objects
            .iter()
            .map(|(handle, object)| (*handle, object_type_name(object)))
            .collect();
        let network_set: HashSet<Handle> = networks.iter().copied().collect();
        let removed = self.remove_with_dependents(network_set.clone());
        let mut dependent_types: BTreeMap<String, usize> = BTreeMap::new();
        for handle in removed.iter().filter(|handle| !network_set.contains(handle)) {
            let name = type_names
                .get(handle)
                .cloned()
                .unwrap_or_else(|| "object".to_string());
            *dependent_types.entry(name).or_default() += 1;
        }
        ConstraintNetworkPrune {
            networks: networks.len(),
            dependents: removed.len() - networks.len(),
            dependent_types: dependent_types.into_iter().collect(),
        }
    }

    /// Remove `seeds`, the objects that depend on them, and every kept reference
    /// to a removed handle, from this document. Returns every removed object
    /// handle, seeds included. A seed that is an entity or a block marker is not
    /// taken out of `entities`; the caller removes those. Call it on a copy that
    /// is about to be written.
    pub(crate) fn remove_with_dependents(&mut self, seeds: HashSet<Handle>) -> HashSet<Handle> {
        // A null handle is no object: as a seed it would claim every object whose
        // owner is unset.
        let mut removed: HashSet<Handle> = seeds.into_iter().filter(|h| !h.is_null()).collect();
        loop {
            let lost_owners: HashSet<Handle> = removed
                .iter()
                .filter_map(|handle| self.object_owner(*handle))
                .filter(|owner| !owner.is_null())
                .collect();
            let mut found: Vec<Handle> = Vec::new();
            for (handle, object) in &self.objects {
                if removed.contains(handle) {
                    continue;
                }
                let owner = self.object_owner(*handle).filter(|owner| !owner.is_null());
                let owned_by_removed = owner.is_some_and(|owner| removed.contains(&owner));
                // An object this codec keeps as opaque bytes may hold references it
                // cannot see, so it goes with an owner that lost a member.
                let opaque_child_of_lost_owner = matches!(object, ObjectType::Unknown { .. })
                    && owner.is_some_and(|owner| lost_owners.contains(&owner));
                // A representation object names the definition it represents; the
                // codec keeps that pointer in a side map, not in the object.
                let represents_removed = self
                    .block_representations
                    .get(handle)
                    .is_some_and(|definition| removed.contains(definition));
                if owned_by_removed
                    || opaque_child_of_lost_owner
                    || represents_removed
                    || depends_on_removed(object, &removed)
                {
                    found.push(*handle);
                }
            }
            if found.is_empty() {
                break;
            }
            removed.extend(found);
        }

        for handle in &removed {
            self.objects.remove(handle);
            self.block_visibility_params.remove(handle);
            self.fields.remove(handle);
            self.context_scales.remove(handle);
            self.xdic_by_handle.remove(handle);
            self.reactors_by_handle.remove(handle);
            self.eed_by_handle.remove(handle);
            self.object_xdata.remove(handle);
            self.block_representations.remove(handle);
        }
        self.block_representations
            .retain(|_, definition| !removed.contains(definition));

        for object in self.objects.values_mut() {
            clean_object_references(object, &removed);
        }
        // Side views of the same objects keep their own copies of the references.
        for parameter in self.block_visibility_params.values_mut() {
            parameter.visit_handles_mut(&mut |handle: &mut Handle| clear_handle(handle, &removed));
        }
        for field in self.fields.values_mut() {
            clear_handle(&mut field.owner, &removed);
            for handle in &mut field.objects {
                clear_handle(handle, &removed);
            }
        }
        self.context_scales
            .retain(|_, scale| !removed.contains(scale));
        self.xdic_by_handle
            .retain(|_, dictionary| !removed.contains(dictionary));
        for values in self.reactors_by_handle.values_mut() {
            values.retain(|handle| !removed.contains(handle));
        }
        for entity in self.entities.iter_mut() {
            let needs_clean = {
                let common = entity.common();
                common.reactors.iter().any(|handle| removed.contains(handle))
                    || common
                        .xdictionary_handle
                        .is_some_and(|handle| removed.contains(&handle))
            };
            if needs_clean {
                let entity = std::sync::Arc::make_mut(entity);
                let common = entity.common_mut();
                common.reactors.retain(|handle| !removed.contains(handle));
                if common
                    .xdictionary_handle
                    .is_some_and(|handle| removed.contains(&handle))
                {
                    common.xdictionary_handle = None;
                }
                common.raw_record = None;
            }
        }

        removed
    }

    fn is_constraint_network(&self, handle: Handle) -> bool {
        matches!(
            self.objects.get(&handle),
            Some(ObjectType::Associative(value))
                if matches!(value.data, AssociativeData::ConstraintGroup(_))
        )
    }
}

/// The type name a save notice gives an object: its DXF name where the codec
/// keeps one, or `object` for a type the notice does not name.
fn object_type_name(object: &ObjectType) -> String {
    match object {
        ObjectType::Associative(value) => value.dxf_name.clone(),
        ObjectType::DynamicBlock(value) => value.dxf_name.clone(),
        ObjectType::Unknown { type_name, .. } => type_name.clone(),
        ObjectType::Dictionary(_) => "DICTIONARY".to_string(),
        ObjectType::XRecord(_) => "XRECORD".to_string(),
        _ => "object".to_string(),
    }
}

/// Whether an object's own data names a removed object as the dependency that
/// drives it (a constraint parameter cannot exist without its dependency).
fn depends_on_removed(object: &ObjectType, removed: &HashSet<Handle>) -> bool {
    match object {
        ObjectType::DynamicBlock(value) => value
            .data
            .constraint_dependency()
            .is_some_and(|handle| removed.contains(&handle)),
        _ => false,
    }
}

fn clear_handle(handle: &mut Handle, removed: &HashSet<Handle>) {
    if removed.contains(handle) {
        *handle = Handle::NULL;
    }
}

/// Clear every handle in a kept object that points at a removed object. Handles
/// the codec models are cleared here; a handle inside an object the codec keeps
/// as opaque bytes cannot be seen and is covered by the owner rule above. A
/// graph node whose expression is removed is removed with its edges, not left
/// without an expression.
fn clean_object_references(object: &mut ObjectType, removed: &HashSet<Handle>) {
    let mut clear = |handle: &mut Handle| clear_handle(handle, removed);
    match object {
        ObjectType::DynamicBlock(value) => {
            if let DynamicBlockData::EvaluationGraph(graph) = &mut value.data {
                graph.remove_nodes_with_expressions(removed);
            }
            value.visit_handles_mut(&mut clear)
        }
        ObjectType::Associative(value) => value.visit_handles_mut(&mut clear),
        ObjectType::BlockVisibilityParameter(value) => value.visit_handles_mut(&mut clear),
        ObjectType::Field(value) => value.visit_handles_mut(&mut clear),
        ObjectType::FieldList(value) => value.visit_handles_mut(&mut clear),
        ObjectType::ClassObject(value) => value.visit_handles_mut(&mut clear),
        ObjectType::TableContent(value) => value.visit_object_handles_mut(&mut clear),
        ObjectType::Dictionary(value) => {
            let gone: HashSet<String> = value
                .entries
                .iter()
                .filter(|(_, handle)| removed.contains(handle))
                .map(|(name, _)| name.clone())
                .collect();
            value.entries.retain(|(_, handle)| !removed.contains(handle));
            value.hard_owner_entries.retain(|name| !gone.contains(name));
        }
        ObjectType::DictionaryWithDefault(value) => {
            value.entries.retain(|(_, handle)| !removed.contains(handle));
            clear_handle(&mut value.default_handle, removed);
        }
        ObjectType::XRecord(value) => {
            value.reactors.retain(|handle| !removed.contains(handle));
            if value
                .xdictionary_handle
                .is_some_and(|handle| removed.contains(&handle))
            {
                value.xdictionary_handle = None;
            }
            value
                .object_references
                .retain(|reference| !removed.contains(&reference.handle));
            value.entries.retain(|entry| {
                !entry
                    .value
                    .as_handle()
                    .is_some_and(|handle| removed.contains(&handle))
            });
            value.preserve_object_reference_stream = false;
        }
        _ => {}
    }
}
