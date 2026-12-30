use super::*;
use crate::command::{CadCommand, CmdOption, CmdResult, EntityTransform, InputKind};
use crate::scene::model::wire_model::WireModel;
use glam::DVec3;

inventory::submit!(crate::command::CommandRegistration {
    names: &["COPYTOLAYER"],
});

impl OpenCADStudio {
    /// Keeps in the LAYISO record only the layers still in the state the
    /// isolation gave them. An Undo that takes the isolation back empties the
    /// record, so a later LAYUNISO never reverts a change made after isolating.
    pub(in crate::app) fn prune_layer_isolation(&mut self, i: usize) {
        let tab = &mut self.tabs[i];
        let Some(record) = tab.layer_isolation.as_mut() else {
            return;
        };
        record.retain_mut(|(name, before, after)| {
            let Some(layer) = tab.scene.document.layers.get(name) else { return false };
            if layer.is_off() != after.0 { before.0 = after.0; }
            if layer.is_locked() != after.1 { before.1 = after.1; }
            before != after
        });
        if record.is_empty() {
            tab.layer_isolation = None;
        }
    }

    pub(super) fn dispatch_layers(&mut self, cmd: &str, i: usize) -> Option<Task<Message>> {
        match cmd {
            // ── Layer object commands ──────────────────────────────────────
            "LAYOFF" => {
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                if handles.is_empty() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    let cmd = SelectObjectsCommand::new("LAYOFF");
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    let layers: rustc_hash::FxHashSet<String> = self.tabs[i]
                        .scene
                        .selected_entities()
                        .into_iter()
                        .map(|(_, e)| e.common().layer.clone())
                        .collect();
                    let mut names: Vec<String> = layers.iter().cloned().collect();
                    names.sort();
                    self.request_layer_off(i, names, false);
                }
            }

            "LAYFRZ" => {
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                if handles.is_empty() {
                    use crate::modules::draw::layers::layfrz::LayFrzCommand;
                    let viewport = self.tabs[i].scene.current_layout != "Model"
                        && self.tabs[i].scene.active_viewport.is_some();
                    let cmd = LayFrzCommand::new(viewport, self.tabs[i].layfrz_vp_freeze);
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    self.freeze_object_layers(i, handles, self.tabs[i].layfrz_vp_freeze);
                }
            }

            // DWGUNITS — change what one drawing unit measures, and convert the
            // model to match. The units pill only relabels, which is all the
            // label is for; this is the one place geometry moves. (#668)
            "DWGUNITS" => {
                use crate::command::KeywordCommand;
                use crate::modules::draw::units;
                // Buttons read as full names; the token behind each is the
                // abbreviation, since that is what gets typed. Unitless is left
                // off — there is nothing to convert to.
                let choices: Vec<(&str, &str, Option<&str>)> = units::all()
                    .filter(|&(code, _)| code != 0)
                    .map(|(code, label)| (label, units::short(code), None))
                    .collect();
                let current = crate::t!(units::label(
                    self.tabs[i].scene.document.header.insertion_units
                ));
                self.command_line.push_info(
                    crate::tf!("DWGUNITS  current unit: {current}", current = current).as_ref(),
                );
                let c = KeywordCommand::new("DWGUNITS", "DWGUNITS  Convert drawing to:", choices);
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("DWGUNITS ") => {
                return Some(self.convert_drawing_units(cmd.trim_start_matches("DWGUNITS").trim()));
            }

            // LAYTRANS — translate this drawing's layers onto a set taken from
            // another drawing. Bare opens the mapping dialog; with a file it
            // maps every name the two drawings share and translates at once,
            // which is what most drawings coming from outside need. (#624)
            "LAYTRANS" => {
                return Some(self.open_layer_translator(None));
            }
            cmd if cmd.starts_with("LAYTRANS ") => {
                let path = std::path::PathBuf::from(cmd.trim_start_matches("LAYTRANS").trim());
                return Some(self.layer_translate_same(&path));
            }

            // LAYDEL <name> — delete a layer and erase the objects on it.
            "LAYDEL" => {
                use crate::command::ValuePromptCommand;
                let c =
                    ValuePromptCommand::new("LAYDEL", "LAYDEL  layer to delete:").with_free_text();
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("LAYDEL ") => {
                let name = cmd.trim_start_matches("LAYDEL").trim();
                if let Some(task) = self.layer_delete_named(i, name) {
                    return Some(task);
                }
            }

            // LAYMRG <source> <target> — move every object from <source> onto
            // <target>, then delete the emptied <source> layer.
            "LAYMRG" => {
                use crate::command::TwoValuePromptCommand;
                let c = TwoValuePromptCommand::new(
                    "LAYMRG",
                    "LAYMRG  source layer (merged away):",
                    "LAYMRG  target layer (kept):",
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("LAYMRG ") => {
                let rest = cmd.trim_start_matches("LAYMRG").trim();
                let parts: Vec<&str> = rest.split_whitespace().collect();
                if parts.len() != 2 {
                    self.command_line
                        .push_info(crate::t!("Usage: LAYMRG <source layer> <target layer>").as_ref());
                    return Some(Task::none());
                }
                let keys: Vec<String> = self.tabs[i]
                    .scene
                    .document
                    .layers
                    .names()
                    .map(|s| s.to_string())
                    .collect();
                let src = keys
                    .iter()
                    .find(|k| k.eq_ignore_ascii_case(parts[0]))
                    .cloned();
                let dst = keys
                    .iter()
                    .find(|k| k.eq_ignore_ascii_case(parts[1]))
                    .cloned();
                let (Some(src), Some(dst)) = (src, dst) else {
                    self.command_line
                        .push_error(crate::t!("LAYMRG: source and target layers must both exist.").as_ref());
                    return Some(Task::none());
                };
                if src == dst {
                    self.command_line
                        .push_error(crate::t!("LAYMRG: source and target are the same layer.").as_ref());
                    return Some(Task::none());
                }
                if src == "0" {
                    self.command_line
                        .push_error(crate::t!("LAYMRG: layer \"0\" cannot be merged away.").as_ref());
                    return Some(Task::none());
                }
                if src.eq_ignore_ascii_case(&self.tabs[i].active_layer) {
                    self.command_line.push_error(
                        crate::t!("LAYMRG: cannot merge the current layer. Make another layer current first.").as_ref(),
                    );
                    return Some(Task::none());
                }
                if self.tabs[i]
                    .scene
                    .document
                    .layers
                    .get(&src)
                    .is_some_and(|layer| layer.is_locked())
                {
                    self.command_line.push_error(
                        crate::tf!(
                            "LAYMRG: layer \"{src}\" is locked. Unlock it before merging it away.",
                            src = src
                        )
                        .as_ref(),
                    );
                    return Some(Task::none());
                }
                self.push_undo_snapshot(i, "LAYMRG");
                // The same move a translation makes for each of its pairs.
                let moved = crate::modules::draw::layers::laytrans::merge_layer(
                    &mut self.tabs[i].scene,
                    &src,
                    &dst,
                    false,
                );
                self.tabs[i].scene.invalidate_dependency_index();
                self.tabs[i]
                    .scene
                    .invalidate_layer_dependencies(std::slice::from_ref(&dst));
                self.tabs[i].dirty = true;
                self.refresh_layer_panel();
                self.command_line.push_output(
                    crate::tf!(
                        "LAYMRG: merged \"{src}\" into \"{dst}\" ({moved} object(s)).",
                        src = src,
                        dst = dst,
                        moved = moved
                    )
                    .as_ref(),
                );
            }

            // LAYERSTATE — save / restore named snapshots of all layer states
            // in the drawing's native ACAD_LAYERSTATES dictionary.
            // LAYERSTATE SAVE <name> | RESTORE <name> | DELETE <name> | ? (list)
            "LAYERSTATE" | "LAS" | "LMAN" => {
                return Some(Task::done(Message::LayerStateManagerOpen));
            }
            cmd if cmd.starts_with("LAYERSTATE ")
                || cmd.starts_with("LAS ")
                || cmd.starts_with("LMAN ") =>
            {
                let rest = cmd
                    .trim_start_matches("LAYERSTATE")
                    .trim_start_matches("LMAN")
                    .trim_start_matches("LAS")
                    .trim();
                let mut parts = rest.splitn(2, char::is_whitespace);
                let sub = parts.next().unwrap_or("").to_uppercase();
                let arg = parts.next().unwrap_or("").trim();
                match sub.as_str() {
                    "" | "?" | "LIST" => {
                        let states = self.tabs[i].scene.document.layer_states();
                        if states.is_empty() {
                            self.command_line.push_info(
                                crate::t!("LAYERSTATE: no saved states. Use LAYERSTATE SAVE <name>.").as_ref(),
                            );
                        } else {
                            let mut names: Vec<&str> =
                                states.iter().map(|state| state.name.as_str()).collect();
                            names.sort_unstable();
                            self.command_line
                                .push_output(crate::tf!("Saved layer states: {}", names.join(", ")).as_ref());
                        }
                    }
                    "SAVE" | "S" => {
                        if arg.is_empty() {
                            self.command_line.push_info(crate::t!("Usage: LAYERSTATE SAVE <name>").as_ref());
                        } else {
                            let description = self.tabs[i]
                                .scene
                                .document
                                .layer_state(arg)
                                .map(|state| state.description)
                                .unwrap_or_default();
                            self.push_undo_snapshot(i, "LAYERSTATE SAVE");
                            let viewport = self.tabs[i].scene.layer_panel_viewport();
                            self.tabs[i].scene.document.capture_layer_state_in_viewport(
                                arg,
                                description,
                                viewport,
                            );
                            self.tabs[i].dirty = true;
                            self.command_line.push_output(
                                crate::tf!("LAYERSTATE: saved \"{arg}\".", arg = arg).as_ref(),
                            );
                        }
                    }
                    "RESTORE" | "R" => {
                        if arg.is_empty() {
                            self.command_line
                                .push_info(crate::t!("Usage: LAYERSTATE RESTORE <name>").as_ref());
                        } else if self.tabs[i].scene.document.layer_state(arg).is_none() {
                            self.command_line.push_error(
                                crate::tf!(
                                    "LAYERSTATE: no saved state named \"{arg}\".",
                                    arg = arg
                                )
                                .as_ref(),
                            );
                        } else {
                            let names: Vec<String> = self.tabs[i]
                                .scene
                                .document
                                .layers
                                .iter()
                                .map(|layer| layer.name.clone())
                                .collect();
                            self.push_undo_snapshot(i, "LAYERSTATE RESTORE");
                            let viewport = self.tabs[i].scene.layer_panel_viewport();
                            let n = self.tabs[i]
                                .scene
                                .document
                                .restore_layer_state_in_viewport(arg, viewport)
                                .unwrap_or(0);
                            self.tabs[i].active_layer = self.tabs[i]
                                .scene
                                .document
                                .header
                                .current_layer_name
                                .clone();
                            self.tabs[i].scene.invalidate_layer_dependencies(&names);
                            self.tabs[i].dirty = true;
                            self.refresh_layer_panel();
                            self.command_line.push_output(
                                crate::tf!(
                                    "LAYERSTATE: restored \"{arg}\" ({n} layer(s)).",
                                    arg = arg,
                                    n = n
                                )
                                .as_ref(),
                            );
                        }
                    }
                    "DELETE" | "D" => {
                        if arg.is_empty() {
                            self.command_line
                                .push_info(crate::t!("Usage: LAYERSTATE DELETE <name>").as_ref());
                        } else if self.tabs[i].scene.document.layer_state(arg).is_none() {
                            self.command_line.push_error(
                                crate::tf!(
                                    "LAYERSTATE: no saved state named \"{arg}\".",
                                    arg = arg
                                )
                                .as_ref(),
                            );
                        } else {
                            self.push_undo_snapshot(i, "LAYERSTATE DELETE");
                            self.tabs[i].scene.document.delete_layer_state(arg);
                            self.tabs[i].dirty = true;
                            self.command_line.push_output(
                                crate::tf!("LAYERSTATE: deleted \"{arg}\".", arg = arg).as_ref(),
                            );
                        }
                    }
                    _ => {
                        self.command_line
                            .push_info(crate::t!("Usage: LAYERSTATE SAVE|RESTORE|DELETE <name> | ? (list)").as_ref());
                    }
                }
            }

            "LAYLCK" => {
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                if handles.is_empty() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    let cmd = SelectObjectsCommand::new("LAYLCK");
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    let layers: rustc_hash::FxHashSet<String> = self.tabs[i]
                        .scene
                        .selected_entities()
                        .into_iter()
                        .map(|(_, e)| e.common().layer.clone())
                        .collect();
                    let names: Vec<String> = layers.iter().cloned().collect();
                    let undo = self.begin_layer_undo(i, "LAYLCK", &names);
                    for name in &layers {
                        if let Some(dl) = self.tabs[i].scene.document.layers.get_mut(name) {
                            dl.lock();
                        }
                    }
                    // Locked layers draw faded (tess `fade_if_locked`), so restyle them.
                    self.tabs[i].scene.invalidate_layer_dependencies(&names);
                    self.tabs[i].dirty = true;
                    self.commit_layer_undo(i, undo);
                    self.refresh_layer_panel();
                    self.refresh_properties();
                    self.command_line.push_info(crate::t!("Layer(s) locked.").as_ref());
                }
            }

            // LAYCUR: the selected objects go to the current layer. With nothing selected it
            // gathers them first; Enter applies, as AutoCAD does.
            "LAYCUR" => {
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                if handles.is_empty() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    let cmd = SelectObjectsCommand::with_prompt(
                        "LAYCUR",
                        "LAYCUR",
                        "Select objects to be changed to the current layer:",
                    );
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    self.change_objects_to_current_layer(i, handles);
                }
            }

            // COPYTOLAYER: select, then the destination layer, then the base point
            // that moves the copies. The copies are placed when the command ends.
            "COPYTOLAYER" => {
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                if handles.is_empty() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    let cmd = SelectObjectsCommand::with_prompt(
                        "COPYTOLAYER",
                        "COPYTOLAYER",
                        "Select objects to copy:",
                    );
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    self.start_copy_to_layer(i, handles);
                }
            }

            "LAYMCUR" => {
                let entities = self.tabs[i].scene.selected_entities();
                if entities.is_empty() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    // LAYMCUR acts on one object's layer; apply on the first pick.
                    let cmd = SelectObjectsCommand::instant("LAYMCUR");
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    let layer = entities[0].1.common().layer.clone();
                    // Keep the document header (CLAYER) in sync, not just the
                    // per-tab default, so a later no-selection ribbon refresh
                    // (e.g. after Esc) doesn't snap back to the stale header
                    // layer. See #93.
                    let handle = self.tabs[i]
                        .scene
                        .document
                        .layers
                        .get(&layer)
                        .map(|l| l.handle)
                        .unwrap_or(codec::types::Handle::NULL);
                    self.tabs[i].scene.document.header.current_layer_name = layer.clone();
                    self.tabs[i].scene.document.header.current_layer_handle = handle;
                    self.tabs[i].active_layer = layer.clone();
                    self.ribbon.active_layer = layer.clone();
                    self.tabs[i].layers.current_layer = layer.clone();
                    self.tabs[i].dirty = true;
                    self.command_line.push_info(
                        crate::tf!("Current layer set to \"{layer}\".", layer = layer).as_ref(),
                    );
                    self.refresh_layer_panel();
                }
            }

            "LAYON" => {
                let names = self.tabs[i]
                    .scene
                    .document
                    .layers
                    .iter()
                    .map(|l| l.name.clone())
                    .collect::<Vec<_>>();
                let undo = self.begin_layer_undo(i, "LAYON", &names);
                for name in &names {
                    if let Some(dl) = self.tabs[i].scene.document.layers.get_mut(&name) {
                        dl.turn_on();
                    }
                }
                self.tabs[i].scene.invalidate_layer_visibility(&names);
                self.tabs[i].dirty = true;
                self.commit_layer_undo(i, undo);
                self.refresh_layer_panel();
                self.command_line.push_info(crate::t!("All layers turned on.").as_ref());
            }

            "LAYTHW" => {
                let names = self.tabs[i]
                    .scene
                    .document
                    .layers
                    .iter()
                    .map(|l| l.name.clone())
                    .collect::<Vec<_>>();
                let undo = self.begin_layer_undo(i, "LAYTHW", &names);
                for name in &names {
                    if let Some(dl) = self.tabs[i].scene.document.layers.get_mut(&name) {
                        dl.thaw();
                    }
                }
                self.tabs[i].scene.invalidate_layer_visibility(&names);
                self.tabs[i].dirty = true;
                self.commit_layer_undo(i, undo);
                self.refresh_layer_panel();
                self.command_line.push_info(crate::t!("All layers thawed.").as_ref());
            }

            "LAYULK" => {
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                if handles.is_empty() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    let cmd = SelectObjectsCommand::new("LAYULK");
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    let layers: rustc_hash::FxHashSet<String> = self.tabs[i]
                        .scene
                        .selected_entities()
                        .into_iter()
                        .map(|(_, e)| e.common().layer.clone())
                        .collect();
                    let names: Vec<String> = layers.iter().cloned().collect();
                    let undo = self.begin_layer_undo(i, "LAYULK", &names);
                    for name in &layers {
                        if let Some(dl) = self.tabs[i].scene.document.layers.get_mut(name) {
                            dl.unlock();
                        }
                    }
                    // Locked layers draw faded (tess `fade_if_locked`), so restyle them.
                    self.tabs[i].scene.invalidate_layer_dependencies(&names);
                    self.tabs[i].dirty = true;
                    self.commit_layer_undo(i, undo);
                    self.refresh_layer_panel();
                    self.refresh_properties();
                    self.command_line.push_info(crate::t!("Layer(s) unlocked.").as_ref());
                }
            }

