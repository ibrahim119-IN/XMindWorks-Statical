//! REFEDIT on an attached DWG xref. REFCLOSE Save writes the working set into the
//! xref's own file, in the file's version and in the file's coordinates (the inverse
//! of the reference placement), then reloads the xref from it. A refusal keeps the
//! session open and writes nothing. Discard writes nothing; it is the block's Discard.

use crate::app::OpenCADStudio;
use crate::io::edit_lock::FileFingerprint;
use crate::io::xref_model::{RefKind, RefStatus};
use codec::{EntityType, Handle};
use std::path::{Path, PathBuf};

impl OpenCADStudio {
    /// Whether tab `i`'s open session edits an attached xref.
    pub(super) fn refedit_session_is_xref(&self, i: usize) -> bool {
        let Some(session) = self.tabs[i].refedit_session.as_ref() else {
            return false;
        };
        self.tabs[i]
            .scene
            .document
            .block_records
            .get(&session.block_name)
            .is_some_and(|record| record.flags.is_xref)
    }

    /// Reports a refusal and keeps the session open.
    fn refedit_xref_refusal(&mut self, message: String) {
        self.command_line.push_error(message.as_ref());
    }

    /// REFCLOSE Save for an xref session: writes the file and reloads the xref.
    pub(super) fn refedit_save_xref(&mut self, i: usize) {
        let Some(session) = self.tabs[i].refedit_session.clone() else {
            return;
        };
        let xref = session.block_name.clone();
        let Some(base_dir) = self.tabs[i]
            .current_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
        else {
            return self.refedit_xref_refusal(
                crate::t!("REFCLOSE: save the drawing first to resolve the xref path.")
                    .into_owned(),
            );
        };
        let entries = crate::io::xref::collect_entries_with_prev(
            &self.tabs[i].scene.document,
            &base_dir,
            self.tabs[i].xref_unloaded.as_set(),
            &self.tabs[i].xref_stat_cache.0,
        );
        let Some(entry) = entries.into_iter().find(|e| {
            e.kind == RefKind::DwgXref
                && e.parent_key.is_none()
                && e.name.eq_ignore_ascii_case(&xref)
        }) else {
            return self.refedit_xref_refusal(
                crate::tf!(
                    "REFCLOSE: {xref} is not an attached xref of this drawing.",
                    xref = xref
                )
                .into_owned(),
            );
        };
        let key = entry.key;
        let file_name = entry.name.clone();
        if entry.status != RefStatus::Loaded {
            return self.refedit_xref_refusal(
                crate::tf!(
                    "REFCLOSE: {file_name} is not loaded; reload it first.",
                    file_name = file_name
                )
                .into_owned(),
            );
        }
        let Some(path) = entry.found_at.clone().map(PathBuf::from) else {
            return self.refedit_xref_refusal(
                crate::tf!(
                    "REFCLOSE: {file_name} cannot be found at {}.",
                    entry.saved_path;
                    file_name = file_name
                )
                .into_owned(),
            );
        };
        let path_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| file_name.clone());
        match std::fs::metadata(&path) {
            Ok(metadata) if metadata.permissions().readonly() => {
                return self.refedit_xref_refusal(
                    crate::tf!(
                        "REFCLOSE: {path_name} is read-only. The edit stays open; make the file writable and save again, or Discard.",
                        path_name = path_name
                    )
                    .into_owned(),
                );
            }
            Ok(_) => {}
            Err(error) => {
                return self.refedit_xref_refusal(
                    crate::tf!(
                        "REFCLOSE: {path_name} cannot be read: {error}.",
                        path_name = path_name,
                        error = error
                    )
                    .into_owned(),
                );
            }
        }
        // The file must still be the one the xref was loaded from.
        let loaded = self.tabs[i].xref_stat_cache.0.get(&key).copied();
        if let (Some(modified), Some(loaded)) = (entry.modified, loaded) {
            if modified != loaded {
                return self.refedit_xref_refusal(
                    crate::tf!(
                        "REFCLOSE: {path_name} changed on disk since it was loaded. Reload it with XREF Reload, then save again. The edit stays open.",
                        path_name = path_name
                    )
                    .into_owned(),
                );
            }
        }

        let space = self.tabs[i].scene.current_layout_block_handle_pub();
        let working = session.working_objects(&self.tabs[i].scene.document, space);
        if !working.outside.is_empty() {
            let count = working.outside.len();
            return self.refedit_xref_refusal(
                crate::tf!(
                    "REFCLOSE: {count} object(s) of {xref} are outside the working set, and Save would drop them from the file. Add them with REFSET Add, or Discard.",
                    count = count,
                    xref = xref
                )
                .into_owned(),
            );
        }

        // The file as it is now: the copies the session made must match its objects one
        // for one, or Save would drop what the drawing never loaded.
        let fingerprint = match FileFingerprint::capture_whole(&path) {
            Ok(fingerprint) => fingerprint,
            Err(error) => {
                return self.refedit_xref_refusal(
                    crate::tf!(
                        "REFCLOSE: {path_name} cannot be read: {error}.",
                        path_name = path_name,
                        error = error
                    )
                    .into_owned(),
                );
            }
        };
        let mut file = match crate::io::load_file(&path) {
            Ok(file) => file,
            Err(error) => {
                return self.refedit_xref_refusal(
                    crate::tf!(
                        "REFCLOSE: {path_name} cannot be read: {error}.",
                        path_name = path_name,
                        error = error
                    )
                    .into_owned(),
                );
            }
        };
        let file_space = file.header.model_space_block_handle;
        let file_objects: Vec<Handle> = file
            .entities()
            .filter(|entity| entity.common().owner_handle == file_space)
            .map(|entity| entity.common().handle)
            .collect();
        if file_objects.len() != session.temp_handles.len() {
            let count = file_objects.len();
            return self.refedit_xref_refusal(
                crate::tf!(
                    "REFCLOSE: {path_name} holds {count} object(s) this drawing did not load, so Save would drop them. The edit stays open.",
                    path_name = path_name,
                    count = count
                )
                .into_owned(),
            );
        }

