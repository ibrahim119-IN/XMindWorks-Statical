use super::{Message, OpenCADStudio};
use crate::command::CadCommand;
use crate::scene::Scene;
use iced::Task;
use std::path::PathBuf;

mod attdef;
mod field;
mod count;
mod blocks;
mod xref_attach;
mod refedit_xref;
pub(crate) mod dash_dimstyle;
mod dash_forms;
mod dash_osnap;
mod dash_plot;
mod dash_units;
mod dash_xbind;
mod paste_special;
mod dim;
pub(crate) mod display;
mod draw;
mod fileops;
mod audit;
mod undo_prompt;
pub(crate) mod inquiry;
mod layerprops;
mod layers;
pub(crate) mod pdf_import;
mod point_cloud;
mod pc_colormap;
mod pc_extract;
mod pdf_underlay;
mod pdf_dialogs;
pub(crate) mod sheet_set;
mod xclip;
mod blockvars;
mod fontvars;
mod plotvars;
mod structure;
mod structure_export;
mod styleprops;
mod view;

// `DrawOrderRefCommand` lives in the `view` family file but is referenced by
// path (`commands::DrawOrderRefCommand`) from `update.rs`, so re-export it at
// the module root to keep that path valid.
pub(crate) use view::DrawOrderCommand;

impl OpenCADStudio {
    fn settle_client_input_for_command_start(&mut self) {
        let displaced_client = self.control.get_point.is_some() || self.control.user_select.is_some();
        self.resolve_get_point(None);
        self.resolve_user_select(false);
        if displaced_client {
            // This draft belonged to the canceled client, not the new prompt.
            self.command_line.input.clear();
            self.command_line.autocomplete_cursor = None;
            self.command_line.cancel_history_navigation();
        }
    }

    /// First `"{prefix}{n}"` (n ≥ 1) not already used by a block record in the
    /// active drawing. Used to auto-name a paste-as-block definition.
    pub(super) fn unique_block_name(&self, prefix: &str) -> String {
        let i = self.active_tab;
        let mut n = 1;
        loop {
            let name = format!("{prefix}{n}");
            if self.tabs[i]
                .scene
                .document
                .block_records
                .get(&name)
                .is_none()
            {
                return name;
            }
            n += 1;
        }
    }

    /// Per-command start state every new command begins from — also used by
    /// entry points that install a command without going through dispatch
    /// (the block palette), so they don't inherit the previous command's last
    /// point, snaps or dynamic-input values. (#1525)
    pub(in crate::app) fn reset_command_start_state(&mut self, i: usize) {
        // Direct installers (including palette click/drop) share the same
        // handover as dispatch: settle the old client before a command owns input.
        self.settle_client_input_for_command_start();
        // A new command owns Enter; an earlier system-variable value prompt
        // must not intercept its point input. Transparent aids bypass this.
        self.pending_setvar = None;
        self.command_line.reset_draft_history();
        // A command parked behind a transparent zoom / MTP goes with it.
        self.clear_suspended_command_chain(i);
        // Starting any command leaves interactive navigation modes (their own
        // command arms below re-enable the selected one).
        self.tabs[i].pan_mode = false;
        self.tabs[i].orbit_mode = false;
        self.tabs[i].zoom_dynamic_mode = false;
        // Reset the last committed point so the first click of the new command
        // is not constrained by ortho/polar relative to a previous command's endpoint.
        self.last_point = None;
        self.snap_cycle = None;
        self.tabs[i].point_angle_override = None;
        self.tabs[i].dyn_coord_relative_explicit = false;
        self.tabs[i].point_preview = None;
        // A new command collects its own points, so the previous command's
        // accepted snaps must not leak into it.
        self.clear_accepted_snaps();
        // Starting a command restarts the right-click cycle, so its first
        // right-click acts as Enter rather than opening the context menu.
        self.tabs[i]
            .scene
            .selection
            .borrow_mut()
            .input.right_click_entered = false;
        // A fresh command starts at the polar/cartesian default — clear
        // any `,`-driven reshape and locked dynamic-input values from a
        // previous command. Otherwise a bare Enter on the first point prompt
        // can commit that stale coordinate instead of accepting the command's
        // default (LIMITS then compares an unintended lower-left point with
        // the displayed default upper-right).
        self.dyn_user_reshaped = false;
        self.dyn_coord_absolute = false;
        self.tabs[i].dyn_fields.clear();
        self.tabs[i].dyn_active = 0;
    }

    /// Dispatch a command name or typed line. A word that is neither a command
    /// nor an alias reports AutoCAD's "Unknown command" and runs nothing: Enter
    /// never substitutes the nearest autocomplete suggestion (only a suggestion
    /// the person highlighted is run, by the command line before it gets here).
    pub(super) fn dispatch_command(&mut self, cmd: &str) -> Task<Message> {
        if !self.finish_table_inline_before_command() {
            return Task::none();
        }
        let task = self.dispatch_command_inner(cmd);
        self.clear_idle_tool_highlight();
        task
    }

    /// Whether a typed `'name …` line names a command that runs transparently
    /// (`'PAN`, `'ZOOM W`, `'SETVAR OSMODE 0`, `'CAL 2+3`), so it can run at a
    /// running prompt and hand control back. Decided the way `dispatch_command`
    /// decides it. A bare apostrophe, or a quoted command that is not
    /// transparent, is `false` and keeps its usual route.
    pub(in crate::app) fn is_typed_transparent(&self, typed: &str) -> bool {
        let Some(rest) = typed.trim().strip_prefix('\'') else {
            return false;
        };
        let rest = rest.trim();
        if rest.is_empty() {
            return false;
        }
        let resolved = self.resolve_alias(rest);
        let cmd = resolved.as_deref().unwrap_or(rest);
        let bare = strip_command_prefixes(cmd).unwrap_or(cmd);
        is_transparent(bare) || is_transparent_capable(bare)
    }

    /// Turn the ribbon highlight off when the command just dispatched left
    /// nothing running: no interactive command, dialog or navigation mode.
    /// One-shot commands (view changes, clipboard, toggles, audits…) would
    /// otherwise leave it lit forever; interactive commands and dialog owners
    /// keep theirs until the command end / modal close clears it. (#355)
    pub(in crate::app) fn clear_idle_tool_highlight(&mut self) {
        let i = self.active_tab;
        if self.tabs[i].active_cmd.is_none()
            && self.active_modal.is_none()
            && !self.tabs[i].pan_mode
            && !self.tabs[i].orbit_mode
            && !self.tabs[i].zoom_dynamic_mode
        {
            self.ribbon.deactivate_tool();
        }
    }