            // LAYISO — isolate the layers used by the completed selection.
            "LAYISO" => {
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(handle, _)| handle)
                    .collect();
                if handles.is_empty() {
                    let command = crate::modules::draw::layers::layiso::LayIsoCommand::new(
                        self.tabs[i].layer_isolation_lock,
                    );
                    self.command_line.push_info(&command.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(command));
                } else {
                    self.isolate_object_layers(i, handles, self.tabs[i].layer_isolation_lock);
                }
            }

            // ISOLATEOBJECTS — hide every object except the current selection
            "ISOLATEOBJECTS" => {
                if self.tabs[i].scene.selected.is_empty() {
                    self.command_line
                        .push_error(crate::t!("ISOLATEOBJECTS: select the objects to isolate first.").as_ref());
                } else {
                    let n = self.tabs[i].scene.selected.len();
                    let before = self.tabs[i].scene.object_isolation.clone();
                    let selected_before =
                        self.tabs[i].scene.selected.iter().copied().collect();
                    self.tabs[i].scene.isolate_selected();
                    self.push_object_visibility_history(
                        i,
                        "ISOLATEOBJECTS",
                        before,
                        selected_before,
                    );
                    self.command_line.push_info(
                        crate::tf!(
                            "Isolated {n} object(s). UNISOLATEOBJECTS to restore.",
                            n = n
                        )
                        .as_ref(),
                    );
                }
            }

            // HIDEOBJECTS — hide the current selection
            "HIDEOBJECTS" => {
                if self.tabs[i].scene.selected.is_empty() {
                    self.command_line
                        .push_error(crate::t!("HIDEOBJECTS: select the objects to hide first.").as_ref());
                } else {
                    let n = self.tabs[i].scene.selected.len();
                    let before = self.tabs[i].scene.object_isolation.clone();
                    let selected_before =
                        self.tabs[i].scene.selected.iter().copied().collect();
                    self.tabs[i].scene.hide_selected();
                    self.push_object_visibility_history(
                        i,
                        "HIDEOBJECTS",
                        before,
                        selected_before,
                    );
                    self.refresh_properties();
                    self.command_line
                        .push_info(crate::tf!("Hid {n} object(s). UNISOLATEOBJECTS to restore.", n = n).as_ref());
                }
            }

            // UNISOLATEOBJECTS — bring back everything hidden by Isolate / Hide
            "UNISOLATEOBJECTS" => {
                if self.tabs[i].scene.is_isolation_active() {
                    let before = self.tabs[i].scene.object_isolation.clone();
                    let selected_before =
                        self.tabs[i].scene.selected.iter().copied().collect();
                    self.tabs[i].scene.end_isolation();
                    self.push_object_visibility_history(
                        i,
                        "UNISOLATEOBJECTS",
                        before,
                        selected_before,
                    );
                    self.command_line
                        .push_info(crate::t!("Isolation ended — all objects shown.").as_ref());
                } else {
                    self.command_line.push_info(crate::t!("No hidden objects.").as_ref());
                }
            }

            // LAYUNISO — put every layer back the way LAYISO found it
            "LAYUNISO" => {
                self.prune_layer_isolation(i);
                match self.tabs[i].layer_isolation.take() {
                    None => {
                        self.command_line
                            .push_info(crate::t!("LAYUNISO: nothing is isolated.").as_ref());
                    }
                    Some(record) => {
                        // Only a layer still in the state LAYISO left it in is put
                        // back, so a change made since isolating (or an isolation
                        // that an Undo already took back) is never reverted.
                        let restore = record;
                        if restore.is_empty() {
                            self.command_line
                                .push_info(crate::t!("LAYUNISO: nothing is isolated.").as_ref());
                        } else {
                            let names: Vec<String> =
                                restore.iter().map(|(name, ..)| name.clone()).collect();
                            let undo = self.begin_layer_undo(i, "LAYUNISO", &names);
                            for (name, before, after) in &restore {
                                if let Some(dl) = self.tabs[i].scene.document.layers.get_mut(name) {
                                    if before.0 != after.0 {
                                        dl.flags.off = before.0;
                                    }
                                    if before.1 != after.1 {
                                        dl.flags.locked = before.1;
                                    }
                                }
                            }
                            self.tabs[i].scene.invalidate_layer_visibility(&names);
                            self.tabs[i].scene.invalidate_layer_dependencies(&names);
                            self.tabs[i].dirty = true;
                            self.commit_layer_undo(i, undo);
                            self.refresh_layer_panel();
                            self.command_line.push_info(
                            crate::tf!(
                                "LAYUNISO: restored {} layer(s) to their states from before LAYISO.",
                                restore.len()
                            )
                            .as_ref(),
                        );
                        }
                    }
                }
            }

            "LAYMATCH" | "LAYMCH" => {
                use crate::modules::draw::layers::match_layer::LayMatchCommand;
                let dest: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                let layers = self.tabs[i].scene.document.layers.iter().map(|layer| layer.name.clone()).collect();
                let cmd = LayMatchCommand::new(dest, layers);
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "MATCHPROP" => {
                use crate::modules::draw::properties::match_prop::MatchPropCommand;
                self.tabs[i].scene.deselect_all();
                let cmd = MatchPropCommand::new(self.match_props_opts);
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "GROUP" => {
                use crate::modules::draw::groups::{group::GroupCommand, group_infos};
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                let cmd = GroupCommand::new(handles, group_infos(&self.tabs[i].scene));
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "GROUPEDIT" => {
                use crate::modules::draw::groups::{groupedit::GroupEditCommand, group_infos};
                let cmd = GroupEditCommand::new(group_infos(&self.tabs[i].scene));
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            // Group selection on and off: PICKSTYLE bit 1, the other bits kept.
            "GROUPSELECTION" => {
                let header = &mut self.tabs[i].scene.document.header;
                header.pick_style ^= 1;
                let on = header.pick_style & 1 != 0;
                self.tabs[i].dirty = true;
                let note = if on {
                    crate::t!("<Groups on>").into_owned()
                } else {
                    crate::t!("<Groups off>").into_owned()
                };
                self.command_line.push_info(&note);
            }

            "UNGROUP" => {
                let mut handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                self.retain_unlocked_targets(i, &mut handles);
                if handles.is_empty() {
                    use crate::modules::draw::groups::ungroup::UngroupCommand;
                    let cmd = UngroupCommand::new();
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    let count = self.group_change_step(i, "UNGROUP", |scene| {
                        scene.delete_groups_containing(&handles)
                    });
                    self.tabs[i].dirty = true;
                    if count > 0 {
                        self.command_line
                            .push_info(crate::tf!("{} group(s) dissolved.", count).as_ref());
                    } else {
                        self.command_line
                            .push_info(crate::t!("No groups found for selected objects.").as_ref());
                    }
                }
            }

            _ => return None,
        }
        Some(self.finish_dispatch(cmd))
    }
}

impl OpenCADStudio {
    /// LAYDEL <name>: deletes a layer and the objects on it. A refusal says why and
    /// returns the task to finish with; a deletion returns `None`. Kept out of the
    /// dispatcher, whose stack frame would otherwise grow with every arm.
    fn layer_delete_named(&mut self, i: usize, name: &str) -> Option<Task<Message>> {
        if name.is_empty() {
            self.command_line
                .push_info(crate::t!("Usage: LAYDEL <layer name>").as_ref());
            return Some(Task::none());
        }
        let resolved = self.tabs[i]
            .scene
            .document
            .layers
            .names()
            .find(|k| k.eq_ignore_ascii_case(name))
            .map(|s| s.to_string());
        let Some(layer) = resolved else {
            self.command_line
                .push_error(crate::tf!("LAYDEL: no layer named \"{name}\".", name = name).as_ref());
            return Some(Task::none());
        };
        if layer == "0" {
            self.command_line
                .push_error(crate::t!("LAYDEL: layer \"0\" cannot be deleted.").as_ref());
            return Some(Task::none());
        }
        if layer.eq_ignore_ascii_case(&self.tabs[i].active_layer) {
            self.command_line.push_error(
                crate::t!(
                    "LAYDEL: cannot delete the current layer. Make another layer current first."
                )
                .as_ref(),
            );
            return Some(Task::none());
        }
        // AutoCAD refuses a locked layer and changes nothing; unlock it first.
        if self.tabs[i]
            .scene
            .document
            .layers
            .get(&layer)
            .is_some_and(|l| l.is_locked())
        {
            self.command_line.push_error(
                crate::tf!(
                    "Layer \"{layer}\" is locked and cannot be deleted.",
                    layer = layer
                )
                .as_ref(),
            );
            return Some(Task::none());
        }
        // Entities match the layer the way the layer table does (case-insensitively),
        // so objects on `WALLS` go with a layer named `Walls`.
        let key = codec::tables::normalize_name(&layer);
        let handles: Vec<codec::Handle> = self.tabs[i]
            .scene
            .document
            .entities()
            .filter(|e| codec::tables::normalize_name(&e.common().layer) == key)
            .map(|e| e.common().handle)
            .collect();
        self.push_undo_snapshot(i, "LAYDEL");
        // The layer record goes first, so the erase does not look up the lock of a
        // layer that is going away.
        self.tabs[i].scene.document.layers.remove(&layer);
        if !handles.is_empty() {
            self.tabs[i].scene.erase_entities(&handles);
        }
        let remaining = handles
            .iter()
            .filter(|h| self.tabs[i].scene.document.get_entity(**h).is_some())
            .count();
        let n = handles.len() - remaining;
        self.tabs[i].scene.bump_geometry();
        self.tabs[i].dirty = true;
        self.refresh_layer_panel();
        self.command_line.push_output(
            crate::tf!(
                "LAYDEL: deleted layer \"{layer}\" and {n} object(s).",
                layer = layer,
                n = n
            )
            .as_ref(),
        );
        None
    }

    /// Translate every layer the two drawings name alike, in one step.
    ///
    /// The common case for a drawing arriving from outside: the names already
    /// line up and only the properties are wrong, so there is nothing to sit in
    /// a dialog and decide.
    pub(in crate::app) fn layer_translate_same(&mut self, path: &std::path::Path) -> Task<Message> {
        use crate::modules::draw::layers::laytrans;
        let i = self.active_tab;
        let targets = match laytrans::load_targets(path) {
            Ok(targets) => targets,
            Err(why) => {
                self.command_line
                    .push_error(crate::tf!("LAYTRANS: {why}.", why = why).as_ref());
                return Task::none();
            }
        };
        let current = self.tabs[i].active_layer.clone();
        let sources = laytrans::source_layers(&self.tabs[i].scene, &current);
        let mappings = laytrans::map_same(&sources, &targets);
        if mappings.is_empty() {
            self.command_line.push_info(
                crate::t!("LAYTRANS: no layer names in common — use LAYTRANS with no file to map them.")
                    .as_ref(),
            );
            return Task::none();
        }
        self.push_undo_snapshot(i, "LAYTRANS");
        let report = laytrans::translate(
            &mut self.tabs[i].scene,
            &mappings,
            &targets,
            &current,
            laytrans::Options::default(),
        );
        self.finish_layer_translation(i, report)
    }

    /// Relabel the drawing's unit and convert the model to suit.
    ///
    /// The label always changes — that is what was asked for. The geometry
    /// changes with it whenever both units measure something, which is what
    /// makes this different from picking a unit off the status bar. Unitless
    /// measures nothing, so a drawing coming from or going to it is relabelled
    /// and left alone.
    pub(in crate::app) fn convert_drawing_units(&mut self, name: &str) -> Task<Message> {
        use crate::command::EntityTransform;
        use crate::modules::draw::units;

        let i = self.active_tab;
        let Some(to) = units::code_for_keyword(name) else {
            self.command_line
                .push_error(crate::t!("DWGUNITS: not a unit this drawing can use.").as_ref());
            return Task::none();
        };
        let from = self.tabs[i].scene.document.header.insertion_units;
        if from == to {
            let label = units::label(to);
            self.command_line
                .push_output(crate::tf!("DWGUNITS: already in {label}.", label = label).as_ref());
            return Task::none();
        }

        self.push_undo_snapshot(i, "DWGUNITS");
        self.tabs[i].scene.document.header.insertion_units = to;

        let factor = units::conversion_factor(from, to).filter(|f| (f - 1.0).abs() > 1e-12);
        let (from_label, to_label) = (units::label(from), units::label(to));
        let Some(factor) = factor else {
            self.tabs[i].dirty = true;
            self.command_line.push_output(
                crate::tf!(
                    "DWGUNITS: now {to_label}. Nothing was converted — {from_label} has no size to convert from.", to_label = to_label, from_label = from_label
                )
                .as_ref(),
            );
            return Task::none();
        };

        let handles = units::model_space_handles(&self.tabs[i].scene);
        let moved = handles.len();
        // A locked layer is protected from editing, not from the drawing
        // changing what its numbers mean. Converting all but the locked layers
        // would leave the drawing at two scales at once, so the locks are
        // lifted for the duration and put back.
        let relocked: Vec<String> = self.tabs[i]
            .scene
            .document
            .layers
            .iter()
            .filter(|layer| layer.is_locked())
            .map(|layer| layer.name.clone())
            .collect();
        for name in &relocked {
            if let Some(layer) = self.tabs[i].scene.document.layers.get_mut(name) {
                layer.flags.locked = false;
            }
        }
        self.tabs[i].scene.transform_entities(
            &handles,
            &EntityTransform::Scale {
                center: glam::DVec3::ZERO,
                factor,
            },
        );
        for name in &relocked {
            if let Some(layer) = self.tabs[i].scene.document.layers.get_mut(name) {
                layer.flags.locked = true;
            }
        }

        // Model framing follows model units; sheet framing stays in paper units.
        let sheets = self.tabs[i].scene.sheet_viewport_handles();
        let scaled: std::collections::HashSet<codec::Handle> = handles.iter().copied().collect();
        let mut reframed = 0usize;
        for entity in self.tabs[i].scene.document.entities_mut() {
            let handle = entity.common().handle;
            let codec::entities::EntityType::Viewport(vp) = entity else {
                continue;
            };
            let is_sheet = !scaled.contains(&handle) && sheets.contains(&handle);
            if is_sheet {
                continue;
            }
            vp.view_center = vp.view_center * factor;
            vp.view_height *= factor;
            if vp.custom_scale.abs() > 1e-12 {
                vp.custom_scale /= factor;
            }
            if !scaled.contains(&handle) {
                vp.view_target = vp.view_target * factor;
            }
            reframed += 1;
        }

        // Keep the active model-space annotation scale in sync as well.
        // annotation_scale is drawing/paper in drawing units, so it follows the
        // geometry. CANNOSCALEVALUE is the named scale's own ratio (1:1 stays
        // 1:1 in any unit) and is left alone.
        if self.tabs[i].scene.annotation_scale.abs() > 1.0e-12 {
            self.tabs[i].scene.annotation_scale *= factor as f32;
        }
        // Sizes the drawing keeps as settings rather than as geometry: dash
        // lengths, default heights and widths, the radii the fillet and chamfer
        // commands start from. They are all lengths in the unit that just
        // changed, so they change with it or the next line drawn comes out at
        // the old scale. Angles and screen-relative sizes are left alone —
        // PDSIZE is a percentage of the screen when negative.
        let header = &mut self.tabs[i].scene.document.header;
        for length in [
            &mut header.linetype_scale,
            &mut header.current_entity_linetype_scale,
            &mut header.text_height,
            &mut header.trace_width,
            &mut header.sketch_increment,
            &mut header.thickness,
            &mut header.polyline_width,
            &mut header.fillet_radius,
            &mut header.chamfer_distance_a,
            &mut header.chamfer_distance_b,
            &mut header.chamfer_length,
        ] {
            *length *= factor;
        }
        if header.point_display_size > 0.0 {
            header.point_display_size *= factor;
        }

        // A dimension style holds its text height and arrow size in drawing
        // units and multiplies them by DIMSCALE, so moving that one factor
        // rescales the whole style. Zero means the dimension lengths are used
        // as drawing units directly, so those lengths scale themselves here.
        // Fixed-height text styles hold a length too.
        for style in self.tabs[i].scene.document.dim_styles.iter_mut() {
            if style.dimscale.abs() > 1e-12 {
                style.dimscale *= factor;
            } else {
                for length in [
                    &mut style.dimdle,
                    &mut style.dimdli,
                    &mut style.dimgap,
                    &mut style.dimexe,
                    &mut style.dimexo,
                    &mut style.dimfxl,
                    &mut style.dimasz,
                    &mut style.dimcen,
                    &mut style.dimtsz,
                    &mut style.dimtxt,
                    &mut style.dimtp,
                    &mut style.dimtm,
                    &mut style.dimrnd,
                ] {
                    *length *= factor;
                }
            }
        }
        for style in self.tabs[i].scene.document.text_styles.iter_mut() {
            if style.height > 0.0 {
                style.height *= factor;
            }
        }

        self.tabs[i].scene.bump_geometry();
        self.tabs[i].dirty = true;
        self.refresh_properties();
        self.command_line.push_output(
            crate::tf!(
                "DWGUNITS: {from_label} to {to_label} — {moved} object(s) scaled by {factor}, {reframed} viewport(s) reframed.", from_label = from_label, to_label = to_label, moved = moved, factor = factor, reframed = reframed
            )
            .as_ref(),
        );
        Task::none()
    }

    /// Open the translator, optionally with a standard already loaded.
    pub(in crate::app) fn open_layer_translator(
        &mut self,
        preload: Option<std::path::PathBuf>,
    ) -> Task<Message> {
        self.layer_translator
            .get_or_insert_with(Default::default);
        self.active_modal = Some(crate::app::ModalKind::LayerTranslator);
        match preload {
            Some(path) => Task::done(Message::LayerTranslatorLoaded(path)),
            None => Task::none(),
        }
    }

    /// Read or write the mapping list as plain `from -> to` lines.
    ///
    /// A drawing standards file is where AutoCAD keeps these, but writing them
    /// there would mean inventing a place inside the DWG for something no other
    /// application reads back. A small text file beside the drawing carries the
    /// same information without touching the drawing's own structure.
    pub(in crate::app) fn layer_translator_mappings_file(&mut self, path: &std::path::Path, save: bool) {
        use crate::modules::draw::layers::laytrans::Mapping;
        if save {
            let Some(state) = self.layer_translator.as_ref() else {
                return;
            };
            let body: String = state
                .mappings
                .iter()
                .map(|m| format!("{} -> {}\n", m.from, m.to))
                .collect();
            match std::fs::write(path, body) {
                Ok(()) => self.command_line.push_output(
                    crate::tf!("LAYTRANS: saved {n} mapping(s).", n = state.mappings.len())
                        .as_ref(),
                ),
                Err(why) => self.command_line.push_error(
                    crate::tf!("LAYTRANS: could not save — {why}.", why = why).as_ref(),
                ),
            }
            return;
        }
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(why) => {
                self.command_line.push_error(
                    crate::tf!("LAYTRANS: could not read — {why}.", why = why).as_ref(),
                );
                return;
            }
        };
        let parsed: Vec<Mapping> = text
            .lines()
            .filter_map(|line| {
                let (from, to) = line.split_once("->")?;
                let (from, to) = (from.trim(), to.trim());
                (!from.is_empty() && !to.is_empty()).then(|| Mapping {
                    from: from.to_string(),
                    to: to.to_string(),
                })
            })
            .collect();
        let count = parsed.len();
        if let Some(state) = self.layer_translator.as_mut() {
            state.mappings = parsed;
        }
        self.command_line.push_output(
            crate::tf!("LAYTRANS: loaded {count} mapping(s).", count = count).as_ref(),
        );
    }

    /// Write what the last translation did beside the drawing.
    pub(in crate::app) fn write_layer_translation_log(&mut self, i: usize) {
        let Some(report) = self.last_layer_translation.as_ref() else {
            return;
        };
        let base = self.tabs[i]
            .current_path
            .clone()
            .unwrap_or_else(|| std::path::PathBuf::from(&self.tabs[i].tab_title));
        let path = base.with_extension("laytrans.log");
        match std::fs::write(&path, report.to_log()) {
            Ok(()) => self
                .command_line
                .push_output(crate::tf!("LAYTRANS: log written to {}.", path.display()).as_ref()),
            Err(why) => self.command_line.push_error(
                crate::tf!("LAYTRANS: could not write log — {why}.", why = why).as_ref(),
            ),
        }
    }

    /// Apply a translation's result: mark the drawing, refresh the panel and
    /// say what moved. Shared by the command and the dialog so both report the
    /// same way.
    pub(in crate::app) fn finish_layer_translation(
        &mut self,
        i: usize,
        report: crate::modules::draw::layers::laytrans::Report,
    ) -> Task<Message> {
        let layers = report.translated.len();
        let objects = report.objects();
        self.tabs[i].dirty = true;
        self.refresh_layer_panel();
        self.refresh_properties();
        for (layer, reason) in &report.skipped {
            self.command_line.push_info(
                crate::tf!(
                    "LAYTRANS: skipped \"{layer}\" — {reason}.",
                    layer = layer,
                    reason = reason
                )
                .as_ref(),
            );
        }
        self.command_line.push_output(
            crate::tf!(
                "LAYTRANS: translated {layers} layer(s), {objects} object(s).",
                layers = layers,
                objects = objects
            )
            .as_ref(),
        );
        self.last_layer_translation = Some(report);
        Task::none()
    }
}

