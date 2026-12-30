//! Dynamic-block visibility-state UI.
//!
//! A dynamic block with a visibility parameter shows a small "lookup" grip;
//! clicking it opens a dropdown of named states. Picking one toggles which of
//! the inserted (anonymous) block's member entities are visible.
//!
//! This is kept separate from the static `GripMenuAction` grip-menu system:
//! the state list is data-driven (owned strings from the file) and the apply
//! step mutates *other* entities (the anonymous block's members), which the
//! per-entity `apply_grip_menu` path can't reach.
//!
//! The members are matched by identity tag (see `dynamic_reference`), not by
//! position. A reference that names the definition itself gets its anonymous
//! copy first, as AutoCAD does, so the definition is never changed for one
//! reference.

use codec::objects::BlockVisibilityParameter;
use codec::types::Vector3;
use codec::{EntityType, Handle};

use crate::app::dynamic_reference::{
    make_anonymous_copy, single_visibility_param, visibility_masks,
};
use crate::scene::model::object::{GripDef, GripShape};

use super::OpenCADStudio;

/// Sentinel grip id for the visibility (lookup) grip, distinct from any
/// entity's own grip ids so the click handler routes it to the dropdown.
pub(super) const VIS_GRIP_ID: usize = usize::MAX;

/// Resolved visibility info for the active tab's selected dynamic-block INSERT.
#[derive(Clone, Debug)]
pub(super) struct VisibilityGrip {
    pub insert_handle: Handle,
    pub state_names: Vec<String>,
    /// The state whose visible members equal the anonymous copy's current
    /// visibility. `None` when no state matches or several are identical.
    pub current: Option<usize>,
}

/// The open visibility-state dropdown.
#[derive(Clone, Debug)]
pub struct VisibilityPopup {
    pub(super) target: PopupTarget,
    pub insert_handle: Handle,
    pub anchor: iced::Point,
    pub items: Vec<String>,
    pub current: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum PopupTarget {
    Visibility,
    Lookup(usize),
}

impl OpenCADStudio {
    /// Recompute the visibility grip for the active tab's single selection and
    /// append it (as a Triangle grip) to `selected_grips`. Clears it when the
    /// selection is not a dynamic-block reference. `wo` is the world offset
    /// already subtracted from the other grips.
    pub(super) fn refresh_visibility_grip(&mut self, wo: [f64; 3]) {
        let i = self.active_tab;
        self.tabs[i].visibility_grip = None;

        let Some(handle) = self.tabs[i].selected_handle else {
            return;
        };
        let doc = &self.tabs[i].scene.document;
        let Some(EntityType::Insert(ins)) = doc.get_entity(handle) else {
            return;
        };
        let Some((def_block, param)) = doc.dynamic_visibility_for_insert(handle) else {
            return;
        };
        // A definition with several visibility parameters has no single list
        // to show; the Properties panel reports it.
        if doc.block_visibility_param_count_for_def(def_block) > 1 {
            return;
        }

        // Where the reference's actions carry the grip (a stretch or move
        // that includes the parameter); the definition's point otherwise.
        let local = match super::dynamic_params::reference_model(doc, handle) {
            Ok(Some(model)) => {
                let values = super::dynamic_eval::ParamValues::read(doc, handle, &model);
                super::dynamic_eval::evaluate(doc, &model, &values)
                    .ok()
                    .and_then(|evaluated| evaluated.markers.get(&param.handle).copied())
            }
            _ => None,
        };
        let wp = ins.get_transform().apply(match local {
            Some(local) => Vector3::new(local.x, local.y, param.def_point.z),
            None => Vector3::new(param.def_point.x, param.def_point.y, param.def_point.z),
        });
        let state_names: Vec<String> = param.states.iter().map(|s| s.name.clone()).collect();
        let current = crate::app::dynamic_reference::reference_visibility_state(doc, handle);

        self.tabs[i].selected_grips.push(GripDef {
            id: VIS_GRIP_ID,
            world: glam::DVec3::new(wp.x - wo[0], wp.y - wo[1], wp.z - wo[2]),
            is_midpoint: false,
            shape: GripShape::Triangle,
            dir: None,
            axis: None,
        });
        self.tabs[i].selected_grip_handles.push(handle);
        self.tabs[i].visibility_grip = Some(VisibilityGrip {
            insert_handle: handle,
            state_names,
            current,
        });
    }

    /// Open the visibility dropdown at `anchor` for the active tab's grip.
    pub(super) fn open_visibility_popup(&mut self, anchor: iced::Point) {
        let i = self.active_tab;
        if let Some(vg) = &self.tabs[i].visibility_grip {
            self.visibility_popup = Some(VisibilityPopup {
                target: PopupTarget::Visibility,
                insert_handle: vg.insert_handle,
                anchor,
                items: vg.state_names.clone(),
                current: vg.current,
            });
        }
    }