    fn dispatch_command_inner(&mut self, cmd: &str) -> Task<Message> {
        let i = self.active_tab;
        // Expand a command alias ("L" → "LINE") on the leading token before any
        // routing, so every path below (Start-tab gate, plugins, all dispatch
        // families, the Repeat menu) sees the canonical command. Arguments after
        // the first space are left untouched. A non-alias passes through as-is.
        // The transparent prefix of commercial solutions: `'PAN` / `'ZOOM` run in the middle
        // of another command and hand control back to it afterwards.
        let (cmd, quoted) = match cmd.trim().strip_prefix('\'') {
            Some(rest) => (rest.trim(), true),
            None => (cmd, false),
        };
        let resolved = self.resolve_alias(cmd);
        let cmd = resolved.as_deref().unwrap_or(cmd);
        if is_spacemouse_command(cmd) {
            return self.run_action(cmd);
        }
        // The `_` / `.` name prefixes do not change how a command runs: `_PAN`
        // is transparent as `PAN` is (CD1-002). `bare` is the bare name.
        let bare = strip_command_prefixes(cmd).unwrap_or(cmd);
        // A drafting aid only flips a flag, so it must not disturb whatever is
        // already running: pressing F8 partway through a LINE means "constrain
        // the rest of this line", not "abandon it". Everything below tears the
        // running command down, so a transparent one skips straight past it.
        // (#677) A quoted navigation command does the same; an interactive
        // one (ZOOM Window) parks the running command and resumes it when the
        // zoom ends, as does a ZOOM the zoom prompt itself hands off to.
        let transparent = is_transparent(bare)
            || (quoted && is_transparent_capable(bare))
            || (self.tabs[i].transparent_resume && bare.starts_with("ZOOM"));
        // A replacement command settles the existing client request before
        // taking keyboard/pointer ownership. One-shot aids and navigation do
        // not displace it; an interactive zoom prompt does.
        if transparent && parks_running_command(bare) {
            self.settle_client_input_for_command_start();
        }
        if transparent {
            let parks = parks_running_command(bare) || asks_over_running_command(bare);
            if parks && self.tabs[i].active_cmd.is_some() {
                self.suspend_active_command(i);
                self.tabs[i].transparent_resume = true;
                self.tabs[i].scene.clear_preview_wire();
            }
            let task = self.dispatch_families(bare, i).unwrap_or_else(Task::none);
            // A one-shot zoom is over already — resume straight away.
            self.resume_transparent_parent(i);
            return task;
        }
        // A new command abandons any grip edit and its numeric input.
        let had_pending_grip_input = self.grip_pending.take().is_some();
        let had_active_grip = self.cancel_active_grip_edit();
        if had_pending_grip_input || had_active_grip {
            self.command_line.input.clear();
        }
        // Starting a command closes any open ribbon dropdown (e.g. a style
        // combo left open) so it does not stay stuck behind the new tool.
        self.ribbon.close_dropdown();
        // Selection keywords last only for the round that asked for them: a
        // Remove or a fixed Window sense must not quietly still be in force
        // when the next command asks for objects. (#596)
        self.select_remove_mode = false;
        self.select_group_pending = false;
        self.select_window = None;
        self.select_multiple = false;
        {
            let mut selection = self.tabs[i].scene.selection.borrow_mut();
            // Cancel the active selection gesture before the new command starts.
            selection.clear_left_selection_gesture();
        }
        // PICKFIRST 0: a command that takes the current selection starts by asking
        // for its objects, so a selection made before it is cleared. A command
        // continued with its own objects (a relaunch, a front-end's answer) keeps them.
        if !self.pick_first && !self.continuing_command {
            let verb = cmd
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_start_matches(['_', '.'])
                .to_ascii_uppercase();
            if crate::app::control::takes_current_selection(&verb) {
                self.tabs[i].scene.deselect_all();
                self.refresh_properties();
            }
        }
        // Cancel any running command before starting a new one.
        if self.tabs[i].active_cmd.is_some() {
            self.tabs[i].scene.clear_preview_wire();
            self.tabs[i].active_cmd = None;
            // Interrupting an ADDSELECTED draw with another command reverts its
            // template-property override too (#239).
            self.restore_add_selected_defaults();
            self.tabs[i].layer_menu_session = false;
        }
        self.reset_command_start_state(i);

        if let Some(path_str) = cmd.strip_prefix("OPEN_RECENT:") {
            let path = PathBuf::from(path_str);
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            return Task::done(Message::OpenPathPicked(Some((path, size))));
        }

        // The Start (welcome) tab has no drawing to act on, so a drawing
        // command would silently do nothing. Allow only the commands that
        // make sense there (create / open a document, or quit) and tell the
        // user otherwise instead of running a no-op. See #96.
        // Anything that acts on the application rather than a drawing belongs
        // here: document lifecycle, the links, and the app-wide configuration
        // editors (shortcuts, aliases) — none of them read the scene. This is
        // the single place that decides; `on_ribbon_tool_click` defers to it
        // rather than keeping a second, blunter copy (#388, #389).
        if self.tabs[i].is_start && !start_allowed(strip_command_prefixes(cmd).unwrap_or(cmd)) {
            self.command_line
                .push_info(crate::t!("No drawing open. Use NEW or OPEN to start a drawing.").as_ref());
            return Task::none();
        }

        // Light the ribbon button of the command now starting, however it was
        // started (typed, alias, shortcut, Repeat), so the user sees where it
        // lives. A transparent command returned above and leaves the running
        // command's highlight alone.
        self.ribbon
            .show_command(strip_command_prefixes(cmd).unwrap_or(cmd));

        if !self.suppress_plugin_dispatch && crate::plugin::try_dispatch(self, i, cmd) {
            // try_dispatch returns true for both finished commands and interactive
            // commands that it just installed. If no command is now active, the
            // tool was a one-shot and we must turn the ribbon highlight off here —
            // normally apply_cmd_result does that, but plugin dispatch can return
            // without producing a CmdResult.
            self.tabs[i].last_cmd = Some(cmd.to_string());
            self.command_line.record_recent(cmd);
            if self.tabs[i].active_cmd.is_none() {
                self.ribbon.deactivate_tool();
            }
            return self.finish_dispatch(cmd);
        }

        // Command families are dispatched in source order (see
        // `dispatch_families`); the first whose `match` arm matches handles it.
        if let Some(t) = self.dispatch_families(cmd, i) {
            // A command resolved — record it for the right-click Repeat menu so
            // commands from every source (command line, ribbon, context menu,
            // shortcuts) appear there, not only typed ones. Recorded after
            // resolution so a partial verb completed via the suggestion
            // fallback (`BAC`) stores the real command (`BACKGROUND`).
            self.command_line.record_recent(cmd);
            // Enter repeats the last command entered, interactive or one-shot
            // (CD1-013). `finish_dispatch` only kept the interactive ones. The
            // command may have closed the tab it was typed in (BCLOSE), so the
            // record goes to the tab that is active now, as `finish_dispatch` does.
            let active = self.active_tab;
            self.tabs[active].last_cmd = Some(cmd.to_string());
            return t;
        }
        // `-NAME` runs NAME's command-line form (AutoCAD's -PURGE, -HATCH,
        // -LAYER). A dash form with its own arm was matched just above; an
        // unregistered name is refused below by its dash name.
        if let Some(t) = self.dispatch_dash_form(cmd) {
            return t;
        }

        // Scripts and typed input may carry the international (`_`) and
        // built-in (`.`) name prefixes (`_LINE`, `._LINE`). Ribbon tools
        // dispatch internal names that start with `_` themselves
        // (`_PCCROPPOLY`), so a name is tried as written first and loses its
        // prefixes only when nothing handles it.
        if let Some(bare) = strip_command_prefixes(cmd) {
            return self.dispatch_command_inner(bare);
        }

        // MTP and M2P are point helpers: they act on an open point prompt, and
        // typed with none open they say so instead of reading as an unknown command.
        if matches!(cmd, "MTP" | "M2P") {
            self.command_line
                .push_info(crate::t!("MTP needs an active point prompt.").as_ref());
            return self.finish_dispatch(cmd);
        }

        // A variable name typed alone is asked for its value, as AutoCAD does
        // (CD1-024). The SETVAR arm decides whether the word is a variable, and
        // returns nothing for a word that is not one.
        if !cmd.is_empty() && cmd.chars().all(|c| c.is_ascii_alphanumeric()) {
            if let Some(task) = self.dispatch_styleprops(&format!("SETVAR_WORD {cmd}"), self.active_tab) {
                return task;
            }
        }

        // No family matched: the word is neither a command nor an alias. AutoCAD
        // reports it and runs nothing; the message quotes the word typed (the
        // first token of a line).
        let word = cmd.split_whitespace().next().unwrap_or(cmd);
        self.command_line.push_error(
            crate::tf!(
                "Unknown command \"{word}\".  Press F1 for help.",
                word = word
            )
            .as_ref(),
        );
        self.finish_dispatch(cmd)
    }