impl OpenCADStudio {
    /// COPYTOLAYER once its objects are selected. Locked-layer objects are
    /// skipped and reported by the shared filter. Dimensions and annotative
    /// objects are skipped with a report: their copies need their own block or
    /// annotation records, which the command's copies do not make.
    pub(in crate::app) fn start_copy_to_layer(&mut self, i: usize, mut handles: Vec<codec::Handle>) {
        self.retain_unlocked_targets(i, &mut handles);
        if handles.is_empty() {
            self.command_line
                .push_info(crate::t!("No editable objects selected.").as_ref());
            return;
        }
        let mut copies = Vec::with_capacity(handles.len());
        let mut copied = Vec::with_capacity(handles.len());
        let mut skipped = 0usize;
        for handle in &handles {
            let scene = &mut self.tabs[i].scene;
            let Some(source) = scene.document.get_entity(*handle).cloned() else {
                continue;
            };
            let annotative = !crate::scene::annotative::annotation_scale_handles_for_entity(
                &scene.document,
                *handle,
            )
            .is_empty();
            if matches!(source, codec::EntityType::Dimension(_)) || annotative {
                skipped += 1;
                continue;
            }
            copies.push(copy_for_placement(&mut scene.document, source));
            copied.push(*handle);
        }
        if skipped > 0 {
            self.command_line.push_info(
                crate::tf!(
                    "COPYTOLAYER skipped {skipped} dimension or annotative object(s): COPYTOLAYER does not copy them yet.", skipped = skipped
                )
                .as_ref(),
            );
        }
        if copies.is_empty() {
            self.command_line
                .push_error(crate::t!("COPYTOLAYER: no object can be copied.").as_ref());
            return;
        }
        let document = &self.tabs[i].scene.document;
        let layers: Vec<String> = document.layers.iter().map(|layer| layer.name.clone()).collect();
        let current_layer = document.header.current_layer_name.clone();
        let wires = self.tabs[i].scene.wire_models_for(&copied);
        let cmd = CopyToLayerCommand::new(copies, wires, layers, current_layer);
        self.command_line.push_info(&cmd.prompt());
        self.tabs[i].active_cmd = Some(Box::new(cmd));
    }
}