    pub(super) fn open_reference_popup(&mut self, id: usize, anchor: iced::Point) -> bool {
        if id == VIS_GRIP_ID {
            self.open_visibility_popup(anchor);
            return true;
        }
        let Some(index) = super::dynamic_params::lookup_grip_index(id) else {
            return false;
        };
        let i = self.active_tab;
        let Some(insert) = self.tabs[i].selected_handle else {
            return true;
        };
        let document = &self.tabs[i].scene.document;
        match super::dynamic_params::reference_model(document, insert) {
            Ok(Some(model)) => {
                if let Some(parameter) = model.lookup.parameters.get(index) {
                    let Some(table) = model.lookup.table(parameter.node) else {
                        self.command_line.push_error(&format!(
                            "The lookup parameter \"{}\" has no lookup table; add a lookup action in the Block Editor.",
                            parameter.name
                        ));
                        return true;
                    };
                    {
                        let values =
                            super::dynamic_eval::ParamValues::read(document, insert, &model);
                        let selected = table.displayed(&values);
                        let items = table.names();
                        let current = items.iter().position(|name| name == &selected);
                        self.visibility_popup = Some(VisibilityPopup {
                            target: PopupTarget::Lookup(index),
                            insert_handle: insert,
                            anchor,
                            items,
                            current,
                        });
                    }
                }
            }
            Err(message) => self.command_line.push_error(&message),
            _ => {}
        }
        true
    }

    pub(super) fn apply_popup_choice(&mut self, popup: VisibilityPopup, index: usize) {
        match popup.target {
            PopupTarget::Visibility => self.apply_visibility_state(popup.insert_handle, index),
            PopupTarget::Lookup(parameter) => {
                if let Some(name) = popup.items.get(index) {
                    if let Err(message) = self.set_dynamic_lookup(
                        self.active_tab,
                        popup.insert_handle,
                        parameter,
                        name,
                    ) {
                        self.command_line.push_error(&message);
                    }
                    self.refresh_properties();
                }
            }
        }
    }

    /// Apply visibility `state_idx` to the dynamic-block reference: set each
    /// anonymous-block member visible/invisible per the state, then rebuild.
    pub(super) fn apply_visibility_state(&mut self, insert_handle: Handle, state_idx: usize) {
        let i = self.active_tab;
        if self.reject_locked_edit(i, insert_handle) {
            self.visibility_popup = None;
            return;
        }

        // Validate against the definition first. Its members carry the identity
        // tags every anonymous copy shares, so a state that resolves here
        // resolves for the copy as well.
        let plan: Result<(Handle, String, bool, BlockVisibilityParameter), String> = {
            let doc = &self.tabs[i].scene.document;
            match doc.get_entity(insert_handle) {
                Some(EntityType::Insert(ins)) => {
                    let block_name = ins.block_name.clone();
                    match doc.dynamic_visibility_for_insert(insert_handle) {
                        None => return,
                        Some((definition, _)) => {
                            let direct = doc
                                .block_records
                                .iter()
                                .find(|b| b.handle == definition)
                                .is_some_and(|def| def.name.eq_ignore_ascii_case(&block_name));
                            single_visibility_param(doc, definition).and_then(|param| {
                                let masks = visibility_masks(doc, definition, &block_name, param)?;
                                if state_idx >= masks.states.len() {
                                    return Err("Unknown visibility state.".to_string());
                                }
                                Ok((definition, block_name.clone(), direct, param.clone()))
                            })
                        }
                    }
                }
                _ => return,
            }
        };
        let (definition, block_name, direct, param) = match plan {
            Ok(plan) => plan,
            Err(message) => {
                self.command_line.push_error(&message);
                self.visibility_popup = None;
                return;
            }
        };

        self.push_undo_snapshot(i, "Visibility State");

        let doc = &mut self.tabs[i].scene.document;
        let target = if direct
            || super::dynamic_reference::copy_is_shared(doc, insert_handle, &block_name)
        {
            match make_anonymous_copy(doc, insert_handle) {
                Ok(name) => name,
                Err(message) => {
                    self.cancel_pending_undo(i);
                    self.command_line.push_error(&message);
                    self.visibility_popup = None;
                    return;
                }
            }
        } else {
            block_name
        };
        let masks = match visibility_masks(doc, definition, &target, &param) {
            Ok(masks) => masks,
            Err(message) => {
                self.cancel_pending_undo(i);
                self.command_line.push_error(&message);
                self.visibility_popup = None;
                return;
            }
        };
        let anon_handles = masks.anon_handles;
        let mask = masks.states[state_idx].clone();

        // Apply invisibility flags to the anonymous block's members.
        for (h, visible) in anon_handles.iter().zip(mask.iter()) {
            if let Some(e) = doc.get_entity_mut(*h) {
                e.common_mut().invisible = !visible;
            }
        }

        self.visibility_popup = None;
        self.tabs[i].scene.bump_geometry();
        self.tabs[i].dirty = true;
        self.refresh_selected_grips();
    }
}
