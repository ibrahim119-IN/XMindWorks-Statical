use super::OpenCADStudio;
use crate::modules::draw::layers::layer_filter;
use crate::ui;
use crate::ui::window::layers::{FilterView, FilterViewKind, LayerTreeNode};
use codec::layer_filters::{LayerFilter, LayerFilterKind};
use codec::Handle;

/// Why `name` cannot be a layer name, in AutoCAD's words; `None` when it can.
/// LAYER NEW, LAYER MAKE and the Layer Manager rename all use this one rule.
pub(crate) fn layer_name_refusal(name: &str) -> Option<String> {
    if codec::document::valid_symbol_table_name(name) {
        return None;
    }
    Some(
        crate::tf!(
            "'{name}' is not a valid layer name. A layer name cannot contain < > / \\ \" : ; ? * | , = or `", name = name
        )
        .into_owned(),
    )
}

impl OpenCADStudio {
    pub(in crate::app) fn match_objects_to_layer(
        &mut self,
        i: usize,
        mut handles: Vec<Handle>,
        requested: String,
    ) {
        let Some(layer) = self.tabs[i]
            .scene
            .document
            .layers
            .get(&requested)
            .map(|layer| layer.name.clone())
        else {
            self.command_line
                .push_error(&format!("Layer \"{requested}\" does not exist."));
            return;
        };
        self.retain_unlocked_targets(i, &mut handles);
        if !handles.is_empty() {
            self.push_undo_snapshot(i, "LAYMATCH");
            for handle in &handles {
                if let Some(entity) = self.tabs[i].scene.document.get_entity_mut(*handle) {
                    entity.common_mut().layer = layer.clone();
                }
            }
            self.invalidate_property_targets(i, &handles);
            self.tabs[i].dirty = true;
            self.sync_ribbon_layers();
        }
        self.command_line.push_info(&if handles.len() == 1 {
            format!("1 object changed to layer \"{layer}\".")
        } else {
            format!("{} objects changed to layer \"{layer}\".", handles.len())
        });
    }

    pub(in crate::app) fn isolate_object_layers(
        &mut self,
        i: usize,
        handles: Vec<Handle>,
        lock: bool,
    ) {
        let selected: rustc_hash::FxHashSet<_> = handles
            .iter()
            .filter_map(|handle| {
                self.tabs[i]
                    .scene
                    .document
                    .get_entity(*handle)
                    .map(|entity| entity.common().layer.clone())
            })
            .collect();
        if selected.is_empty() {
            return;
        }
        self.tabs[i].layer_isolation_lock = lock;
        let names: Vec<_> = self.tabs[i]
            .scene
            .document
            .layers
            .iter()
            .map(|layer| layer.name.clone())
            .collect();
        let undo = self.begin_layer_undo(i, "LAYISO", &names);
        self.prune_layer_isolation(i);
        let mut record = self.tabs[i].layer_isolation.take().unwrap_or_default();
        for name in &names {
            if selected.contains(name) {
                continue;
            }
            if let Some(layer) = self.tabs[i].scene.document.layers.get_mut(name) {
                let before = (layer.is_off(), layer.is_locked());
                if lock {
                    layer.lock();
                } else {
                    layer.turn_off();
                }
                let after = (layer.is_off(), layer.is_locked());
                if before != after {
                    match record.iter_mut().find(|(recorded, ..)| recorded == name) {
                        Some(entry) => entry.2 = after,
                        None => record.push((name.clone(), before, after)),
                    }
                }
            }
        }
        self.tabs[i].layer_isolation = Some(record);
        self.tabs[i].scene.invalidate_layer_visibility(&names);
        if lock {
            self.tabs[i].scene.invalidate_layer_dependencies(&names);
        }
        self.tabs[i].dirty = true;
        self.commit_layer_undo(i, undo);
        self.refresh_layer_panel();
        self.command_line
            .push_info(crate::tf!("LAYISO: isolated {} layer(s).", selected.len()).as_ref());
    }