/// A copy of `source` ready to be committed as a new object. The sub-object
/// handles of an INSERT's attributes and a 3D polyline's vertices are fresh,
/// and the top-level and owner handles are cleared, as the clipboard paste does.
fn copy_for_placement(doc: &mut codec::CadDocument, mut source: codec::EntityType) -> codec::EntityType {
    match &mut source {
        codec::EntityType::Insert(ins) => {
            for att in ins.attributes.iter_mut() {
                att.common.handle = doc.allocate_handle();
            }
        }
        codec::EntityType::Polyline3D(p) => {
            for v in p.vertices.iter_mut() {
                v.handle = doc.allocate_handle();
            }
        }
        _ => {}
    }
    source.common_mut().handle = codec::Handle::NULL;
    source.common_mut().owner_handle = codec::Handle::NULL;
    source
}

/// COPYTOLAYER's prompts after the selection, as AutoCAD runs them: the
/// destination layer, the report of the copies, then the base point (or
/// Displacement) and second point that move them. The copies are committed
/// when the command ends, so the whole run is one undo step.
pub struct CopyToLayerCommand {
    copies: Vec<codec::EntityType>,
    /// Wires of the copied objects, moved along for the preview.
    wires: Vec<WireModel>,
    /// The layer names of the drawing, for the destination check.
    layers: Vec<String>,
    /// The current layer: the default destination.
    current_layer: String,
    step: CopyToLayerStep,
}

