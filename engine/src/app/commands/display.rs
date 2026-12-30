use super::*;

impl OpenCADStudio {
    pub(super) fn dispatch_display(&mut self, cmd: &str, i: usize) -> Option<Task<Message>> {
        match cmd {
            // Interactive pan: left-drag pans the view until Esc. The only pan
            // path when there is no middle mouse button (trackpad / web).
            "PAN" => {
                self.tabs[i].pan_mode = true;
                self.clear_navigation_hover(i);
                self.command_line
                    .push_output(crate::t!("PAN: drag with the left mouse button. Press Esc to exit.").as_ref());
            }

            // ── TABLE structure and cell editing ───────────────────────────────
            cmd if cmd.starts_with("TABLE ") => {
                let rest = cmd.trim_start_matches("TABLE").trim();
                #[derive(Clone)]
                enum TableAction {
                    Cell(usize, usize, String),
                    InsertRow(usize),
                    DeleteRow(usize),
                    InsertColumn(usize),
                    DeleteColumn(usize),
                    Merge(usize, usize, usize, usize),
                    Unmerge(usize, usize),
                    RowHeight(usize, f64),
                    ColumnWidth(usize, f64),
                    Lock(usize, usize, bool),
                    Block(usize, usize, String),
                    Formula(usize, usize, String),
                    Field(usize, usize, codec::Handle),
                }
                let words: Vec<&str> = rest.split_whitespace().collect();
                let integer = |index: usize| {
                    words.get(index).and_then(|value| value.parse::<usize>().ok())
                };
                let real = |index: usize| {
                    words.get(index).and_then(|value| value.parse::<f64>().ok())
                };
                let action = match words.first().map(|word| word.to_ascii_uppercase()).as_deref() {
                    Some("CELL") => {
                        let parts: Vec<&str> = rest.splitn(4, char::is_whitespace).collect();
                        match (integer(1), integer(2)) {
                            (Some(row), Some(column)) => Some(TableAction::Cell(
                                row,
                                column,
                                parts.get(3).copied().unwrap_or("").to_string(),
                            )),
                            _ => None,
                        }
                    }
                    Some("INSERTROW") => integer(1).map(TableAction::InsertRow),
                    Some("DELETEROW") => integer(1).map(TableAction::DeleteRow),
                    Some("INSERTCOLUMN") | Some("INSERTCOL") => {
                        integer(1).map(TableAction::InsertColumn)
                    }
                    Some("DELETECOLUMN") | Some("DELETECOL") => {
                        integer(1).map(TableAction::DeleteColumn)
                    }
                    Some("MERGE") => match (integer(1), integer(2), integer(3), integer(4)) {
                        (Some(r1), Some(c1), Some(r2), Some(c2)) => {
                            Some(TableAction::Merge(r1, c1, r2, c2))
                        }
                        _ => None,
                    },
                    Some("UNMERGE") => match (integer(1), integer(2)) {
                        (Some(row), Some(column)) => Some(TableAction::Unmerge(row, column)),
                        _ => None,
                    },
                    Some("ROWHEIGHT") => match (integer(1), real(2)) {
                        (Some(row), Some(height)) if height > 0.0 => {
                            Some(TableAction::RowHeight(row, height))
                        }
                        _ => None,
                    },
                    Some("COLUMNWIDTH") | Some("COLWIDTH") => match (integer(1), real(2)) {
                        (Some(column), Some(width)) if width > 0.0 => {
                            Some(TableAction::ColumnWidth(column, width))
                        }
                        _ => None,
                    },
                    Some("LOCK") => match (integer(1), integer(2), words.get(3)) {
                        (Some(row), Some(column), Some(value)) => Some(TableAction::Lock(
                            row,
                            column,
                            !value.eq_ignore_ascii_case("OFF"),
                        )),
                        _ => None,
                    },
                    Some("BLOCK") => {
                        let parts: Vec<&str> = rest.splitn(4, char::is_whitespace).collect();
                        match (integer(1), integer(2), parts.get(3)) {
                            (Some(row), Some(column), Some(name)) if !name.trim().is_empty() => {
                                Some(TableAction::Block(row, column, name.trim().to_string()))
                            }
                            _ => None,
                        }
                    }
                    Some("FORMULA") => {
                        let parts: Vec<&str> = rest.splitn(4, char::is_whitespace).collect();
                        match (integer(1), integer(2), parts.get(3)) {
                            (Some(row), Some(column), Some(expression))
                                if !expression.trim().is_empty() =>
                            {
                                Some(TableAction::Formula(
                                    row,
                                    column,
                                    expression.trim().to_string(),
                                ))
                            }
                            _ => None,
                        }
                    }
                    Some("FIELD") => match (integer(1), integer(2), words.get(3)) {
                        (Some(row), Some(column), Some(value)) => {
                            u64::from_str_radix(value.trim_start_matches("0x"), 16)
                                .ok()
                                .map(|handle| {
                                    TableAction::Field(
                                        row,
                                        column,
                                        codec::Handle::new(handle),
                                    )
                                })
                        }
                        _ => None,
                    },
                    _ => None,
                };
                let Some(action) = action else {
                    self.command_line.push_info(
                        crate::t!("Usage: TABLE CELL | INSERTROW | DELETEROW | INSERTCOL | DELETECOL | MERGE | UNMERGE | ROWHEIGHT | COLWIDTH | LOCK | BLOCK | FORMULA | FIELD").as_ref(),
                    );
                    return Some(Task::none());
                };
                let Some(selected_handles) = self.selected_edit_targets(i, |_| true) else {
                    self.command_line
                        .push_error(crate::t!("TABLE: select a table first.").as_ref());
                    return Some(Task::none());
                };
                if selected_handles.is_empty() {
                    return Some(Task::none());
                }
                let block_handle = if let TableAction::Block(_, _, name) = &action {
                    self.tabs[i]
                        .scene
                        .document
                        .block_records
                        .iter()
                        .find(|record| record.name.eq_ignore_ascii_case(name))
                        .map(|record| record.handle)
                } else {
                    None
                };
                if matches!(action, TableAction::Block(_, _, _)) && block_handle.is_none() {
                    self.command_line.push_error(
                        crate::t!("TABLE: block definition not found.").as_ref(),
                    );
                    return Some(Task::none());
                }
                if let TableAction::Field(_, _, field_handle) = &action {
                    if !self.tabs[i].scene.document.fields.contains_key(field_handle) {
                        self.command_line.push_error(
                            crate::t!("TABLE: field handle not found.").as_ref(),
                        );
                        return Some(Task::none());
                    }
                }
                self.push_undo_snapshot(i, "TABLE EDIT");
                let mut changed = false;
                for handle in &selected_handles {
                    let Some(codec::EntityType::Table(table)) =
                        self.tabs[i].scene.document.get_entity_mut(*handle)
                    else {
                        continue;
                    };
                    // `changed` tracks this table while the action runs.
                    let changed_before = std::mem::take(&mut changed);
                    match &action {
                        TableAction::Cell(row, column, text) => {
                            if let Some(cell) = table.cell_mut(*row, *column) {
                                use codec::entities::table::CellStateFlags;
                                if !cell.state.intersects(
                                    CellStateFlags::CONTENT_LOCKED
                                        | CellStateFlags::CONTENT_READ_ONLY,
                                ) {
                                    cell.set_text(text);
                                    changed = true;
                                }
                            }
                        }
                        TableAction::InsertRow(row) if *row <= table.row_count() => {
                            let height = table
                                .rows
                                .get((*row).min(table.row_count().saturating_sub(1)))
                                .map(|row| row.height)
                                .unwrap_or(0.5);
                            table.insert_row(*row);
                            table.set_row_height(*row, height);
                            changed = true;
                        }
                        TableAction::DeleteRow(row)
                            if table.row_count() > 1 && *row < table.row_count() =>
                        {
                            table.remove_row(*row);
                            changed = true;
                        }
                        TableAction::InsertColumn(column) if *column <= table.column_count() => {
                            let width = table
                                .columns
                                .get((*column).min(table.column_count().saturating_sub(1)))
                                .map(|column| column.width)
                                .unwrap_or(2.0);
                            table.insert_column(*column, width);
                            changed = true;
                        }
                        TableAction::DeleteColumn(column)
                            if table.column_count() > 1 && *column < table.column_count() =>
                        {
                            table.remove_column(*column);
                            changed = true;
                        }
                        TableAction::Merge(r1, c1, r2, c2)
                            if *r1 < table.row_count()
                                && *r2 < table.row_count()
                                && *c1 < table.column_count()
                                && *c2 < table.column_count() =>
                        {
                            table.merge_cells(codec::entities::table::CellRange::new(
                                (*r1).min(*r2),
                                (*c1).min(*c2),
                                (*r1).max(*r2),
                                (*c1).max(*c2),
                            ));
                            changed = true;
                        }
                        TableAction::Unmerge(row, column) => {
                            table.unmerge_cell(*row, *column);
                            changed = true;
                        }
                        TableAction::RowHeight(row, height) if *row < table.row_count() => {
                            table.set_row_height(*row, *height);
                            changed = true;
                        }
                        TableAction::ColumnWidth(column, width)
                            if *column < table.column_count() =>
                        {
                            table.set_column_width(*column, *width);
                            changed = true;
                        }
                        TableAction::Lock(row, column, locked) => {
                            if let Some(cell) = table.cell_mut(*row, *column) {
                                use codec::entities::table::CellStateFlags;
                                cell.state.set(CellStateFlags::CONTENT_LOCKED, *locked);
                                cell.state.set(CellStateFlags::FORMAT_LOCKED, *locked);
                                changed = true;
                            }
                        }
                        TableAction::Block(row, column, _) => {
                            if let (Some(handle), Some(cell)) =
                                (block_handle, table.cell_mut(*row, *column))
                            {
                                use codec::entities::table::{
                                    CellContent, CellStateFlags, CellType,
                                };
                                if !cell.state.intersects(
                                    CellStateFlags::CONTENT_LOCKED
                                        | CellStateFlags::CONTENT_READ_ONLY,
                                ) {
                                    cell.contents.clear();
                                    cell.contents.push(CellContent::block(handle));
                                    cell.cell_type = CellType::Block;
                                    changed = true;
                                }
                            }
                        }
                        TableAction::Formula(row, column, expression) => {
                            if let Some(cell) = table.cell_mut(*row, *column) {
                                use codec::entities::table::CellStateFlags;
                                if !cell.state.intersects(
                                    CellStateFlags::CONTENT_LOCKED
                                        | CellStateFlags::CONTENT_READ_ONLY,
                                ) {
                                    let formula = if expression.starts_with('=') {
                                        expression.clone()
                                    } else {
                                        format!("={expression}")
                                    };
                                    cell.set_text(&formula);
                                    changed = true;
                                }
                            }
                        }
                        TableAction::Field(row, column, field_handle) => {
                            let mut attached = false;
                            if let Some(cell) = table.cell_mut(*row, *column) {
                                use codec::entities::table::{
                                    CellContent, CellStateFlags, CellType,
                                };
                                if !cell.state.intersects(
                                    CellStateFlags::CONTENT_LOCKED
                                        | CellStateFlags::CONTENT_READ_ONLY,
                                ) {
                                    let mut content = CellContent::text("");
                                    content.field_handle = Some(*field_handle);
                                    cell.contents.clear();
                                    cell.contents.push(content);
                                    cell.cell_type = CellType::Text;
                                    attached = true;
                                }
                            }
                            if attached {
                                if !table.field_handles.contains(field_handle) {
                                    table.field_handles.push(*field_handle);
                                }
                                changed = true;
                            }
                        }
                        _ => {}
                    }
                    if changed {
                        // The stored picture no longer shows the cells: draw
                        // from them, and redraw the picture.
                        table.block_record_handle = None;
                    }
                    changed |= changed_before;
                }
                if changed {
                    self.invalidate_property_targets(i, &selected_handles);
                    self.tabs[i].dirty = true;
                    self.refresh_properties();
                    self.command_line
                        .push_output(crate::t!("TABLE: edit applied.").as_ref());
                } else {
                    self.command_line
                        .push_error(crate::t!(
                            "TABLE: row/column is out of range or the cell is locked."
                        ).as_ref());
                }
            }

            // ── UCSICON — toggle UCS icon visibility on all viewports ────────────
            // UCSICON ON       — show UCS icon in all viewports
            // UCSICON OFF      — hide UCS icon in all viewports
            // UCSICON NOORIGIN — show icon but not at origin (show at corner)
            // UCSICON ORIGIN   — show icon at UCS origin
            "UCSICON" => {
                use crate::command::KeywordCommand;
                let c = KeywordCommand::new(
                    "UCSICON",
                    "UCSICON  [On / Off / NoOrigin / Origin]:",
                    vec![
                        ("On", "ON", None),
                        ("Off", "OFF", None),
                        ("NoOrigin", "NOORIGIN", None),
                        ("Origin", "ORIGIN", None),
                    ],
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("UCSICON ") => {
                let sub = cmd.split_whitespace().nth(1).unwrap_or("").to_uppercase();
                match sub.as_str() {
                    "ON" | "OFF" | "NOORIGIN" | "ORIGIN" => {
                        self.push_undo_snapshot(i, "UCSICON");
                        let visible = sub != "OFF";
                        let at_origin = sub == "ORIGIN";
                        // Update model-space icon flags.
                        self.show_ucs_icon = visible;
                        self.ribbon.set_ucs_icon(visible);
                        if sub == "NOORIGIN" || sub == "ORIGIN" {
                            self.ucs_icon_at_origin = at_origin;
                        }
                        let mut count = 0usize;
                        for entity in self.tabs[i].scene.document.entities_mut() {
                            if let codec::EntityType::Viewport(vp) = entity {
                                vp.status.ucs_icon_visible = visible;
                                if sub == "NOORIGIN" || sub == "ORIGIN" {
                                    vp.status.ucs_icon_at_origin = at_origin;
                                }
                                count += 1;
                            }
                        }
                        self.tabs[i].dirty = true;
                        self.command_line.push_output(
                            crate::tf!(
                                "UCSICON {sub}: updated {count} viewport(s) + model space.",
                                sub = sub,
                                count = count
                            )
                            .as_ref(),
                        );
                    }
                    "" => {
                        // Bare UCSICON toggles visibility.
                        self.push_undo_snapshot(i, "UCSICON");
                        let visible = !self.show_ucs_icon;
                        self.show_ucs_icon = visible;
                        self.ribbon.set_ucs_icon(visible);
                        for entity in self.tabs[i].scene.document.entities_mut() {
                            if let codec::EntityType::Viewport(vp) = entity {
                                vp.status.ucs_icon_visible = visible;
                            }
                        }
                        self.tabs[i].dirty = true;
                        let state = if visible { "ON" } else { "OFF" };
                        self.command_line
                            .push_output(crate::tf!("UCSICON {state}", state = state).as_ref());
                    }
                    _ => {
                        self.command_line
                            .push_info(crate::t!("Usage: UCSICON ON | OFF | NOORIGIN | ORIGIN").as_ref());
                    }
                }
            }

            // ── NAVVCUBE — toggle ViewCube visibility ────────────────────────────
            "NAVVCUBE" => {
                return Some(Task::done(Message::ToggleViewCube));
            }

            // ── LIMITS — drawing/grid boundary for the active space ─────────────
            "LIMITS" => {
                use crate::modules::view::limits::LimitsCommand;
                let (min, max) = self.tabs[i]
                    .scene
                    .current_drawing_limits()
                    .unwrap_or((glam::DVec2::ZERO, glam::DVec2::new(12.0, 9.0)));
                let command = LimitsCommand::new(min, max);
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
            }
            "LIMITS ON" | "LIMITS OFF" => {
                let enabled = cmd.ends_with("ON");
                if self.tabs[i].scene.drawing_limit_check_enabled() != enabled {
                    self.push_undo_snapshot(i, "LIMITS");
                    self.tabs[i].scene.set_drawing_limit_check(enabled);
                    self.tabs[i].dirty = true;
                }
                self.command_line.push_output(crate::t!(if enabled {
                    "Limits checking ON."
                } else {
                    "Limits checking OFF."
                }).as_ref());
            }
            cmd if cmd.starts_with("LIMITS SET ") => {
                let tokens: Vec<&str> = cmd["LIMITS SET ".len()..].split_whitespace().collect();
                let values: Result<Vec<f64>, _> =
                    tokens.iter().map(|value| value.parse()).collect();
                let Ok(values) = values else {
                    self.command_line
                        .push_error(crate::t!("LIMITS: four numeric coordinates required.").as_ref());
                    return Some(Task::none());
                };
                if tokens.len() != 4 || !values.iter().all(|value| value.is_finite()) {
                    self.command_line
                        .push_error(crate::t!("LIMITS: four finite numeric coordinates required.").as_ref());
                } else {
                    let first = glam::DVec2::new(values[0], values[1]);
                    let opposite = glam::DVec2::new(values[2], values[3]);
                    let min = first.min(opposite);
                    let max = first.max(opposite);
                    if min.x == max.x || min.y == max.y {
                        self.command_line
                            .push_error(crate::t!("LIMITS: corners must define a non-zero area.").as_ref());
                    } else {
                        self.push_undo_snapshot(i, "LIMITS");
                        self.tabs[i].scene.set_current_drawing_limits(min, max);
                        self.tabs[i].dirty = true;
                        // The numbers take the drawing's LUPREC, as LIST and DIST do. The
                        // wording stays the catalog's (keyed by its template), so the
                        // translations still apply.
                        let rendered = format!(
                            "Drawing limits: {},{} to {},{}.",
                            crate::i18n::FormatValue(&crate::entities::common::format_length(
                                min.x
                            )),
                            crate::i18n::FormatValue(&crate::entities::common::format_length(
                                min.y
                            )),
                            crate::i18n::FormatValue(&crate::entities::common::format_length(
                                max.x
                            )),
                            crate::i18n::FormatValue(&crate::entities::common::format_length(
                                max.y
                            )),
                        );
                        self.command_line.push_output(
                            crate::i18n::translate_format(
                                "Drawing limits: {:.4},{:.4} to {:.4},{:.4}.",
                                rendered,
                            )
                            .as_ref(),
                        );
                    }
                }
            }

            // ── PROPERTIES — toggle Properties panel visibility ──────────────────
            "PROPERTIES" | "PROPS" => {
                return Some(Task::done(Message::ToggleProperties));
            }

            // ── FILETAB — toggle file/document tabs ──────────────────────────────
            "FILETAB" => {
                return Some(Task::done(Message::ToggleFileTabs));
            }

            // ── LAYOUTTAB — toggle layout/paper-space tabs ───────────────────────
            "LAYOUTTAB" => {
                return Some(Task::done(Message::ToggleLayoutTabs));
            }

            // ── REDRAW / REGEN ──────────────────────────────────────────────
            // REDRAW — force a full re-rasterize of the current viewport next
            // frame, WITHOUT touching the DB (never bumps geometry_epoch /
            // block_epoch, never pushes undo). Scope: Active. This arm does not
            // itself clear previews or cancel commands (the normal non-transparent
            // dispatch teardown, commands/mod.rs:90-96, governs that separately);
            // it only queues a per-viewport cache invalidation.
            "REDRAW" => {
                use crate::scene::ViewportRefreshScope;
                self.tabs[i].scene.request_refresh(ViewportRefreshScope::Active);
                self.command_line.push_output(crate::t!("REDRAW: viewport refreshed.").as_ref());
                return Some(Task::none());
            }
            // REDRAWALL — force re-rasterize of every generated viewport.
            "REDRAWALL" => {
                use crate::scene::ViewportRefreshScope;
                self.tabs[i].scene.request_refresh(ViewportRefreshScope::All);
                self.command_line.push_output(crate::t!("REDRAWALL: viewports refreshed.").as_ref());
                return Some(Task::none());
            }
            // Rebuild tessellation caches without modifying the document.
            "REGEN" | "REGENALL" => {
                // A regen is a field evaluation event (FIELDEVAL bit 16). Field text
                // it rewrites is an undo step and a change to the drawing, as
                // UPDATEFIELD makes it; a regen that changes nothing is neither.
                self.push_undo_snapshot(i, "REGEN");
                let (changed, _found) = self.tabs[i].scene.update_fields(16, None);
                if changed > 0 {
                    self.tabs[i].dirty = true;
                }
                self.finish_pending_history(i);
                // Empty the glyph atlas first: glyphs it refused while full are laid out
                // again, and the next full atlas reports its refusal again.
                crate::scene::text::sdf_atlas::reset_font_entries();
                self.tabs[i].scene.populate_meshes_from_document();
                self.command_line.push_output(crate::t!("REGEN: regenerated model.").as_ref());
                return Some(Task::none());
            }

            // ── Drafting aids — same toggles the status-bar pills drive, also
            //    reachable by name from the command line. ─────────────────────────
            // GRID — its spacing prompt. F7 shows or hides the grid (run_action).
            "GRID" => {
                return Some(self.start_spacing_aid_prompt(
                    crate::app::drafting_settings::SpacingAid::Grid,
                ));
            }
            // GRID ON | OFF, GRID <spacing> | <x>,<y>, GRID ASPECT <x> <y>.
            cmd if cmd.starts_with("GRID ") => {
                let args = &cmd["GRID ".len()..];
                return Some(self.spacing_aid_command(
                    crate::app::drafting_settings::SpacingAid::Grid,
                    args,
                ));
            }
            // SNAP — its spacing prompt. F9 toggles grid snap (run_action).
            "SNAP" => {
                return Some(self.start_spacing_aid_prompt(
                    crate::app::drafting_settings::SpacingAid::Snap,
                ));
            }
            // SNAP ON | OFF, SNAP <spacing> | <x>,<y>, SNAP ASPECT <x> <y>.
            cmd if cmd.starts_with("SNAP ") => {
                let args = &cmd["SNAP ".len()..];
                return Some(self.spacing_aid_command(
                    crate::app::drafting_settings::SpacingAid::Snap,
                    args,
                ));
            }
            // ISOPLANE — cycle the isometric drafting axis pair (F5).
            "ISOPLANE" => {
                return Some(Task::done(Message::CycleIsoPlane));
            }
            cmd if cmd.starts_with("ISOPLANE ") => {
                let plane = match cmd.trim_start_matches("ISOPLANE").trim() {
                    "LEFT" | "L" => Some(crate::app::settings::IsoPlane::Left),
                    "TOP" | "T" => Some(crate::app::settings::IsoPlane::Top),
                    "RIGHT" | "R" => Some(crate::app::settings::IsoPlane::Right),
                    _ => None,
                };
                if let Some(plane) = plane {
                    return Some(Task::done(Message::SetIsoPlane(plane)));
                }
                self.command_line
                    .push_error(crate::t!("ISOPLANE: expected Left, Top, or Right.").as_ref());
            }
            // ISODRAFT — enable or disable isometric drafting.
            "ISODRAFT" => {
                return Some(Task::done(Message::ToggleIsometricDrafting));
            }
            cmd if cmd.starts_with("ISODRAFT ") => {
                let requested = match cmd.trim_start_matches("ISODRAFT").trim() {
                    "1" | "ON" => Some(true),
                    "0" | "OFF" => Some(false),
                    _ => None,
                };
                match requested {
                    Some(value) if value != self.isometric_drafting => {
                        return Some(Task::done(Message::ToggleIsometricDrafting));
                    }
                    Some(_) => {}
                    None => self
                        .command_line
                        .push_error(crate::t!("ISODRAFT: expected On or Off.").as_ref()),
                }
            }
            // POLAR — toggle polar tracking.
            "POLAR" => {
                return Some(Task::done(Message::TogglePolar));
            }
            // DSETTINGS / OSNAP — open the drafting-settings popup, which is OCS's
            // settings surface (the persisted DYN/ORTHO/POLAR/OSNAP prefs).
            "DSETTINGS" | "OSNAP" => {
                return Some(Task::done(Message::ToggleSnapPopup));
            }
            // UNITS — length and angle formats, plus the insertion unit. The
            // status-bar button covers the length format alone; everything else
            // about how this drawing writes numbers is here.
            "UNITS" | "DDUNITS" => {
                return Some(Task::done(Message::OpenDrawingUnits));
            }
            // UNITS SET — the `-UNITS` flow's last step (see dash_forms.rs).
            cmd if cmd.starts_with("UNITS SET ") => {
                self.set_units_line(i, &cmd["UNITS SET ".len()..]);
                return Some(Task::none());
            }

            // ── CLEANSCREEN — collapse the surrounding panels for a full canvas ──
            "CLEANSCREEN" => {
                return Some(Task::done(Message::ToggleCleanScreen));
            }
            // ── QUICKPROPERTIES — toggle the floating quick-properties readout ───
            "QUICKPROPERTIES" => {
                return Some(Task::done(Message::ToggleQuickProperties));
            }

            // ── TOOLPALETTES opens the Tool Palettes window; TOOLPALETTESCLOSE closes it ──
            "TOOLPALETTES" => self.set_tool_palettes_palette(true),
            "TOOLPALETTESCLOSE" => self.set_tool_palettes_palette(false),

            // ── XDATA — read/write extended entity data ──────────────────────────
            // XDATA LIST             — show all xdata records on selected entities
            // XDATA SET <app> <str>  — append a string xdata value for <app>
            // XDATA CLEAR            — remove all xdata from selected entities
            // XDATA CLEAR <app>      — remove xdata for a specific application
            "XDATA" => {
                use crate::command::SelectThenKeywordCommand;
                let has_sel = !self.tabs[i].scene.selected_entities().is_empty();
                let c = SelectThenKeywordCommand::new(
                    "XDATA",
                    "XDATA  [List / Clear]  (SET <app> <value> by typing):",
                    vec![("List", "LIST", None), ("Clear", "CLEAR", None)],
                    has_sel,
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("XDATA ") => {
                use codec::xdata::{ExtendedDataRecord, XDataValue};
                let rest = cmd.trim_start_matches("XDATA").trim();
                let parts: Vec<&str> = rest.splitn(3, char::is_whitespace).collect();
                let sub = parts.first().map(|s| s.to_uppercase()).unwrap_or_default();
                let selected_handles: Vec<codec::Handle> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .iter()
                    .map(|(h, _)| *h)
                    .collect();
                if selected_handles.is_empty() {
                    self.command_line
                        .push_error(crate::t!("XDATA: select entities first.").as_ref());
                } else {
                    match sub.as_str() {
                        "LIST" | "" => {
                            for sh in &selected_handles {
                                if let Some(entity) = self.tabs[i].scene.document.get_entity(*sh) {
                                    let xd = &entity.common().extended_data;
                                    if xd.is_empty() {
                                        self.command_line
                                            .push_output(crate::tf!("  {:x}: no xdata.", sh.value()).as_ref());
                                    } else {
                                        for rec in xd.records() {
                                            self.command_line.push_output(crate::tf!(
                                                "  {:x} [{}]: {} value(s)",
                                                sh.value(),
                                                rec.application_name,
                                                rec.values.len()
                                            ).as_ref());
                                            for v in &rec.values {
                                                self.command_line
                                                    .push_output(crate::tf!("    {:?}", v).as_ref());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        "SET" => {
                            let app = parts.get(1).copied().unwrap_or("OpenCADStudio");
                            let val = parts.get(2).copied().unwrap_or("");
                            let mut editable = selected_handles.clone();
                            self.retain_unlocked_targets(i, &mut editable);
                            if editable.is_empty() {
                                return Some(Task::none());
                            }
                            self.push_undo_snapshot(i, "XDATA SET");
                            for sh in &editable {
                                if let Some(entity) =
                                    self.tabs[i].scene.document.get_entity_mut(*sh)
                                {
                                    let mut rec = ExtendedDataRecord::new(app);
                                    rec.add_value(XDataValue::String(val.to_string()));
                                    entity.common_mut().extended_data.add_record(rec);
                                }
                            }
                            self.tabs[i].dirty = true;
                            self.command_line.push_output(
                                crate::tf!(
                                    "XDATA: set [{app}] = \"{val}\" on {} entity/entities.",
                                    editable.len(); app = app, val = val
                                )
                                .as_ref(),
                            );
                        }
                        "CLEAR" => {
                            let app_filter = parts.get(1).copied();
                            let mut editable = selected_handles.clone();
                            self.retain_unlocked_targets(i, &mut editable);
                            if editable.is_empty() {
                                return Some(Task::none());
                            }
                            self.push_undo_snapshot(i, "XDATA CLEAR");
                            for sh in &editable {
                                if let Some(entity) =
                                    self.tabs[i].scene.document.get_entity_mut(*sh)
                                {
                                    let xd = &mut entity.common_mut().extended_data;
                                    if let Some(app) = app_filter {
                                        // Rebuild without the matching app.
                                        let kept: Vec<_> = xd
                                            .records()
                                            .iter()
                                            .filter(|r| r.application_name != app)
                                            .cloned()
                                            .collect();
                                        xd.clear();
                                        for r in kept {
                                            xd.add_record(r);
                                        }
                                    } else {
                                        xd.clear();
                                    }
                                }
                            }
                            self.tabs[i].dirty = true;
                            self.command_line.push_output(crate::t!("XDATA: cleared.").as_ref());
                        }
                        _ => {
                            self.command_line
                                .push_info(crate::t!("Usage: XDATA LIST | SET <app> <value> | CLEAR [app]").as_ref());
                        }
                    }
                }
            }

            // ── EXTRUDE ────────────────────────────────────────────────────
            "EXTRUDE" => {
                use crate::modules::insert::solid3d_cmds::ExtrudeCommand;
                // A preselection becomes the complete source set; otherwise
                // the interactive command gathers any number of profiles.
                let selected: Vec<_> = self.tabs[i].scene.selected_entities().into_iter().collect();
                let color = self.tabs[i].scene.layer_color(&self.tabs[i].active_layer);
                if !selected.is_empty() {
                    let mut cmd = ExtrudeCommand::new_named(cmd, color);
                    let first_curve = selected
                        .iter()
                        .find_map(|(_, entity)| crate::entities::curve::entity_curve(entity));
                    let anchor = first_curve
                        .as_ref()
                        .map(|curve| glam::DVec3::from_array(curve.plane.origin))
                        .unwrap_or(glam::DVec3::ZERO);
                    let direction = first_curve
                        .and_then(|curve| curve.plane.normal())
                        .map(glam::DVec3::from_array);
                    cmd.set_preselection(
                        selected
                            .iter()
                            .map(|(handle, entity)| (*handle, (*entity).clone()))
                            .collect(),
                        anchor,
                        direction,
                    );
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    let cmd = ExtrudeCommand::new_named(cmd, color);
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                }
            }

            "THICKEN" => {
                use crate::modules::insert::solid3d_cmds::ThickenCommand;
                let selected = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(handle, entity)| (handle, entity.clone()))
                    .collect();
                let command = ThickenCommand::new(selected);
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
            }

            "PRESSPULL" => {
                use crate::modules::insert::solid3d_cmds::PresspullCommand;
                let color = self.tabs[i].scene.layer_color(&self.tabs[i].active_layer);
                let mut command = PresspullCommand::new(color);
                command.set_isolines(crate::entities::solid3d::clamp_header_isolines(self.tabs[i].scene.document.header.isolines));
                command.set_preselection(self.presspull_preselection());
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
            }

            // ── REVOLVE ────────────────────────────────────────────────────
            "REVOLVE" => {
                use crate::modules::insert::solid3d_cmds::RevolveCommand;
                let selected: Vec<_> = self.tabs[i].scene.selected_entities().into_iter().collect();
                let color = self.tabs[i].scene.layer_color(&self.tabs[i].active_layer);
                let isolines = crate::entities::solid3d::clamp_header_isolines(self.tabs[i].scene.document.header.isolines);
                let mut cmd = RevolveCommand::new(color, isolines);
                if !selected.is_empty() {
                    cmd.set_preselection(
                        selected
                            .iter()
                            .map(|(handle, entity)| (*handle, (*entity).clone()))
                            .collect(),
                    );
                }
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            // ── SWEEP ──────────────────────────────────────────────────────
            "SWEEP" => {
                use crate::modules::insert::solid3d_cmds::SweepCommand;
                let color = self.tabs[i].scene.layer_color(&self.tabs[i].active_layer);
                let isolines = crate::entities::solid3d::clamp_header_isolines(self.tabs[i].scene.document.header.isolines);
                let mut cmd = SweepCommand::new(color, isolines);
                cmd.set_parameters(self.tabs[i].scene.named_parameters().clone());
                let selected = self.tabs[i].scene.selected_handles_in_order()
                    .into_iter()
                    .filter_map(|handle| self.tabs[i].scene.document.get_entity(handle)
                        .cloned().map(|entity| (handle, entity)))
                    .collect::<Vec<_>>();
                if !selected.is_empty() {
                    cmd.set_preselection(selected);
                }
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            // ── LOFT ───────────────────────────────────────────────────────
            "LOFT" => {
                use crate::modules::insert::solid3d_cmds::LoftCommand;
                let color = self.tabs[i].scene.layer_color(&self.tabs[i].active_layer);
                let isolines = crate::entities::solid3d::clamp_header_isolines(self.tabs[i].scene.document.header.isolines);
                let selected = self.tabs[i].scene.selected_handles_in_order().into_iter()
                    .filter_map(|handle| self.tabs[i].scene.document.get_entity(handle)
                        .cloned().map(|entity| (handle, entity))).collect();
                let available = self.tabs[i].scene.document.entities()
                    .map(|entity| (entity.common().handle, entity.clone())).collect();
                let cmd = LoftCommand::new(color, isolines, crate::command::ExtrudeMode::Solid, selected, available);
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            // ── OBJ import ───────────────────────────────────────────────
            "IMPORTOBJ" | "OBJIMPORT" => {
                return Some(Task::done(Message::ObjImport));
            }

            // ── STL export ────────────────────────────────────────────────
            "STLOUT" | "EXPORTSTL" => {
                return Some(Task::done(Message::StlExport));
            }

            // STEPOUT — export 3D meshes to STEP AP203 format
            "STEPOUT" | "EXPORTSTEP" | "STPOUT" => {
                return Some(Task::done(Message::StepExport));
            }

            // ── Plot Style Editor GUI ─────────────────────────────────────
            "PLOTSTYLEPANEL" | "PLOTSTYLEEDITOR" | "STYLESMANAGER" => {
                return Some(Task::done(Message::PlotStylePanelOpen));
            }

            // ── Plot / Page Setup ──────────────────────────────────────────
            // PLOT / PRINT open the full plot dialog (printer, paper, scale,
            // options); EXPORT / EXPORTPDF stay a direct PDF export.
            "PLOT" | "PRINT" => {
                return Some(Task::done(Message::PlotDialogOpen));
            }
            "PRINTALL" => {
                return Some(Task::done(Message::PrintAllOpen));
            }
            // The answers of the -PLOT prompts, sent when the last prompt is answered.
            cmd if cmd.starts_with("PLOT RUN ") => {
                return Some(self.run_plot_flow(cmd["PLOT RUN ".len()..].trim()));
            }
            // PREVIEW — the plot of the current layout as it would print, in the
            // preview window (same PDF the plot writes), with Plot and Close.
            "PREVIEW" => {
                return Some(Task::done(Message::PlotPreviewOpen));
            }
            // PUBLISH — the sheet list dialog; `-PUBLISH file.dsd` (the dash form
            // runs this with the file) publishes a sheet list with its own options.
            "PUBLISH" => {
                return Some(Task::done(Message::PublishOpen));
            }
            cmd if cmd.starts_with("PUBLISH ") => {
                let path = cmd["PUBLISH ".len()..].trim().trim_matches('"');
                return Some(Task::done(Message::PublishDsdFile(
                    std::path::PathBuf::from(path),
                )));
            }
            // PRINTERS — what the system reports about printing, on the
            // command line: the default printer, every printer it lists (or
            // why it could not), and how a plot will reach them. The report
            // a user pastes into a bug report instead of a screenshot.
            "PRINTERS" => {
                for line in crate::io::print_to_printer::printer_report() {
                    self.command_line.push_output(&line);
                }
            }
            // PRINTERS <name> — what that printer reports about its sheets
            // and printable area (asks the driver; may take a moment for an
            // offline network queue).
            cmd if cmd.starts_with("PRINTERS ") => {
                let name = cmd["PRINTERS ".len()..].trim();
                for line in crate::io::print_to_printer::printer_media_report(name) {
                    self.command_line.push_output(&line);
                }
            }
            // EXPORTPDF ALL [file] / EXPORT ALL [file] — every paper layout of the
            // drawing as one PDF through the PUBLISH path; without a file, ask where.
            cmd if cmd == "EXPORTPDF ALL" || cmd.starts_with("EXPORTPDF ALL ") || cmd == "EXPORT ALL" || cmd.starts_with("EXPORT ALL ") => {
                let rest = cmd.split_once(' ').and_then(|(_, rest)| rest.split_once(' ').map(|(_, file)| file)).unwrap_or("");
                let file = rest.trim().trim_matches('"');
                let path = (!file.is_empty()).then(|| std::path::PathBuf::from(file));
                return Some(Task::done(Message::PlotExportAll(path)));
            }
            // EXPORT (PA1-005): FILEDIA 1 (the default) opens the save dialog, whose
            // type filter lists the types TYREX writes. FILEDIA 0 asks for the file
            // name, and the name's extension picks the writer (`export_to_path`).
            "EXPORT" => {
                if self.profile_variables.filedia {
                    return Some(Task::done(Message::ExportDialog));
                }
                let cmd = ExportNamePrompt {
                    default: self.export_default_name(),
                };
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }
            // EXPORT RUN <name>: the name answered at the EXPORT prompt.
            cmd if cmd.starts_with("EXPORT RUN ") => {
                let name = cmd["EXPORT RUN ".len()..].trim().trim_matches('"');
                return Some(self.export_to_path(std::path::PathBuf::from(name)));
            }
            // EXPORTPDF is the PDF plot, as it was: no name prompt.
            "EXPORTPDF" => {
                return Some(Task::done(Message::PlotExport));
            }
            // PLOTSTYLE — load or clear CTB/STB plot style table
            cmd if cmd == "PLOTSTYLE" || cmd.starts_with("PLOTSTYLE ") => {
                let sub = cmd
                    .split_once(' ')
                    .map(|(_, r)| r.trim().to_uppercase())
                    .unwrap_or_default();
                match sub.as_str() {
                    "CLEAR" | "NONE" => {
                        return Some(Task::done(Message::PlotStyleClear));
                    }
                    "" | "LOAD" => {
                        let active = self
                            .active_plot_style
                            .as_ref()
                            .map(|t| crate::tf!("Active: {}", t.name).into_owned())
                            .unwrap_or_else(|| crate::t!("No plot style loaded.").into_owned());
                        self.command_line.push_info(&active);
                        return Some(Task::done(Message::PlotStyleLoad));
                    }
                    "?" | "STATUS" => {
                        let msg = self
                            .active_plot_style
                            .as_ref()
                            .map(|t| {
                                crate::tf!(
                                    "Plot style: {}  ({} color overrides)",
                                    t.name,
                                    t.aci_entries.iter().filter(|e| e.color.is_some()).count()
                                ).into_owned()
                            })
                            .unwrap_or_else(|| crate::t!("No plot style table loaded.").into_owned());
                        self.command_line.push_output(&msg);
                    }
                    _ => {
                        self.command_line
                            .push_error(crate::t!("Usage: PLOTSTYLE [LOAD | CLEAR | STATUS]").as_ref());
                    }
                }
            }
            // TRANSPARENCY — raster images show transparent pixels (ON) or
            // draw every pixel in its colour (OFF).
            "TRANSPARENCY" => {
                let c = crate::modules::insert::image_transparency::TransparencyCommand::new();
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            "TRANSPARENCY MODE" | "TRANSPARENCY ON" | "TRANSPARENCY OFF" => {
                use codec::entities::ImageDisplayFlags;
                let targets = self
                    .selected_edit_targets(i, |entity| {
                        matches!(entity, codec::EntityType::RasterImage(_))
                    })
                    .unwrap_or_default();
                let images: Vec<(codec::Handle, bool)> = targets
                    .into_iter()
                    .filter_map(|handle| match self.tabs[i].scene.document.get_entity(handle) {
                        Some(codec::EntityType::RasterImage(image)) => Some((
                            handle,
                            image.flags.contains(ImageDisplayFlags::TRANSPARENCY_ON),
                        )),
                        _ => None,
                    })
                    .collect();
                let Some(&(_, first_on)) = images.first() else {
                    return Some(Task::none());
                };
                let handles: Vec<codec::Handle> = images.iter().map(|(handle, _)| *handle).collect();
                if cmd == "TRANSPARENCY MODE" {
                    let c = crate::modules::insert::image_transparency::TransparencyCommand::mode(
                        handles, first_on,
                    );
                    self.command_line.push_info(&c.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(c));
                } else {
                    let on = cmd == "TRANSPARENCY ON";
                    self.push_undo_snapshot(i, "TRANSPARENCY");
                    for handle in &handles {
                        if let Some(codec::EntityType::RasterImage(image)) =
                            self.tabs[i].scene.document.get_entity_mut(*handle)
                        {
                            image.flags.set(ImageDisplayFlags::TRANSPARENCY_ON, on);
                        }
                    }
                    let changes: Vec<_> = handles
                        .iter()
                        .map(|handle| (*handle, crate::scene::ChangeKind::Modified))
                        .collect();
                    self.tabs[i].scene.bump_entities(&changes);
                    self.tabs[i].dirty = true;
                }
            }
            // UNDERLAY — edit properties of selected PDF/DWF/DGN underlay entities.
            // Usage:
            //   UNDERLAY FADE <0-80>
            //   UNDERLAY CONTRAST <0-100>
            //   UNDERLAY ON | OFF
            //   UNDERLAY CLIP ON | OFF
            //   UNDERLAY MONO ON | OFF
            "UNDERLAY" => {
                use crate::command::SelectThenKeywordCommand;
                let has_sel = !self.tabs[i].scene.selected_entities().is_empty();
                let c = SelectThenKeywordCommand::new(
                    "UNDERLAY",
                    "UNDERLAY  [Fade / Contrast / On / Off / Mono / Clip]:",
                    vec![
                        ("Fade", "FADE", Some("UNDERLAY  fade 0-100:")),
                        ("Contrast", "CONTRAST", Some("UNDERLAY  contrast 0-100:")),
                        ("On", "ON", None),
                        ("Off", "OFF", None),
                        ("Mono", "MONO", Some("UNDERLAY MONO  [On / Off]:")),
                        ("Clip", "CLIP", Some("UNDERLAY CLIP  [On / Off]:")),
                    ],
                    has_sel,
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("UNDERLAY ") => {
                let sub = cmd
                    .split_once(' ')
                    .map(|(_, r)| r.trim().to_uppercase())
                    .unwrap_or_default();
                let targets = self.selected_edit_targets(i, |_| true);
                if targets.is_none() {
                    self.command_line
                        .push_error(crate::t!("UNDERLAY: select underlay entities first.").as_ref());
                } else if targets.as_ref().is_some_and(|handles| handles.is_empty()) {
                    // Every selected object is on a locked layer; the skip is reported.
                } else {
                    let handles = targets.unwrap_or_default();
                    let parts: Vec<&str> = sub.splitn(2, char::is_whitespace).collect();
                    let action = parts.first().copied().unwrap_or("");
                    let arg = parts.get(1).copied().unwrap_or("").trim();
                    let mut changed = 0usize;
                    self.push_undo_snapshot(i, "UNDERLAY");
                    for h in &handles {
                        if let Some(codec::EntityType::Underlay(ul)) = self.tabs[i]
                            .scene
                            .document
                            .entities_mut()
                            .find(|e| e.common().handle == *h)
                        {
                            match action {
                                "FADE" => {
                                    if let Ok(v) = arg.parse::<u8>() {
                                        ul.set_fade(v);
                                        changed += 1;
                                    }
                                }
                                "CONTRAST" => {
                                    if let Ok(v) = arg.parse::<u8>() {
                                        ul.set_contrast(v);
                                        changed += 1;
                                    }
                                }
                                "ON" => {
                                    ul.set_on(true);
                                    changed += 1;
                                }
                                "OFF" => {
                                    ul.set_on(false);
                                    changed += 1;
                                }
                                "CLIP" => match arg {
                                    "ON" => {
                                        ul.flags |=
                                            codec::entities::UnderlayDisplayFlags::CLIPPING;
                                        changed += 1;
                                    }
                                    "OFF" => {
                                        ul.clear_clip();
                                        changed += 1;
                                    }
                                    _ => {}
                                },
                                "MONO" => match arg {
                                    "ON" => {
                                        ul.set_monochrome(true);
                                        changed += 1;
                                    }
                                    "OFF" => {
                                        ul.set_monochrome(false);
                                        changed += 1;
                                    }
                                    _ => {}
                                },
                                _ => {
                                    // No sub-command: print status.
                                    self.command_line.push_output(crate::tf!(
                                        "Underlay {:x}: fade={}, contrast={}, on={}, clip={}, mono={}",
                                        h.value(),
                                        ul.fade,
                                        ul.contrast,
                                        ul.is_on(),
                                        ul.is_clipping(),
                                        ul.is_monochrome(),
                                    ).as_ref());
                                }
                            }
                        }
                    }
                    if changed > 0 {
                        self.tabs[i].dirty = true;
                        self.command_line.push_info(
                            crate::tf!("Updated {changed} underlay(s).", changed = changed)
                                .as_ref(),
                        );
                    } else if !action.is_empty() {
                        self.command_line.push_error(
                            crate::t!("Usage: UNDERLAY [FADE <n>|CONTRAST <n>|ON|OFF|CLIP ON|OFF|MONO ON|OFF]").as_ref()
                        );
                    }
                }
            }

            // PAGESETUP is folded into the unified plot dialog.
            "PAGESETUP" => {
                return Some(Task::done(Message::PlotDialogOpen));
            }

            // Add or remove the current representation on the selected
            // annotative objects. With no preselection, gather one through the
            // regular selection engine before applying the action.
            action @ ("OBJECTSCALE ADD" | "OBJECTSCALE DELETE") => {
                let targets = self.selected_edit_targets(i, |_| true);
                let nothing_selected = targets.is_none();
                let selected: Vec<codec::Handle> = targets.unwrap_or_default();
                if nothing_selected {
                    let action = if action.ends_with("ADD") {
                        "OBJECTSCALE ADD"
                    } else {
                        "OBJECTSCALE DELETE"
                    };
                    let command = crate::modules::annotate::annotation_scale::AnnotationScaleSelectionCommand::new(
                        "OBJECTSCALE",
                        action,
                    );
                    self.command_line
                        .push_info(&crate::command::CadCommand::prompt(&command));
                    self.tabs[i].active_cmd = Some(Box::new(command));
                    return Some(Task::none());
                }
                if selected.is_empty() {
                    return Some(Task::none());
                }
                let Some(scale) = self.tabs[i].scene.creation_annotation_scale_handle() else {
                    self.command_line
                        .push_error(crate::t!("OBJECTSCALE: the active annotation scale is unavailable.").as_ref());
                    return Some(Task::none());
                };

                let adding = action.ends_with("ADD");
                let handles: Vec<_> = selected
                    .into_iter()
                    .filter(|handle| {
                        let memberships = crate::scene::annotative::object_scale_memberships(
                            &self.tabs[i].scene.document,
                            *handle,
                        );
                        let member = memberships.iter().any(|(_, current)| *current == scale);
                        if adding {
                            !member
                                && self.tabs[i]
                                    .scene
                                    .document
                                    .get_entity(*handle)
                                    .is_some_and(crate::scene::annotative::supports_annotation_context)
                        } else {
                            member
                        }
                    })
                    .collect();
                if handles.is_empty() {
                    self.command_line.push_info(
                        if adding {
                            crate::t!("OBJECTSCALE: the selected objects already have the current scale, or do not support annotation scales.")
                        } else {
                            crate::t!("OBJECTSCALE: the selected objects do not have the current scale.")
                        }
                        .as_ref(),
                    );
                    return Some(Task::none());
                }

                self.push_undo_snapshot(i, "OBJECTSCALE");
                let mut changed = Vec::new();
                for handle in handles {
                    let ok = if adding {
                        let created = crate::scene::annotative::create_annotation_context(
                            &mut self.tabs[i].scene.document,
                            handle,
                            scale,
                        );
                        if created {
                            crate::scene::annotative::set_entity_annotative(
                                &mut self.tabs[i].scene.document,
                                handle,
                                true,
                            );
                        }
                        created
                    } else {
                        crate::scene::annotative::remove_annotation_context_for_scale(
                            &mut self.tabs[i].scene.document,
                            handle,
                            scale,
                        )
                    };
                    if ok {
                        changed.push(handle);
                    }
                }
                let changes: Vec<_> = changed
                    .iter()
                    .copied()
                    .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                    .collect();
                self.tabs[i].scene.bump_entities(&changes);
                self.tabs[i].dirty = true;
                self.command_line.push_output(crate::tf!(
                    "OBJECTSCALE: {} the current scale on {} object(s).",
                    if adding { "added" } else { "removed" },
                    changed.len()
                ).as_ref());
                return Some(Task::none());
            }

            // HYPERLINK <url> — attach a hyperlink to the selected objects, stored
            // in the standard PE_URL XData record so it round-trips in the file.
            "HYPERLINK" => {
                use crate::command::SelectThenValueCommand;
                let has_sel = !self.tabs[i].scene.selected_entities().is_empty();
                let c = SelectThenValueCommand::new(
                    "HYPERLINK",
                    "HYPERLINK  URL to attach:",
                    has_sel,
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("HYPERLINK ") => {
                use codec::xdata::XDataValue;
                let url = cmd.strip_prefix("HYPERLINK").unwrap_or("").trim().to_string();
                if url.is_empty() {
                    self.command_line.push_info(crate::t!("Usage: HYPERLINK <url>   (select objects first)").as_ref());
                    return Some(Task::none());
                }
                let Some(handles) = self.selected_edit_targets(i, |_| true) else {
                    self.command_line.push_error(crate::t!("HYPERLINK: select objects first.").as_ref());
                    return Some(Task::none());
                };
                if handles.is_empty() {
                    return Some(Task::none());
                }
                self.push_undo_snapshot(i, "HYPERLINK");
                let mut n = 0usize;
                for h in &handles {
                    if self.tabs[i].scene.document.get_entity(*h).is_some() {
                        crate::scene::view::dispatch::set_entity_xdata(
                            &mut self.tabs[i].scene.document,
                            *h,
                            "PE_URL",
                            Some(vec![XDataValue::String(url.clone())]),
                        );
                        n += 1;
                    }
                }
                self.invalidate_property_targets(i, &handles);
                self.tabs[i].dirty = true;
                self.refresh_properties();
                self.command_line.push_output(
                    crate::tf!("HYPERLINK: attached to {n} object(s).", n = n).as_ref(),
                );
                return Some(Task::none());
            }

            // ADJUST / IMAGEADJUST — set brightness / contrast / fade on selected raster images
            //   IMAGEADJUST BRIGHTNESS|CONTRAST|FADE <0-100>
            "ADJUST" | "IMAGEADJUST" => {
                use crate::command::SelectThenKeywordCommand;
                let has_sel = !self.tabs[i].scene.selected_entities().is_empty();
                let c = SelectThenKeywordCommand::new(
                    "ADJUST",
                    "ADJUST  [Brightness / Contrast / Fade]:",
                    vec![
                        ("Brightness", "BRIGHTNESS", Some("ADJUST  brightness 0-100:")),
                        ("Contrast", "CONTRAST", Some("ADJUST  contrast 0-100:")),
                        ("Fade", "FADE", Some("ADJUST  fade 0-100:")),
                    ],
                    has_sel,
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("ADJUST ") || cmd.starts_with("IMAGEADJUST ") => {
                let rest = cmd.split_once(' ').map_or("", |(_, rest)| rest).trim();
                let parts: Vec<&str> = rest.splitn(2, char::is_whitespace).collect();
                let action = parts.first().map(|s| s.to_uppercase()).unwrap_or_default();
                let arg = parts.get(1).copied().unwrap_or("").trim();
                let targets = self.selected_edit_targets(i, |entity| {
                    matches!(entity, codec::EntityType::RasterImage(_))
                });
                if targets.is_none() {
                    self.command_line
                        .push_error(crate::t!("ADJUST: select raster image(s) first.").as_ref());
                } else if targets.as_ref().is_some_and(|handles| handles.is_empty()) {
                    // Every selected image is on a locked layer; the skip is reported.
                } else if action.is_empty() {
                    self.command_line
                        .push_info(crate::t!("Usage: ADJUST BRIGHTNESS|CONTRAST|FADE <0-100>").as_ref());
                } else if let Ok(v) = arg.parse::<u8>() {
                    let handles = targets.unwrap_or_default();
                    let v = v.min(100);
                    self.push_undo_snapshot(i, "ADJUST");
                    let mut changed = 0usize;
                    let mut changed_handles = Vec::new();
                    for h in &handles {
                        if let Some(codec::EntityType::RasterImage(img)) = self.tabs[i]
                            .scene
                            .document
                            .entities_mut()
                            .find(|e| e.common().handle == *h)
                        {
                            match action.as_str() {
                                "BRIGHTNESS" => {
                                    img.brightness = v;
                                    changed += 1;
                                    changed_handles.push(*h);
                                }
                                "CONTRAST" => {
                                    img.contrast = v;
                                    changed += 1;
                                    changed_handles.push(*h);
                                }
                                "FADE" => {
                                    img.fade = v;
                                    changed += 1;
                                    changed_handles.push(*h);
                                }
                                _ => {}
                            }
                        }
                    }
                    if changed > 0 {
                        self.tabs[i].dirty = true;
                        for &handle in &changed_handles {
                            self.tabs[i].scene.reseed_derived_caches(handle);
                        }
                        let changes: Vec<_> = changed_handles
                            .into_iter()
                            .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                            .collect();
                        self.tabs[i].scene.bump_entities(&changes);
                        self.command_line.push_output(
                            crate::tf!(
                                "ADJUST: {action} = {v} on {changed} image(s).",
                                action = action,
                                v = v,
                                changed = changed
                            )
                            .as_ref(),
                        );
                    } else {
                        self.command_line.push_error(
                            crate::t!("ADJUST: no raster images selected, or unknown property (use BRIGHTNESS|CONTRAST|FADE).").as_ref(),
                        );
                    }
                } else {
                    self.command_line.push_error(crate::t!("ADJUST: value must be 0-100.").as_ref());
                }
            }

            // ANNOSCALE / CANNOSCALE <ratio> — set the current annotation scale
            // (e.g. 1:50, 2:1, or a plain factor). Drives annotative-object size
            // in model space and is written to the drawing header.
            "ANNOSCALE" | "CANNOSCALE" => {
                use crate::command::ValuePromptCommand;
                let c = ValuePromptCommand::new(
                    "ANNOSCALE",
                    "ANNOSCALE  new annotation scale  (e.g. 1:50, 2:1, or a factor):",
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            "ANNOALLVISIBLE" => {
                use crate::command::ValuePromptCommand;
                let c = ValuePromptCommand::new(
                    "ANNOALLVISIBLE",
                    "ANNOALLVISIBLE  new value [0/1]:",
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("ANNOALLVISIBLE ") => {
                let value = cmd.split_whitespace().nth(1).unwrap_or("");
                match value {
                    "0" | "OFF" | "FALSE" => {
                        self.tabs[i].scene.set_annotation_all_visible(false);
                        self.tabs[i].dirty = true;
                    }
                    "1" | "ON" | "TRUE" => {
                        self.tabs[i].scene.set_annotation_all_visible(true);
                        self.tabs[i].dirty = true;
                    }
                    _ => self
                        .command_line
                        .push_error(crate::t!("ANNOALLVISIBLE: enter 0 or 1.").as_ref()),
                }
            }
            "ANNOAUTOSCALE" => {
                use crate::command::ValuePromptCommand;
                let c = ValuePromptCommand::new(
                    "ANNOAUTOSCALE",
                    "ANNOAUTOSCALE  new value [-4..4]:",
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("ANNOAUTOSCALE ") => {
                let value = cmd.split_whitespace().nth(1).unwrap_or("");
                match value.parse::<i8>() {
                    Ok(mode @ -4..=4) => self.annotation_auto_scale = mode,
                    _ => self.command_line.push_error(
                        crate::t!("ANNOAUTOSCALE: enter an integer from -4 through 4.").as_ref(),
                    ),
                }
            }
            "ANNOUPDATE" => {
                let Some(handles) = self.selected_edit_targets(i, |_| true) else {
                    self.command_line
                        .push_error(crate::t!("ANNOUPDATE: select annotation objects first.").as_ref());
                    return Some(Task::none());
                };
                if handles.is_empty() {
                    return Some(Task::none());
                }
                self.push_undo_snapshot(i, "ANNOUPDATE");
                let scale = self.tabs[i].scene.creation_annotation_scale_handle();
                let mut updated = 0usize;
                for handle in &handles {
                    if crate::scene::annotative::update_entity_from_annotation_style(
                        &mut self.tabs[i].scene.document,
                        *handle,
                        scale,
                    ) {
                        updated += 1;
                    }
                }
                if updated > 0 {
                    let changes: Vec<_> = handles
                        .into_iter()
                        .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                        .collect();
                    self.tabs[i].scene.bump_entities(&changes);
                    self.tabs[i].dirty = true;
                }
                self.command_line.push_output(
                    crate::tf!(
                        "ANNOUPDATE: updated {updated} object(s).",
                        updated = updated
                    )
                    .as_ref(),
                );
                return Some(Task::none());
            }
            cmd if cmd.starts_with("ANNOSCALE ") || cmd.starts_with("CANNOSCALE ") => {
                let arg = cmd
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if arg.is_empty() {
                    let name = self.tabs[i]
                        .scene
                        .document
                        .header
                        .current_annotation_scale
                        .clone();
                    self.command_line.push_output(
                        crate::tf!("Current annotation scale: {name}", name = name).as_ref(),
                    );
                    return Some(Task::none());
                }
                let previous = self.tabs[i].scene.displayed_annotation_scale_handle();
                match self.tabs[i].scene.set_annotation_scale_named(&arg) {
                    Some(handle) => {
                        if self.annotation_auto_scale > 0 {
                            self.tabs[i].scene.add_annotation_scale_to_objects(
                                handle,
                                previous,
                                self.annotation_auto_scale as u8,
                            );
                        }
                        self.tabs[i].dirty = true;
                        self.command_line
                            .push_output(crate::tf!("Annotation scale: {arg}", arg = arg).as_ref());
                    }
                    None => self
                        .command_line
                        .push_error(crate::t!("Usage: ANNOSCALE <ratio>  e.g. 1:50, 2:1, or a factor").as_ref()),
                }
            }

            // SCALELISTEDIT — list / add / delete the drawing's annotation scales.
            //   SCALELISTEDIT              list
            //   SCALELISTEDIT ADD 1:50     add (name is a paper:drawing ratio)
            //   SCALELISTEDIT DELETE 1:50  remove (not the current scale)
            "SCALELISTEDIT" => {
                use crate::command::KeywordCommand;
                let c = KeywordCommand::new(
                    "SCALELISTEDIT",
                    "SCALELISTEDIT  [Add / Delete]:",
                    vec![
                        ("Add", "ADD", Some("SCALELISTEDIT ADD  new scale ratio (e.g. 1:50):")),
                        ("Delete", "DELETE", Some("SCALELISTEDIT DELETE  scale ratio to remove:")),
                    ],
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("SCALELISTEDIT ") => {
                let rest = cmd.trim_start_matches("SCALELISTEDIT").trim();
                let mut parts = rest.splitn(2, char::is_whitespace);
                let sub = parts.next().unwrap_or("").to_uppercase();
                let arg = parts.next().unwrap_or("").trim();
                match sub.as_str() {
                    "ADD" => match arg.split_once(':') {
                        Some((p, d)) => match (p.trim().parse::<f64>(), d.trim().parse::<f64>()) {
                            (Ok(paper), Ok(drawing)) if paper > 0.0 && drawing > 0.0 => {
                                self.push_undo_snapshot(i, "SCALELISTEDIT");
                                if self.tabs[i].scene.add_scale(arg, paper, drawing) {
                                    self.tabs[i].dirty = true;
                                    self.command_line.push_output(
                                        crate::tf!("Added annotation scale {arg}.", arg = arg)
                                            .as_ref(),
                                    );
                                } else {
                                    self.command_line.push_info(
                                        crate::tf!("Scale {arg} already exists.", arg = arg)
                                            .as_ref(),
                                    );
                                }
                            }
                            _ => self
                                .command_line
                                .push_error(crate::t!("SCALELISTEDIT ADD: use a ratio like 1:50.").as_ref()),
                        },
                        None => self
                            .command_line
                            .push_error(crate::t!("SCALELISTEDIT ADD: use a ratio like 1:50.").as_ref()),
                    },
                    "DELETE" | "REMOVE" => {
                        let current = self.tabs[i]
                            .scene
                            .document
                            .header
                            .current_annotation_scale
                            .clone();
                        if arg.is_empty() {
                            self.command_line.push_info(crate::t!("Usage: SCALELISTEDIT DELETE <name>").as_ref());
                        } else if arg.eq_ignore_ascii_case(&current) {
                            self.command_line.push_error(
                                crate::tf!(
                                    "Cannot delete the current annotation scale ({arg}).",
                                    arg = arg
                                )
                                .as_ref(),
                            );
                        } else {
                            self.push_undo_snapshot(i, "SCALELISTEDIT");
                            if self.tabs[i].scene.remove_scale(arg) {
                                self.tabs[i].dirty = true;
                                self.command_line.push_output(
                                    crate::tf!("Removed annotation scale {arg}.", arg = arg)
                                        .as_ref(),
                                );
                            } else {
                                self.command_line.push_info(
                                    crate::tf!("No annotation scale named {arg}.", arg = arg)
                                        .as_ref(),
                                );
                            }
                        }
                    }
                    "" => {
                        let names: Vec<String> = self.tabs[i]
                            .scene
                            .scale_list()
                            .into_iter()
                            .map(|(n, _, _)| n)
                            .collect();
                        if names.is_empty() {
                            self.command_line.push_info(crate::t!("No annotation scales defined.").as_ref());
                        } else {
                            self.command_line
                                .push_output(crate::tf!("Annotation scales: {}", names.join(", ")).as_ref());
                        }
                    }
                    _ => self
                        .command_line
                        .push_info(crate::t!("Usage: SCALELISTEDIT [ADD 1:50 | DELETE 1:50]").as_ref()),
                }
            }

            // OBJECTSCALE — open the Annotation Object Scale dialog for the
            // selected object (add / remove its per-object scale representations).
            // Reachable now that the immediate "add current scale" quick action
            // moved to the explicit `OBJECTSCALE ADD` keyword above.
            "OBJECTSCALE" => {
                return Some(Task::done(Message::AnnoObjectScaleOpen));
            }

            // Reset every alternate scale representation to the position of
            // the representation visible at the current annotation scale.
            "ANNORESET" => {
                let Some(handles) = self.selected_edit_targets(i, |_| true) else {
                    let command = crate::modules::annotate::annotation_scale::AnnotationScaleSelectionCommand::new(
                        "ANNORESET",
                        "ANNORESET",
                    );
                    self.command_line
                        .push_info(&crate::command::CadCommand::prompt(&command));
                    self.tabs[i].active_cmd = Some(Box::new(command));
                    return Some(Task::none());
                };
                if handles.is_empty() {
                    return Some(Task::none());
                }
                let scale = self.tabs[i].scene.creation_annotation_scale_handle();
                let candidates: Vec<_> = handles
                    .into_iter()
                    .filter(|handle| {
                        crate::scene::annotative::object_scale_memberships(
                            &self.tabs[i].scene.document,
                            *handle,
                        )
                        .len()
                            > 1
                    })
                    .collect();
                if candidates.is_empty() {
                    self.command_line.push_info(
                        crate::t!("ANNORESET: no selected object has alternate scale representations.")
                            .as_ref(),
                    );
                    return Some(Task::none());
                }
                self.push_undo_snapshot(i, "ANNORESET");
                let mut changed = Vec::new();
                for handle in candidates {
                    if crate::scene::annotative::reset_annotation_context_positions(
                        &mut self.tabs[i].scene.document,
                        handle,
                        scale,
                    ) {
                        changed.push(handle);
                    }
                }
                if !changed.is_empty() {
                    let changes: Vec<_> = changed
                        .iter()
                        .copied()
                        .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                        .collect();
                    self.tabs[i].scene.bump_entities(&changes);
                    self.tabs[i].dirty = true;
                }
                self.command_line.push_output(
                    crate::tf!(
                        "ANNORESET: synchronized {} object(s) from the current scale.",
                        changed.len()
                    )
                    .as_ref(),
                );
                return Some(Task::none());
            }

            // DATALINK <path.csv> — create a persistent linked table.
            "DATALINK" => {
                self.open_data_link_manager(false);
            }
            cmd if cmd.starts_with("DATALINK ") => {
                let path = cmd.trim_start_matches("DATALINK").trim();
                if path.is_empty() {
                    self.command_line.push_info(
                        crate::t!("Usage: DATALINK <path-to-.csv>").as_ref(),
                    );
                    return Some(Task::none());
                }
                match std::fs::read_to_string(path) {
                    Ok(text) => {
                        let rows_data = parse_csv_table(&text);
                        let nrows = rows_data.len();
                        let ncols = rows_data.iter().map(|r| r.len()).max().unwrap_or(0);
                        if nrows == 0 || ncols == 0 {
                            self.command_line
                                .push_error(crate::t!("DATALINK: the CSV file is empty.").as_ref());
                            return Some(Task::none());
                        }
                        use codec::entities::TableBuilder;
                        use codec::types::Vector3;
                        let mut table = TableBuilder::new(nrows, ncols)
                            .at(Vector3::new(0.0, 0.0, 0.0))
                            .row_height(0.5)
                            .column_width(2.0)
                            .build();
                        for (r, row) in rows_data.iter().enumerate() {
                            for (c, cell) in row.iter().enumerate() {
                                table.set_cell_text(r, c, cell);
                            }
                        }
                        let doc = &self.tabs[i].scene.document;
                        let current_style = doc.header.current_table_style_name.clone();
                        table.table_style_handle = doc.objects.iter().find_map(|(handle, object)| {
                            match object {
                                codec::objects::ObjectType::TableStyle(style)
                                    if style.name.eq_ignore_ascii_case(&current_style) =>
                                {
                                    Some(*handle)
                                }
                                _ => None,
                            }
                        });
                        let link_path = std::fs::canonicalize(path)
                            .map(|value| value.to_string_lossy().into_owned())
                            .unwrap_or_else(|_| path.to_string());
                        let command = crate::modules::annotate::data_link::DataLinkPlaceCommand::new(
                            table, &link_path,
                        );
                        self.command_line
                            .push_info(&crate::command::CadCommand::prompt(&command));
                        self.tabs[i].active_cmd = Some(Box::new(command));
                    }
                    Err(e) => {
                        self.command_line.push_error(
                            crate::tf!("DATALINK: cannot read \"{path}\": {e}", path = path, e = e)
                                .as_ref(),
                        );
                    }
                }
            }

            cmd if cmd == "DATALINKUPDATE" || cmd.starts_with("DATALINKUPDATE ") => {
                let write_back = cmd
                    .trim_start_matches("DATALINKUPDATE")
                    .trim()
                    .eq_ignore_ascii_case("WRITE");
                let selected: Vec<codec::Handle> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .filter_map(|(handle, entity)| {
                        matches!(entity, codec::EntityType::Table(_)).then_some(handle)
                    })
                    .collect();
                let table_handles = if selected.is_empty() {
                    self.tabs[i]
                        .scene
                        .document
                        .entities()
                        .filter_map(|entity| {
                            matches!(entity, codec::EntityType::Table(_))
                                .then_some(entity.common().handle)
                        })
                        .collect::<Vec<_>>()
                } else {
                    selected
                };
                let mut jobs = Vec::new();
                for handle in &table_handles {
                    let Some(codec::EntityType::Table(table)) =
                        self.tabs[i].scene.document.get_entity(*handle)
                    else {
                        continue;
                    };
                    let link_handle = table
                        .rows
                        .iter()
                        .flat_map(|row| row.cells.iter())
                        .find_map(|cell| cell.data_link_handle);
                    let Some(link_handle) = link_handle else {
                        continue;
                    };
                    jobs.push((*handle, link_handle));
                }
                if jobs.is_empty() {
                    self.command_line
                        .push_error(crate::t!("DATALINKUPDATE: no linked tables found.").as_ref());
                    return Some(Task::none());
                }
                if write_back {
                    let mut written = 0usize;
                    let mut errors = Vec::new();
                    for (table_handle, link_handle) in &jobs {
                        let Some(codec::EntityType::Table(table)) =
                            self.tabs[i].scene.document.get_entity(*table_handle)
                        else {
                            continue;
                        };
                        let csv = table_to_csv(table);
                        match crate::app::annotation_data::data_link_write_path(
                            &self.tabs[i].scene.document,
                            *link_handle,
                        )
                        .and_then(|path| std::fs::write(path, csv).map_err(|error| error.to_string()))
                        {
                            Ok(()) => written += 1,
                            Err(error) => errors.push(error),
                        }
                    }
                    if written > 0 {
                        self.command_line.push_output(
                            crate::tf!("DATALINKUPDATE: wrote {} linked source(s).", written).as_ref(),
                        );
                    }
                    for error in errors {
                        self.command_line.push_error(&error);
                    }
                    return Some(Task::none());
                }
                let updates: Vec<_> = jobs
                    .into_iter()
                    .filter_map(|(table_handle, link_handle)| {
                        crate::app::annotation_data::read_data_link(
                            &self.tabs[i].scene.document,
                            link_handle,
                        )
                        .ok()
                        .map(|rows| (table_handle, link_handle, rows))
                    })
                    .filter(|(_, _, rows)| !rows.is_empty())
                    .collect();
                if updates.is_empty() {
                    self.command_line
                        .push_error(crate::t!("DATALINKUPDATE: linked sources could not be read.").as_ref());
                    return Some(Task::none());
                }
                self.push_undo_snapshot(i, "DATALINKUPDATE");
                use codec::entities::table::CellStateFlags;
                let mut changed_handles = Vec::new();
                for (table_handle, link_handle, rows) in updates {
                    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
                    let Some(codec::EntityType::Table(table)) =
                        self.tabs[i].scene.document.get_entity_mut(table_handle)
                    else {
                        continue;
                    };
                    while table.row_count() < rows.len() {
                        table.add_row();
                    }
                    while table.row_count() > rows.len() {
                        table.remove_row(table.row_count() - 1);
                    }
                    while table.column_count() < columns {
                        let width = table.columns.last().map(|column| column.width).unwrap_or(2.0);
                        table.add_column(width);
                    }
                    while table.column_count() > columns {
                        table.remove_column(table.column_count() - 1);
                    }
                    for row in 0..rows.len() {
                        for column in 0..columns {
                            if let Some(cell) = table.cell_mut(row, column) {
                                cell.set_text(
                                    rows[row].get(column).map(String::as_str).unwrap_or(""),
                                );
                                cell.has_linked_data = true;
                                cell.data_link_handle = Some(link_handle);
                                cell.data_link_rows = rows.len() as i32;
                                cell.data_link_columns = columns as i32;
                                cell.state.insert(
                                    CellStateFlags::LINKED
                                        | CellStateFlags::CONTENT_LOCKED
                                        | CellStateFlags::FORMAT_LOCKED,
                                );
                            }
                        }
                    }
                    changed_handles.push(table_handle);
                }
                self.invalidate_property_targets(i, &changed_handles);
                self.tabs[i].dirty = true;
                self.refresh_properties();
                self.command_line.push_output(
                    crate::tf!("DATALINKUPDATE: updated {} linked table(s).", changed_handles.len())
                        .as_ref(),
                );
            }

            // LANDXMLIMPORT <path> — import survey points (LandXML <CgPoint>
            // elements) as Point objects. Reads the coordinate text content
            // (northing easting elevation) → Point at (easting, northing, elev).
            "LANDXMLIMPORT" => {
                use crate::command::ValuePromptCommand;
                // A path may hold spaces: the whole typed line is the name (CD1-011).
                let c =
                    ValuePromptCommand::new("LANDXMLIMPORT", "LANDXMLIMPORT  path to the .xml file:")
                        .with_name_check(|typed: &str| Ok(typed.trim().trim_matches('"').to_string()));
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("LANDXMLIMPORT ") => {
                let path = cmd.trim_start_matches("LANDXMLIMPORT").trim();
                if path.is_empty() {
                    self.command_line.push_info(
                        crate::t!("Usage: LANDXMLIMPORT <path-to-.xml>  (imports CgPoint survey points)").as_ref(),
                    );
                    return Some(Task::none());
                }
                match std::fs::read_to_string(path) {
                    Ok(xml) => {
                        let (pts, left_out) = parse_landxml_cgpoints(&xml);
                        if left_out > 0 {
                            self.command_line.push_info(&format!(
                                "LANDXMLIMPORT: {left_out} CgPoint element(s) were not read; each needs three numbers."
                            ));
                        }
                        if pts.is_empty() {
                            self.command_line
                                .push_info(crate::t!("LANDXMLIMPORT: no <CgPoint> survey points found.").as_ref());
                            return Some(Task::none());
                        }
                        self.push_undo_snapshot(i, "LANDXMLIMPORT");
                        for [x, y, z] in &pts {
                            let mut p = codec::entities::Point::new();
                            p.location = codec::types::Vector3::new(*x, *y, *z);
                            self.tabs[i]
                                .scene
                                .add_entity_clone(codec::EntityType::Point(p));
                        }
                        self.tabs[i].dirty = true;
                        self.command_line.push_output(crate::tf!(
                            "LANDXMLIMPORT: imported {} survey point(s). Use ZOOM EXTENTS to view.",
                            pts.len()
                        ).as_ref());
                    }
                    Err(e) => self.command_line.push_error(
                        crate::tf!(
                            "LANDXMLIMPORT: cannot read \"{path}\": {e}",
                            path = path,
                            e = e
                        )
                        .as_ref(),
                    ),
                }
            }

            "UNDERLAYLAYERS" | "ULAYERS" => self.open_underlay_layers_dialog(i),
            // RECAP is Autodesk ReCap, a separate product: TYREX does not offer it, and
            // says so. (SYNCPVIEWPORTS is answered by the view arm.)
            "RECAP" => {
                self.command_line
                    .push_info(crate::tf!("{cmd}: not yet implemented.", cmd = cmd).as_ref());
            }

            _ => return None,
        }
        Some(self.finish_dispatch(cmd))
    }
}

// Scan LandXML text for <CgPoint> survey points. Each element's text content is
// "northing easting elevation"; returned as [easting, northing, elevation] so it
// maps to a Point at (X=easting, Y=northing, Z=elevation). Tolerant manual scan
// (no XML dependency). An element is read only up to its own close tag: a
// self-closing or unterminated element, or one whose text is not exactly three
// finite numbers, is left out and counted, never read as the next point's
// coordinates (PT1-034). Returns the points and the count left out.
// (landxml cgpoint scan)
fn parse_landxml_cgpoints(xml: &str) -> (Vec<[f64; 3]>, usize) {
    const OPEN: &str = "<CgPoint";
    const CLOSE: &str = "</CgPoint>";
    let mut out = Vec::new();
    let mut left_out = 0usize;
    let mut rest = xml;
    while let Some(open) = rest.find(OPEN) {
        let after = &rest[open + OPEN.len()..];
        // Skip the container element "<CgPoints>".
        if !matches!(
            after.chars().next(),
            Some(' ') | Some('>') | Some('/') | Some('\t') | Some('\n') | Some('\r')
        ) {
            rest = after;
            continue;
        }
        let Some(gt) = after.find('>') else {
            left_out += 1;
            rest = after;
            continue;
        };
        let start_tag = &after[..gt];
        let body = &after[gt + 1..];
        if start_tag.ends_with('/') {
            // A self-closing element has no text, so no coordinates.
            left_out += 1;
            rest = body;
            continue;
        }
        let Some(close) = body.find(CLOSE) else {
            left_out += 1;
            rest = body;
            continue;
        };
        // Another element starting before this one closes: this one is unterminated.
        if body.find(OPEN).is_some_and(|next| next < close) {
            left_out += 1;
            rest = body;
            continue;
        }
        let numbers: Result<Vec<f64>, _> = body[..close]
            .split_whitespace()
            .map(str::parse::<f64>)
            .collect();
        match numbers {
            Ok(n) if n.len() == 3 && n.iter().all(|v| v.is_finite()) => {
                out.push([n[1], n[0], n[2]])
            }
            _ => left_out += 1,
        }
        rest = &body[close + CLOSE.len()..];
    }
    (out, left_out)
}

pub(crate) fn parse_csv_table(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\n' if !quoted => {
                if field.ends_with('\r') {
                    field.pop();
                }
                row.push(std::mem::take(&mut field));
                if row.iter().any(|value| !value.is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            _ => field.push(ch),
        }
    }
    if field.ends_with('\r') {
        field.pop();
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        if row.iter().any(|value| !value.is_empty()) {
            rows.push(row);
        }
    }
    rows
}

pub(crate) fn table_to_csv(table: &codec::entities::Table) -> String {
    fn escape(value: &str) -> String {
        if value.contains([',', '"', '\r', '\n']) {
            format!("\"{}\"", value.replace('"', "\"\""))
        } else {
            value.to_string()
        }
    }
    table
        .rows
        .iter()
        .map(|row| {
            row.cells
                .iter()
                .map(|cell| escape(cell.text_value()))
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join("\r\n")
}

use crate::command::CmdResult;
use glam::DVec3;

/// The EXPORT file-name prompt (FILEDIA 0). The name's extension picks the writer; a
/// blank answer takes the default shown in the angle brackets.
struct ExportNamePrompt {
    default: String,
}

impl CadCommand for ExportNamePrompt {
    fn name(&self) -> &'static str {
        "EXPORT"
    }

    fn prompt(&self) -> String {
        crate::tf!(
            "Enter file name (extension defines export type) <{}>:",
            self.default
        )
        .into_owned()
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn input_kind(&self) -> crate::command::InputKind {
        crate::command::InputKind::FreeText
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let typed = text.trim();
        let name = if typed.is_empty() {
            self.default.as_str()
        } else {
            typed
        };
        Some(CmdResult::Dispatch(format!("EXPORT RUN {name}")))
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Dispatch(format!("EXPORT RUN {}", self.default))
    }
}

impl OpenCADStudio {
    /// The default file name EXPORT's prompt shows and a blank answer takes. AutoCAD
    /// shows the drawing's name with .dwf. TYREX has no DWF writer, so the default is
    /// the drawing's name with .pdf; an unsaved drawing shows drawing.pdf.
    pub(in crate::app) fn export_default_name(&self) -> String {
        let i = self.active_tab;
        match self.tabs[i].current_path.as_deref() {
            Some(path) => path.with_extension("pdf").display().to_string(),
            None => "drawing.pdf".to_string(),
        }
    }

    /// EXPORT with FILEDIA 1: the save dialog. Its type filter lists the types TYREX
    /// writes; the file it returns goes to `export_to_path`.
    pub(in crate::app) fn export_dialog(&self) -> Task<Message> {
        let default = self.export_default_name();
        let file_name = std::path::Path::new(&default)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "drawing.pdf".to_string());
        Task::perform(
            async move {
                crate::sys::file_dialog()
                    .set_title(crate::t!("Export").as_ref())
                    .set_file_name(&file_name)
                    .add_filter(crate::t!("PDF Files").as_ref(), &["pdf"])
                    .add_filter(crate::t!("STL Files").as_ref(), &["stl"])
                    .add_filter(crate::t!("STEP Files").as_ref(), &["step", "stp"])
                    .add_filter(crate::t!("DWG Files").as_ref(), &["dwg"])
                    .save_file()
                    .await
                    .map(|h| crate::sys::handle_path(&h))
            },
            Message::ExportPath,
        )
    }

    /// Writes the drawing to `path` through the writer its extension names. Each
    /// writer is an existing owner: .pdf is the PDF plot (PlotExport's path), .stl and
    /// .step/.stp are the STL and STEP exports, and .dwg is the whole drawing as WBLOCK
    /// writes it. Any other name is refused and nothing is written or changed. There is
    /// no DXF here: AutoCAD saves DXF through SAVEAS, not EXPORT.
    pub(in crate::app) fn export_to_path(&mut self, path: std::path::PathBuf) -> Task<Message> {
        let i = self.active_tab;
        let extension = path
            .extension()
            .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        match extension.as_str() {
            "pdf" => Task::done(Message::PlotExportPath(Some(path))),
            "stl" => Task::done(Message::StlExportPath(Some(path))),
            "step" | "stp" => Task::done(Message::StepExportPath(Some(path))),
            "dwg" => {
                if self.tabs[i].current_path.as_ref() == Some(&path) {
                    self.command_line.push_error(
                        crate::t!("EXPORT: cannot write to the current drawing file.").as_ref(),
                    );
                    return Task::none();
                }
                // The whole drawing, through WBLOCK's entire-drawing write.
                let mut state = crate::ui::window::wblock::WblockState::new(
                    Vec::new(),
                    Vec::new(),
                    0,
                    path.display().to_string(),
                );
                state.source_mode = crate::ui::window::wblock::WblockSourceMode::EntireDrawing;
                self.wblock = Some(state);
                Task::done(Message::WblockApply)
            }
            _ => {
                let message = if extension.is_empty() {
                    crate::t!(
                        "EXPORT: give the file an extension: .pdf, .stl, .step, .stp or .dwg."
                    )
                    .into_owned()
                } else {
                    crate::tf!(
                        "EXPORT: \".{}\" is not a type TYREX exports. Use .pdf, .stl, .step, .stp or .dwg.",
                        extension
                    )
                    .into_owned()
                };
                self.command_line.push_error(&message);
                Task::none()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::OpenCADStudio;

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    #[test]
    fn redraw_requests_and_leaves_geometry_untouched() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let geom_before = app.tabs[i].scene.geometry_epoch;
        let block_before = app.tabs[i].scene.block_epoch;
        succeeds(&mut app, |a| a.run_command_line("REDRAW"));
        assert!(
            app.tabs[i].scene.refresh_pending_any(),
            "REDRAW must leave a pending force request"
        );
        assert_eq!(app.tabs[i].scene.geometry_epoch, geom_before, "REDRAW must not regen");
        assert_eq!(app.tabs[i].scene.block_epoch, block_before, "REDRAW must not regen blocks");
    }

    #[test]
    fn aliases_route_like_full_verbs() {
        let mut full = fresh_app();
        let mut short = fresh_app();
        succeeds(&mut full, |a| a.run_command_line("REDRAW"));
        succeeds(&mut short, |a| a.run_command_line("R"));
        let i = full.active_tab;
        assert!(short.tabs[i].scene.refresh_pending_any(), "'R' must trigger REDRAW");
        assert_eq!(
            short.tabs[i].scene.refresh_pending_any(),
            full.tabs[i].scene.refresh_pending_any(),
            "'R' and 'REDRAW' must leave the same refresh state"
        );
    }

    #[test]
    fn redrawall_marks_all_tiles() {
        let mut app = fresh_app();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("REDRAWALL"));
        assert!(app.tabs[i].scene.refresh_pending_any(), "REDRAWALL must leave a force request");
    }

    #[test]
    fn regen_rebuilds_but_does_not_dirty_document() {
        // REGEN empties the shared glyph atlas: run alone, not beside text-laying tests.
        if crate::scene::text::sdf_atlas::isolated_tests::delegate_to_child_process(
            module_path!(),
            "regen_rebuilds_but_does_not_dirty_document",
        ) {
            return;
        }
        let mut app = fresh_app();
        let i = app.active_tab;
        let geom_before = app.tabs[i].scene.geometry_epoch;
        let block_before = app.tabs[i].scene.block_epoch;
        app.tabs[i].dirty = false;
        succeeds(&mut app, |a| a.run_command_line("REGEN"));
        assert_ne!(app.tabs[i].scene.geometry_epoch, geom_before, "REGEN must regenerate geometry");
        assert_ne!(app.tabs[i].scene.block_epoch, block_before, "REGEN must regenerate block epoch");
        assert!(!app.tabs[i].dirty, "REGEN must NOT mark the document as modified (no DB change)");
        succeeds(&mut app, |a| a.run_command_line("REGENALL"));
        assert!(!app.tabs[i].dirty, "REGENALL must not dirty the document either");
    }

    /// SC1-011: a REGEN that rewrites field text is one undo step and marks the
    /// drawing changed, as UPDATEFIELD does; a REGEN that changes nothing adds none.
    #[test]
    fn regen_that_rewrites_field_text_is_one_undo_step_and_marks_the_drawing_changed() {
        // REGEN empties the shared glyph atlas: run alone, not beside text-laying tests.
        if crate::scene::text::sdf_atlas::isolated_tests::delegate_to_child_process(
            module_path!(),
            "regen_that_rewrites_field_text_is_one_undo_step_and_marks_the_drawing_changed",
        ) {
            return;
        }
        let mut app = fresh_app();
        let i = app.active_tab;
        let host = app.tabs[i]
            .scene
            .add_entity(codec::EntityType::Text(codec::entities::Text::default()));
        // A drawing-name field re-evaluates on regen (a date field waits for an
        // explicit update), so its stored value is stale here.
        crate::entities::field::set_text_field(
            &mut app.tabs[i].scene.document,
            host,
            Some(("\\AcVar DwgName".to_string(), Vec::new())),
            "STALE",
        );
        let stored = |app: &OpenCADStudio| {
            codec::fields::host_fields(&app.tabs[i].scene.document, host)
                .expect("the text keeps its field")
                .1[0]
                .value
                .clone()
        };
        app.tabs[i].dirty = false;
        let steps_before = app.tabs[i].history.undo_stack.len();

        succeeds(&mut app, |a| a.run_command_line("REGEN"));

        assert_ne!(stored(&app), "STALE", "the regen re-evaluated the field");
        assert!(app.tabs[i].dirty, "a regen that rewrote field text marks the drawing changed");
        assert_eq!(
            app.tabs[i].history.undo_stack.len(),
            steps_before + 1,
            "a regen that rewrote field text is one undo step",
        );
        app.automation_op(r#"{"op":"undo"}"#);
        assert_eq!(stored(&app), "STALE", "UNDO takes the regen back");
        assert_eq!(app.tabs[i].history.undo_stack.len(), steps_before);

        // The first regen after the undo rewrites the field again: one more step.
        succeeds(&mut app, |a| a.run_command_line("REGEN"));
        assert_eq!(app.tabs[i].history.undo_stack.len(), steps_before + 1);

        // A regen that changes nothing adds no step.
        succeeds(&mut app, |a| a.run_command_line("REGEN"));
        assert_eq!(
            app.tabs[i].history.undo_stack.len(),
            steps_before + 1,
            "a regen that changes nothing adds no undo step",
        );
    }

    #[test]
    fn regen_rebuilds_the_mesh_map_rather_than_only_bumping_the_epoch() {
        // REGEN empties the shared glyph atlas: run alone, not beside text-laying tests.
        if crate::scene::text::sdf_atlas::isolated_tests::delegate_to_child_process(
            module_path!(),
            "regen_rebuilds_the_mesh_map_rather_than_only_bumping_the_epoch",
        ) {
            return;
        }
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;

        let stale = codec::Handle::new(0xDEAD);
        app.tabs[i].scene.meshes.insert(stale, stale_mesh());
        let epoch_before = app.tabs[i].scene.geometry_epoch;

        succeeds(&mut app, |a| a.run_command_line("REGEN"));

        assert!(
            !app.tabs[i].scene.meshes.contains_key(&stale),
            "REGEN left a stale mesh",
        );
        assert_ne!(
            app.tabs[i].scene.geometry_epoch, epoch_before,
            "REGEN did not bump the geometry epoch",
        );
    }

    /// A full glyph atlas refuses glyphs and says so once; REGEN empties the atlas, so the
    /// refused glyphs are drawn and the next full atlas says so again. Driven through the
    /// command line. The atlas is process-wide, so the test runs alone (see
    /// `sdf_atlas::isolated_tests`).
    #[test]
    fn regen_draws_a_refused_glyph_again_and_rearms_the_notice() {
        use crate::scene::pipeline::take_refused_hatch_notices;
        use crate::scene::text::glyph_quads::layout_glyph_quads_shared;
        use crate::scene::text::sdf_atlas::{GlyphSlot, isolated_tests, lock_atlas, text_atlas};

        if isolated_tests::delegate_to_child_process(
            module_path!(),
            "regen_draws_a_refused_glyph_again_and_rearms_the_notice",
        ) {
            return;
        }
        // Bakes "A" under families no other step uses until the atlas refuses one, and
        // returns that family. The packer does not change on a refusal, so the same
        // glyph is refused again until the atlas is emptied.
        fn fill_atlas(tag: &str) -> String {
            let mut n = 0u32;
            loop {
                let family = format!("{tag}-{n}");
                if matches!(
                    lock_atlas(text_atlas()).glyph_slot(&family, 'A', false),
                    GlyphSlot::Refused
                ) {
                    return family;
                }
                n += 1;
                assert!(n < 100_000, "the glyph atlas never filled");
            }
        }
        const NOTICE: &str = "Text left out: the glyph atlas is full, so 1 glyph(s) are not drawn. \
                              Use REGEN to draw them again.";

        let mut app = fresh_app();
        // The second pass refuses again after the first command: its notice shows the
        // first command re-armed the report.
        for command in ["REGEN", "REGENALL"] {
            let family = fill_atlas(command);
            // The notice goes to this thread's queue. The refusal is reported once.
            let _ = take_refused_hatch_notices();
            let (quads, _) =
                layout_glyph_quads_shared(2.5, 0.0, 1.0, 0.0, 1.0, &family, false, "A");
            assert!(
                quads.is_empty(),
                "{command}: the full atlas refuses the glyph"
            );
            assert_eq!(
                take_refused_hatch_notices(),
                vec![NOTICE.to_string()],
                "{command}: the first refusal is reported once",
            );

            // The command empties the atlas: the refused glyph is drawn again.
            succeeds(&mut app, |a| a.run_command_line(command));
            let (quads, _) =
                layout_glyph_quads_shared(2.5, 0.0, 1.0, 0.0, 1.0, &family, false, "A");
            assert_eq!(
                quads.len(),
                1,
                "{command} must draw the refused glyph again"
            );
        }
    }

    #[test]
    fn the_isolines_slider_rebuilds_once_on_release_and_not_while_dragging() {
        use crate::app::Message;

        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;

        let seed = |app: &mut OpenCADStudio, i: usize| {
            let stale = codec::Handle::new(0xBEEF);
            app.tabs[i].scene.meshes.insert(stale, stale_mesh());
            stale
        };
        let stale = seed(&mut app, i);

        for value in [4i16, 3, 2, 1, 0] {
            let _ = app.update(Message::IsolinesChanged(value));
        }
        assert!(
            app.tabs[i].scene.meshes.contains_key(&stale),
            "the drag itself must not rebuild the meshes",
        );
        assert_eq!(app.tabs[i].scene.document.header.isolines, 0);

        let _ = app.update(Message::IsolinesReleased);
        assert!(
            !app.tabs[i].scene.meshes.contains_key(&stale),
            "releasing after a change rebuilds them",
        );

        let stale = seed(&mut app, i);
        let _ = app.update(Message::IsolinesChanged(0));
        let _ = app.update(Message::IsolinesReleased);
        assert!(
            app.tabs[i].scene.meshes.contains_key(&stale),
            "releasing without a change must rebuild nothing",
        );
    }

    fn stale_mesh() -> crate::scene::model::mesh_model::MeshLodSet {
        crate::scene::model::mesh_model::MeshLodSet {
            lods: Vec::new(),
            material: None,
            face_materials: Default::default(),
            visual_style: None,
            complete: true,
            edge_verts: Vec::new(),
            edge_verts_low: Vec::new(),
            curved_gens: Vec::new(),
            metrics: Default::default(),
            world_aabb: [0.0; 4],
            z_aabb: [0.0; 2],
            instance_source: None,
            instance_transform: None,
            instance_handle: None,
            instance_color: None,
            instance_aabb: None,
        }
    }
}

#[cfg(test)]
mod printers_command_tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::OpenCADStudio;

    #[test]
    fn printers_reports_the_default_and_the_list() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let before = app.command_line.history.len();
        succeeds(&mut app, |a| a.run_command_line("PRINTERS"));
        let lines: Vec<String> = app.command_line.history[before..]
            .iter()
            .map(|line| line.text.clone())
            .collect();
        // One line for the default printer, at least one for the list (a
        // count and names, "none", or the system's error).
        assert!(lines.len() >= 2, "{lines:?}");
    }
}

#[cfg(test)]
mod table_formula_tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::OpenCADStudio;
    use codec::entities::Table;
    use codec::types::Vector3;
    use codec::{EntityType, Handle};

    /// A fresh drawing holding a `rows` x `columns` table with `cells` set,
    /// and the table selected for TABLE.
    fn app_with_table(
        rows: usize,
        columns: usize,
        cells: &[(usize, usize, &str)],
    ) -> (OpenCADStudio, Handle) {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let mut table = Table::new(Vector3::new(0.0, 0.0, 0.0), rows, columns);
        for (row, column, text) in cells {
            table.set_cell_text(*row, *column, text);
        }
        let handle = app.tabs[i].scene.add_entity(EntityType::Table(Box::new(table)));
        app.tabs[i].scene.select_entity(handle, false);
        (app, handle)
    }

    /// The text a cell shows: a formula field's live value, else the cell text.
    fn shown(app: &OpenCADStudio, table: Handle, row: usize, column: usize) -> String {
        let document = &app.tabs[app.active_tab].scene.document;
        let Some(EntityType::Table(t)) = document.get_entity(table) else {
            panic!("table missing");
        };
        let content = t
            .cell(row, column)
            .and_then(|cell| cell.contents.first())
            .expect("cell has content");
        match content.field_handle {
            Some(field) => crate::entities::field::cell_text(document, field, table)
                .expect("formula field evaluates"),
            None => content.value.display().to_string(),
        }
    }

    fn is_formula_field(app: &OpenCADStudio, table: Handle, row: usize, column: usize) -> bool {
        let document = &app.tabs[app.active_tab].scene.document;
        matches!(
            document.get_entity(table),
            Some(EntityType::Table(t))
                if t.cell(row, column)
                    .and_then(|c| c.contents.first())
                    .is_some_and(|c| c.field_handle.is_some())
        )
    }

    /// TABLE FORMULA stores the formula as the cell's AcExpr field, and the
    /// cell shows its live value (SUM over A1:A3 of 10, 20, 30).
    #[test]
    fn table_formula_stores_a_cell_formula_field_with_its_value() {
        let (mut app, table) = app_with_table(5, 2, &[(0, 0, "10"), (1, 0, "20"), (2, 0, "30")]);
        succeeds(&mut app, |a| a.run_command_line("TABLE FORMULA 3 1 =Sum(A1:A3)"));
        assert!(is_formula_field(&app, table, 3, 1));
        assert_eq!(shown(&app, table, 3, 1), "60");
    }

    /// A cell typed as a formula (TABLE CELL) becomes the same kind of field.
    #[test]
    fn a_typed_formula_becomes_a_cell_formula_field() {
        let (mut app, table) = app_with_table(5, 2, &[(0, 0, "10"), (1, 0, "20"), (2, 0, "30")]);
        succeeds(&mut app, |a| a.run_command_line("TABLE CELL 4 1 =Sum(A1:A3)"));
        assert!(is_formula_field(&app, table, 4, 1));
        assert_eq!(shown(&app, table, 4, 1), "60");
    }

    /// A formula's result follows the cells it reads.
    #[test]
    fn a_formula_follows_the_cells_it_reads() {
        let (mut app, table) = app_with_table(5, 2, &[(0, 0, "10"), (1, 0, "20"), (2, 0, "30")]);
        succeeds(&mut app, |a| a.run_command_line("TABLE FORMULA 3 1 =Sum(A1:A3)"));
        succeeds(&mut app, |a| a.run_command_line("TABLE CELL 1 0 50"));
        assert_eq!(shown(&app, table, 3, 1), "90");
    }

    /// Arithmetic, cell references, COUNT and AVERAGE, as the codec's cell
    /// formulas evaluate them. A formula that reads cells shows a plain number
    /// (`20`), not the six-decimal form of a constant formula.
    #[test]
    fn arithmetic_references_count_and_average_evaluate() {
        let (mut app, table) = app_with_table(5, 3, &[(0, 0, "10"), (1, 0, "20"), (2, 0, "30")]);
        succeeds(&mut app, |a| a.run_command_line("TABLE FORMULA 3 1 =(A1+A2)*2"));
        succeeds(&mut app, |a| a.run_command_line("TABLE FORMULA 3 2 =A3*2+A1"));
        succeeds(&mut app, |a| a.run_command_line("TABLE FORMULA 4 1 =Count(A1:A3)"));
        succeeds(&mut app, |a| a.run_command_line("TABLE FORMULA 4 2 =Average(A1:A3)"));
        assert_eq!(shown(&app, table, 3, 1), "60");
        assert_eq!(shown(&app, table, 3, 2), "70");
        assert_eq!(shown(&app, table, 4, 1), "3");
        assert_eq!(shown(&app, table, 4, 2), "20");
    }

    /// Absolute references (`$A$1`) name the same cells as relative ones.
    #[test]
    fn absolute_references_name_the_same_cells() {
        let (mut app, table) = app_with_table(5, 2, &[(0, 0, "10"), (1, 0, "20"), (2, 0, "30")]);
        succeeds(&mut app, |a| a.run_command_line("TABLE FORMULA 3 1 =Sum($A$1:$A$3)"));
        assert_eq!(shown(&app, table, 3, 1), "60");
        succeeds(&mut app, |a| a.run_command_line("TABLE FORMULA 4 1 =$A$2*2"));
        assert_eq!(shown(&app, table, 4, 1), "40");
    }

    /// A malformed formula or a division by zero shows `####` in place of a
    /// value, and never panics.
    #[test]
    fn a_bad_formula_shows_hashes() {
        let (mut app, table) = app_with_table(5, 2, &[(0, 0, "10")]);
        for (row, expression) in [(3, "=Sum(A1:A3"), (4, "=)("), (2, "=1/0")] {
            succeeds(&mut app, |a| a.run_command_line(&format!("TABLE FORMULA {row} 1 {expression}")));
            assert_eq!(shown(&app, table, row, 1), "####", "{expression}");
        }
    }

    /// A range can name any row: it is bounded by the table, so an enormous
    /// reference sums the column's cells and nothing more.
    #[test]
    fn an_enormous_range_is_bounded_by_the_table() {
        let (mut app, table) = app_with_table(5, 2, &[(0, 0, "10"), (1, 0, "20"), (2, 0, "30")]);
        succeeds(&mut app, |a| a.run_command_line("TABLE FORMULA 4 1 =SUM(A1:A18446744073709551615)"));
        assert_eq!(shown(&app, table, 4, 1), "60");
    }

    /// The formula field and its cached value survive a DXF save and reopen.
    #[test]
    fn a_table_formula_round_trips_through_dxf() {
        let (mut app, table) = app_with_table(5, 2, &[(0, 0, "10"), (1, 0, "20"), (2, 0, "30")]);
        succeeds(&mut app, |a| a.run_command_line("TABLE FORMULA 3 1 =Sum(A1:A3)"));
        let bytes = codec::DxfWriter::new(&app.tabs[app.active_tab].scene.document)
            .write_to_vec()
            .expect("write DXF");
        let read = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
            .expect("open DXF")
            .read()
            .expect("read DXF");
        let Some(EntityType::Table(t)) = read.get_entity(table) else {
            panic!("table lost in the DXF round trip");
        };
        let field = t
            .cell(3, 1)
            .and_then(|c| c.contents.first())
            .and_then(|c| c.field_handle)
            .expect("formula field survives");
        assert_eq!(
            crate::entities::field::cell_text(&read, field, table).as_deref(),
            Some("60")
        );
    }
    /// A drawing saved by an earlier build holds the formula as text. Opening
    /// it makes the cell a formula field and shows the value.
    #[test]
    fn a_formula_saved_as_text_becomes_a_cell_formula_on_open() {
        // Added to the document directly, as the file loader does (no scene edit).
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let mut table = Table::new(Vector3::new(0.0, 0.0, 0.0), 5, 2);
        let cells = [(0, 0, "10"), (1, 0, "20"), (2, 0, "30"), (3, 1, "=Sum(A1:A3)")];
        for (row, column, text) in cells {
            table.set_cell_text(row, column, text);
        }
        let table = app.tabs[i]
            .scene
            .document
            .add_entity(EntityType::Table(Box::new(table)))
            .expect("add table");
        assert!(!is_formula_field(&app, table, 3, 1));
        crate::entities::field::attach_all_table_formulas(&mut app.tabs[i].scene.document);
        assert!(is_formula_field(&app, table, 3, 1));
        assert_eq!(shown(&app, table, 3, 1), "60");
    }
}

#[cfg(test)]
mod zoom_previous_tests {
    use crate::app::test_outcome::{reply_ok, succeeds};
    use crate::app::OpenCADStudio;
    use glam::DVec3;

    /// The target and distance of tab `i`'s model-space camera.
    fn view(app: &OpenCADStudio) -> (DVec3, f32) {
        let camera = app.tabs[app.active_tab].scene.camera.borrow();
        (camera.target, camera.distance)
    }

    /// PK1-011: ZOOM PREVIOUS steps back one view at a time through the earlier
    /// windows, so after three ZOOM WINDOW calls two ZOOM PREVIOUS return to the
    /// second window and then to the first.
    #[test]
    fn zoom_previous_steps_back_through_earlier_windows() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        app.handle_zoom_to_window(DVec3::new(0.0, 0.0, 0.0), DVec3::new(100.0, 80.0, 0.0));
        let view_a = view(&app);
        app.handle_zoom_to_window(DVec3::new(10.0, 10.0, 0.0), DVec3::new(30.0, 25.0, 0.0));
        let view_b = view(&app);
        app.handle_zoom_to_window(DVec3::new(5.0, 5.0, 0.0), DVec3::new(9.0, 7.0, 0.0));
        assert_ne!(view(&app), view_b, "the third window must change the view");

        succeeds(&mut app, |a| a.run_command_line("ZOOM PREVIOUS"));
        assert_eq!(view(&app), view_b, "the first ZOOM PREVIOUS returns to the second view");
        succeeds(&mut app, |a| a.run_command_line("ZOOM PREVIOUS"));
        assert_eq!(view(&app), view_a, "the second ZOOM PREVIOUS returns to the first view");
    }
}

#[cfg(test)]
mod limits_echo_tests {
    use crate::app::test_outcome::{reply_ok, succeeds};
    use crate::app::{Message, OpenCADStudio};

    /// Type a line into the command line and press Enter, as the user does.
    fn submit_typed(app: &mut OpenCADStudio, text: &str) {
        let task = app.update(Message::CommandInput(text.into()));
        app.drive_headless_task(task).unwrap();
        let task = app.update(Message::CommandSubmit);
        app.drive_headless_task(task).unwrap();
    }

    /// IN1-020: the LIMITS echo takes the drawing's LUPREC, as LIST and DIST do.
    #[test]
    fn limits_echo_uses_luprec() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        succeeds(&mut app, |a| a.run_command_line("SETVAR LUPREC 2"));
        // The user's route: LIMITS, then the two corners at its prompt, each typed
        // and submitted with Enter.
        submit_typed(&mut app, "LIMITS");
        submit_typed(&mut app, "0,0");
        submit_typed(&mut app, "10,12.5");
        let text = app.command_line.history_plain_text();
        assert!(
            text.contains("Drawing limits: 0.00,0.00 to 10.00,12.50."),
            "{text}"
        );
    }
}

#[cfg(test)]
mod landxml_cgpoint_tests {
    use super::parse_landxml_cgpoints;

    /// PT1-034: a self-closing CgPoint does not swallow the point after it, and
    /// text with a stray fourth number is left out, not shifted into the next.
    #[test]
    fn a_self_closing_cgpoint_does_not_swallow_the_next_point() {
        let xml = "<CgPoints>\
            <CgPoint name=\"gone\" />\
            <CgPoint>10.0 20.0 30.0</CgPoint>\
            <CgPoint>1 2 3 4</CgPoint>\
            <CgPoint>40.0 50.0 60.0</CgPoint>\
            </CgPoints>";
        let (points, left_out) = parse_landxml_cgpoints(xml);
        assert_eq!(points, vec![[20.0, 10.0, 30.0], [50.0, 40.0, 60.0]]);
        assert_eq!(
            left_out, 2,
            "the self-closing element and the four-number text"
        );
    }

    /// CD1-018: the register's proof cases. An empty self-closing CgPoint does not
    /// swallow the point after it, and an infinite coordinate is refused.
    #[test]
    fn an_empty_cgpoint_and_an_infinite_coordinate_are_handled_as_the_register_asks() {
        let (points, left_out) = parse_landxml_cgpoints(
            "<CgPoints><CgPoint name=\"a\"/><CgPoint>100 200 5</CgPoint></CgPoints>",
        );
        assert_eq!(points, vec![[200.0, 100.0, 5.0]]);
        assert_eq!(left_out, 1, "the empty point is counted as left out");
        let (points, left_out) = parse_landxml_cgpoints("<CgPoint>1 inf 3</CgPoint>");
        assert!(points.is_empty(), "an infinite coordinate is not a point");
        assert_eq!(left_out, 1);
    }

    /// PT1-034: an unterminated element is left out, and a non-finite number is
    /// not read as a coordinate.
    #[test]
    fn an_unterminated_or_non_finite_cgpoint_is_left_out() {
        let xml = "<CgPoint>1 2 3<CgPoint>4 5 6</CgPoint><CgPoint>NaN 2 3</CgPoint><CgPoint>7 8";
        let (points, left_out) = parse_landxml_cgpoints(xml);
        assert_eq!(points, vec![[5.0, 4.0, 6.0]]);
        assert_eq!(
            left_out, 3,
            "the open-before-close, the NaN and the trailing unclosed one"
        );
    }
}

/// EXPORT (PA1-005): with FILEDIA 0 it asks for a file name whose extension picks
/// the writer; with FILEDIA 1 it opens a save dialog. Tests go through the command
/// line, so the prompt and its dispatch are the ones a person gets.
#[cfg(test)]
mod export_tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::OpenCADStudio;
    use codec::EntityType;

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    fn history(app: &OpenCADStudio) -> String {
        app.command_line.history_plain_text()
    }

    /// A path in the temp folder with no file of that name left over from before.
    fn temp_file(stem: &str, extension: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir()
            .join(format!("w22b-export-{stem}-{}.{extension}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    /// Types `text` on the command line and submits it, as the command line does, so
    /// an active prompt takes it as its answer. Returns the task the answer started.
    fn answer_prompt(app: &mut OpenCADStudio, text: &str) -> iced::Task<crate::app::Message> {
        let _ = app.update(crate::app::Message::CommandInput(text.to_string()));
        app.update(crate::app::Message::CommandSubmit)
    }

    /// A line on the drawing, so the PDF has something to plot.
    fn add_line(app: &mut OpenCADStudio) {
        let i = app.active_tab;
        let mut line = codec::entities::Line::new();
        line.end = codec::types::Vector3::new(100.0, 50.0, 0.0);
        app.tabs[i].scene.add_entity(EntityType::Line(line));
    }

    /// A solid box with its B-rep, so the STL writer has a solid to write.
    fn add_box(app: &mut OpenCADStudio) {
        let body = kernel::brep::make::cuboid([0.0; 3], [10.0; 3]).expect("a box");
        let history = crate::scene::model::solid_history::brep_op(&body);
        app.add_solid_model(
            crate::modules::insert::solid3d_cmds::empty_solid3d(),
            body,
            history,
        );
    }

    #[test]
    fn export_with_filedia_0_prompts_for_a_name_with_the_drawing_pdf_default() {
        let mut app = fresh_app();
        succeeds(&mut app, |a| a.run_command_line("SETVAR FILEDIA 0"));
        succeeds(&mut app, |a| a.run_command_line("EXPORT"));
        assert!(
            history(&app).contains("Enter file name (extension defines export type) <drawing.pdf>:"),
            "{}",
            history(&app)
        );
        assert!(
            app.tabs[app.active_tab].active_cmd.is_some(),
            "EXPORT waits for the name"
        );
    }

    /// AutoCAD's default is the drawing name with .dwf; TYREX has no DWF writer, so
    /// the default is the drawing's name with .pdf.
    #[test]
    fn the_export_default_is_the_saved_drawing_name_with_pdf() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let drawing = std::path::PathBuf::from("C:/work/plan.dwg");
        app.tabs[i].current_path = Some(drawing.clone());
        succeeds(&mut app, |a| a.run_command_line("SETVAR FILEDIA 0"));
        succeeds(&mut app, |a| a.run_command_line("EXPORT"));
        let expected = drawing.with_extension("pdf").display().to_string();
        assert!(
            history(&app).contains(&format!("<{expected}>:")),
            "{}",
            history(&app)
        );
    }

    #[test]
    fn a_pdf_name_at_the_export_prompt_reaches_the_pdf_writer() {
        let mut app = fresh_app();
        add_line(&mut app);
        app.plot_dialog.background = false;
        let path = temp_file("prompt", "pdf");
        succeeds(&mut app, |a| a.run_command_line("SETVAR FILEDIA 0"));
        succeeds(&mut app, |a| a.run_command_line("EXPORT"));
        let task = answer_prompt(&mut app, &path.display().to_string());
        app.drive_headless_task(task)
            .expect("the PDF writer runs headless");
        let bytes = std::fs::read(&path).expect("EXPORT wrote the PDF");
        assert!(bytes.starts_with(b"%PDF"), "not a PDF");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_stl_name_at_the_export_prompt_writes_the_solids_as_stl() {
        let mut app = fresh_app();
        add_box(&mut app);
        let path = temp_file("prompt", "stl");
        succeeds(&mut app, |a| a.run_command_line("SETVAR FILEDIA 0"));
        succeeds(&mut app, |a| a.run_command_line("EXPORT"));
        let task = answer_prompt(&mut app, &path.display().to_string());
        app.drive_headless_task(task)
            .expect("the STL writer runs headless");
        let bytes = std::fs::read(&path).expect("EXPORT wrote the STL");
        assert!(!bytes.is_empty(), "the STL has content");
        let _ = std::fs::remove_file(&path);
    }

    /// A .dwg name takes the whole drawing through WBLOCK's entire-drawing write.
    #[test]
    fn a_dwg_name_writes_the_whole_drawing_through_the_wblock_path() {
        let mut app = fresh_app();
        add_line(&mut app);
        let path = temp_file("whole", "dwg");
        succeeds(&mut app, |a| a.run_command_line("SETVAR FILEDIA 0"));
        succeeds(&mut app, |a| a.run_command_line("EXPORT"));
        let task = answer_prompt(&mut app, &path.display().to_string());
        app.drive_headless_task(task)
            .expect("the DWG writer runs headless");
        assert!(path.exists(), "the whole drawing is written as DWG");
        let _ = std::fs::remove_file(&path);
    }

    /// An extension TYREX cannot write is refused, the refusal names the types it can
    /// export, and nothing is written or changed.
    #[test]
    fn a_dwf_name_is_refused_with_the_types_tyrex_exports_and_writes_nothing() {
        let mut app = fresh_app();
        add_line(&mut app);
        let i = app.active_tab;
        let dirty_before = app.tabs[i].dirty;
        let revision_before = app.tabs[i].edit_revision;
        let path = temp_file("refused", "dwf");
        succeeds(&mut app, |a| a.run_command_line("SETVAR FILEDIA 0"));
        succeeds(&mut app, |a| a.run_command_line("EXPORT"));
        let task = answer_prompt(&mut app, &path.display().to_string());
        app.drive_headless_task(task)
            .expect("the refusal runs headless");
        let text = history(&app);
        assert!(text.contains("EXPORT:"), "{text}");
        assert!(
            text.contains(".pdf, .stl, .step, .stp or .dwg"),
            "the types TYREX exports are named: {text}"
        );
        assert!(!path.exists(), "nothing is written");
        assert_eq!(
            app.tabs[i].dirty, dirty_before,
            "the drawing is not changed"
        );
        assert_eq!(app.tabs[i].edit_revision, revision_before);
    }

    /// EXPORTPDF is the PDF plot and never asks for a name, with FILEDIA 0 or 1.
    #[test]
    fn exportpdf_plots_without_asking_for_a_name() {
        for filedia in ["0", "1"] {
            let mut app = fresh_app();
            succeeds(&mut app, |a| a.run_command_line(&format!("SETVAR FILEDIA {filedia}")));
            succeeds(&mut app, |a| a.run_command_line("EXPORTPDF"));
            assert!(
                !history(&app).contains("Enter file name"),
                "FILEDIA {filedia}: {}",
                history(&app)
            );
            assert!(app.tabs[app.active_tab].active_cmd.is_none());
        }
    }

    /// FILEDIA 1 (the default) opens the save dialog, not a name prompt.
    #[test]
    fn export_with_filedia_1_opens_the_save_dialog_not_a_name_prompt() {
        let mut app = fresh_app();
        succeeds(&mut app, |a| a.run_command_line("SETVAR FILEDIA 1"));
        succeeds(&mut app, |a| a.run_command_line("EXPORT"));
        assert!(
            !history(&app).contains("Enter file name"),
            "{}",
            history(&app)
        );
        assert!(app.tabs[app.active_tab].active_cmd.is_none());
    }
}