    pub(in crate::app) fn freeze_object_layers(
        &mut self,
        i: usize,
        handles: Vec<Handle>,
        viewport: bool,
    ) {
        self.tabs[i].layfrz_vp_freeze = viewport;
        let layers: rustc_hash::FxHashSet<_> = handles
            .iter()
            .filter_map(|handle| {
                self.tabs[i]
                    .scene
                    .document
                    .get_entity(*handle)
                    .map(|entity| entity.common().layer.clone())
            })
            .collect();
        let mut names: Vec<_> = layers.into_iter().collect();
        names.sort();
        let active = (viewport && self.tabs[i].scene.current_layout != "Model")
            .then_some(self.tabs[i].scene.active_viewport)
            .flatten();
        if let Some(active) = active {
            self.handle_vp_layer_edit(
                crate::command::VpTarget::Current(active),
                crate::command::VpLayerEdit::Freeze(true),
                names,
                Vec::new(),
            );
        } else {
            let names = self.freezable_layers(i, names);
            if names.is_empty() {
                return;
            }
            let undo = self.begin_layer_undo(i, "LAYFRZ", &names);
            for name in &names {
                if let Some(layer) = self.tabs[i].scene.document.layers.get_mut(name) {
                    layer.freeze();
                }
            }
            self.tabs[i].scene.invalidate_layer_visibility(&names);
            self.tabs[i].dirty = true;
            self.commit_layer_undo(i, undo);
            self.refresh_layer_panel();
            self.command_line
                .push_info(crate::tf!("Layer(s) frozen: {}.", names.join(", ")).as_ref());
        }
    }

    pub(in crate::app) fn request_layer_off(
        &mut self,
        i: usize,
        names: Vec<String>,
        layer_command: bool,
    ) {
        let current = &self.tabs[i].scene.document.header.current_layer_name;
        if names.iter().any(|name| name.eq_ignore_ascii_case(current))
            && self.tabs[i]
                .scene
                .document
                .layers
                .get(current)
                .is_some_and(|layer| !layer.is_off())
        {
            let command = crate::modules::draw::layers::layoff::LayerOffConfirm::new(
                current.clone(),
                names,
                layer_command,
            );
            use crate::command::CadCommand;
            self.command_line.push_info(&command.prompt());
            self.tabs[i].active_cmd = Some(Box::new(command));
        } else {
            self.apply_layer_off(i, &names, layer_command);
        }
    }

    pub(in crate::app) fn apply_layer_off(
        &mut self,
        i: usize,
        names: &[String],
        layer_command: bool,
    ) {
        if names.is_empty() {
            return;
        }
        let undo =
            self.begin_layer_undo(i, if layer_command { "LAYER OFF" } else { "LAYOFF" }, names);
        for name in names {
            if let Some(layer) = self.tabs[i].scene.document.layers.get_mut(name) {
                layer.turn_off();
            }
        }
        self.tabs[i].scene.invalidate_layer_visibility(names);
        self.tabs[i].dirty = true;
        self.commit_layer_undo(i, undo);
        self.refresh_layer_panel();
        if layer_command {
            self.command_line
                .push_output(crate::t!("LAYER: layers turned off.").as_ref());
        } else {
            self.command_line
                .push_info(crate::tf!("Layer(s) turned off: {}.", names.join(", ")).as_ref());
        }
        self.refresh_properties();
    }