        // The working set in the file's names and coordinates.
        let mut replacements = Vec::with_capacity(working.in_set.len());
        for handle in &working.in_set {
            let Some(mut entity) = self.tabs[i].scene.document.get_entity(*handle).cloned() else {
                continue;
            };
            crate::modules::draw::modify::refedit::apply_insert_inverse_transform(
                &mut entity,
                &session,
            );
            let mut entity =
                crate::modules::draw::modify::explode::normalize_entity_for_block(entity);
            if let Some(name) =
                crate::io::xref::map_entity_symbols_to_file(&mut entity, &xref, &file)
            {
                return self.refedit_xref_refusal(
                    crate::tf!(
                        "REFCLOSE: {path_name} has no {name}, and Save would drop the object that uses it. Use a name the file holds, or Discard. The edit stays open.",
                        path_name = path_name,
                        name = name
                    )
                    .into_owned(),
                );
            }
            entity.common_mut().handle = Handle::NULL;
            entity.common_mut().owner_handle = file_space;
            replacements.push(entity);
        }

        // Replace the file's model space with the working set, then write it through
        // the save path SAVE uses, in the file's own version.
        for handle in &file_objects {
            file.remove_entity(*handle);
        }
        if let Some(record) = file
            .block_records
            .iter_mut()
            .find(|record| record.handle == file_space)
        {
            record.entity_handles.retain(|h| !file_objects.contains(h));
        }
        for entity in replacements {
            if let Err(error) = file.add_entity(entity) {
                return self.refedit_xref_refusal(
                    crate::tf!(
                        "REFCLOSE: {path_name} could not take an object: {error}.",
                        path_name = path_name,
                        error = error
                    )
                    .into_owned(),
                );
            }
        }
        let version = crate::io::save_version(file.version, crate::io::is_dwg_path(&path));
        let notices = match crate::io::save_owned_as_version_atomic(
            file,
            &path,
            version,
            false,
            Some(fingerprint),
            None,
        ) {
            Ok(notices) => notices,
            Err(error) => {
                return self.refedit_xref_refusal(
                    crate::tf!(
                        "REFCLOSE: {path_name} could not be saved: {error}. The edit stays open.",
                        path_name = path_name,
                        error = error
                    )
                    .into_owned(),
                );
            }
        };

        // The file is written: the session ends, the working objects leave the drawing,
        // and the xref is reloaded from the file.
        let Some(session) = self.tabs[i].refedit_session.take() else {
            return;
        };
        self.tabs[i].scene.set_refedit_keep(None);
        self.tabs[i]
            .scene
            .set_refedit_locked(rustc_hash::FxHashSet::default());
        self.tabs[i].scene.deselect_all();
        self.tabs[i].scene.erase_entities(&working.in_set);
        let mut keys = rustc_hash::FxHashSet::default();
        keys.insert(session.br_handle);
        let (infos, _dropped) = crate::io::xref::resolve_xrefs_for_keys(
            &mut self.tabs[i].scene.document,
            &base_dir,
            &keys,
        );
        for info in &infos {
            for diagnostic in &info.diagnostics {
                self.command_line.push_error(diagnostic.as_ref());
            }
        }
        let fresh = crate::io::xref::collect_entries_with_prev(
            &self.tabs[i].scene.document,
            &base_dir,
            self.tabs[i].xref_unloaded.as_set(),
            &self.tabs[i].xref_stat_cache.0,
        );
        if let Some(modified) = fresh.iter().find(|e| e.key == key).and_then(|e| e.modified) {
            self.tabs[i].xref_stat_cache.insert(key, modified);
        }

        // Added objects are the working objects the session made or took in; a copy
        // that came back unchanged is not added.
        let added = working
            .in_set
            .iter()
            .filter(|handle| !session.temp_handles.contains(handle))
            .count();
        let instances = self.tabs[i]
            .scene
            .document
            .entities()
            .filter(
                |entity| matches!(entity, EntityType::Insert(insert) if insert.block_name == xref),
            )
            .count();
        self.command_line
            .push_output(crate::t!("Regenerating model.").as_ref());
        if added == 1 {
            self.command_line
                .push_output(crate::tf!("1 object added to {xref}", xref = xref).as_ref());
        } else {
            self.command_line.push_output(
                crate::tf!(
                    "{added} objects added to {xref}",
                    added = added,
                    xref = xref
                )
                .as_ref(),
            );
        }
        if instances == 1 {
            self.command_line
                .push_output(crate::t!("1 xref instance updated").as_ref());
        } else {
            self.command_line.push_output(
                crate::tf!("{instances} xref instances updated", instances = instances).as_ref(),
            );
        }
        self.command_line
            .push_output(crate::tf!("{xref} redefined and reloaded.", xref = xref).as_ref());
        for notice in &notices {
            self.command_line.push_output(notice.as_ref());
        }

        self.tabs[i].dirty = true;
        self.tabs[i].scene.rebuild_derived_caches();
        if session.owns_undo_group || session.array_group {
            self.end_undo_group(i);
        }
        // Undo cannot restore the file, so it does not go back past this save. A pending
        // snapshot is finished first, so it sits below the floor, not above it.
        self.finish_pending_history(i);
        self.tabs[i].history.xref_floor = self.tabs[i].history.undo_stack.len();
    }
}