    /// Try each command family in source order, returning the first that
    /// handles `cmd`, or `None` when none match. Each family returns
    /// `Some(task)` for an arm it owns (early-returning or falling through to
    /// `finish_dispatch`), or `None` to defer to the next — equivalent to one
    /// sequential `match` over all arms.
    /// TIME and STATUS report the drawing's times and counts (Q1-008, PA1-003,
    /// PA1-004). TIME ON, OFF and RESET change the user elapsed timer in the
    /// drawing header; TIME with no option, or Display, reports.
    fn dispatch_time_status(&mut self, cmd: &str, i: usize) -> Option<Task<Message>> {
        use crate::modules::draw::inquiry::time_status::{self, TimeCommand, TimeOption};
        let mut words = cmd.split_whitespace();
        match words.next()? {
            "STATUS" => {
                let tab = &self.tabs[i];
                let inputs = time_status::StatusInputs {
                    name: tab
                        .current_path
                        .as_ref()
                        .and_then(|path| path.file_name())
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "Drawing1.dwg".to_string()),
                    layout: tab.scene.current_layout.clone(),
                    paper_space: tab.scene.current_layout != "Model"
                        && tab.scene.active_viewport.is_none(),
                    grid_on: self.show_grid,
                    ortho_on: self.ortho_mode,
                    snap_on: self.snapper.grid_snap(),
                    snap_spacing: (self.snapper.snap_spacing_x, self.snapper.snap_spacing_y),
                    grid_spacing: (self.grid_spacing_x, self.grid_spacing_y),
                    object_snaps: crate::snap::ALL_SNAP_MODES
                        .iter()
                        .filter(|(mode, _, _)| self.snapper.enabled.contains(mode))
                        .map(|(mode, _, _)| time_status::object_snap_name(*mode))
                        .collect(),
                };
                let lines = time_status::status_lines(&tab.scene.document, &inputs);
                for line in lines {
                    self.command_line.push_output(&line);
                }
                Some(Task::none())
            }
            "TIME" => {
                let rest: Vec<&str> = words.collect();
                if self.continuing_command {
                    // The TIME prompt sends each answer back as `TIME <option>`
                    // (TimeCommand). The answer is carried out, its result is shown,
                    // and the prompt asks again until Enter ends the command.
                    match rest.first().and_then(|word| TimeOption::from_word(word)) {
                        Some(TimeOption::Display) => self.show_time_report(i),
                        Some(TimeOption::Timer(change)) => self.change_time_timer(i, change),
                        None => {}
                    }
                    self.command_line.push_output("");
                    return Some(self.begin_dash_flow(Box::new(TimeCommand), "TIME", ""));
                }
                // TIME reports the drawing, then asks for an option. An option typed
                // with the command answers that prompt.
                self.show_time_report(i);
                self.command_line.push_output("");
                Some(self.begin_dash_flow(Box::new(TimeCommand), "TIME", &rest.join(" ")))
            }
            _ => None,
        }
    }

    /// Prints TIME's report for tab `i`: the drawing's times, its editing time, the
    /// user elapsed timer and the next automatic save.
    fn show_time_report(&mut self, i: usize) {
        use crate::modules::draw::inquiry::time_status;
        let tab = &self.tabs[i];
        let clock = time_status::TimeClock {
            now: time_status::now_julian_local(),
            session: tab.session_elapsed(),
            modified: tab.dirty,
            savetime_min: self.savetime_min,
            since_launch: self.start.elapsed(),
        };
        let lines = time_status::time_lines(&tab.scene.document, &clock);
        for line in lines {
            self.command_line.push_output(&line);
        }
    }

    /// Carries out a TIME ON, OFF or RESET on tab `i`. The session so far is counted
    /// into the drawing once and the session restarts. The drawing is marked changed
    /// only when the option alters it, since the autosave countdown depends on that.
    fn change_time_timer(
        &mut self,
        i: usize,
        change: crate::modules::draw::inquiry::time_status::TimerChange,
    ) {
        use crate::modules::draw::inquiry::time_status::{self, TimerChange};
        let session = self.tabs[i].session_elapsed();
        let changed =
            time_status::change_user_timer(&mut self.tabs[i].scene.document, change, session);
        self.tabs[i].restart_session();
        if changed {
            self.tabs[i].dirty = true;
        }
        let message = match change {
            TimerChange::On => crate::t!("Timer on."),
            TimerChange::Off => crate::t!("Timer off."),
            TimerChange::Reset => crate::t!("Timer reset to zero."),
        };
        self.command_line.push_info(message.as_ref());
    }

    fn dispatch_families(&mut self, cmd: &str, i: usize) -> Option<Task<Message>> {
        if let Some(t) = self.dispatch_time_status(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_fileops(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_layers(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_xref_attach(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_blocks(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_pdf_underlay(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_pc_colormap(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_pc_extract(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_attdef(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_sheet_set(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_field(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_count(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_structure(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_draw(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_dim(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_inquiry(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_view(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_layerprops(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_plotvars(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_fontvars(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_blockvars(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_styleprops(cmd, i) {
            return Some(t);
        }
        if let Some(t) = self.dispatch_display(cmd, i) {
            return Some(t);
        }
        None
    }

    /// `-NAME [args]` for a registered command runs `NAME [args]`, the command
    /// itself, which here is its command-line form. `None` when `cmd` is not a
    /// dash form or NAME is not a registered command, so the caller refuses it
    /// by its dash name.
    fn dispatch_dash_form(&mut self, cmd: &str) -> Option<Task<Message>> {
        let rest = cmd.strip_prefix('-')?;
        let (verb, args) = match rest.split_once(char::is_whitespace) {
            Some((verb, args)) => (verb, args.trim()),
            None => (rest, ""),
        };
        if verb.is_empty() {
            return None;
        }
        // The verb expands through the alias table as it does at the command
        // line (`-L` is `-LINE`). A target that is itself a dash form is refused,
        // so no chain of aliases can loop back through here.
        let canonical = self.resolve_alias(verb).unwrap_or_else(|| verb.to_string());
        let name = canonical.split_whitespace().next().unwrap_or("");
        // The dialog commands' dash forms are their command-line flows.
        if let Some(task) = self.start_dash_form(name, args) {
            return Some(task);
        }
        if name.is_empty()
            || name.starts_with('-')
            || !crate::command::is_registered_command(name)
        {
            return None;
        }
        let bare = if args.is_empty() {
            canonical
        } else {
            format!("{canonical} {args}")
        };
        Some(self.dispatch_command_inner(&bare))
    }

    /// Shared tail run after a `dispatch_*` family handler whose matched arm
    /// did not early-return. Focuses the command line whenever a command just
    /// became active.
    fn finish_dispatch(&mut self, cmd: &str) -> Task<Message> {
        let i = self.active_tab;
        // A command that just started replaces a group's display with each object's grips.
        self.refresh_selected_grips();
        if self.tabs[i].active_cmd.is_some() {
            self.tabs[i].last_cmd = Some(cmd.to_string());
            self.sync_dyn_fields();
            self.focus_cmd_input()
        } else {
            Task::none()
        }
    }
}

/// Commands that toggle a drafting aid and nothing else.
///
/// They are reachable from a function key, and a function key gets pressed
/// mid-command — that is the point of it. Running them through the ordinary
/// path cancelled the active command, cleared its preview and dropped its base
/// point, so F8 during a MOVE both ended the move and made the dragged ghost
/// vanish. Nothing here starts a command, opens a document or reads geometry,
/// so there is nothing for the teardown to protect. (#677)
/// Commands that may run transparently (`'PAN`, `'ZOOM …`): the navigation
/// set, which never edits the drawing, and `SETVAR name value`, which sets one
/// variable and neither starts nor ends a command (a bare `SETVAR` opens its
/// prompt, so it is not transparent).
fn is_transparent_capable(cmd: &str) -> bool {
    cmd == "PAN"
        || cmd == "ZOOM"
        || cmd.starts_with("ZOOM ")
        || cmd.starts_with("SETVAR ")
        // CAL evaluates an expression and hands back to the running prompt (CD1-002).
        || cmd.starts_with("CAL ")
        || matches!(cmd, "CAL" | "QUICKCALC" | "QC")
        || matches!(cmd, "ZW" | "ZE" | "ZA" | "ZP" | "ZI" | "ZO" | "ZD" | "ZEA" | "ZOBJ")
}

/// ZOOM forms that install an interactive prompt (window corners, object
/// pick) and so need the running command parked while they last.
fn zoom_prompts(cmd: &str) -> bool {
    matches!(
        cmd,
        "ZOOM" | "ZOOM WINDOW" | "ZOOM W" | "ZW" | "ZOOM OBJECT" | "ZOOM O" | "ZOBJ"
    )
}

/// Transparent commands whose bare form installs an interactive prompt, so the
/// running command is parked while it lasts: the zoom prompts above, and the
/// bare CAL expression prompt (its value is shown; handing it back to the
/// parent point prompt is a separate step, CD1-002).
fn parks_running_command(cmd: &str) -> bool {
    zoom_prompts(cmd) || matches!(cmd, "CAL" | "QUICKCALC" | "QC")
}

/// The bare GRID, SNAP and ORTHO words ask for a value. Their prompt is parked over
/// a running command as a zoom prompt is, but it does not settle a client request
/// waiting for a point: an aid does not displace that client.
fn asks_over_running_command(cmd: &str) -> bool {
    matches!(cmd, "GRID" | "SNAP" | "ORTHO")
}

pub fn is_transparent(cmd: &str) -> bool {
    is_spacemouse_command(cmd)
        || matches!(
            cmd,
            "ORTHO" | "GRID" | "SNAP" | "POLAR" | "OSNAP" | "DSETTINGS"
                | "HELP" | "SAVE" | "QSAVE" | "SAVEAS" | "ISOPLANE"
        )
}

fn is_spacemouse_command(cmd: &str) -> bool {
    matches!(
        cmd,
        "SPACEMOUSE"
            | "SPACEMOUSEPAUSE"
            | "SPACEMOUSEPAN"
            | "SPACEMOUSEPANZOOM"
            | "SPACEMOUSEAUTO"
            | "SPACEMOUSE3D"
    )
}

/// Whether `cmd` makes sense on the Start (welcome) tab — document lifecycle,
/// links, and app-wide configuration; nothing that reads the scene. Single
/// source of truth: the dispatch gate refuses everything else, and the ribbon
/// dims the tools this rejects.
pub fn start_allowed(cmd: &str) -> bool {
    is_spacemouse_command(cmd) || matches!(
        cmd,
        "NEW"
            | "OPEN"
            | "EXIT"
            | "QUIT"
            | "REPORT"
            | "CHANGELOG"
            | "ABOUT"
            | "PLUGINS"
            | "PLUGINMANAGER"
            | "WEBVERSION"
            | "HELP"
            | "PERF"
            | "CUI"
            | "ALIASEDIT"
            | "CUILOAD"
            | "CUIIMPORT"
            // The start page's Open Sheet Set and Recover buttons. Both read a
            // file into the app and need no drawing (see the Start page tests).
            | "OPENSHEETSET"
            | "RECOVER"
            // The start page already offers Options as a button, so the
            // command that opens the same dialog belongs here too.
            | "OPTIONS"
            | "OP"
    ) || cmd.starts_with("RECOVER ")
        || cmd.starts_with("OPENSHEETSET ")
}

// ── Autocomplete registry — one-shot commands ──────────────────────────────
// These commands dispatch a single action (file ops, view, layer/style
// managers, undo/redo, …) rather than installing an interactive `CadCommand`,
// so they have no module of their own to register from. They are surfaced for
// command-line autocomplete here. Internal dispatch tokens that the user never
// types (REFEDIT_BEGIN, REFCLOSE_SAVE, REFCLOSE_DISCARD) are intentionally
// excluded.
inventory::submit!(crate::command::CommandRegistration {
    names: &[
        // Drafting-aid / display toggles + customization entry points wired in the
        // dispatch families (no interactive command module of their own).
        "ALIASEDIT",
        "CLEANSCREEN",
        "CUI",
        "DSETTINGS",
        "PARAMETERS",
        "GRID",
        "ISODRAFT",
        "ISOPLANE",
        "OSNAP",
        "POLAR",
        "QUICKPROPERTIES",
        "SNAP",
        "OPTIONS",
        "OP",
        "SYNCPVIEWPORTS",
        "VPSYNC",
        // Viewport-arrangement shortcuts (delegate to VPORTS configurations).
        "CASCADE",
        "HORIZONTAL",
        "VERTICAL",
        "VPJOIN",
        // Standard aliases for existing commands.
        "BMAKE",
        "EXPORTPDF",
        "PRINTALL",
        "DDIM",
        // Inquiry: list the whole drawing database.
        "DBLIST",
        // Inquiry: the drawing's times and its object and layer counts.
        "TIME",
        "STATUS",
        // Layer management.
        "LAYDEL",
        "LAYTRANS",
        "DWGUNITS",
        "LAYMRG",
        "LAYERSTATE",
        "LAS",
        "LMAN",
        // 3D move (same operation as MOVE, which already works in 3D).
        "3DMOVE",
        // Quick leader (same as LEADER).
        "QLEADER",
        "QL",
        // Restore the last-erased objects.
        "OOPS",
        // Plan (top) view.
        "PICKADD",
        "PICKDRAG",
        "PLAN",
        // Current object colour (CECOLOR).
        "COLOR",
        "COLOUR",
        "CECOLOR",
        "LINEWEIGHT",
        "LW",
        "CETRANSPARENCY",
        "DDCOLOR",
        "BYLAYER",
        // Synchronise block attributes.
        "ATTSYNC",
        // Drawing units picker.
        "UNITS",
        "UN",
        "DDUNITS",
        // Visual styles (mapped to the wireframe / shaded view).
        "VSCURRENT",
        "SHADEMODE",
        // Raster image brightness / contrast / fade.
        "ADJUST",
        "IMAGEADJUST",
        // Block list + block-attribute list (command-line forms).
        "BLOCKPALETTE",
        "BLOCKSPALETTE",
        "BLOCKSPALETTECLOSE",
        "-INSERT",
        "BLOCKMRULIST",
        "BLOCKREDEFINEMODE",
        "BLOCKNAVIGATE",
        "BLOCKSTATE",
        "EXPLMODE",
        "INSNAME",
        "ATTMAN",
        "BATTMAN",
        // Drawing-content overview.
        "ADCENTER",
        "CONTENTBROWSER",
        "ADC",
        "ADCENTERCLOSE",
        // Annotation scale.
        "ANNOSCALE",
        "CANNOSCALE",
        "ANNOALLVISIBLE",
        "ANNOAUTOSCALE",
        "ANNOUPDATE",
        "SCALELISTEDIT",
        "OBJECTSCALE",
        "ANNORESET",
        // Import CSV into a table + LandXML survey points.
        "DATALINK",
        "DATALINKUPDATE",
        "LANDXMLIMPORT",
        // Keyboard-shortcut (CUI) export / import.
        "CUIEXPORT",
        "CUIIMPORT",
        "CUILOAD",
        // Save every open drawing.
        "SAVEALL",
        // Draw-order: all text/dims to front or back; hatches to back.
        "TEXTTOFRONT",
        "TEXTTOBACK",
        "HATCHTOBACK",
        "HB",
        // Criteria-based selection (same as QSELECT) + copy with picked base.
        "FILTER",
        "FI",
        "COPYBASE",
        // Change justification of selected text/mtext.
        "JUSTIFYTEXT",
        // Command-line arithmetic calculator.
        "CAL",
        // Text tools: case, mask, width fit, sequential numbering, arc layout.
        "TCASE",
        "TEXTMASK",
        "TEXTFIT",
        "TEXTFILL",
        "TCOUNT",
        "ARCTEXT",
        // Jogged radius dimension.
        "DIMJOGGED",
        "DJO",
        "DIMJOG",
        // Mark objects annotative.
        "OBJECTSCALE",
        // Copy nested objects out of a block.
        "NCOPY",
        "NCOPYALL",
        // Close tab, hidden-line / visual styles, calculator, hyperlink.
        "CLOSE",
        "HIDE",
        "HI",
        "VISUALSTYLES",
        "QUICKCALC",
        "QC",
        "HYPERLINK",
        "XOPEN",
        "REGION",
        "REG",
        // Redraw / regenerate the display caches.
        "REDRAW",
        "REDRAWALL",
        "REGEN",
        "REGENALL",
        "ARCHIVE",
        "ETRANSMIT",
        "FLATSHOT",
        "CONVTOSURFACE",
        // Slice/section + interference + press-pull/thicken + 3D transforms + wall/pyramid.
        "SLICE",
        "SL",
        "INTERFERE",
        "INF",
        "PRESSPULL",
        "THICKEN",
        "3DROTATE",
        "ROTATE3D",
        "POLYSOLID",
        "3DMIRROR",
        "MIRROR3D",
        "3DALIGN",
        "ALIGN3D",
        "SECTION",
        "SECTIONPLANE",
        "PYRAMID",
        "PYR",
        "SPLINEFIT",
        "FITSPLINE",
        // System variables (typeable directly).
        "MIRRTEXT",
        "PERSPECTIVE",
        "GRIDMODE",
        "GRIDUNIT",
        "ZOOMWHEEL",
        "ZOOMFACTOR",
        "SHORTCUTMENU",
        "SHORTCUTMENUDURATION",
        "CURSORSIZE",
        "PICKBOX",
        "ARRAYASSOCIATIVITY",
        "PICKFIRST",
        "PICKAUTO",
        "APERTURE",
        "POLARMODE",
        "POLARADDANG",
        "CURSORTYPE",
        "SNAPANG",
        "ATTREQ",
        "ATTDIA",
        "DIMASSOC",
        "ANGBASE",
        "ANGDIR",
        "REGENMODE",
        "BLIPMODE",
        "SPLFRAME",
        "DELOBJ",
        "OFFSETGAPTYPE",
        "PLINEGEN",
        "PSLTSCALE",
        "MSLTSCALE",
        // The substitute font for a missing SHX font (commands/fontvars.rs).
        "FONTALT",
        // Plot preferences and the current-layout variables (commands/plotvars.rs).
        "PLOTOFFSET",
        "PAPERUPDATE",
        "PLOTROTMODE",
        "PLOTTRANSPARENCYOVERRIDE",
        "BACKGROUNDPLOT",
        "CTAB",
        "TILEMODE",
        "PSETUPIN",
        "-PSETUPIN",
        "DISPSILH",
        "WORLDVIEW",
        "LIMCHECK",
        "DRAGMODE",
        "LUNITS",
        "LUPREC",
        "AUNITS",
        "AUPREC",
        "THICKNESS",
        "ELEVATION",
        "INSUNITS",
        "SPLINETYPE",
        "ISOLINES",
        "DIMASO",
        "DIMSHO",
        "QTEXTMODE",
        "PLIMCHECK",
        "VISRETAIN",
        "USRTIMER",
        "ATTMODE",
        "COORDS",
        "OSMODE",
        "PICKSTYLE",
        "SPLINESEGS",
        "SURFU",
        "SURFV",
        "SURFTYPE",
        "SHADEDGE",
        "MAXACTVP",
        "CMLJUST",
        "CMLSCALE",
        "CMLSTYLE",
        "TEXTQLTY",
        "SORTENTS",
        "FRAME",
        "IMAGEFRAME",
        "PDFFRAME",
        "DWFFRAME",
        "DGNFRAME",
        "PDFOSNAP",
        "UOSNAP",
        "FIELDDISPLAY",
        "FIELDEVAL",
        "PDFIMPORTMODE",
        "PDFIMPORTFILTER",
        "PDFIMPORTLAYERS",
        "PDFIMPORTIMAGEPATH",
        "XDWGFADECTL",
        "POINTCLOUDCLIPFRAME",
        "POINTCLOUDDENSITY",
        "POINTCLOUDPOINTSIZE",
        "POINTCLOUDLOCK",
        "POINTCLOUDAUTOUPDATE",
        "POINTCLOUDBOUNDARY",
        "POINTCLOUDRTDENSITY",
        "POINTCLOUDLOD",
        "POINTCLOUDPOINTMAX",
        "POINTCLOUDVISRETAIN",
        "POINTCLOUDSHADING",
        "POINTCLOUDCACHESIZE",
        "POINTCLOUD2DVSDISPLAY",
        "POINTCLOUDLIGHTING",
        "POINTCLOUDLIGHTSOURCE",
        "POINTCLOUDPOINTMAXLEGACY",
        "XCLIPFRAME",
        "WIPEOUTFRAME",
        "ATTMODE0",
        "ATTMODE1",
        "ATTMODE2",
        "FRAMES0",
        "FRAMES1",
        "FRAMES3",
        "FRAMES2",
        "UOSNAP0",
        "UOSNAP1",
        "HALOGAP",
        "TRACEWID",
        "SKETCHINC",
        "SKPOLY",
        "SKTOLERANCE",
        "CLIPROMPTLINES",
        "COMMANDLINEFADETIME",
        "COLORTHEME",
        "SELECTIONAREA",
        "SELECTIONAREAOPACITY",
        "SELECTIONEFFECT",
        "SELECTIONEFFECTCOLOR",
        "WINDOWSAREACOLOR",
        "WINDOWAREACOLOR",
        "CROSSINGAREACOLOR",
        "SELECTIONPREVIEW",
        "GRIPSIZE",
        "GRIPCOLOR",
        "GRIPHOT",
        "GRIPHOVER",
        "GRIPOBJLIMIT",
        "GROUPDISPLAYMODE",
        // Dispatched all along, but absent from the registry, so command-line
        // completion never offered them.
        "ISAVEBAK",
        "SAVETIME",
        "FILEASSOC",
        // Reset selected entities' overrides to follow their layer.
        "SETBYLAYER",
        // Remove duplicate objects; set drawing base point; audit integrity;
        // read/write system variables.
        "OVERKILL",
        "BASE",
        "AUDIT",
        "SETVAR",
        "SCRIPT",
        "SCR",
        "FINDNONPURGEABLE",
        "3DORBIT",
        "3O",
        "ABOUT",
        "ATTACH",
        "ATTDISP",
        "ATTEXT",
        "BACKGROUND",
        "CDIMSTY",
        "CELTSCALE",
        "CHANGE",
        "CHANGELOG",
        "CHPROP",
        "CLAYER",
        "CLEAR",
        "CLR",
        "COLORSCHEME",
        "COUNT",
        "DATAEXTRACTION",
        "DE",
        "DESELALL",
        "DESELECT",
        "DIMSTYLE",
        "DRAWORDER",
        "DRAWORDER_FRONT",
        "DRAWORDER_BACK",
        "DRAWORDER_ABOVE",
        "DRAWORDER_UNDER",
        "DWGPROP",
        "DWGPROPS",
        "EATTEXT",
        "EXIT",
        "EXPORT",
        "EXPORTSTEP",
        "EXPORTSTL",
        "EXTERNALREFERENCES",
        "POINTCLOUDMANAGER",
        "POINTCLOUDMANAGERCLOSE",
        "EXTRIM",
        "FILETAB",
        "FIND",
        "FINDALL",
        "FLATTEN",
        "HELP",
        "HIDEOBJECTS",
        "IM",
        "IMAGE",
        "IMAGEATTACH",
        "TRANSPARENCY",
        "IMAGEEMBED",
        "IMPORTOBJ",
        "ISOLATEOBJECTS",
        "LA",
        "LAYER",
        "LAYERS",
        "LAYISO",
        "LAYON",
        "LAYOUTMANAGER",
        "LAYOUTPANEL",
        "LAYOUTTAB",
        "LAYTHW",
        "LAYUNISO",
        "LI",
        "LINETYPE",
        "LIST",
        "LTSCALE",
        "LWDISPLAY",
        "MASSPROP",
        "MLEADERSTYLE",
        "MLSTYLE",
        "MREDO",
        "MS",
        "MSPACE",
        "MODEL",
        "CHSPACE",
        "NAVVCUBE",
        "NEW",
        "QNEW",
        "OBJIMPORT",
        "OPEN",
        "ORTHO",
        "P",
        "PAN",
        "PAGESETUP",
        "PERF",
        "PERSP",
        "PLOT",
        "PRINTERS",
        "PREVIEW",
        "PUBLISH",
        "PLOTSTYLE",
        "PLOTSTYLEEDITOR",
        "PLOTSTYLEPANEL",
        "PR",
        "PRINT",
        "PROPERTIES",
        "PROPS",
        "PSPACE",
        "PURGE",
        "QP",
        "QUICKPRINT",
        "QS",
        "QSAVE",
        "QSELECT",
        "QUIT",
        "REDO",
        "RENAME",
        "REPORT",
        "SA",
        "SAVE",
        "SAVEAS",
        "SCALETEXT",
        "SELECTALL",
        "SELECTSIMILAR",
        "SELSIM",
        // Draw a new object of the same type as the selected one. (#239)
        "ADDSELECTED",
        // Outline of origin planes, open sketch and solid bodies.
        "BROWSER",
        // Open and close a sketch: a drawing plane, a square-on view and
        // snapping, held together until the profile is done.
        "CREATESKETCH",
        "FINISHSKETCH",
        "SHEETSET",
        "SHEETSETHIDE",
        "NEWSHEETSET",
        "OPENSHEETSET",
        "SSMAUTOOPEN",
        "SSLOCATE",
        "SSMPOLLTIME",
        "SSMSHEETSTATUS",
        "SSMSTATE",
        "SSFOUND",
        "SHORTCUTS",
        "SSM",
        "STEPOUT",
        "STLOUT",
        "STPOUT",
        "STYLE",
        "STYLESMANAGER",
        "TABLESTYLE",
        "TOOLPALETTES",
        "TOOLPALETTESCLOSE",
        "TP",
        "TS",
        "U",
        "UCS",
        "UCSICON",
        "UNDERLAY",
        "UNDO",
        "UNISOLATEOBJECTS",
        "USERI",
        "USERR",
        "VIEW",
        "VPMAX",
        "VPMIN",
        "VPORTS",
        "VS",
        "VW",
        "WB",
        "WBLOCK",
        "WEBVERSION",
        "XA",
        "XATTACH",
        "XDATA",
        "XR",
        "XREF",
        "-XREF",
        "XRELOAD",
        "ZOOM",
    ]
});

#[cfg(test)]
mod marquee_cancel_tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::{GripPendingValue, Message, OpenCADStudio};
    use crate::scene::model::object::GripMenuAction;
    use crate::scene::pick::grip::GripEdit;
    use codec::Handle;
    use iced::time::Instant;

    fn fresh() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    /// Arm a held box drag.
    fn arm_marquee(app: &mut OpenCADStudio) {
        let i = app.active_tab;
        let mut sel = app.tabs[i].scene.selection.borrow_mut();
        sel.input.left_down = true;
        sel.input.left_press_pos = Some(iced::Point::new(10.0, 10.0));
        sel.input.left_press_time = Some(Instant::now());
        sel.input.left_dragging = true;
        sel.gesture.box_anchor = Some(iced::Point::new(10.0, 10.0));
        sel.gesture.box_anchor_world = Some(glam::DVec3::new(1.0, 2.0, 0.0));
        sel.gesture.box_current = Some(iced::Point::new(40.0, 40.0));
        sel.gesture.box_crossing = true;
        sel.gesture.box_crossing_locked = true;
    }

    /// Arm a held lasso drag.
    fn arm_lasso(app: &mut OpenCADStudio) {
        let i = app.active_tab;
        let mut sel = app.tabs[i].scene.selection.borrow_mut();
        sel.input.left_down = true;
        sel.input.left_press_pos = Some(iced::Point::new(10.0, 10.0));
        sel.input.left_press_time = Some(Instant::now());
        sel.input.left_dragging = true;
        sel.gesture.poly_active = true;
        sel.gesture.poly_points = vec![
            iced::Point::new(10.0, 10.0),
            iced::Point::new(20.0, 30.0),
        ];
        sel.gesture.poly_crossing = true;
    }

    #[test]
    fn typing_a_command_cancels_a_half_drawn_marquee() {
        let mut app = fresh();
        arm_marquee(&mut app);
        let i = app.active_tab;

        succeeds(&mut app, |a| a.dispatch_command("LINE"));

        let sel = app.tabs[i].scene.selection.borrow();
        assert!(!sel.input.left_down);
        assert!(sel.input.left_press_pos.is_none());
        assert!(sel.input.left_press_time.is_none());
        assert!(!sel.input.left_dragging);
        assert!(sel.gesture.box_anchor.is_none());
        assert!(sel.gesture.box_anchor_world.is_none());
        assert!(sel.gesture.box_current.is_none());
        assert!(!sel.gesture.box_crossing);
        assert!(!sel.gesture.box_crossing_locked);
    }

    #[test]
    fn typing_a_command_cancels_a_held_lasso() {
        let mut app = fresh();
        arm_lasso(&mut app);
        let i = app.active_tab;

        succeeds(&mut app, |a| a.dispatch_command("LINE"));

        let sel = app.tabs[i].scene.selection.borrow();
        assert!(!sel.input.left_down);
        assert!(sel.input.left_press_pos.is_none());
        assert!(sel.input.left_press_time.is_none());
        assert!(!sel.input.left_dragging);
        assert!(!sel.gesture.poly_active);
        assert!(sel.gesture.poly_points.is_empty());
        assert!(!sel.gesture.poly_crossing);
    }

    #[test]
    fn an_aliased_command_cancels_it_as_well() {
        let mut app = fresh();
        arm_marquee(&mut app);
        let i = app.active_tab;

        succeeds(&mut app, |a| a.dispatch_command("L"));

        assert_eq!(
            app.tabs[i].active_cmd.as_deref().map(|cmd| cmd.name()),
            Some("LINE")
        );
        let sel = app.tabs[i].scene.selection.borrow();
        assert!(sel.gesture.box_anchor.is_none());
        assert!(sel.gesture.box_anchor_world.is_none());
    }

    #[test]
    fn a_transparent_command_leaves_the_marquee_alone() {
        let mut app = fresh();
        arm_marquee(&mut app);
        let i = app.active_tab;

        succeeds(&mut app, |a| a.dispatch_command("ORTHO"));

        let sel = app.tabs[i].scene.selection.borrow();
        assert!(sel.input.left_down);
        assert!(sel.input.left_press_pos.is_some());
        assert!(sel.input.left_press_time.is_some());
        assert!(sel.input.left_dragging);
        assert!(sel.gesture.box_anchor.is_some());
        assert!(sel.gesture.box_anchor_world.is_some());
        assert!(sel.gesture.box_current.is_some());
        assert!(sel.gesture.box_crossing);
        assert!(sel.gesture.box_crossing_locked);
    }

    #[test]
    fn starting_a_command_cancels_a_grip_value_edit() {
        let mut app = fresh();
        let i = app.active_tab;
        let handle = Handle::new(42);
        app.tabs[i].active_grip = Some(GripEdit::radius(
            handle,
            1,
            glam::DVec3::new(2.0, 0.0, 0.0),
        ));
        app.grip_pending = Some(GripPendingValue {
            handle,
            grip_id: 1,
            action: GripMenuAction::Radius,
            label: "New radius",
        });
        app.command_line.input = "5".to_string();

        succeeds(&mut app, |a| a.dispatch_command("LINE"));

        assert!(app.tabs[i].active_grip.is_none());
        assert!(app.grip_pending.is_none());
        assert!(app.command_line.input.is_empty());
        assert_eq!(
            app.tabs[i].active_cmd.as_deref().map(|cmd| cmd.name()),
            Some("LINE")
        );
    }

    /// Enter repeats the most recent command, a one-shot one included: after
    /// ZOOM EXTENTS the empty Enter runs ZOOM, not the LINE before it (CD1-013).
    #[test]
    fn enter_repeats_a_one_shot_command_not_the_interactive_one_before_it() {
        let mut app = fresh();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.dispatch_command("LINE"));
        let _ = app.update(Message::CommandEscape);
        succeeds(&mut app, |a| a.dispatch_command("ZOOM EXTENTS"));
        assert!(app.tabs[i].active_cmd.is_none(), "ZOOM EXTENTS is one-shot");
        assert_eq!(app.tabs[i].last_cmd.as_deref(), Some("ZOOM EXTENTS"));

        let _ = app.update(Message::CommandFinalize);
        assert!(app.tabs[i].active_cmd.is_none(), "no LINE is started");
        assert_eq!(app.tabs[i].last_cmd.as_deref(), Some("ZOOM EXTENTS"));
    }

    #[test]
    fn command_finalize_repeats_last_cmd() {
        let mut app = fresh();
        let i = app.active_tab;
        assert_eq!(app.tabs[i].last_cmd, None);

        // Run LINE command
        succeeds(&mut app, |a| a.dispatch_command("LINE"));
        assert_eq!(app.tabs[i].last_cmd.as_deref(), Some("LINE"));

        // Cancel LINE with Escape
        let _ = app.update(Message::CommandEscape);
        assert!(app.tabs[i].active_cmd.is_none());
        assert_eq!(app.tabs[i].last_cmd.as_deref(), Some("LINE"));

        // Press Enter (CommandFinalize) on empty command line repeats LINE
        let _ = app.update(Message::CommandFinalize);
        assert_eq!(
            app.tabs[i].active_cmd.as_deref().map(|cmd| cmd.name()),
            Some("LINE")
        );
    }
}

/// `cmd` without its leading `_` / `.` name prefixes (`_LINE`, `.LINE`,
/// `._LINE`), or `None` when it carries none.
fn strip_command_prefixes(cmd: &str) -> Option<&str> {
    let bare = cmd.trim_start_matches(['_', '.']);
    (bare.len() != cmd.len() && !bare.is_empty()).then_some(bare)
}

#[cfg(test)]
mod ribbon_highlight_tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::OpenCADStudio;

    fn fresh() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    #[test]
    fn a_typed_alias_lights_the_button_of_the_command_it_starts() {
        let mut app = fresh();
        succeeds(&mut app, |a| a.dispatch_command("O"));
        assert!(app.tabs[app.active_tab].active_cmd.is_some());
        assert_eq!(app.ribbon.active_tool(), Some("OFFSET"));
        succeeds(&mut app, |a| a.dispatch_command("L"));
        assert_eq!(app.ribbon.active_tool(), Some("LINE"));
    }

    #[test]
    fn a_transparent_command_keeps_the_running_command_lit() {
        let mut app = fresh();
        succeeds(&mut app, |a| a.dispatch_command("LINE"));
        succeeds(&mut app, |a| a.dispatch_command("'ZOOM E"));
        assert!(app.tabs[app.active_tab].active_cmd.is_some());
        assert_eq!(app.ribbon.active_tool(), Some("LINE"));
    }

    #[test]
    fn a_one_shot_command_leaves_nothing_lit() {
        // REGEN cancels the running LINE and finishes at once, so neither
        // its own button nor LINE's may stay lit.
        let mut app = fresh();
        succeeds(&mut app, |a| a.dispatch_command("LINE"));
        succeeds(&mut app, |a| a.dispatch_command("REGEN"));
        assert!(app.tabs[app.active_tab].active_cmd.is_none());
        assert_eq!(app.ribbon.active_tool(), None);
    }
}

#[cfg(test)]
mod ribbon_entry_tests {
    use crate::app::test_outcome::refused;
    use crate::app::OpenCADStudio;
    use crate::modules::RibbonItem;

    /// Ribbon commands the sweep does not run: each opens a web page or ends
    /// the application when dispatched here. They are checked against the
    /// command registry instead.
    const NOT_DISPATCHED: &[&str] = &[
        "EXIT", "QUIT", "WEBVERSION", "HELP", "REPORT", "CHANGELOG",
    ];

    /// The commands of the dropdown `dropdown_id`, on whichever tab holds it.
    fn dropdown_commands(dropdown_id: &str) -> Vec<&'static str> {
        for module in crate::modules::registry::all_modules() {
            for group in module.ribbon_groups() {
                for item in &group.tools {
                    match item {
                        RibbonItem::LargeDropdown { id, items, .. }
                        | RibbonItem::Dropdown { id, items, .. }
                            if *id == dropdown_id =>
                        {
                            return items.iter().map(|(cmd, _, _)| *cmd).collect();
                        }
                        _ => {}
                    }
                }
            }
        }
        panic!("no ribbon dropdown {dropdown_id}");
    }

    /// The Home tab's Annotation Dimensions and the Annotate tab's Dimension
    /// dropdown read one list, the AutoCAD dimension set for the commands here,
    /// in AutoCAD's Home tab order: Linear, Aligned, Angular, Arc Length, Radius,
    /// Diameter, Jogged, Ordinate, then Quick Dimension.
    #[test]
    fn both_dimension_dropdowns_offer_the_same_autocad_set() {
        let expected = [
            "DIMLINEAR",
            "DIMALIGNED",
            "DIMANGULAR",
            "DIMARC",
            "DIMRADIUS",
            "DIMDIAMETER",
            "DIMJOGGED",
            "DIMORDINATE",
            "QDIM",
        ];
        assert_eq!(dropdown_commands("ANNOTATION_DIMENSIONS"), expected);
        assert_eq!(dropdown_commands("ANNOTATE_DIM"), expected);
    }

    /// The last entry of the Dimensions dropdown is named in full, as AutoCAD names it.
    #[test]
    fn quick_dimension_is_named_in_full_in_the_dimensions_dropdown() {
        let items = crate::modules::annotate::dimension_dropdown_items();
        let (command, label, _) = items.last().expect("the dropdown has entries");
        assert_eq!(*command, "QDIM");
        assert_eq!(*label, "Quick Dimension");
    }

    /// A ribbon entry can never be dead: every command a ribbon names either
    /// runs without "Unknown command", or, where running it would leave the
    /// application, is a registered command.
    #[test]
    fn every_ribbon_entry_dispatches_to_a_known_command() {
        let registered = crate::command::all_registered_command_names();
        let mut commands: Vec<&str> = crate::modules::registry::ribbon_commands()
            .keys()
            .map(String::as_str)
            .collect();
        commands.sort_unstable();
        let mut dead = Vec::new();
        let mut stubs = Vec::new();
        for command in commands {
            if NOT_DISPATCHED.contains(&command) {
                if !registered.contains(&command) {
                    dead.push(command.to_string());
                }
                continue;
            }
            let mut app = OpenCADStudio::new_for_test();
            app.automation_op(r#"{"op":"new"}"#);
            // A refusal is an answer here: the history below decides what counts.
            let _task = app.dispatch_command(command);
            let history = app.command_line.history_plain_text();
            if history.contains("Unknown command") {
                dead.push(command.to_string());
            } else if stub_reply(&history) && !KNOWN_STUB_REPLIES.contains(&command) {
                stubs.push(command.to_string());
            }
        }
        assert!(dead.is_empty(), "ribbon entries that dispatch to nothing: {dead:?}");
        assert!(stubs.is_empty(), "ribbon entries that only answer with a stub: {stubs:?}");
    }

    /// Ribbon commands whose stub reply is deliberate, with the reason (CD1-014).
    /// Any other command that answers "not yet implemented" fails the ribbon test.
    const KNOWN_STUB_REPLIES: &[&str] = &["RECAP"];

    /// Whether a command's reply says the command is a stub (not built yet).
    fn stub_reply(history: &str) -> bool {
        ["not yet implemented", "not implemented", "unsupported"]
            .iter()
            .any(|phrase| history.contains(phrase))
    }

    #[test]
    fn a_stub_reply_is_caught_by_the_ribbon_test() {
        assert!(stub_reply("FOO: not yet implemented."));
        assert!(!stub_reply("ZOOM: 2 object(s) in view."));
    }

    /// SYNCPVIEWPORTS is answered by the view arm: with nothing selected it asks for
    /// the viewports, not the stub reply (CD1-014).
    #[test]
    fn syncpviewports_is_answered_by_the_view_command() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        refused(&mut app, "SYNCPVIEWPORTS: select two or more viewports (the first is the master).", |a| a.dispatch_command("SYNCPVIEWPORTS"));
        let history = app.command_line.history_plain_text();
        assert!(history.contains("select two or more viewports"), "{history}");
        assert!(!history.contains("not yet implemented"), "{history}");
    }

    /// Every Output and Add-ins button, sent the way a click sends it, reaches
    /// its command: none is refused and none reports an unknown command.
    #[test]
    fn output_and_add_ins_buttons_run_their_commands_through_the_click_path() {
        for tool_id in [
            "PLOT",
            "PREVIEW",
            "PAGESETUP",
            "PRINTALL",
            "PLOTSTYLE",
            "PUBLISH",
            "EXPORT",
            "PLUGINMANAGER",
        ] {
            let mut app = OpenCADStudio::new_for_test();
            app.automation_op(r#"{"op":"new"}"#);
            let event = crate::modules::registry::click_event(tool_id);
            // The dialogs a click opens are the returned tasks; they are not run
            // here, so a test never opens a native file or printer dialog.
            crate::app::test_outcome::succeeds(&mut app, |a| {
                a.update(crate::app::Message::RibbonToolClick {
                    tool_id: tool_id.to_string(),
                    event,
                })
            });
            let history = app.command_line.history_plain_text();
            assert!(!history.contains("Unknown command"), "{tool_id}: {history}");
            assert!(!history.contains("not yet implemented"), "{tool_id}: {history}");
        }
    }

    /// The `/`-separated keywords in each `[...]` group of a prompt, such as
    /// `Distance`, `Radius` from `[Distance/Radius]`. A group word that is not a
    /// plain keyword (`X,Y`, a placeholder, a numeric range such as `1-255`) is
    /// left out: a range names a value the prompt takes, not a keyword to type.
    fn bracketed_keywords(prompt: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut rest = prompt;
        while let Some(open) = rest.find('[') {
            let Some(len) = rest[open..].find(']') else {
                break;
            };
            for word in rest[open + 1..open + len].split('/') {
                let word = word.trim();
                if !word.is_empty()
                    && !word.starts_with(|c: char| c.is_ascii_digit())
                    && word
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '?'))
                {
                    words.push(word.to_string());
                }
            }
            rest = &rest[open + len + 1..];
        }
        words
    }

    /// Every bracketed keyword in a command's first prompt is offered as a chip
    /// or accepted as typed input: a prompt never lists an option the command
    /// refuses. Each command runs in a fresh app, the same exclusions as the
    /// ribbon sweep.
    #[test]
    fn every_first_prompt_offers_each_bracketed_keyword() {
        let mut names: Vec<&str> = crate::command::all_registered_command_names()
            .into_iter()
            .filter(|name| !name.starts_with('-') && !NOT_DISPATCHED.contains(name))
            .collect();
        names.sort_unstable();
        names.dedup();
        let start = |name: &str| {
            let mut app = OpenCADStudio::new_for_test();
            app.automation_op(r#"{"op":"new"}"#);
            // A refusal is an answer here: a command that refuses has no prompt to check.
            let _task = app.dispatch_command(name);
            app
        };
        let mut mismatches = Vec::new();
        let mut dead = Vec::new();
        let (mut prompts, mut keywords) = (0usize, 0usize);
        for name in names {
            let app = start(name);
            if app.command_line.history_plain_text().contains("Unknown command") {
                dead.push(name.to_string());
            }
            let i = app.active_tab;
            let Some(command) = app.tabs[i].active_cmd.as_ref() else {
                continue;
            };
            let prompt = command.prompt();
            let chips = command.options();
            // The prefix a refusal may name: the registered name, or, when the registration is an
            // alias that the pgp table expands to the command that answered, that command's name
            // (its echo, as AutoCAD prints it). Nothing else is accepted.
            let mut prefixes = vec![name.to_string()];
            if let Some(target) = app.command_aliases.get(&name.to_ascii_uppercase()) {
                if target.eq_ignore_ascii_case(command.name()) {
                    prefixes.push(target.clone());
                }
            }
            prompts += 1;
            for word in bracketed_keywords(&prompt) {
                keywords += 1;
                let offered = chips.iter().any(|chip| {
                    chip.label.eq_ignore_ascii_case(&word) || chip.keyword.eq_ignore_ascii_case(&word)
                });
                if offered {
                    continue;
                }
                let mut probe = start(name);
                probe.command_line.last_error = None;
                let _ = probe.update(crate::app::Message::CommandInput(word.clone()));
                let _ = probe.update(crate::app::Message::CommandSubmit);
                if let Some(error) = probe.command_line.last_error.clone() {
                    // GRID and SNAP list the options they do not offer yet, as AutoCAD
                    // does, and refuse each one by name and ask again (PA1-007). That
                    // named refusal is the only error a listed keyword may give.
                    let refusal = format!("{} is not available yet.", word.to_ascii_uppercase());
                    let named_refusal = prefixes
                        .iter()
                        .any(|prefix| error == format!("{prefix}: {refusal}"));
                    if !named_refusal {
                        mismatches.push(format!("{name}: [{word}] in \"{prompt}\" -> {error}"));
                    }
                }
            }
        }
        // A walk that visited nothing would pass vacuously.
        assert!(prompts > 50 && keywords > 50, "walked {prompts} prompts, {keywords} keywords");
        assert!(dead.is_empty(), "registered names that dispatch to nothing: {dead:?}");
        assert!(mismatches.is_empty(), "prompts that list what they refuse:\n{}", mismatches.join("\n"));
    }

    /// A dash form is refused as unknown only when its bare name is: `-NAME`
    /// runs wherever `NAME` runs, for every registered command. Same exclusions
    /// as the ribbon sweep.
    #[test]
    fn every_registered_command_accepts_its_dash_form() {
        let mut names: Vec<&str> = crate::command::all_registered_command_names()
            .into_iter()
            .filter(|name| !name.starts_with('-') && !NOT_DISPATCHED.contains(name))
            .collect();
        names.sort_unstable();
        names.dedup();
        let refused_by_name = |line: &str| {
            let mut app = OpenCADStudio::new_for_test();
            app.automation_op(r#"{"op":"new"}"#);
            // A refusal is an answer here: only an unknown command is a failure.
            let _task = app.dispatch_command(line);
            app.command_line
                .history_plain_text()
                .contains("Unknown command")
        };
        let mut dash_only_refused = Vec::new();
        for name in names {
            let dash = format!("-{name}");
            if refused_by_name(&dash) && !refused_by_name(name) {
                dash_only_refused.push(dash);
            }
        }
        assert!(
            dash_only_refused.is_empty(),
            "dash forms refused while the bare name runs: {dash_only_refused:?}"
        );
    }
}

#[cfg(test)]
mod donate_removed_tests {
    use crate::app::{Message, OpenCADStudio};

    /// DONATE is no longer a command. Typed at the command line it reports an
    /// unknown command like any other unknown word, and opens neither a dialog
    /// nor a page.
    #[test]
    fn typing_donate_reports_an_unknown_command_and_opens_nothing() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let tabs = app.tabs.len();
        let _ = app.update(Message::CommandInput("DONATE".to_string()));
        let _ = app.update(Message::CommandSubmit);
        assert!(app
            .command_line
            .history_plain_text()
            .contains("Unknown command \"DONATE\".  Press F1 for help."));
        assert!(app.active_modal.is_none());
        assert_eq!(app.tabs.len(), tabs);
        assert!(app.tabs[app.active_tab].active_cmd.is_none());
        assert!(app.dispatch_view("DONATE", app.active_tab).is_none());
    }
}

#[cfg(test)]
mod time_status_command_tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::OpenCADStudio;
    use codec::entities::Line;
    use codec::types::Vector3;
    use codec::EntityType;

    /// STATUS names the drawing and counts its objects, and TIME reports the
    /// drawing's editing time, as the command line prints them (Q1-008).
    #[test]
    fn status_counts_the_objects_and_time_reports_the_editing_time() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        for x in [0.0, 5.0, 10.0] {
            let line = Line::from_points(Vector3::new(x, 0.0, 0.0), Vector3::new(x, 4.0, 0.0));
            app.tabs[i].scene.add_entity(EntityType::Line(line));
        }

        succeeds(&mut app, |a| a.run_command_line("STATUS"));
        let history = app.command_line.history_plain_text();
        assert!(history.contains("3 objects in Drawing1.dwg"), "{history}");
        assert!(history.contains("Model space limits are"), "{history}");
        assert!(!history.contains("Unknown command"), "{history}");

        succeeds(&mut app, |a| a.run_command_line("TIME"));
        let history = app.command_line.history_plain_text();
        assert!(history.contains("  Total editing time:"), "{history}");
        assert!(!history.contains("Unknown command"), "{history}");
    }

    /// TIME adds the session time since the drawing was opened to its stored
    /// totals (Q1-008). The session is back-dated ten minutes rather than
    /// waiting ten minutes.
    #[test]
    fn time_reports_the_session_since_the_drawing_was_opened() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].session_offset = std::time::Duration::from_secs(600);

        app.tabs[i].scene.document.header.user_timer = true;
        succeeds(&mut app, |a| a.run_command_line("TIME"));
        let history = app.command_line.history_plain_text();
        assert!(
            history.contains("  Total editing time:     0 days 00:10:"),
            "{history}"
        );
        assert!(
            history.contains("  Elapsed timer (on):     0 days 00:10:"),
            "{history}"
        );
        type_at_prompt(&mut app, "");
    }

    /// A drawing of three lines from the origin, for STATUS and TIME.
    fn three_lines_app() -> OpenCADStudio {
        use codec::entities::Line;
        use codec::types::Vector3;
        use codec::EntityType;
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        for end in [(10.0, 0.0), (10.0, 5.0), (0.0, 5.0)] {
            let line =
                Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(end.0, end.1, 0.0));
            app.tabs[i].scene.add_entity(EntityType::Line(line));
        }
        app
    }

    /// STATUS through the command line counts the three lines and prints the limits
    /// and the extents of their box (PA1-004's proof).
    #[test]
    fn status_through_the_command_line_counts_three_lines_and_prints_limits() {
        let mut app = three_lines_app();
        succeeds(&mut app, |a| a.run_command_line("STATUS"));
        let history = app.command_line.history_plain_text();
        assert!(history.contains("3 objects in Drawing1.dwg"), "{history}");
        assert!(history.contains("Model space limits are"), "{history}");
        assert!(history.contains("Model space uses"), "{history}");
    }

    /// Types `line` one keystroke at a time and presses Enter, as a person does. It is
    /// an answer when a prompt is open, and a command when none is. An empty line is
    /// just Enter.
    fn type_at_prompt(app: &mut OpenCADStudio, line: &str) {
        for ch in line.chars() {
            let value = format!("{}{}", app.command_line.input, ch);
            let _ = app.update(crate::app::Message::CommandInput(value));
        }
        let _ = app.update(crate::app::Message::CommandSubmit);
    }

    /// TIME asks for an option and asks again after each answer, until Enter ends it.
    /// Each option prints its message, and an option changes the timer (PA1-003).
    #[test]
    fn time_prompt_answers_print_their_messages_and_ask_again_until_enter() {
        let mut app = three_lines_app();
        let i = app.active_tab;
        app.tabs[i].dirty = false;
        succeeds(&mut app, |a| a.run_command_line("TIME"));
        assert!(app.tabs[i].active_cmd.is_some(), "TIME asks for an option");

        type_at_prompt(&mut app, "OFF");
        assert!(!app.tabs[i].scene.document.header.user_timer);
        type_at_prompt(&mut app, "ON");
        assert!(app.tabs[i].scene.document.header.user_timer);
        app.tabs[i].scene.document.header.user_elapsed_time = 2.0;
        type_at_prompt(&mut app, "RESET");
        assert_eq!(app.tabs[i].scene.document.header.user_elapsed_time, 0.0);
        assert!(
            app.tabs[i].dirty,
            "a timer change marks the drawing changed"
        );

        let history = app.command_line.history_plain_text();
        for message in ["Timer off.", "Timer on.", "Timer reset to zero."] {
            assert!(history.contains(message), "{history}");
        }
        assert_eq!(
            history
                .matches("Enter option [Display/ON/OFF/Reset]:")
                .count(),
            4,
            "the prompt asks again after each answer: {history}"
        );
        assert!(app.tabs[i].active_cmd.is_some(), "the prompt is still open");

        type_at_prompt(&mut app, "");
        assert!(app.tabs[i].active_cmd.is_none(), "Enter ends TIME");
    }

    /// Display prints the report again. After RESET on an off timer the report reads
    /// zero, as the measured log does (PA1-003).
    #[test]
    fn time_display_reprints_the_report_and_reset_reads_zero() {
        let mut app = three_lines_app();
        let i = app.active_tab;
        app.tabs[i].scene.document.header.user_timer = false;
        app.tabs[i].scene.document.header.user_elapsed_time = 2.0;

        succeeds(&mut app, |a| a.run_command_line("TIME"));
        type_at_prompt(&mut app, "RESET");
        type_at_prompt(&mut app, "D");

        let history = app.command_line.history_plain_text();
        assert!(
            history.contains("  Elapsed timer (off):    0 days 00:00:00:000"),
            "{history}"
        );
        assert_eq!(
            history.matches("Times for this drawing:").count(),
            2,
            "the report prints at TIME and at Display: {history}"
        );
        type_at_prompt(&mut app, "");
    }

    /// TIME with an option on the line prints the report, then carries the option out
    /// at the prompt and asks again.
    #[test]
    fn time_typed_with_an_option_answers_the_prompt_after_its_report() {
        let mut app = three_lines_app();
        let i = app.active_tab;
        type_at_prompt(&mut app, "TIME ON");

        let history = app.command_line.history_plain_text();
        assert!(history.contains("Times for this drawing:"), "{history}");
        assert!(history.contains("Timer on."), "{history}");
        assert!(app.tabs[i].scene.document.header.user_timer);
        assert!(app.tabs[i].active_cmd.is_some(), "the prompt asks again");

        type_at_prompt(&mut app, "");
        assert!(app.tabs[i].active_cmd.is_none());
    }

    /// The next automatic save reads "<no modifications yet>" for an unchanged drawing
    /// and counts down once TIME has changed it (PA1-003).
    #[test]
    fn time_next_automatic_save_counts_down_only_after_a_change() {
        let mut app = three_lines_app();
        let i = app.active_tab;
        app.tabs[i].dirty = false;
        app.savetime_min = 10;

        succeeds(&mut app, |a| a.run_command_line("TIME"));
        assert!(
            app.command_line
                .history_plain_text()
                .contains("  Next automatic save in: <no modifications yet>"),
            "{}",
            app.command_line.history_plain_text()
        );
        type_at_prompt(&mut app, "OFF");
        type_at_prompt(&mut app, "D");
        let history = app.command_line.history_plain_text();
        assert!(
            history.contains("  Next automatic save in: 0 days 00:"),
            "{history}"
        );
        type_at_prompt(&mut app, "");
    }

    /// TIME ON, an edit and a save: the session joins the user timer, which keeps
    /// running, and the session restarts (TDUSRTIMER).
    #[test]
    fn a_save_adds_the_session_to_the_user_timer_while_it_is_on() {
        let mut app = three_lines_app();
        let i = app.active_tab;
        type_at_prompt(&mut app, "TIME ON");
        type_at_prompt(&mut app, "");
        app.tabs[i].session_offset = std::time::Duration::from_secs(600);
        app.tabs[i].dirty = true;
        let user_before = app.tabs[i].scene.document.header.user_elapsed_time;
        let total_before = app.tabs[i].scene.document.header.total_editing_time;

        app.record_user_save_times(i);

        // The save adds the session, which is ten minutes here, to the user timer and
        // to the editing total alike.
        let header = &app.tabs[i].scene.document.header;
        assert!(header.user_timer, "the timer keeps running after a save");
        let ten_minutes = 600.0 / 86_400.0;
        assert!(
            (header.user_elapsed_time - user_before - ten_minutes).abs() < 1e-6,
            "the session joins the user timer: {}",
            header.user_elapsed_time
        );
        assert!(
            (header.total_editing_time - total_before - ten_minutes).abs() < 1e-6,
            "the session joins the editing total: {}",
            header.total_editing_time
        );
        assert!(
            app.tabs[i].opened_at.elapsed() < std::time::Duration::from_secs(60),
            "the session restarts at the save"
        );
    }
}

#[cfg(test)]
mod unknown_command_tests {
    use crate::app::{Message, OpenCADStudio};
    use crate::ui::command_line::ranked_matches;

    fn fresh() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    /// Types `line` one keystroke at a time and presses Enter, as a person does.
    fn run_line(app: &mut OpenCADStudio, line: &str) {
        for ch in line.chars() {
            let value = format!("{}{}", app.command_line.input, ch);
            let _ = app.update(Message::CommandInput(value));
        }
        let _ = app.update(Message::CommandSubmit);
    }

    fn active_prompt(app: &OpenCADStudio) -> Option<String> {
        let i = app.active_tab;
        app.tabs[i].active_cmd.as_ref().map(|cmd| cmd.prompt())
    }

    fn error(app: &OpenCADStudio) -> String {
        app.command_line.last_error.clone().unwrap_or_default()
    }

    /// AutoCAD's text for a word that is not a command or alias.
    fn unknown(word: &str) -> String {
        format!("Unknown command \"{word}\".  Press F1 for help.")
    }

    #[test]
    fn an_unknown_word_reports_autocads_message_and_runs_nothing() {
        let mut app = fresh();
        run_line(&mut app, "XYZ");
        assert_eq!(error(&app), unknown("XYZ"));
        assert!(active_prompt(&app).is_none());
    }

    /// Enter on a partial word must not run the nearest suggestion: `BAC`
    /// would otherwise start BACKGROUND, and `CIRC` CIRCLE.
    #[test]
    fn a_partial_word_is_not_completed_on_enter() {
        for word in ["BAC", "CIRC"] {
            let mut app = fresh();
            run_line(&mut app, word);
            assert_eq!(error(&app), unknown(word), "{word}");
            assert!(active_prompt(&app).is_none(), "{word} started a command");
        }
    }

    /// DIM is the smart dimension command. It starts its own prompt and must not
    /// silently run DIMALIGNED, the nearest suggestion.
    #[test]
    fn dim_starts_the_smart_command_not_dimaligned() {
        let mut app = fresh();
        run_line(&mut app, "DIM");
        assert!(error(&app).is_empty(), "DIM is a known command");
        let prompt = active_prompt(&app).expect("DIM prompt");
        assert!(
            prompt.contains("Select objects or specify first extension line origin"),
            "{prompt}"
        );
        assert!(!prompt.contains("DIMALIGNED"), "{prompt}");
    }

    /// The suggestion list stays on screen while typing, but nothing in it is
    /// chosen until the person moves the highlight.
    #[test]
    fn typing_shows_suggestions_without_choosing_one() {
        let mut app = fresh();
        for ch in "CIRC".chars() {
            let value = format!("{}{}", app.command_line.input, ch);
            let _ = app.update(Message::CommandInput(value));
        }
        assert!(!app.command_line.autocomplete_matches().is_empty());
        assert_eq!(app.command_line.selected_suggestion(), None);
    }

    /// A suggestion the person highlights with the arrow keys is what Enter runs,
    /// as AutoCAD's AutoComplete does.
    #[test]
    fn an_arrow_highlighted_suggestion_runs_on_enter() {
        let mut app = fresh();
        let matches = ranked_matches(
            "CIRC",
            &app.command_line.dynamic_commands,
            &app.command_line.command_aliases,
        );
        assert!(matches.len() >= 2, "CIRC needs two suggestions: {matches:?}");
        for ch in "CIRC".chars() {
            let value = format!("{}{}", app.command_line.input, ch);
            let _ = app.update(Message::CommandInput(value));
        }
        let _ = app.update(Message::CommandHistoryNext);
        let _ = app.update(Message::CommandHistoryNext);
        let _ = app.update(Message::CommandSubmit);
        let i = app.active_tab;
        assert_eq!(app.tabs[i].last_cmd.as_deref(), Some(matches[1].as_str()));
        assert!(error(&app).is_empty(), "got: {}", error(&app));
    }

    /// DTEXT is AutoCAD's name for TEXT and runs the same single-line text
    /// command with the same prompts.
    #[test]
    fn dtext_runs_text_with_the_same_prompts() {
        let mut text = fresh();
        run_line(&mut text, "TEXT");
        let expected = active_prompt(&text).expect("TEXT starts a prompt");
        let mut dtext = fresh();
        run_line(&mut dtext, "DTEXT");
        assert!(error(&dtext).is_empty(), "got: {}", error(&dtext));
        assert_eq!(active_prompt(&dtext).as_deref(), Some(expected.as_str()));
    }
}

/// Typed transparent commands and the repeat of the last command (CD1-001,
/// CD1-002, CD1-013).
#[cfg(test)]
mod typed_transparent_tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::{Message, OpenCADStudio};

    fn fresh_line() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        succeeds(&mut app, |a| a.dispatch_command("LINE"));
        app
    }

    fn active(app: &OpenCADStudio) -> Option<&'static str> {
        app.tabs[app.active_tab].active_cmd.as_deref().map(|cmd| cmd.name())
    }

    fn history(app: &OpenCADStudio) -> String {
        app.command_line.history_plain_text()
    }

    /// Types `line` one keystroke at a time and presses Enter, as a person does.
    fn type_and_submit(app: &mut OpenCADStudio, line: &str) {
        for ch in line.chars() {
            let value = format!("{}{}", app.command_line.input, ch);
            let _ = app.update(Message::CommandInput(value));
        }
        let _ = app.update(Message::CommandSubmit);
    }

    #[test]
    fn a_typed_transparent_pan_runs_at_a_running_prompt_and_the_line_stays() {
        let mut app = fresh_line();
        type_and_submit(&mut app, "'PAN");
        assert!(app.tabs[app.active_tab].pan_mode, "'PAN ran");
        assert_eq!(active(&app), Some("LINE"));
        assert!(!history(&app).contains("Point or option keyword required."));
    }

    #[test]
    fn a_typed_transparent_zoom_window_parks_the_line_and_resumes_it() {
        let mut app = fresh_line();
        type_and_submit(&mut app, "'ZOOM W");
        assert_eq!(active(&app), Some("ZOOM WINDOW"));
        assert!(app.tabs[app.active_tab].transparent_resume);
        let _ = app.update(Message::CommandEscape);
        assert_eq!(active(&app), Some("LINE"));
        assert!(!app.tabs[app.active_tab].transparent_resume);
    }

    #[test]
    fn a_transparent_command_read_from_a_script_line_runs_whole() {
        let mut app = fresh_line();
        let _ = app.feed_script_line("'PAN");
        assert!(app.tabs[app.active_tab].pan_mode);
        assert_eq!(active(&app), Some("LINE"));
    }

    #[test]
    fn a_bare_apostrophe_or_a_non_transparent_quoted_command_keeps_its_route() {
        let mut app = fresh_line();
        type_and_submit(&mut app, "'");
        assert_eq!(active(&app), Some("LINE"), "a bare apostrophe cancels nothing");
        type_and_submit(&mut app, "'LINE");
        assert_eq!(active(&app), Some("LINE"));
    }

    /// A prefixed name is transparent as the bare name is (CD1-002).
    #[test]
    fn an_underscore_prefixed_transparent_command_does_not_cancel_the_line() {
        let mut app = fresh_line();
        succeeds(&mut app, |a| a.dispatch_command("'_PAN"));
        assert!(app.tabs[app.active_tab].pan_mode);
        assert_eq!(active(&app), Some("LINE"));
    }

    /// CAL is transparent: an inline expression shows its value and the line
    /// goes on; the bare form parks the line while its prompt is up.
    #[test]
    fn a_quoted_cal_does_not_cancel_the_running_command() {
        let mut app = fresh_line();
        succeeds(&mut app, |a| a.dispatch_command("'CAL 2+3"));
        assert_eq!(active(&app), Some("LINE"));
        assert!(history(&app).contains("= 5"));

        succeeds(&mut app, |a| a.dispatch_command("'CAL"));
        assert_eq!(active(&app), Some("CAL"));
        assert!(app.tabs[app.active_tab].suspended_cmd.is_some());
        let _ = app.update(Message::CommandEscape);
        assert_eq!(active(&app), Some("LINE"));
        assert!(app.tabs[app.active_tab].suspended_cmd.is_none());
    }
}
