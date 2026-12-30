use super::*;
use crate::command::{CadCommand, CmdResult, InputKind};
use glam::DVec3;

const RECOVER_PROMPT: &str = "RECOVER  Enter the name of the drawing to recover:";

/// The bare RECOVER prompt, as AutoCAD asks for the file to recover. The typed
/// name runs `RECOVER <name>`, the inline form (Q1-009).
pub(super) struct RecoverCommand;

impl CadCommand for RecoverCommand {
    fn name(&self) -> &'static str {
        "RECOVER"
    }

    fn prompt(&self) -> String {
        RECOVER_PROMPT.to_string()
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    /// A drawing name may hold spaces, so the whole line is the name.
    fn input_kind(&self) -> InputKind {
        InputKind::FreeText
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let name = text.trim();
        if name.is_empty() {
            return Some(CmdResult::Cancel);
        }
        Some(CmdResult::Dispatch(format!("RECOVER {name}")))
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

impl OpenCADStudio {
    pub(super) fn dispatch_fileops(&mut self, cmd: &str, i: usize) -> Option<Task<Message>> {
        match cmd {
            // QNEW starts from the default template (Options > Files); NEW
            // asks which template to start from (#1635).
            "QNEW" => return Some(Task::done(Message::TabNew)),
            // NEW <template> starts from that template without the dialog (CD1-010).
            cmd if cmd.starts_with("NEW ") => {
                let template = PathBuf::from(cmd["NEW ".len()..].trim().trim_matches('"'));
                return Some(Task::done(Message::NewFromTemplate(Some(template))));
            }
            "NEW" => {
                return Some(Task::perform(
                    async {
                        crate::sys::file_dialog()
                            .set_title(crate::t!("Select Template").as_ref())
                            .add_filter(
                                crate::t!("Drawing Template (*.dwt)").as_ref(),
                                &["dwt", "DWT", "dwg", "DWG", "dxf", "DXF"],
                            )
                            .pick_file()
                            .await
                            .map(|handle| crate::sys::handle_path(&handle))
                    },
                    Message::NewFromTemplate,
                ));
            }
            "OPEN" => return Some(Task::done(Message::OpenFile)),
            // OPEN <path> opens that drawing without the file dialog (CD1-010).
            cmd if cmd.starts_with("OPEN ") => {
                let path = PathBuf::from(cmd["OPEN ".len()..].trim().trim_matches('"'));
                return Some(match std::fs::metadata(&path) {
                    Ok(meta) => Task::done(Message::OpenPathPicked(Some((path, meta.len())))),
                    Err(err) => {
                        self.command_line.push_error(
                            crate::tf!("OPEN: cannot open \"{}\": {}", path.display(), err).as_ref(),
                        );
                        Task::none()
                    }
                });
            }
            "SAVE" | "QSAVE" => return Some(Task::done(Message::SaveFile)),
            // SAVEALL — write every open drawing that already has a file path.
            // Tabs without a path (never saved) are skipped with a note.
            "SAVEALL" => {
                if self.read_only {
                    self.command_line
                        .push_error(crate::t!("Read-only session (--read-only): saving is disabled.").as_ref());
                    return Some(Task::none());
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let mut saved = 0usize;
                    let mut skipped = 0usize;
                    for t in 0..self.tabs.len() {
                        if self.tabs[t].is_start {
                            continue;
                        }
                        if let Some(path) = self.tabs[t].current_path.clone() {
                            if self
                                .active_save_jobs
                                .contains_key(&self.tabs[t].id)
                            {
                                self.command_line.push_info(crate::tf!(
                                    "SAVEALL: {} already has a save running",
                                    path.display()
                                ).as_ref());
                                skipped += 1;
                                continue;
                            }
                            match self.save_tab_synchronously_protected(
                                t,
                                path.clone(),
                                false,
                            ) {
                                Ok(()) => {
                                    saved += 1;
                                }
                                Err(e) => self.command_line.push_error(
                                    crate::tf!(
                                        "SAVEALL: {} failed: {e}",
                                        path.display(); e = e
                                    )
                                    .as_ref(),
                                ),
                            }
                        } else {
                            skipped += 1;
                        }
                    }
                    self.command_line.push_output(crate::tf!(
                        "SAVEALL: saved {saved} drawing(s){}.",
                        if skipped > 0 {
                            crate::tf!("; {skipped} need SAVEAS (no file path yet)", skipped = skipped).into_owned()
                        } else {
                            String::new()
                        }; saved = saved
                    ).as_ref());
                }
                #[cfg(target_arch = "wasm32")]
                {
                    self.command_line
                        .push_info(crate::t!("SAVEALL: save each tab individually in the web build.").as_ref());
                }
                return Some(Task::none());
            }
            "SAVEAS" => return Some(Task::done(Message::SaveAs)),
            // SAVEAS <name> has no inline form yet: the Save As dialog names the file
            // and its format. Said plainly, rather than read as an unknown command (CD1-010).
            cmd if cmd.starts_with("SAVEAS ") => {
                self.command_line.push_error(
                    crate::t!("SAVEAS <name> is not available at the command line: type SAVEAS alone to name the file in the Save As dialog.")
                        .as_ref(),
                );
                return Some(Task::none());
            }
            // Typed UNDO asks for a count (AutoCAD's prompt); Ctrl+Z and the
            // Undo button take the shortcut arm in `shortcuts.rs`, one at a time.
            "UNDO" => return Some(self.start_undo_prompt(i)),
            "MREDO" => return Some(self.start_redo_prompt(i)),
            cmd if cmd.starts_with("UNDO ") => {
                return Some(self.undo_inline(i, &cmd["UNDO ".len()..]));
            }
            cmd if cmd.starts_with("MREDO ") => {
                return Some(self.redo_inline(i, &cmd["MREDO ".len()..]));
            }
            "REDO" => return Some(Task::done(Message::Redo)),
            // OOPS — restore the objects removed by the most recent ERASE,
            // without undoing any work done since.
            "OOPS" => {
                if self.tabs[i].oops_cache.is_empty() {
                    let erased_elsewhere = self
                        .tabs
                        .iter()
                        .enumerate()
                        .any(|(other, tab)| other != i && !tab.oops_cache.is_empty());
                    if erased_elsewhere {
                        self.command_line.push_info(
                            crate::t!(
                                "OOPS: the last ERASE was in another drawing — nothing to restore here."
                            )
                            .as_ref(),
                        );
                    } else {
                        self.command_line.push_info(crate::t!("OOPS: nothing to restore.").as_ref());
                    }
                } else {
                    let restored = std::mem::take(&mut self.tabs[i].oops_cache);
                    let groups = std::mem::take(&mut self.tabs[i].oops_groups);
                    let objects = std::mem::take(&mut self.tabs[i].oops_objects);
                    let pending = self.begin_undo(i, "OOPS", restored.len(), true);
                    self.tabs[i].scene.restore_object_images(objects);
                    let restored = self.tabs[i].scene.restore_erased_entities(restored);
                    self.tabs[i]
                        .scene
                        .reattach_group_members(&groups, &restored);
                    let n = restored.len();
                    self.tabs[i].dirty = true;
                    self.refresh_properties();
                    if let Some(pending) = pending {
                        self.commit_undo_delta(i, pending);
                    }
                    self.command_line
                        .push_output(crate::tf!("OOPS: restored {n} object(s).", n = n).as_ref());
                }
            }
            "CLEAR" | "CLR" => return Some(Task::done(Message::ClearScene)),
            // Visual-style commands. OCS renders either a wireframe or a shaded
            // view; the named styles map onto the closest of the two and the
            // chosen style is reported so the mapping is explicit. (`SOLID` is
            // intentionally NOT a visual-style verb — it is the 2D filled-polygon
            // draw command; the shaded ribbon button drives `SetWireframe`.)
            // One interactive picker behind every verb that asks for a style,
            // offering exactly what the render-mode widget offers. (#621)
            "VS" | "VSCURRENT" | "SHADEMODE" | "VISUALSTYLES" => {
                use crate::command::KeywordCommand;
                use crate::modules::view::visual_style;
                let c = KeywordCommand::new(
                    "VSCURRENT",
                    visual_style::keyword_prompt(),
                    visual_style::keyword_choices(),
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            // A style by name: `VSCURRENT FLAT`, and what the picker dispatches.
            cmd if cmd.starts_with("VSCURRENT ")
                || cmd.starts_with("SHADEMODE ")
                || cmd.starts_with("VS ") =>
            {
                use crate::modules::view::visual_style;
                let style = cmd.split_whitespace().nth(1).unwrap_or("");
                let Some(mode) = visual_style::mode_for_keyword(style) else {
                    self.command_line
                        .push_error(crate::t!(visual_style::keyword_prompt()).as_ref());
                    return Some(Task::none());
                };
                let label = crate::t!(visual_style::label_for(mode));
                self.command_line
                    .push_output(crate::tf!("Visual style: {label}.", label = label).as_ref());
                return Some(Task::done(Message::SetRenderMode(mode)));
            }
            // CLOSE — close the active drawing tab (with the unsaved-changes
            // prompt the tab-close handler already runs).
            "CLOSE" => {
                return Some(match self.tabs.get(self.active_tab) {
                    Some(tab) => Task::done(Message::TabClose(tab.id)),
                    None => Task::none(),
                });
            }

            // ARCHIVE / ETRANSMIT — package the drawing and every external file it
            // references (xrefs, the xrefs they nest, raster images, underlays, point
            // clouds) into a sibling "<name>_archive" folder. An open drawing with
            // unsaved edits is saved first, so the package holds what is on screen.
            "ARCHIVE" | "ETRANSMIT" => {
                use std::path::PathBuf;
                if let Some(src) = self.tabs[i].current_path.clone() {
                    if self.tabs[i].dirty {
                        if self.read_only {
                            self.command_line.push_error(&format!(
                                "{cmd}: the drawing has unsaved changes and this session is read-only; nothing was packaged."
                            ));
                            return Some(Task::none());
                        }
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            if self.active_save_jobs.contains_key(&self.tabs[i].id) {
                                self.command_line.push_error(&format!(
                                    "{cmd}: a save of {} is still running; nothing was packaged.",
                                    src.display()
                                ));
                                return Some(Task::none());
                            }
                            // The same save SAVEALL runs. A failed save packages nothing.
                            if let Err(error) =
                                self.save_tab_synchronously_protected(i, src.clone(), false)
                            {
                                self.command_line.push_error(&format!(
                                    "{cmd}: saving {} failed ({}); nothing was packaged.",
                                    src.display(),
                                    error.message
                                ));
                                return Some(Task::none());
                            }
                            self.command_line.push_output(&format!(
                                "{cmd}: saved {} first, because it had unsaved changes.",
                                src.display()
                            ));
                        }
                        #[cfg(target_arch = "wasm32")]
                        {
                            self.command_line.push_error(&format!(
                                "{cmd}: the drawing has unsaved changes; save it first, then package it."
                            ));
                            return Some(Task::none());
                        }
                    }
                    let stem = src
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "drawing".into());
                    let parent = src
                        .parent()
                        .map(|p| p.to_path_buf())
                        .unwrap_or_else(|| PathBuf::from("."));
                    let folder = parent.join(format!("{stem}_archive"));
                    match std::fs::create_dir_all(&folder) {
                        Ok(()) => {
                            let (references, missing) =
                                transmittal_references(&self.tabs[i].scene.document, &parent);
                            let mut packed = std::collections::HashMap::new();
                            let mut names: Vec<String> = Vec::new();
                            let mut problems: Vec<String> = Vec::new();
                            for file in std::iter::once(src.clone()).chain(references) {
                                match pack_transmittal_file(&file, &folder, &mut packed) {
                                    Ok(true) => names.push(
                                        file.file_name()
                                            .map(|name| name.to_string_lossy().into_owned())
                                            .unwrap_or_default(),
                                    ),
                                    Ok(false) => {}
                                    Err(error) => problems.push(error),
                                }
                            }
                            for problem in problems {
                                self.command_line.push_error(&format!("{cmd}: {problem}"));
                            }
                            for name in &missing {
                                self.command_line
                                    .push_error(&format!("{cmd}: missing, not included: {name}"));
                            }
                            self.command_line.push_output(
                                crate::tf!(
                                    "{cmd}: packaged {} file(s) into {}",
                                    names.len(),
                                    folder.display(); cmd = cmd
                                )
                                .as_ref(),
                            );
                            if !names.is_empty() {
                                self.command_line
                                    .push_info(&format!("{cmd}: packaged: {}", names.join(", ")));
                            }
                            // AutoCAD's transmittal also packs fonts, linetype files and plot
                            // style tables; TYREX does not pack them yet, so the report says so.
                            self.command_line.push_info(&format!(
                                "{cmd}: not included: fonts, linetype (LIN) files, plot style tables (CTB/STB)."
                            ));
                        }
                        Err(e) => self.command_line.push_error(
                            crate::tf!("{cmd}: cannot create folder ({e}).", cmd = cmd, e = e)
                                .as_ref(),
                        ),
                    }
                } else {
                    self.command_line
                        .push_error(crate::t!("ARCHIVE: save the drawing first (it has no file path yet).").as_ref());
                }
            }

            // A bare RECOVER asks for the drawing, as AutoCAD does.
            "RECOVER" => {
                self.command_line.push_info(RECOVER_PROMPT);
                self.tabs[i].active_cmd = Some(Box::new(RecoverCommand));
                return Some(Task::none());
            }
            // RECOVER <name> reads the drawing tolerantly at once: records it cannot read
            // are dropped and counted, and the rest opens as an unsaved tab (Q1-009).
            cmd if cmd.starts_with("RECOVER ") => {
                let path = PathBuf::from(cmd["RECOVER ".len()..].trim().trim_matches('"'));
                return Some(match std::fs::metadata(&path) {
                    Ok(meta) => Task::done(Message::RecoverPathPicked(Some((path, meta.len())))),
                    Err(err) => {
                        self.command_line.push_error(
                            crate::tf!("RECOVER: cannot open \"{}\": {}", path.display(), err).as_ref(),
                        );
                        Task::none()
                    }
                });
            }

            "EXIT" | "QUIT" => {
                // Funnel through the OS close path so the unsaved-changes
                // dialog runs before `iced::exit()`. Falls back to a hard
                // exit if there's no main window registered yet.
                if let Some(id) = self.main_window {
                    return Some(Task::done(Message::WindowCloseRequested(id)));
                }
                return Some(self.exit_app());
            }

            // ── Frame-budget HUD (Phase 5.3) ───────────────────────────────
            // Toggle the per-rebuild wire-tessellation readout overlay.
            "PERF" => {
                self.perf_hud = !self.perf_hud;
                crate::perf::set_ui_enabled(self.perf_hud);
                self.command_line.push_info(crate::t!(if self.perf_hud {
                    "PERF panel on — tracing render and interaction costs"
                } else {
                    "PERF panel off"
                }).as_ref());
                return Some(Task::none());
            }

            // ── Background color ───────────────────────────────────────────
            // Usage:  BACKGROUND <r> <g> <b>      (0–255 each)
            //         BACKGROUND DEFAULT|BLACK|DARKGRAY|GRAY|LIGHTGRAY|WHITE  (preset)
            //         BACKGROUND DEFAULT          (restore the app default, rgb 33,40,48)
            // The chosen colour is also stored as the persisted default
            // (`default_bg_color` / `default_paper_bg_color`) so it survives
            // restarts and applies to new drawings (#188).
            // Bare BACKGROUND enters an interactive prompt for the colour, so
            // the command works both as a one-shot (`BACKGROUND BLACK`) and as a
            // type-then-choose flow (`BACKGROUND` ⏎, then `BLACK`). The prompt
            // delegates back to the inline handler below via `Dispatch`.
            "BACKGROUND" => {
                use crate::command::ValuePromptCommand;
                let c = ValuePromptCommand::new(
                    "BACKGROUND",
                    "BACKGROUND  colour [Theme/Classic/Default/Black/DarkGray/Gray/LightGray/White] or R G B (0–255):",
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("BACKGROUND ") => {
                let args = cmd.split_whitespace().skip(1).collect::<Vec<_>>();
                let is_paper = self.tabs[i].scene.current_layout != "Model";
                let first_arg = args.first().map(|s| s.to_uppercase()).unwrap_or_default();
                if first_arg == "THEME" || first_arg == "AUTO" {
                    self.model_space.mode = crate::app::config::ModelSpaceMode::MatchTheme;
                    self.sync_model_space_theme(true);
                    self.persist_settings_if_changed();
                    self.command_line
                        .push_output(crate::t!("Model space background set to Match Theme.").as_ref());
                } else if first_arg == "CLASSIC" {
                    self.model_space.mode = crate::app::config::ModelSpaceMode::ClassicDark;
                    self.sync_model_space_theme(true);
                    self.persist_settings_if_changed();
                    self.command_line
                        .push_output(crate::t!("Model space background set to Classic CAD Dark.").as_ref());
                } else if first_arg == "DEFAULT" || first_arg == "RESET" {
                    if is_paper {
                        self.model_space.custom_paper_bg = None;
                        self.paper_bg_input.clear();
                    } else {
                        self.model_space.mode = crate::app::config::ModelSpaceMode::MatchTheme;
                        self.model_space.custom_bg = None;
                        self.model_bg_input.clear();
                    }
                    self.sync_model_space_theme(true);
                    self.persist_settings_if_changed();
                    self.command_line
                        .push_output(crate::t!("Background reset to default.").as_ref());
                } else if first_arg == "DESK" {
                    let sub_args = &args[1..];
                    let sub_first = sub_args.first().map(|s| s.to_uppercase()).unwrap_or_default();
                    if sub_first == "DEFAULT" || sub_first == "RESET" {
                        self.model_space.custom_desk_bg = None;
                        self.sync_model_space_theme(false);
                        self.persist_settings_if_changed();
                        self.command_line
                            .push_output(crate::t!("Paper desk surround background reset to default.").as_ref());
                    } else if let Some(rgba) = parse_background_color(sub_args) {
                        let [r, g, b, _] = rgba;
                        let rgb = [(r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8];
                        self.model_space.custom_desk_bg = Some(rgb);
                        self.sync_model_space_theme(false);
                        self.persist_settings_if_changed();
                        self.command_line.push_output(crate::tf!(
                            "Desk surround background: rgb({}, {}, {})",
                            rgb[0],
                            rgb[1],
                            rgb[2]
                        ).as_ref());
                    } else {
                        self.command_line.push_info(crate::t!("Usage: BACKGROUND DESK <r> <g> <b> | DEFAULT").as_ref());
                    }
                } else if let Some(rgba) = parse_background_color(&args) {
                    let [r, g, b, _] = rgba;
                    let rgb = [(r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8];
                    if is_paper {
                        self.model_space.custom_paper_bg = Some(rgb);
                        self.paper_bg_input = crate::app::config::rgb_to_hex(rgb);
                    } else {
                        self.model_space.mode = crate::app::config::ModelSpaceMode::Custom;
                        self.model_space.custom_bg = Some(rgb);
                        self.model_bg_input = crate::app::config::rgb_to_hex(rgb);
                    }
                    self.sync_model_space_theme(true);
                    self.persist_settings_if_changed();
                    self.command_line.push_output(crate::tf!(
                        "Background: rgb({}, {}, {})",
                        rgb[0],
                        rgb[1],
                        rgb[2]
                    ).as_ref());
                } else {
                    self.command_line.push_info(
                        crate::t!("Usage: BACKGROUND <r> <g> <b> (0–255) | THEME|CLASSIC|DEFAULT|DESK|BLACK|DARKGRAY|GRAY|LIGHTGRAY|WHITE").as_ref(),
                    );
                }
            }
            // ORTHO asks for its mode; F8 toggles the orthogonal cursor constraint
            // (run_action). Camera projection is a separate concern: PARALLEL /
            // PERSP, driven by the Projection ribbon group.
            "ORTHO" => return Some(self.start_ortho_prompt()),
            // ORTHO ON | OFF, the typed mode the bare word toggles.
            cmd if cmd.starts_with("ORTHO ") => {
                let args = &cmd["ORTHO ".len()..];
                return Some(self.ortho_command(args));
            }
            "PARALLEL" => return Some(Task::done(Message::SetProjection(true))),
            "PERSP" => return Some(Task::done(Message::SetProjection(false))),
            "LAYERS" => return Some(Task::done(Message::ToggleLayers)),

            // SCRIPT <path> — run a command script: each non-comment
            // line is fed through the same command path the `--script` startup
            // flag uses. Blank rows submit Enter to the active command.
            "SCRIPT" | "SCR" => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    return Some(Task::perform(
                        async move {
                            crate::sys::file_dialog()
                                .add_filter("Script files (*.scr)", &["scr"])
                                .pick_file()
                                .await
                                .map(|h| crate::sys::handle_path(&h))
                        },
                        |path| match path {
                            Some(p) => Message::Command(format!("SCRIPT \"{}\"", p.display())),
                            None => Message::Noop,
                        },
                    ));
                }
                #[cfg(target_arch = "wasm32")]
                {
                    use crate::command::ValuePromptCommand;
                    let c = ValuePromptCommand::new("SCRIPT", "SCRIPT  path to the .scr file:");
                    self.command_line.push_info(&c.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(c));
                }
            }
            cmd if cmd.starts_with("SCRIPT ") || cmd.starts_with("SCR ") => {
                let path = cmd.split_once(' ').map(|(_, r)| r.trim().to_string());
                match path {
                    Some(p) if !p.is_empty() => {
                        let clean_path = p.trim().trim_matches(|c| c == '"' || c == '\'');
                        match std::fs::read_to_string(clean_path) {
                            Ok(text) => {
                                let cmds: Vec<Task<Message>> = text
                                    .lines()
                                    .map(str::trim)
                                    .filter(|l| !l.starts_with('#') && !l.starts_with(';'))
                                    .map(|l| Task::done(Message::ScriptLine(l.to_string())))
                                    .collect();
                                self.command_line.push_output(
                                    crate::tf!(
                                        "SCRIPT: running {} command(s) from {clean_path}.",
                                        cmds.len(); clean_path = clean_path
                                    )
                                    .as_ref(),
                                );
                                return Some(Task::batch(cmds));
                            }
                            Err(e) => {
                                self.command_line.push_error(
                                    crate::tf!(
                                        "SCRIPT: cannot read {clean_path}: {e}",
                                        clean_path = clean_path,
                                        e = e
                                    )
                                    .as_ref(),
                                );
                            }
                        }
                    }
                    _ => {
                        self.command_line
                            .push_info(crate::t!("Usage: SCRIPT <path to .scr file>").as_ref());
                    }
                }
            }

            _ => return None,
        }
        Some(self.finish_dispatch(cmd))
    }
}

/// The external files a drawing needs, found the way the XREF manager finds them:
/// its raster images, underlays and point clouds, the xrefs it names and the xrefs
/// those nest, and the same kinds of file referenced by each of those drawings.
/// Returns the files found and the references that could not be found.
fn transmittal_references(
    doc: &codec::CadDocument,
    base: &std::path::Path,
) -> (Vec<std::path::PathBuf>, Vec<String>) {
    use crate::io::xref_model::{RefKind, RefStatus};
    use std::path::PathBuf;
    let unloaded = std::collections::HashSet::default();
    let mut found: Vec<PathBuf> = Vec::new();
    let mut found_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut missing: Vec<String> = Vec::new();
    // Drawings whose own references are still to be read.
    let mut drawings: Vec<PathBuf> = Vec::new();
    let mut read: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut take_rows = |rows: Vec<crate::io::xref_model::ReferenceEntry>,
                         drawings: &mut Vec<PathBuf>| {
        for row in rows {
            if row.status == RefStatus::Unreferenced {
                continue;
            }
            match row.found_at {
                Some(path) => {
                    let path = PathBuf::from(path);
                    let key = crate::io::xref_model::normalize_lexical(&path.to_string_lossy());
                    if found_keys.insert(key) {
                        if row.kind == RefKind::DwgXref {
                            drawings.push(path.clone());
                        }
                        found.push(path);
                    }
                }
                None if !row.saved_path.trim().is_empty() && !missing.contains(&row.saved_path) => {
                    missing.push(row.saved_path);
                }
                None => {}
            }
        }
    };
    // Packing walks every nested reference now, so each list is read here, on this
    // thread, before its rows are taken (the walk already loads each drawing).
    take_rows(
        crate::io::xref::collect_entries_settled(
            doc,
            base,
            &unloaded,
            &std::collections::HashMap::new(),
        ),
        &mut drawings,
    );
    while let Some(drawing) = drawings.pop() {
        if !read.insert(crate::io::xref_model::normalize_lexical(
            &drawing.to_string_lossy(),
        )) {
            continue;
        }
        // A drawing that cannot be read is listed as Failed by its parent's row; its
        // own images and underlays are then unknown and not packed.
        let Ok(nested) = crate::io::load_file(&drawing) else {
            continue;
        };
        let dir = drawing.parent().unwrap_or(base).to_path_buf();
        take_rows(
            crate::io::xref::collect_entries_settled(
                &nested,
                &dir,
                &unloaded,
                &std::collections::HashMap::new(),
            ),
            &mut drawings,
        );
    }
    (found, missing)
}

/// Copy one referenced file into the transmittal folder under its own name.
/// `Ok(true)` when it was copied, `Ok(false)` when this same file is already in
/// the folder. A different file that has the same name is refused, never
/// overwritten.
fn pack_transmittal_file(
    source: &std::path::Path,
    folder: &std::path::Path,
    packed: &mut std::collections::HashMap<std::ffi::OsString, String>,
) -> Result<bool, String> {
    let Some(name) = source.file_name() else {
        return Ok(false);
    };
    let key = crate::io::xref_model::normalize_lexical(&source.to_string_lossy());
    if let Some(first) = packed.get(name) {
        if *first == key {
            return Ok(false);
        }
        return Err(format!(
            "{} is not packed: another file named {} is already in the package",
            source.display(),
            name.to_string_lossy()
        ));
    }
    std::fs::copy(source, folder.join(name))
        .map_err(|error| format!("cannot copy {} ({error}).", source.display()))?;
    packed.insert(name.to_os_string(), key);
    Ok(true)
}

/// Parse the argument list of the `BACKGROUND` command into an `[r,g,b,a]`
/// colour (channels 0.0–1.0, `a` always 1.0). Accepts:
///   * three whitespace-separated 0–255 values: `255 255 255`
///   * a named preset: WHITE / BLACK / GRAY|GREY / DARKGRAY|DARKGREY / LTGRAY
/// Returns `None` if the arguments don't match either form.
fn parse_background_color(args: &[&str]) -> Option<[f32; 4]> {
    let to_rgba = |[r, g, b]: [u8; 3]| [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0];
    // Single token: a named preset or comma-separated "r,g,b".
    if args.len() == 1 {
        let text = args[0].trim();
        let parts: Vec<&str> = text.split(',').collect();
        if parts.len() == 3 {
            if let (Ok(r), Ok(g), Ok(b)) = (
                parts[0].trim().parse::<u8>(),
                parts[1].trim().parse::<u8>(),
                parts[2].trim().parse::<u8>(),
            ) {
                return Some(to_rgba([r, g, b]));
            }
        }
        let preset = match text.to_ascii_uppercase().as_str() {
            "WHITE" => [255, 255, 255],
            "BLACK" => [0, 0, 0],
            "GRAY" | "GREY" => [128, 128, 128],
            "DARKGRAY" | "DARKGREY" | "DKGRAY" => [64, 64, 64],
            "LTGRAY" | "LIGHTGRAY" | "LIGHTGREY" => [192, 192, 192],
            _ => return None,
        };
        return Some(to_rgba(preset));
    }
    // Three separate tokens: `r g b`.
    if args.len() >= 3 {
        let r = args[0].parse::<u8>().ok()?;
        let g = args[1].parse::<u8>().ok()?;
        let b = args[2].parse::<u8>().ok()?;
        return Some(to_rgba([r, g, b]));
    }
    None
}

#[cfg(test)]
mod tests {
    use crate::app::test_outcome::{refused, succeeds};
    use crate::app::{Message, OpenCADStudio};

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    #[test]
    fn multiline_script_draws_line() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let before_count = app.tabs[i].scene.document.entities().count();

        // Feed standard multi-line CAD script sequence
        let _ = app.update(Message::ScriptLine("LINE".into()));
        assert!(app.tabs[i].active_cmd.is_some(), "LINE command should be active");

        let _ = app.update(Message::ScriptLine("0,0".into()));
        assert!(app.tabs[i].active_cmd.is_some(), "LINE command should stay active after first point");

        let _ = app.update(Message::ScriptLine("10,10".into()));
        let _ = app.update(Message::ScriptLine("".into())); // Enter to finish

        let after_count = app.tabs[i].scene.document.entities().count();
        assert_eq!(after_count, before_count + 1, "Line entity should have been created");
        assert!(app.tabs[i].active_cmd.is_none(), "LINE command should be finished");
    }

    #[test]
    fn single_line_script_still_works() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let before_count = app.tabs[i].scene.document.entities().count();

        let _ = app.update(Message::ScriptLine("CIRCLE 5,5 2".into()));

        let after_count = app.tabs[i].scene.document.entities().count();
        assert_eq!(after_count, before_count + 1, "Circle entity should have been created");
        assert!(app.tabs[i].active_cmd.is_none(), "CIRCLE command should be finished");
    }

    #[test]
    fn command_name_prefixes_are_stripped() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let before_count = app.tabs[i].scene.document.entities().count();

        let _ = app.update(Message::ScriptLine("_CIRCLE 10,10 3".into()));

        let after_count = app.tabs[i].scene.document.entities().count();
        assert_eq!(after_count, before_count + 1, "_CIRCLE should resolve to CIRCLE and create entity");
    }

    #[test]
    fn test_script_scr_draws_all_entities() {
        let mut app = fresh_app();
        let i = app.active_tab;
        const SCRIPT: &str = r#"
_LINE
0,0
100,0
100,100
0,100
C

_LINE
0,0
100,100

_LINE
0,100
100,0

CIRCLE
50,50
35

CIRCLE 50,50 15

ZOOM EXTENTS
"#;
        for line in SCRIPT.lines().map(str::trim).filter(|l| !l.starts_with('#') && !l.starts_with(';')) {
            let _ = app.update(Message::ScriptLine(line.to_string()));
        }
        // 4 square edges + 2 diagonal lines + 2 circles = 8 entities
        assert_eq!(app.tabs[i].scene.document.entities().count(), 8);
    }

    #[test]
    fn blank_line_repeats_last_command_when_idle() {
        let mut app = fresh_app();
        let i = app.active_tab;

        // Blank line before any command does nothing and does not panic
        let _ = app.update(Message::ScriptLine("".into()));
        assert!(app.tabs[i].active_cmd.is_none());

        // 1. Draw a line
        let _ = app.update(Message::ScriptLine("LINE".into()));
        let _ = app.update(Message::ScriptLine("0,0".into()));
        let _ = app.update(Message::ScriptLine("10,10".into()));
        let _ = app.update(Message::ScriptLine("".into())); // finishes LINE
        assert_eq!(app.tabs[i].scene.document.entities().count(), 1);
        assert!(app.tabs[i].active_cmd.is_none());

        // 2. Blank line when idle repeats LINE
        let _ = app.update(Message::ScriptLine("".into()));
        assert!(app.tabs[i].active_cmd.is_some(), "Blank line should repeat LINE");
        let _ = app.update(Message::ScriptLine("20,20".into()));
        let _ = app.update(Message::ScriptLine("30,30".into()));
        let _ = app.update(Message::ScriptLine("".into())); // finishes second LINE
        assert_eq!(app.tabs[i].scene.document.entities().count(), 2);
        assert!(app.tabs[i].active_cmd.is_none());

        // 3. Single-line command repeat
        let _ = app.update(Message::ScriptLine("CIRCLE 5,5 2".into()));
        assert_eq!(app.tabs[i].scene.document.entities().count(), 3);
        assert!(app.tabs[i].active_cmd.is_none());

        // Blank line repeats CIRCLE
        let _ = app.update(Message::ScriptLine("".into()));
        assert!(app.tabs[i].active_cmd.is_some(), "Blank line should repeat CIRCLE");
        let _ = app.update(Message::ScriptLine("15,15".into()));
        let _ = app.update(Message::ScriptLine("3".into()));
        assert_eq!(app.tabs[i].scene.document.entities().count(), 4);
        assert!(app.tabs[i].active_cmd.is_none());
    }

    /// OOPS restores what the last ERASE removed in the drawing that ERASE ran
    /// in. Each drawing keeps its own erase history, so OOPS in another drawing
    /// says where the erase was and restores nothing.
    #[test]
    fn oops_restores_only_into_the_drawing_the_erase_happened_in() {
        let mut app = fresh_app();
        let first = app.active_tab;
        let line = codec::EntityType::Line(codec::entities::Line::from_points(
            codec::types::Vector3::new(0.0, 0.0, 0.0),
            codec::types::Vector3::new(10.0, 0.0, 0.0),
        ));
        let handle = app.tabs[first].scene.add_entity(line);
        app.tabs[first].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("ERASE"));
        assert!(app.tabs[first].scene.document.get_entity(handle).is_none());

        app.push_test_document();
        let other = app.tabs.len() - 1;
        app.active_tab = other;
        succeeds(&mut app, |a| a.run_command_line("OOPS"));
        assert!(
            app.tabs[other].scene.document.get_entity(handle).is_none(),
            "OOPS in another drawing restores nothing"
        );
        assert!(
            app.command_line.history_plain_text().contains("another drawing"),
            "OOPS says the last ERASE was in another drawing"
        );

        app.active_tab = first;
        succeeds(&mut app, |a| a.run_command_line("OOPS"));
        assert!(
            app.tabs[first].scene.document.get_entity(handle).is_some(),
            "OOPS in the drawing of the ERASE restores the line"
        );
    }

    /// A drawing file in `dir` holding `doc`, written the way a save writes it.
    fn write_drawing(path: &std::path::Path, doc: &codec::CadDocument) {
        let bytes = crate::io::save_to_bytes(doc, "dwg", codec::DxfVersion::AC1032).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// A drawing whose block `name` is an xref of `path`.
    fn drawing_referencing(name: &str, path: &std::path::Path) -> codec::CadDocument {
        let mut doc = codec::CadDocument::new();
        let mut br = codec::tables::BlockRecord::new(name);
        br.flags.is_xref = true;
        br.xref_path = path.to_string_lossy().into_owned();
        doc.block_records.add(br).unwrap();
        doc
    }

    fn one_line() -> codec::EntityType {
        codec::EntityType::Line(codec::entities::Line::from_points(
            codec::types::Vector3::ZERO,
            codec::types::Vector3::new(5.0, 0.0, 0.0),
        ))
    }

    /// PA2-006: ETRANSMIT saves the open drawing first, as SAVEALL does, and the
    /// package holds the saved edits.
    #[test]
    fn etransmit_saves_unsaved_edits_and_packages_the_saved_drawing() {
        let dir = crate::test_temp::TempPath::new("etransmit_dirty");
        std::fs::create_dir_all(&dir).unwrap();
        let drawing = dir.join("plan.dwg");
        write_drawing(&drawing, &codec::CadDocument::new());

        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i].current_path = Some(drawing.to_path_buf());
        app.tabs[i].scene.add_entity(one_line());
        app.tabs[i].dirty = true;

        succeeds(&mut app, |a| a.run_command_line("ETRANSMIT"));

        let packaged = dir.join("plan_archive").join("plan.dwg");
        let reopened = crate::io::load_file(&packaged).expect("the package holds the drawing");
        assert_eq!(
            reopened.entities().count(),
            1,
            "the package has the unsaved line"
        );
        let on_disk = crate::io::load_file(&drawing).expect("the drawing was saved");
        assert_eq!(
            on_disk.entities().count(),
            1,
            "the saved drawing has the line"
        );
        let log = app.command_line.history_plain_text();
        assert!(
            log.contains("saved"),
            "ETRANSMIT says it saved first: {log}"
        );
        assert!(!app.tabs[i].dirty, "the saved drawing is no longer dirty");
    }

    /// PA2-006: when the drawing has unsaved edits and cannot be saved (here a
    /// read-only session), nothing is packaged and the command says why.
    #[test]
    fn etransmit_packages_nothing_when_the_drawing_cannot_be_saved() {
        let dir = crate::test_temp::TempPath::new("etransmit_refused");
        std::fs::create_dir_all(&dir).unwrap();
        let drawing = dir.join("plan.dwg");
        write_drawing(&drawing, &codec::CadDocument::new());

        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i].current_path = Some(drawing.to_path_buf());
        app.tabs[i].scene.add_entity(one_line());
        app.tabs[i].dirty = true;
        app.read_only = true;

        refused(&mut app, "ETRANSMIT: the drawing has unsaved changes and this session is read-only; nothing was packaged.", |a| a.run_command_line("ETRANSMIT"));

        assert!(
            !dir.join("plan_archive").exists(),
            "no package folder is created when the save is refused"
        );
        assert!(
            app.command_line
                .history_plain_text()
                .contains("nothing was packaged"),
            "{}",
            app.command_line.history_plain_text()
        );
    }

    /// PA2-007: an xref nested in an xref is packed with the drawing that names it.
    #[test]
    fn etransmit_packs_a_nested_xref_and_its_xref() {
        let dir = crate::test_temp::TempPath::new("etransmit_nested");
        std::fs::create_dir_all(&dir).unwrap();
        let inner = dir.join("inner.dwg");
        let mid = dir.join("mid.dwg");
        let host = dir.join("host.dwg");
        let mut inner_doc = codec::CadDocument::new();
        inner_doc.add_entity(one_line()).unwrap();
        write_drawing(&inner, &inner_doc);
        write_drawing(&mid, &drawing_referencing("INNER", &inner));
        write_drawing(&host, &drawing_referencing("MID", &mid));

        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i].current_path = Some(host.to_path_buf());
        app.tabs[i].scene.document = drawing_referencing("MID", &mid);
        app.tabs[i].scene.document.version = codec::DxfVersion::AC1032;

        succeeds(&mut app, |a| a.run_command_line("ETRANSMIT"));

        let folder = dir.join("host_archive");
        for name in ["host.dwg", "mid.dwg", "inner.dwg"] {
            assert!(folder.join(name).exists(), "{name} is in the package");
        }
    }

    /// PA2-007: a PDF underlay the drawing names is packed with it.
    #[test]
    fn etransmit_packs_an_underlay_file() {
        let dir = crate::test_temp::TempPath::new("etransmit_underlay");
        std::fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join("sheet.pdf");
        std::fs::write(&pdf, b"%PDF-1.4 sheet").unwrap();
        let drawing = dir.join("plan.dwg");

        let mut doc = codec::CadDocument::new();
        let definition = doc.allocate_handle();
        let mut def = codec::entities::UnderlayDefinition::new(codec::entities::UnderlayType::Pdf);
        def.file_path = pdf.to_string_lossy().into_owned();
        doc.objects.insert(
            definition,
            codec::objects::ObjectType::UnderlayDefinition(def),
        );
        let mut underlay = codec::entities::Underlay::new(codec::entities::UnderlayType::Pdf);
        underlay.definition_handle = definition;
        doc.add_entity(codec::EntityType::Underlay(underlay))
            .unwrap();
        write_drawing(&drawing, &doc);

        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i].current_path = Some(drawing.to_path_buf());
        app.tabs[i].scene.document = doc;

        succeeds(&mut app, |a| a.run_command_line("ETRANSMIT"));

        assert!(
            dir.join("plan_archive").join("sheet.pdf").exists(),
            "the underlay file is in the package: {}",
            app.command_line.history_plain_text()
        );
    }
}