#[derive(Clone, Copy)]
enum CopyToLayerStep {
    /// The destination layer name, `?` or `=`.
    Layer,
    /// The base point, Displacement or eXit.
    Base,
    /// The second point, given the base point.
    Second(DVec3),
    /// The displacement vector.
    Displacement,
}

impl CopyToLayerCommand {
    pub fn new(
        copies: Vec<codec::EntityType>,
        wires: Vec<WireModel>,
        layers: Vec<String>,
        current_layer: String,
    ) -> Self {
        Self {
            copies,
            wires,
            layers,
            current_layer,
            step: CopyToLayerStep::Layer,
        }
    }

    /// The drawing's layer with this name, matched without regard to case.
    fn layer_named(&self, name: &str) -> Option<String> {
        self.layers
            .iter()
            .find(|layer| layer.eq_ignore_ascii_case(name))
            .cloned()
    }

    /// Places the copies on `layer`, reports them, and asks for the base point.
    fn place_on(&mut self, layer: String) -> CmdResult {
        for copy in &mut self.copies {
            copy.common_mut().layer = layer.clone();
        }
        let note = format!(
            "{} object(s) copied and placed on layer \"{layer}\".",
            self.copies.len()
        );
        self.step = CopyToLayerStep::Base;
        CmdResult::Noted {
            result: Box::new(CmdResult::NeedPoint),
            note,
        }
    }