    /// Apply the current layer to the document header and all per-tab/UI
    /// creation state. Both built-in commands and plugin settings use this.
    pub(super) fn set_current_layer_name(&mut self, tab: usize, layer: &str) -> Result<(), String> {
        // Names match case-insensitively, but the current layer is the table's
        // own entry: store its spelling so the header, the ribbon and the layer
        // new objects take all agree with the layer table.
        let (name, handle) = self.tabs[tab]
            .scene
            .document
            .layers
            .get(layer)
            .map(|entry| (entry.name.clone(), entry.handle))
            .ok_or_else(|| format!("layer {layer:?} does not exist"))?;
        self.tabs[tab].scene.document.header.current_layer_name = name.clone();
        self.tabs[tab].scene.document.header.current_layer_handle = handle;
        self.tabs[tab].active_layer = name.clone();
        self.tabs[tab].layers.current_layer = name.clone();
        self.tabs[tab].dirty = true;
        if tab == self.active_tab {
            self.ribbon.active_layer = name;
            self.refresh_layer_panel();
        }
        Ok(())
    }
    pub(super) fn load_layer_state_editor(&mut self, selected: Option<String>) {
        let i = self.active_tab;
        if let Some(name) = selected {
            if let Some(state) = self.tabs[i].scene.document.layer_state(&name) {
                self.layer_state_name_buf = state.name.clone();
                self.layer_state_description_buf = state.description;
                self.layer_state_selected = Some(state.name);
                return;
            }
        }
        self.layer_state_selected = None;
        self.layer_state_description_buf.clear();
        let names: Vec<String> = self.tabs[i]
            .scene
            .document
            .layer_states()
            .into_iter()
            .map(|state| state.name)
            .collect();
        let n = (1usize..)
            .find(|n| {
                let candidate = format!("Layer State {n}");
                !names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&candidate))
            })
            .unwrap_or(1);
        self.layer_state_name_buf = format!("Layer State {n}");
    }

    /// Why the Layer Manager may not delete `name`, or `None` when it may. AutoCAD's
    /// Layer Properties Manager never removes objects, so a layer that holds
    /// objects (inside block definitions too) stays, with layer 0, Defpoints, the
    /// current layer and an xref-dependent layer. Removing objects is LAYDEL's job.
    pub(super) fn layer_delete_refusal(&self, i: usize, name: &str) -> Option<String> {
        let document = &self.tabs[i].scene.document;
        let Some(layer) = document.layers.get(name) else {
            return Some(crate::tf!("LAYER: no layer named \"{name}\".", name = name).into_owned());
        };
        if name == "0" {
            return Some(crate::t!("Layer \"0\" cannot be deleted.").into_owned());
        }
        if name.eq_ignore_ascii_case("Defpoints") {
            return Some(
                crate::tf!("Layer \"{name}\" cannot be deleted.", name = name).into_owned(),
            );
        }
        if name.eq_ignore_ascii_case(&document.header.current_layer_name) {
            return Some(
                crate::tf!(
                    "Layer \"{name}\" is the current layer and cannot be deleted. Make another layer current first.", name = name
                )
                .into_owned(),
            );
        }
        if layer.flags.xref_dependent {
            return Some(
                crate::tf!(
                    "Layer \"{name}\" is xref-dependent and cannot be deleted.",
                    name = name
                )
                .into_owned(),
            );
        }
        let objects = document
            .entities()
            .filter(|e| e.common().layer.eq_ignore_ascii_case(name))
            .count();
        if objects > 0 {
            return Some(
                crate::tf!(
                    "Layer \"{name}\" has {objects} object(s) and cannot be deleted. Move or erase them first.", name = name, objects = objects
                )
                .into_owned(),
            );
        }
        None
    }

    /// Reload the `LayerPanel` cache from the document and push the
    /// fresh state through to the ribbon dropdown + every other
    /// layer-aware UI mirror. Use this whenever a command mutates the
    /// document's layer table directly (LAYOFF / LAYFRZ / LAYLCK …) so
    /// the panel + dropdown reflect the change. See #39.
    pub(super) fn refresh_layer_panel(&mut self) {
        let i = self.active_tab;
        let doc_layers = self.tabs[i].scene.document.layers.clone();
        let vp_info = self.tabs[i].scene.viewport_list();
        self.tabs[i]
            .layers
            .sync_with_viewports(&doc_layers, vp_info);
        self.sync_layer_filters(i);
        self.sync_ribbon_layers();
    }

    /// Copies the drawing's layer filters into the Layer Manager's filter strip.
    /// A group's members are named here, from the layer table.
    pub(super) fn sync_layer_filters(&mut self, i: usize) {
        let document = &self.tabs[i].scene.document;
        let records = document.layer_filter_records();
        let names_by_record: std::collections::HashMap<codec::Handle, String> = records
            .iter()
            .map(|(handle, filter)| (*handle, filter.name.clone()))
            .collect();
        let views: Vec<FilterView> = records
            .into_iter()
            .map(|(_, filter)| {
                // A nested reference names another filter's record; one that no
                // longer exists is left out of the tree.
                let nested: Vec<String> = filter
                    .nested
                    .iter()
                    .filter_map(|handle| names_by_record.get(handle).cloned())
                    .collect();
                let kind = match filter.kind {
                    LayerFilterKind::Property { expression } => FilterViewKind::Property {
                        expr: layer_filter::parse(&expression),
                        expression,
                    },
                    LayerFilterKind::Group { members } => FilterViewKind::Group {
                        members: members
                            .iter()
                            .filter_map(|handle| {
                                document
                                    .layers
                                    .iter()
                                    .find(|layer| layer.handle == *handle)
                                    .map(|layer| layer.name.clone())
                            })
                            .collect(),
                    },
                };
                FilterView {
                    name: filter.name,
                    nested,
                    kind,
                }
            })
            .collect();
        self.tabs[i].layers.set_filters(views);
    }

    /// The drawing's filter with `name` (names ignore case), as stored.
    fn stored_layer_filter(&self, i: usize, name: &str) -> Option<LayerFilter> {
        self.tabs[i]
            .scene
            .document
            .layer_filters()
            .into_iter()
            .find(|filter| filter.name.eq_ignore_ascii_case(name))
    }

    /// Shows the tree node the engineer picked: All, All Used Layers or a filter.
    pub(super) fn layer_tree_select(&mut self, node: LayerTreeNode) {
        let i = self.active_tab;
        self.tabs[i].layers.select_tree_node(node);
        self.sync_used_layers(i);
    }

    /// Expands or collapses the filter `name` in the tree. Only the Layer Manager
    /// shows this; the drawing does not change.
    pub(super) fn layer_tree_toggle(&mut self, name: &str) {
        let i = self.active_tab;
        self.tabs[i].layers.toggle_tree_node(name);
    }

    /// Creates a property filter that shows every layer, or a group of the
    /// layers selected in the table, and makes it the filter shown.
    pub(super) fn layer_filter_new(&mut self, group: bool) {
        let i = self.active_tab;
        let stem = if group { "Group" } else { "Filter" };
        let taken: Vec<String> = self.tabs[i]
            .scene
            .document
            .layer_filters()
            .into_iter()
            .map(|filter| filter.name)
            .collect();
        let name = (1..)
            .map(|n| format!("{stem} {n}"))
            .find(|candidate| !taken.iter().any(|t| t.eq_ignore_ascii_case(candidate)))
            .unwrap_or_else(|| stem.to_string());
        let kind = if group {
            let members = self
                .selected_layer_names(i)
                .iter()
                .filter_map(|layer| {
                    self.tabs[i]
                        .scene
                        .document
                        .layers
                        .get(layer)
                        .map(|l| l.handle)
                })
                .collect();
            LayerFilterKind::Group { members }
        } else {
            LayerFilterKind::Property {
                expression: "NAME==\"*\"".to_string(),
            }
        };
        self.push_undo_snapshot(i, "LAYER FILTER");
        self.tabs[i].scene.document.store_layer_filter(LayerFilter {
            name: name.clone(),
            kind,
            nested: Vec::new(),
        });
        self.tabs[i].dirty = true;
        self.layer_tree_select(LayerTreeNode::Filter(name));
        self.refresh_layer_panel();
    }

    /// Deletes the filter the Layer Manager shows. The layers stay as they are.
    pub(super) fn layer_filter_delete(&mut self) {
        let i = self.active_tab;
        let Some(name) = self.tabs[i].layers.active_filter.clone() else {
            return;
        };
        self.push_undo_snapshot(i, "LAYER FILTER");
        self.tabs[i].scene.document.delete_layer_filter(&name);
        self.tabs[i].dirty = true;
        self.layer_tree_select(LayerTreeNode::All);
        self.refresh_layer_panel();
    }

    /// Renames the filter the Layer Manager shows to the name in its box.
    pub(super) fn layer_filter_rename(&mut self) {
        let i = self.active_tab;
        let Some(old) = self.tabs[i].layers.active_filter.clone() else {
            return;
        };
        let new = self.tabs[i].layers.filter_name_edit.trim().to_string();
        if new.is_empty() || new == old {
            return;
        }
        let taken = self.stored_layer_filter(i, &new).is_some();
        if self.stored_layer_filter(i, &old).is_none() {
            return;
        }
        if taken && !new.eq_ignore_ascii_case(&old) {
            self.command_line.push_error(
                crate::tf!(
                    "LAYER FILTER: a filter named \"{new}\" already exists.",
                    new = new
                )
                .as_ref(),
            );
            return;
        }
        self.push_undo_snapshot(i, "LAYER FILTER");
        self.tabs[i].scene.document.rename_layer_filter(&old, &new);
        self.tabs[i].dirty = true;
        self.layer_tree_select(LayerTreeNode::Filter(new));
        self.refresh_layer_panel();
    }

    /// Stores the expression typed in the active property filter. Each change is
    /// stored as typed; an expression that cannot be read is shown as such.
    pub(super) fn layer_filter_set_expression(&mut self, expression: String) {
        let i = self.active_tab;
        let Some(name) = self.tabs[i].layers.active_filter.clone() else {
            return;
        };
        let Some(mut filter) = self.stored_layer_filter(i, &name) else {
            return;
        };
        if !matches!(filter.kind, LayerFilterKind::Property { .. }) {
            return;
        }
        filter.kind = LayerFilterKind::Property { expression };
        self.tabs[i].scene.document.store_layer_filter(filter);
        self.tabs[i].dirty = true;
        self.refresh_layer_panel();
    }

    /// Adds (or removes) the layers selected in the table to (or from) the
    /// active group filter.
    pub(super) fn layer_filter_change_members(&mut self, add: bool) {
        let i = self.active_tab;
        let Some(name) = self.tabs[i].layers.active_filter.clone() else {
            return;
        };
        let Some(mut filter) = self.stored_layer_filter(i, &name) else {
            return;
        };
        let names = self.selected_layer_names(i);
        if names.is_empty() {
            self.command_line.push_error(
                crate::t!("LAYER FILTER: select the layers in the table first.").as_ref(),
            );
            return;
        }
        let handles: Vec<Handle> = names
            .iter()
            .filter_map(|layer| {
                self.tabs[i]
                    .scene
                    .document
                    .layers
                    .get(layer)
                    .map(|l| l.handle)
            })
            .collect();
        let LayerFilterKind::Group { members } = &mut filter.kind else {
            return;
        };
        if add {
            for handle in handles {
                if !members.contains(&handle) {
                    members.push(handle);
                }
            }
        } else {
            members.retain(|member| !handles.contains(member));
        }
        self.push_undo_snapshot(i, "LAYER FILTER");
        self.tabs[i].scene.document.store_layer_filter(filter);
        self.tabs[i].dirty = true;
        self.refresh_layer_panel();
    }

    /// Pick up layers an entity edit registered on the fly (`ensure_layer`).
    pub(super) fn sync_registered_layers(&mut self, tab: usize) {
        if !std::mem::take(&mut self.tabs[tab].scene.layer_table_dirty) {
            return;
        }
        self.tabs[tab].dirty = true;
        self.refresh_layer_panel();
    }

    pub(super) fn sync_ribbon_layers(&mut self) {
        let i = self.active_tab;
        // The Start (welcome) tab has no document — leave the layer and
        // linetype dropdowns empty instead of showing a placeholder "0".
        if self.tabs[i].is_start {
            self.ribbon.set_layers(vec![], "");
            self.ribbon.set_available_linetypes(vec![]);
            self.sync_ribbon_styles();
            return;
        }
        let active = self.tabs[i].active_layer.clone();
        let vp_column = self.tabs[i].scene.active_viewport.and_then(|vp| {
            (self.tabs[i].scene.current_layout != "Model")
                .then(|| self.tabs[i].layers.vp_cols.iter().position(|c| c.handle == vp))
                .flatten()
        });
        let infos: Vec<crate::ui::ribbon::LayerInfo> = self.tabs[i]
            .layers
            .layers
            .iter()
            // The reference's hidden system layers (`*ADSK_CONSTRAINTS`) stay out.
            .filter(|l| !l.name.starts_with('*'))
            .map(|l| crate::ui::ribbon::LayerInfo {
                name: l.name.clone(),
                color: crate::ui::window::layers::iced_color_from_acad(&l.color),
                visible: l.visible,
                frozen: l.frozen,
                locked: l.locked,
                vp_frozen: vp_column
                    .map(|column| (column, l.vp_frozen.get(column).copied().unwrap_or(false))),
            })
            .collect();
        let names: Vec<String> = infos.iter().map(|l| l.name.clone()).collect();
        let active = if names.contains(&active) {
            active
        } else {
            "0".to_string()
        };
        self.tabs[i].active_layer = active.clone();
        self.tabs[i].layers.current_layer = active.clone();
        self.ribbon.set_layers(infos, &active);
        let lt_items: Vec<ui::properties::LinetypeItem> = self.tabs[i]
            .scene
            .document
            .line_types
            .iter()
            .map(|lt| {
                let name = if lt.name.eq_ignore_ascii_case("bylayer") {
                    "ByLayer".to_string()
                } else {
                    lt.name.clone()
                };
                let art = crate::io::linetypes::extract_pattern(&lt.description);
                ui::properties::LinetypeItem { name, art }
            })
            .collect();
        self.tabs[i].layers.sync_linetypes(lt_items.clone());
        self.ribbon.set_available_linetypes(lt_items);
        self.sync_ribbon_styles();
    }

    pub(super) fn sync_ribbon_styles(&mut self) {
        let i = self.active_tab;
        // The Start (welcome) tab has no real document — keep the Annotate
        // style dropdowns empty rather than showing a placeholder style.
        if self.tabs[i].is_start {
            self.ribbon
                .set_styles(vec![], "", vec![], "", vec![], "", vec![], "");
            return;
        }
        let doc = &self.tabs[i].scene.document;

        let text_names: Vec<String> = doc
            .text_styles
            .iter()
            .filter(|s| !s.is_shape_file)
            .map(|s| s.name.clone())
            .collect();
        let active_text = doc.header.current_text_style_name.clone();
        let active_text = if text_names.contains(&active_text) {
            active_text
        } else {
            text_names
                .first()
                .cloned()
                .unwrap_or_default()
        };

        let dim_names: Vec<String> = doc.dim_styles.iter().map(|s| s.name.clone()).collect();
        let active_dim = doc.header.current_dimstyle_name.clone();
        let active_dim = if dim_names.contains(&active_dim) {
            active_dim
        } else {
            dim_names
                .first()
                .cloned()
                .unwrap_or_default()
        };

        let mleader_names: Vec<String> = doc
            .objects
            .values()
            .filter_map(|o| {
                if let codec::objects::ObjectType::MultiLeaderStyle(mls) = o {
                    Some(mls.name.clone())
                } else {
                    None
                }
            })
            .collect();
        let current_mleader =
            doc.header.current_mleader_style_name.clone();

        let active_mleader =
            mleader_names
                .iter()
                .find(|name| {
                    name.eq_ignore_ascii_case(
                        &current_mleader
                    )
                })
                .cloned()
                .or_else(|| {
                    mleader_names.first().cloned()
                })
                .unwrap_or_default();

        let table_names: Vec<String> = doc
            .objects
            .values()
            .filter_map(|o| {
                if let codec::objects::ObjectType::TableStyle(ts) = o {
                    Some(ts.name.clone())
                } else {
                    None
                }
            })
            .collect();
        let active_table = self.ribbon.active_table_style.clone();
        let active_table = if table_names.contains(&active_table) {
            active_table
        } else {
            table_names
                .first()
                .cloned()
                .unwrap_or_default()
        };

        let active_mleader2 = active_mleader.clone();
        let active_table2 = active_table.clone();
        self.ribbon.set_styles(
            text_names,
            &active_text,
            dim_names,
            &active_dim,
            mleader_names,
            &active_mleader2,
            table_names,
            &active_table2,
        );
    }
}