    /// Ends the command with the copies moved by `delta`, or left where they
    /// were placed when there is none.
    fn finish(&mut self, delta: Option<DVec3>) -> CmdResult {
        let mut copies = std::mem::take(&mut self.copies);
        if let Some(delta) = delta {
            for copy in &mut copies {
                crate::scene::view::dispatch::apply_transform(copy, &EntityTransform::Translate(delta));
            }
        }
        CmdResult::CommitEntitiesAndExit(copies)
    }
}

impl CadCommand for CopyToLayerCommand {
    fn name(&self) -> &'static str {
        "COPYTOLAYER"
    }

    fn prompt(&self) -> String {
        match self.step {
            CopyToLayerStep::Layer => format!(
                "Specify the destination layer name or [?/= (select object)] <{}>:",
                self.current_layer
            ),
            CopyToLayerStep::Base => "Specify base point or [Displacement/eXit] <eXit>:".to_string(),
            CopyToLayerStep::Second(_) => {
                "Specify second point or <use first point as displacement>:".to_string()
            }
            CopyToLayerStep::Displacement => "Specify displacement:".to_string(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            CopyToLayerStep::Base => vec![
                CmdOption::new("Displacement", "D"),
                CmdOption::enter("eXit"),
            ],
            CopyToLayerStep::Second(_) => vec![CmdOption::enter("Use first point as displacement")],
            CopyToLayerStep::Layer | CopyToLayerStep::Displacement => Vec::new(),
        }
    }

    fn wants_text_input(&self) -> bool {
        matches!(self.step, CopyToLayerStep::Layer | CopyToLayerStep::Base)
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            // A layer name may hold spaces, so it is typed in full.
            CopyToLayerStep::Layer => InputKind::FreeText,
            _ => InputKind::Point,
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        matches!(self.step, CopyToLayerStep::Base)
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let typed = text.trim();
        match self.step {
            CopyToLayerStep::Layer => {
                if typed.is_empty() {
                    return Some(self.on_enter());
                }
                if typed == "?" {
                    let mut names = self.layers.clone();
                    names.sort_unstable_by_key(|name| name.to_uppercase());
                    return Some(CmdResult::Noted {
                        result: Box::new(CmdResult::NeedPoint),
                        note: format!("Layers: {}", names.join(", ")),
                    });
                }
                if typed == "=" {
                    return Some(CmdResult::ReportError(
                        "COPYTOLAYER: = (select object) is not available yet. Type the layer name.".to_string(),
                    ));
                }
                Some(match self.layer_named(typed) {
                    Some(layer) => self.place_on(layer),
                    None => CmdResult::ReportError(format!("Layer \"{typed}\" does not exist.")),
                })
            }
            CopyToLayerStep::Base => match typed.to_uppercase().as_str() {
                "D" | "DISPLACEMENT" => {
                    self.step = CopyToLayerStep::Displacement;
                    Some(CmdResult::NeedPoint)
                }
                "X" | "EXIT" => Some(self.finish(None)),
                _ => None,
            },
            CopyToLayerStep::Second(_) | CopyToLayerStep::Displacement => None,
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            CopyToLayerStep::Layer => CmdResult::NeedPoint,
            CopyToLayerStep::Base => {
                self.step = CopyToLayerStep::Second(pt);
                CmdResult::NeedPoint
            }
            CopyToLayerStep::Second(base) => self.finish(Some(pt - base)),
            CopyToLayerStep::Displacement => self.finish(Some(pt)),
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            CopyToLayerStep::Layer => {
                let layer = self.current_layer.clone();
                self.place_on(layer)
            }
            CopyToLayerStep::Base | CopyToLayerStep::Displacement => self.finish(None),
            // Enter at the second point uses the base point as the displacement.
            CopyToLayerStep::Second(base) => self.finish(Some(base)),
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        match self.step {
            CopyToLayerStep::Layer => CmdResult::Cancel,
            // The copies are already reported as placed, so Escape keeps them.
            _ => self.finish(None),
        }
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        let CopyToLayerStep::Second(base) = self.step else {
            return Vec::new();
        };
        let delta = pt - base;
        let mut out: Vec<WireModel> = self
            .wires
            .iter()
            .map(|wire| wire.translated(delta))
            .collect();
        out.push(WireModel::solid_f64(
            "rubber_band".into(),
            vec![base.to_array(), pt.to_array()],
            WireModel::PREVIEW,
            false,
        ));
        out
    }

    fn preserve_commit_layer(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::app::test_outcome::reply_ok;
    use crate::app::{Message, OpenCADStudio};
    use codec::EntityType;
    use crate::command::StepInput;
    use crate::app::test_outcome::succeeds;

    /// A drawing with Walls (on, holds the selected line), Doors (on) and
    /// Hidden (already off before any isolation).
    fn app_with_three_layers() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        for name in ["Walls", "Doors", "Hidden"] {
            reply_ok(&app.automation_op(&format!(r#"{{"op":"run","cmd":"LAYER NEW {name}"}}"#)));
        }
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .document
            .layers
            .get_mut("Hidden")
            .expect("Hidden layer")
            .turn_off();
        let mut line = codec::entities::Line::new();
        line.common.layer = "Walls".to_string();
        let handle = app.tabs[i].scene.add_entity(EntityType::Line(line));
        app.tabs[i].scene.select_entity(handle, true);
        app
    }

    fn is_off(app: &OpenCADStudio, name: &str) -> bool {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .document
            .layers
            .get(name)
            .expect("layer exists")
            .is_off()
    }

    fn run(app: &mut OpenCADStudio, cmd: &str) {
        let line = serde_json::json!({ "op": "run", "cmd": cmd }).to_string();
        reply_ok(&app.automation_op(&line));
    }

    fn isolate_off(app: &mut OpenCADStudio) {
        let i = app.active_tab;
        let handles = app.tabs[i].scene.selected.iter().copied().collect();
        app.tabs[i].scene.deselect_all();
        run(app, "LAYISO");
        for input in [
            StepInput::Text("Settings".into()),
            StepInput::Text("Off".into()),
            StepInput::SelectionComplete(handles),
            StepInput::Enter,
        ] {
            succeeds(app, |a| a.feed_command(input));
        }
    }

    #[test]
    fn layuniso_puts_back_each_layers_own_state_from_before_layiso() {
        let mut app = app_with_three_layers();
        isolate_off(&mut app);
        assert!(!is_off(&app, "Walls"), "the selected layer stays on");
        assert!(is_off(&app, "Doors"), "LAYISO turns the other layers off");

        run(&mut app, "LAYUNISO");
        assert!(!is_off(&app, "Walls"));
        assert!(!is_off(&app, "Doors"), "Doors was on before LAYISO, so it comes back on");
        assert!(
            is_off(&app, "Hidden"),
            "Hidden was off before LAYISO, so LAYUNISO must not turn it on"
        );
    }

    #[test]
    fn layuniso_is_one_undo_step() {
        let mut app = app_with_three_layers();
        isolate_off(&mut app);
        run(&mut app, "LAYUNISO");

        let _ = app.update(Message::Undo);
        assert!(is_off(&app, "Doors"), "one undo returns to the isolated drawing");
        assert!(!is_off(&app, "Walls"));

        let _ = app.update(Message::Undo);
        assert!(!is_off(&app, "Doors"), "a second undo returns to the LAYISO before state");
    }

    #[test]
    fn layuniso_says_so_when_nothing_is_isolated() {
        let mut app = app_with_three_layers();
        run(&mut app, "LAYUNISO");

        assert!(!is_off(&app, "Doors"), "nothing changes when nothing is isolated");
        assert!(is_off(&app, "Hidden"));
        let last = app.command_line.history.last().map(|entry| entry.text.clone());
        assert!(
            last.as_deref().is_some_and(|text| text.contains("nothing is isolated")),
            "LAYUNISO must say nothing is isolated, got {last:?}"
        );
    }
}

impl OpenCADStudio {
    /// LAYCUR's change: each object takes the current layer, as one undo step.
    /// Locked-layer objects are skipped and reported by the shared filter. The
    /// message is AutoCAD's: "One object changed to layer X (the current layer)."
    /// for one object, and `N objects changed to layer "X" (the current layer).`
    /// for more (both as AutoCAD 2027 printed them headless).
    pub(in crate::app) fn change_objects_to_current_layer(&mut self, i: usize, mut handles: Vec<codec::Handle>) {
        self.retain_unlocked_targets(i, &mut handles);
        if handles.is_empty() {
            self.command_line
                .push_info(crate::t!("No editable objects selected.").as_ref());
            return;
        }
        let layer = self.tabs[i].scene.document.header.current_layer_name.clone();
        self.push_undo_snapshot(i, "LAYCUR");
        for handle in &handles {
            if let Some(entity) = self.tabs[i].scene.document.get_entity_mut(*handle) {
                entity.common_mut().layer = layer.clone();
            }
        }
        self.invalidate_property_targets(i, &handles);
        self.tabs[i].dirty = true;
        self.sync_ribbon_layers();
        let count = handles.len();
        let line = if count == 1 {
            format!("One object changed to layer {layer} (the current layer).")
        } else {
            format!("{count} objects changed to layer \"{layer}\" (the current layer).")
        };
        self.command_line.push_output(&line);
    }
}

#[cfg(test)]
mod copytolayer_tests {
    use crate::app::test_outcome::{refused, reply_ok, succeeds};
    use crate::app::OpenCADStudio;
    use crate::command::StepInput;
    use codec::entities::Line;
    use codec::types::Vector3;
    use codec::{EntityType, Handle};
    use glam::DVec3;

    /// A drawing with two layers, Walls and Doors, and no objects.
    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        for name in ["Walls", "Doors"] {
            reply_ok(&app.automation_op(&format!(r#"{{"op":"run","cmd":"LAYER NEW {name}"}}"#)));
        }
        app
    }

    /// A horizontal line on Walls at height `y`, selected when `selected` is set.
    fn add_wall_line(app: &mut OpenCADStudio, from: f64, to: f64, y: f64, selected: bool) -> Handle {
        let i = app.active_tab;
        let mut line = Line::from_points(Vector3::new(from, y, 0.0), Vector3::new(to, y, 0.0));
        line.common.layer = "Walls".to_string();
        let handle = app.tabs[i].scene.add_entity(EntityType::Line(line));
        if selected {
            app.tabs[i].scene.select_entity(handle, false);
        }
        handle
    }

    /// The (start x, end x) of each line on `layer`.
    fn lines_on(app: &OpenCADStudio, layer: &str) -> Vec<(f64, f64)> {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .document
            .entities()
            .filter(|e| e.common().layer == layer)
            .filter_map(|e| match e {
                EntityType::Line(line) => Some((line.start.x, line.end.x)),
                _ => None,
            })
            .collect()
    }

    /// Two selected Walls lines with COPYTOLAYER started on them.
    fn started_on_two_lines(app: &mut OpenCADStudio) {
        add_wall_line(app, 0.0, 10.0, 0.0, true);
        add_wall_line(app, 0.0, 10.0, 5.0, true);
        succeeds(app, |a| a.run_command_line("COPYTOLAYER"));
    }

    fn prompt_of(app: &OpenCADStudio) -> String {
        app.tabs[app.active_tab]
            .active_cmd
            .as_ref()
            .map(|c| c.prompt())
            .unwrap_or_default()
    }

    #[test]
    fn copytolayer_places_copies_on_the_named_layer_and_moves_them_as_one_step() {
        let mut app = fresh_app();
        let i = app.active_tab;
        started_on_two_lines(&mut app);
        assert_eq!(
            prompt_of(&app),
            "Specify the destination layer name or [?/= (select object)] <0>:"
        );

        succeeds(&mut app, |a| a.feed_command(StepInput::Text("doors".into())));
        let history = app.command_line.history_plain_text();
        assert!(history.contains("2 object(s) copied and placed on layer \"Doors\"."), "{history}");
        assert_eq!(prompt_of(&app), "Specify base point or [Displacement/eXit] <eXit>:");

        app.finish_pending_history(i);
        let undo_before = app.tabs[i].history.undo_stack.len();
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(5.0, 0.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(12.0, 0.0, 0.0))));
        app.finish_pending_history(i);

        assert!(app.tabs[i].active_cmd.is_none(), "the second point ends the command");
        let mut doors = lines_on(&app, "Doors");
        doors.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(doors, vec![(7.0, 17.0), (7.0, 17.0)], "copies moved by the base-to-second vector");
        assert_eq!(lines_on(&app, "Walls").len(), 2, "the originals stay on Walls");
        assert!(lines_on(&app, "Walls").iter().all(|line| *line == (0.0, 10.0)));
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1, "one undo step");
    }

    #[test]
    fn copytolayer_enter_at_the_base_point_leaves_the_copies_in_place() {
        let mut app = fresh_app();
        let i = app.active_tab;
        started_on_two_lines(&mut app);
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("Doors".into())));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("X".into())));
        assert!(app.tabs[i].active_cmd.is_none());
        assert_eq!(lines_on(&app, "Doors").len(), 2);
        assert!(lines_on(&app, "Doors").iter().all(|line| *line == (0.0, 10.0)));
    }

    #[test]
    fn copytolayer_refuses_an_unknown_layer_and_copies_nothing() {
        let mut app = fresh_app();
        let i = app.active_tab;
        started_on_two_lines(&mut app);
        let before = app.tabs[i].scene.document.entities().count();
        refused(&mut app, "Layer \"Nowhere\" does not exist.", |a| a.feed_command(StepInput::Text("Nowhere".into())));
        let history = app.command_line.history_plain_text();
        assert!(history.contains("Layer \"Nowhere\" does not exist."), "{history}");
        assert!(app.tabs[i].active_cmd.is_some(), "the prompt stays up for another name");
        succeeds(&mut app, |a| a.feed_command(StepInput::Escape));
        assert!(app.tabs[i].active_cmd.is_none());
        assert_eq!(app.tabs[i].scene.document.entities().count(), before, "nothing copied");
        assert!(lines_on(&app, "Doors").is_empty());
    }

    #[test]
    fn copytolayer_enter_at_the_layer_prompt_uses_the_current_layer() {
        let mut app = fresh_app();
        let i = app.active_tab;
        started_on_two_lines(&mut app);
        succeeds(&mut app, |a| a.feed_command(StepInput::Text(String::new())));
        let history = app.command_line.history_plain_text();
        assert!(history.contains("2 object(s) copied and placed on layer \"0\"."), "{history}");
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("X".into())));
        assert_eq!(lines_on(&app, "0").len(), 2, "the copies land on the current layer 0");
        assert_eq!(lines_on(&app, "Walls").len(), 2, "the originals stay on Walls");
        assert!(app.tabs[i].active_cmd.is_none());
    }

    #[test]
    fn copytolayer_escape_at_the_layer_prompt_copies_nothing() {
        let mut app = fresh_app();
        let i = app.active_tab;
        started_on_two_lines(&mut app);
        succeeds(&mut app, |a| a.feed_command(StepInput::Escape));
        assert!(app.tabs[i].active_cmd.is_none());
        assert_eq!(app.tabs[i].scene.document.entities().count(), 2);
    }

    #[test]
    fn the_dash_form_runs_copytolayer_and_asks_for_the_layer() {
        let mut app = fresh_app();
        let i = app.active_tab;
        add_wall_line(&mut app, 0.0, 10.0, 0.0, true);
        succeeds(&mut app, |a| a.run_command_line("-COPYTOLAYER"));
        assert!(prompt_of(&app).starts_with("Specify the destination layer name"), "{}", prompt_of(&app));
        let history = app.command_line.history_plain_text();
        assert!(!history.contains("Unknown command"), "{history}");
        assert!(app.tabs[i].active_cmd.is_some());
    }

    #[test]
    fn copytolayer_with_only_locked_objects_says_nothing_is_selected() {
        let mut app = fresh_app();
        let i = app.active_tab;
        add_wall_line(&mut app, 0.0, 10.0, 0.0, true);
        app.tabs[i].scene.document.layers.get_mut("Walls").expect("Walls").lock();
        succeeds(&mut app, |a| a.run_command_line("COPYTOLAYER"));
        assert!(app.tabs[i].active_cmd.is_none());
        let history = app.command_line.history_plain_text();
        assert!(history.contains("No editable objects selected."), "{history}");
        assert_eq!(app.tabs[i].scene.document.entities().count(), 1, "nothing copied");
    }
}
