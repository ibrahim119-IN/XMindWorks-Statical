// In-place single-line TEXT editor: a plain text-entry box anchored at the
// insertion-point click. Unlike MText, plain-text entities carry no inline
// formatting, so there is no toolbar or rich preview — just a field the user
// types into, committed on Enter.
//
// This module also hosts `begin_text_edit`, the shared router that opens the
// right in-place editor (this plain box, or the rich MText editor) for any
// text-bearing entity, plus the field read/write helpers both editors use to
// commit back to the correct entity slot.

#[cfg(test)]
use crate::app::test_outcome::succeeds;
use codec::types::Vector3;
use codec::{EntityType, Handle, Text};
use glam::DVec3;

/// Which text slot of which entity an editor session reads from and writes to.
/// `Text`/`AttDef`/`AttEnt`/`Dim`/`Tolerance` are plain (single-line box);
/// `MText`/`MLeader` are rich (MText editor).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TextEntityField {
    /// `Text.value`.
    Text,
    /// `AttributeDefinition.default_value`.
    AttDef,
    /// `AttributeEntity` value.
    AttEnt,
    /// `Dimension` text override (`base.text`).
    Dim,
    /// `Tolerance.text` (feature-control-frame string).
    Tolerance,
    /// `MText.value`.
    MText,
    /// `MultiLeader.context.text_string`.
    MLeader,
    TableCell { row: usize, column: usize },
}

impl TextEntityField {
    /// True for fields edited with the rich MText editor.
    pub fn is_rich(self) -> bool {
        matches!(self, TextEntityField::MText | TextEntityField::MLeader)
    }
}

/// Read the current text of an entity's editable slot, or `None` if the entity
/// carries no editable text.
pub fn read_text_field(entity: &EntityType) -> Option<(String, TextEntityField)> {
    match entity {
        EntityType::Text(t) => Some((t.value.clone(), TextEntityField::Text)),
        EntityType::MText(m) => Some((m.value.clone(), TextEntityField::MText)),
        EntityType::AttributeDefinition(a) => {
            Some((a.default_value.clone(), TextEntityField::AttDef))
        }
        EntityType::AttributeEntity(a) => {
            Some((a.get_value().to_string(), TextEntityField::AttEnt))
        }
        EntityType::Dimension(d) => Some((
            crate::entities::dimension::dimension_text_override(d.base())
                .unwrap_or("")
                .to_string(),
            TextEntityField::Dim,
        )),
        EntityType::Tolerance(t) => Some((t.text.clone(), TextEntityField::Tolerance)),
        EntityType::MultiLeader(ml) => {
            Some((ml.context.text_string.clone(), TextEntityField::MLeader))
        }
        _ => None,
    }
}

/// Write `value` into an entity's editable slot. Returns true on a match.
pub fn write_text_field(entity: &mut EntityType, field: TextEntityField, value: String) -> bool {
    match (entity, field) {
        (EntityType::Text(t), TextEntityField::Text) => t.value = value,
        (EntityType::MText(m), TextEntityField::MText) => m.value = value,
        (EntityType::AttributeDefinition(a), TextEntityField::AttDef) => a.default_value = value,
        (EntityType::AttributeEntity(a), TextEntityField::AttEnt) => a.set_value(value),
        // An empty value drops the override, so the dimension reads its
        // measured value again, as the Properties path does.
        (EntityType::Dimension(d), TextEntityField::Dim) => {
            crate::entities::dimension::set_dimension_text_override(
                d.base_mut(),
                (!value.trim().is_empty()).then_some(value),
            )
        }
        (EntityType::Tolerance(t), TextEntityField::Tolerance) => t.text = value,
        (EntityType::MultiLeader(ml), TextEntityField::MLeader) => {
            ml.context.text_string = value;
        }
        (EntityType::Table(table), TextEntityField::TableCell { row, column }) => {
            let Some(cell) = table.cell_mut(row, column) else { return false };
            let lines = value.replace("/n", "\n").replace("\\n", "\n");
            cell.set_text(&codec::entities::table::cell_mtext_from_plain(&lines));
            table.block_record_handle = None;
        }
        _ => return false,
    }
    true
}

fn vec3(v: Vector3) -> DVec3 {
    DVec3::new(v.x, v.y, v.z)
}

/// Live state of the open in-place TEXT editor. Absent (`None`) when no editor
/// is up.
pub struct TextInlineState {
    /// World insertion point (WCS, same convention the committed entity uses).
    pub pos: DVec3,
    /// The plain text being entered.
    pub value: String,
    undo: Vec<String>,
    redo: Vec<String>,
    /// Text height (drawing units), used when creating a new TEXT entity.
    pub height: f64,
    /// `Some` when editing an existing entity; `None` for a fresh TEXT.
    pub editing: Option<Handle>,
    /// Which entity slot this session writes to on commit.
    pub field: TextEntityField,
    /// Fully prepared entity supplied by the interactive TEXT command. Editing
    /// existing text and legacy direct-open paths leave this empty.
    pub creation: Option<Text>,
    /// Canvas-space anchor where the field is drawn (the insertion-point click).
    pub screen_anchor: iced::Point,
    /// The drawing tab the field was opened in (`DocumentTab::id`). A commit writes
    /// only into that drawing, so it is refused while another drawing is active.
    pub owner_tab: u64,
    table_undo_group: bool,
}

impl TextInlineState {
    pub(super) fn set_value(&mut self, value: String) {
        if self.value != value {
            self.undo.push(std::mem::replace(&mut self.value, value));
            self.redo.clear();
        }
    }

    /// Type `text` at the end of the field. Used when a keystroke arrives as a
    /// message rather than to the focused field (a Unicode-injected space too).
    pub(super) fn append_text(&mut self, text: &str) {
        let value = format!("{}{}", self.value, text);
        self.set_value(value);
    }

    /// Delete the character before the end of the field.
    pub(super) fn backspace_text(&mut self) {
        let mut value = self.value.clone();
        value.pop();
        self.set_value(value);
    }

    pub(super) fn undo(&mut self) {
        if let Some(value) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.value, value));
        }
    }

    pub(super) fn redo(&mut self) {
        if let Some(value) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.value, value));
        }
    }
}
pub(super) fn can_edit_text(mut handle: Handle, document: &codec::CadDocument) -> bool {
    for _ in 0..8 {
        match document.get_entity(handle) {
            Some(codec::EntityType::Leader(l)) => {
                let ann = l.annotation_handle;
                if ann.is_null() || ann == handle {
                    return false;
                }
                handle = ann;
            }
            _ => break,
        }
    }
    if let Some(entity) = document.get_entity(handle) {
        read_text_field(entity).is_some()
    } else {
        false
    }
}

impl super::OpenCADStudio {
    /// Open the right in-place editor for `handle`: the plain box for single-
    /// line text entities, the rich MText editor for MText / MultiLeader. A
    /// Leader resolves to the entity it annotates. Returns the focus task for
    /// the plain box (the rich editor needs no field focus).
    pub(super) fn begin_text_edit(&mut self, handle: Handle) -> iced::Task<super::Message> {
        let i = self.active_tab;
        if self.tabs[i].scene.is_layer_locked(handle) {
            return iced::Task::none();
        }
        // Resolve a Leader chain to the annotated entity.
        let mut target = handle;
        for _ in 0..8 {
            match self.tabs[i].scene.document.get_entity(target) {
                Some(EntityType::Leader(l)) => {
                    let ann = l.annotation_handle;
                    if ann.is_null() || ann == target {
                        return iced::Task::none();
                    }
                    target = ann;
                }
                _ => break,
            }
        }
        if self.tabs[i].scene.is_layer_locked(target) {
            return iced::Task::none();
        }
        if matches!(
            self.tabs[i].scene.document.get_entity(target),
            Some(EntityType::Tolerance(_))
        ) {
            self.open_tolerance_dialog(Some(target));
            return iced::Task::none();
        }
        if matches!(
            self.tabs[i].scene.document.get_entity(target),
            Some(EntityType::AttributeDefinition(_))
        ) {
            self.open_attdef_edit(target);
            return iced::Task::none();
        }
        // Snapshot what we need before borrowing `self` mutably to open.
        let Some(entity) = self.tabs[i].scene.document.get_entity(target) else {
            return iced::Task::none();
        };
        let Some((value, field)) = read_text_field(entity) else {
            return iced::Task::none();
        };
        let (pos, height) = match entity {
            EntityType::Text(t) => (vec3(t.insertion_point), t.height),
            EntityType::MText(m) => (vec3(m.insertion_point), m.height),
            EntityType::AttributeDefinition(a) => (vec3(a.insertion_point), a.height),
            EntityType::AttributeEntity(a) => (vec3(a.insertion_point), a.height),
            EntityType::Dimension(d) => (vec3(d.base().insertion_point), 0.25),
            EntityType::Tolerance(t) => (vec3(t.insertion_point), t.text_height),
            EntityType::MultiLeader(ml) => {
                (vec3(ml.context.text_location), ml.context.text_height)
            }
            _ => (DVec3::ZERO, 0.25),
        };

        if field.is_rich() {
            self.open_mtext_editor(pos, Some(target), &value, height, None);
            self.unfocus_widgets()
        } else {
            self.open_text_inline(pos, Some(target), &value, height, field, None);
            iced::widget::operation::focus(iced::widget::Id::new(super::view::TEXT_INLINE_ID))
        }
    }

    /// Open the in-place plain-text editor at `pos`, writing to `field` on
    /// commit. `handle` is `Some` when editing an existing entity.
    pub(super) fn open_text_inline(
        &mut self,
        pos: DVec3,
        handle: Option<Handle>,
        initial: &str,
        height: f64,
        field: TextEntityField,
        creation: Option<Text>,
    ) {
        if handle.is_some_and(|h| self.tabs[self.active_tab].scene.is_layer_locked(h)) {
            return;
        }
        let mut state = TextInlineState {
            pos,
            value: initial.to_string(),
            undo: Vec::new(),
            redo: Vec::new(),
            height: if height > 0.0 { height } else { 0.25 },
            editing: handle,
            field,
            creation,
            screen_anchor: iced::Point::new(60.0, 90.0),
            owner_tab: self.tabs[self.active_tab].id,
            table_undo_group: false,
        };
        if let Some(p) = self.tabs[self.active_tab].scene.selection.borrow().input.last_move_pos {
            state.screen_anchor = p;
        }
        self.replace_text_inline(Some(state));
    }

    fn replace_text_inline(&mut self, state: Option<TextInlineState>) -> Option<TextInlineState> {
        let previous = std::mem::replace(&mut self.text_inline, state);
        if let Some(ed) = previous.as_ref() {
            if ed.table_undo_group {
                if let Some(i) = self.tabs.iter().position(|tab| tab.id == ed.owner_tab) {
                    self.end_undo_group(i);
                }
            }
        }
        previous
    }

    pub(in crate::app) fn open_table_cell_inline(
        &mut self,
        handle: Handle,
        row: usize,
        column: usize,
    ) -> bool {
        let i = self.active_tab;
        if self.reject_locked_edit(i, handle) {
            return false;
        }
        let Some(EntityType::Table(table)) = self.tabs[i].scene.document.get_entity(handle) else {
            return false;
        };
        let style = table
            .table_style_handle
            .and_then(|handle| self.tabs[i].scene.document.objects.get(&handle))
            .and_then(|object| match object {
                codec::objects::ObjectType::TableStyle(style) => Some(style),
                _ => None,
            });
        let Some(pos) =
            crate::modules::annotate::table_cmd::table_cell_center(table, style, row, column)
        else {
            return false;
        };
        if crate::modules::annotate::table_cmd::cell_locked(table, row, column) {
            self.command_line
                .push_error(crate::t!("The cell is content locked.").as_ref());
            return false;
        }
        let value = codec::entities::mtext_format::parse_mtext(
            table.cell_text(row, column).unwrap_or(""),
            true,
        )
        .to_plain_text()
        .replace('\n', "/n");
        let height = self.tabs[i].scene.document.header.text_height;
        self.open_text_inline(
            pos,
            Some(handle),
            &value,
            height,
            TextEntityField::TableCell { row, column },
            None,
        );
        if self.text_inline.is_none() {
            return false;
        }
        let owns_group = !self.undo_group_open(i);
        if owns_group {
            self.begin_undo_group(i);
        }
        let scene = &self.tabs[i].scene;
        let frame = scene.viewport_edit_frame(self.vp_size);
        let tile = frame
            .as_ref()
            .map(|(_, bounds)| *bounds)
            .unwrap_or_else(|| scene.active_model_tile_bounds(self.vp_size.0, self.vp_size.1));
        let base = scene.camera.borrow();
        let camera = frame.as_ref().map(|(camera, _)| camera).unwrap_or(&*base);
        let anchor = camera.project(
            pos,
            iced::Rectangle {
                x: 0.0,
                y: 0.0,
                width: tile.width,
                height: tile.height,
            },
        );
        if let Some(ed) = self.text_inline.as_mut() {
            ed.table_undo_group = owns_group;
            if let Some(anchor) = anchor {
                ed.screen_anchor = iced::Point::new(anchor.x + tile.x, anchor.y + tile.y);
            }
        }
        true
    }

    pub(in crate::app) fn text_inline_tab(&mut self, previous: bool) -> iced::Task<super::Message> {
        let Some(ed) = self.text_inline.as_ref() else {
            return iced::Task::none();
        };
        let TextEntityField::TableCell { row, column } = ed.field else {
            return iced::Task::none();
        };
        let Some(handle) = ed.editing else {
            return iced::Task::none();
        };
        let i = self.active_tab;
        if ed.owner_tab != self.tabs[i].id {
            return iced::Task::none();
        }
        let owns_group = ed.table_undo_group;
        let Some(EntityType::Table(table)) = self.tabs[i].scene.document.get_entity(handle) else {
            return iced::Task::none();
        };
        let columns = table.column_count();
        let Some(index) = row
            .checked_mul(columns)
            .and_then(|index| index.checked_add(column))
        else {
            self.command_line
                .push_error(crate::t!("No editable table cell picked.").as_ref());
            return iced::Task::none();
        };
        let next = if previous {
            index.checked_sub(1)
        } else {
            index.checked_add(1)
        };
        let Some(next) = next.filter(|index| columns > 0 && *index / columns < table.row_count())
        else {
            if !previous {
                if self.text_inline_commit() {
                    self.command_line.push_info(
                        crate::t!("Adding a table row with Tab is not supported; cell editing ended.")
                            .as_ref(),
                    );
                }
                return iced::Task::none();
            }
            self.command_line
                .push_error(crate::t!("No editable table cell picked.").as_ref());
            return iced::Task::none();
        };
        if crate::modules::annotate::table_cmd::cell_locked(table, next / columns, next % columns) {
            self.command_line
                .push_error(crate::t!("The cell is content locked.").as_ref());
            return iced::Task::none();
        }
        if let Some(ed) = self.text_inline.as_mut() {
            ed.table_undo_group = false;
        }
        if !self.text_inline_commit() {
            if let Some(ed) = self.text_inline.as_mut() {
                ed.table_undo_group = owns_group;
            }
            return iced::Task::none();
        }
        if self.open_table_cell_inline(handle, next / columns, next % columns) {
            if let Some(ed) = self.text_inline.as_mut() {
                ed.table_undo_group = owns_group;
            }
            return iced::widget::operation::focus(iced::widget::Id::new(
                super::view::overlay::TEXT_INLINE_ID,
            ));
        }
        if owns_group {
            self.end_undo_group(i);
        }
        iced::Task::none()
    }

    /// Commit the editor: create a new TEXT entity or update the edited slot.
    /// Empty content drops a new entity. An edited single-line TEXT keeps its text,
    /// and the command line says why; other edited slots are written as typed.
    pub(super) fn text_inline_commit(&mut self) -> bool {
        if let Some(owner) = self.text_inline.as_ref().map(|ed| ed.owner_tab) {
            if self.tabs[self.active_tab].id != owner {
                self.command_line.push_error(
                    crate::t!("This text was typed in another drawing. Switch back to that drawing to finish it.")
                        .as_ref(),
                );
                return false;
            }
        }
        let i = self.active_tab;
        if let Some(ed) = self.text_inline.as_ref() {
            if let (Some(handle), TextEntityField::TableCell { row, column }) = (ed.editing, ed.field) {
                if self.tabs[i].scene.is_layer_locked(handle) {
                    self.reject_locked_edit(i, handle);
                    return false;
                }
                let editable = self.tabs[i].scene.document.get_entity(handle).is_some_and(|entity| match entity {
                    EntityType::Table(table) => table.cell(row, column).is_some()
                        && !crate::modules::annotate::table_cmd::cell_locked(table, row, column),
                    _ => false,
                });
                if !editable {
                    self.command_line.push_error(crate::t!("The cell is content locked.").as_ref());
                    return false;
                }
                let unchanged = self.tabs[i].scene.document.get_entity(handle).is_some_and(|entity| match entity {
                    EntityType::Table(table) => codec::entities::mtext_format::parse_mtext(
                        table.cell_text(row, column).unwrap_or(""), true,
                    ).to_plain_text().replace('\n', "/n") == ed.value,
                    _ => false,
                });
                if unchanged {
                    self.text_inline_cancel();
                    return true;
                }
                let value = ed.value.clone();
                let field = ed.field;
                self.push_undo_snapshot(i, "TABLE CELL");
                if let Some(entity) = self.tabs[i].scene.document.get_entity_mut(handle) {
                    write_text_field(entity, field, value);
                }
                self.tabs[i]
                    .scene
                    .bump_entities(&[(handle, crate::scene::ChangeKind::Modified)]);
                self.tabs[i].dirty = true;
                self.text_inline_cancel();
                self.refresh_properties();
                return true;
            }
        }
        let Some(ed) = self.replace_text_inline(None) else { return false };
        if ed.value.trim().is_empty() && ed.editing.is_none() {
            self.refresh_properties();
            return false;
        }
        if ed.value.trim().is_empty() && matches!(ed.field, TextEntityField::Text) {
            self.command_line.push_error(
                crate::t!("The text is empty, so nothing was changed.").as_ref(),
            );
            self.refresh_properties();
            return false;
        }
        if let Some(h) = ed.editing {
            if self.tabs[i].scene.is_layer_locked(h) {
                self.refresh_properties();
                return false;
            }
            self.push_undo_snapshot(i, "TEXT");
            if let Some(entity) = self.tabs[i].scene.document.get_entity_mut(h) {
                write_text_field(entity, ed.field, ed.value.clone());
            }
            // A changed dimension text leaves its baked *D block stale; drop it so
            // the saved drawing re-bakes the text it now shows.
            if matches!(ed.field, TextEntityField::Dim) {
                self.tabs[i].scene.invalidate_dim_block_recorded(h);
            }
            self.tabs[i]
                .scene
                .bump_entities(&[(h, crate::scene::ChangeKind::Modified)]);
            self.tabs[i].dirty = true;
        } else {
            let plane = if self.tabs[i].editing_model_space() {
                self.tabs[i].ucs_xform().working_plane()
            } else {
                crate::command::WorkingPlane::default()
            };
            let command_creation = ed.creation.is_some();
            let mut t = if let Some(mut prepared) = ed.creation {
                prepared.value = ed.value.clone();
                prepared
            } else {
                let position = plane.to_local(ed.pos);
                Text::with_value(
                    &ed.value,
                    Vector3::new(position.x, position.y, position.z),
                )
                .with_height(ed.height)
            };
            // New text inherits the document's current text style (STYLE), not
            // the entity default. See #92.
            let cur_style = self.tabs[i]
                .scene
                .document
                .header
                .current_text_style_name
                .clone();
            if !cur_style.is_empty() {
                if t.style.trim().is_empty() {
                    t.style = cur_style;
                }
            }
            if command_creation {
                let annotation_multiplier = if crate::scene::annotative::text_style_is_annotative(
                    &self.tabs[i].scene.document,
                    &t.style,
                ) {
                    self.tabs[i].scene.creation_annotation_multiplier()
                } else {
                    1.0
                };
                let display_height = crate::entities::text::text_run_placement_at_scale(
                    &t,
                    &self.tabs[i].scene.document,
                    annotation_multiplier as f32,
                )
                .height as f64
                    * annotation_multiplier;
                if let Some(command) = self.tabs[i].suspended_cmd.as_mut() {
                    command.on_editor_display_height(display_height);
                }
            }
            self.push_undo_snapshot(i, "TEXT");
            if command_creation {
                self.tabs[i].text_justification = (t.horizontal_alignment, t.vertical_alignment);
            }
            self.tabs[i].scene.document.header.current_text_style_name = t.style.clone();
            let variable_height = self.tabs[i]
                .scene
                .document
                .text_styles
                .iter()
                .find(|style| style.name.eq_ignore_ascii_case(&t.style))
                .is_none_or(|style| style.height <= 1.0e-9);
            if variable_height
                && !matches!(
                    t.horizontal_alignment,
                    codec::entities::TextHorizontalAlignment::Aligned
                )
            {
                self.tabs[i].scene.document.header.text_height = t.height;
            }
            let _ = self.commit_entity_handle(plane.place_entity(EntityType::Text(t)));
            self.tabs[i].dirty = true;
        }
        self.refresh_properties();
        true
    }

    /// Discard the editor without changing the drawing.
    pub(super) fn text_inline_cancel(&mut self) {
        self.replace_text_inline(None);
    }

    pub(in crate::app) fn finish_table_inline_before_command(&mut self) -> bool {
        if self.text_inline.as_ref().is_some_and(|ed| {
            matches!(ed.field, TextEntityField::TableCell { .. })
        }) {
            return self.text_inline_commit();
        }
        true
    }
}

#[cfg(test)]
mod single_line_empty_edit_tests {
    use super::*;
    use crate::app::{Message, OpenCADStudio};
    use codec::types::Vector3;

    // Clearing an existing single-line TEXT and pressing OK keeps the text and says
    // why, the same as clearing an MText does.
    #[test]
    fn clearing_an_existing_text_keeps_it_and_says_so() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let text = codec::entities::Text::with_value("Keep", Vector3::new(1.0, 2.0, 0.0));
        let h = app.tabs[i].scene.add_entity(EntityType::Text(text));
        let _ = app.begin_text_edit(h);
        app.text_inline.as_mut().expect("the editor opens").value.clear();
        let revision = app.command_line.error_revision;
        let _ = app.update(Message::TextInlineOk);
        assert_ne!(app.command_line.error_revision, revision, "the empty text is reported");
        match app.tabs[i].scene.document.get_entity(h) {
            Some(EntityType::Text(t)) => assert_eq!(t.value, "Keep", "the text is unchanged"),
            other => panic!("expected the text, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod dimension_text_edit_tests {
    use super::*;
    use crate::app::viewport_dimension_tests::preview_text;
    use crate::app::{Message, OpenCADStudio};
    use codec::entities::{Dimension, DimensionOrdinate};
    use codec::types::{Handle, Vector3};

    fn ordinate(text: Option<&str>) -> Dimension {
        let mut dim = DimensionOrdinate::x_ordinate(
            Vector3::new(-50.0, 10.0, 0.0),
            Vector3::new(-50.0, 30.0, 0.0),
        );
        crate::entities::dimension::set_dimension_text_override(
            &mut dim.base,
            text.map(str::to_string),
        );
        Dimension::Ordinate(dim)
    }

    fn add(app: &mut OpenCADStudio, dim: Dimension) -> Handle {
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(EntityType::Dimension(dim))
    }

    fn dimension(app: &OpenCADStudio, handle: Handle) -> Dimension {
        let Some(EntityType::Dimension(dim)) =
            app.tabs[app.active_tab].scene.document.get_entity(handle).cloned()
        else {
            panic!("expected a dimension")
        };
        dim
    }

    /// Edit the dimension in place through the real editor and commit it.
    fn edit_in_place(app: &mut OpenCADStudio, handle: Handle, value: &str) {
        let _ = app.begin_text_edit(handle);
        app.text_inline
            .as_mut()
            .expect("the in-place editor opens for a dimension")
            .value = value.to_string();
        let _ = app.update(Message::TextInlineOk);
    }

    // The shown text and the saved text are the same field: an override
    // typed in place replaces the text the dimension displays and writes.
    #[test]
    fn in_place_edit_changes_the_displayed_and_saved_dimension_text() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let handle = add(&mut app, ordinate(Some("ABC")));
        assert_eq!(preview_text(&app, &EntityType::Dimension(dimension(&app, handle))), "ABC");

        edit_in_place(&mut app, handle, "XYZ");

        let dim = dimension(&app, handle);
        assert_eq!(dim.base().text_override(), Some("XYZ"), "saved text");
        assert_eq!(preview_text(&app, &EntityType::Dimension(dim)), "XYZ", "displayed text");
    }

    // An empty edit drops the override, as the Properties path does, so the
    // dimension reads its measured value again.
    #[test]
    fn empty_in_place_edit_reverts_to_the_measured_value() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let measured = add(&mut app, ordinate(None));
        let measured_text =
            preview_text(&app, &EntityType::Dimension(dimension(&app, measured)));
        let handle = add(&mut app, ordinate(Some("ABC")));

        edit_in_place(&mut app, handle, "");

        let dim = dimension(&app, handle);
        assert_eq!(dim.base().text_override(), None, "no saved override");
        assert_eq!(
            preview_text(&app, &EntityType::Dimension(dim)),
            measured_text,
            "displayed text is the measured value again"
        );
    }
}

#[cfg(test)]
mod continue_line_tests {
    use super::*;
    use crate::app::{Message, OpenCADStudio};
    use crate::command::StepInput;
    use glam::DVec3;
    use std::collections::HashSet;

    fn add_layer(app: &mut OpenCADStudio, name: &str) {
        let i = app.active_tab;
        let mut layer = codec::tables::Layer::new(name);
        layer.handle = app.tabs[i].scene.document.allocate_handle();
        let _ = app.tabs[i].scene.document.layers.add(layer);
    }

    fn texts(document: &codec::CadDocument) -> Vec<Text> {
        document
            .entities()
            .filter_map(|entity| match entity {
                EntityType::Text(text) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// Types `value` into the open editor and commits it through the real update path.
    fn type_and_commit(app: &mut OpenCADStudio, value: &str) {
        app.text_inline
            .as_mut()
            .expect("the TEXT editor opens")
            .value = value.to_string();
        let _ = app.update(Message::TextInlineOk);
    }

    /// After a commit TEXT opens the next line's editor; Escape ends the command there.
    fn end_command(app: &mut OpenCADStudio) {
        app.text_inline_cancel();
        let _ = app.post_editor_closed(false);
    }

    #[test]
    fn text_rubber_band_keeps_survey_coordinates_at_height_and_rotation() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        succeeds(&mut app, |a| a.run_command_line("TEXT"));
        let start = DVec3::new(512345.678, 3456789.123, 0.0);
        // A 3-by-4 offset has length 5 (3*3 + 4*4 = 25).
        let cursor = start + DVec3::new(3.0, 4.0, 0.0);
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(start)));
        let i = app.active_tab;
        for rotation in [false, true] {
            let wire = app.tabs[i]
                .active_cmd
                .as_mut()
                .unwrap()
                .on_mouse_move(cursor)
                .expect("rubber band");
            assert_eq!(wire.points.len(), 2);
            for (index, expected) in [start, cursor].into_iter().enumerate() {
                let actual = DVec3::from_array(wire.points[index].map(f64::from))
                    + DVec3::from_array(wire.points_low[index].map(f64::from));
                // Two f32 halves reconstruct this survey ordinate to about 3.3e-9.
                assert!((actual - expected).abs().max_element() <= 1e-8);
            }
            if !rotation {
                succeeds(&mut app, |a| a.feed_command(StepInput::Point(cursor)));
            }
        }
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(cursor)));
        assert_eq!(
            app.text_inline
                .as_ref()
                .unwrap()
                .creation
                .as_ref()
                .unwrap()
                .height,
            5.0
        );
    }

    #[test]
    fn next_text_uses_the_last_committed_justification() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        succeeds(&mut app, |a| a.run_command_line("TEXT"));
        for text in ["J", "MC"] {
            succeeds(&mut app, |a| a.feed_command(StepInput::Text(text.into())));
        }
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        type_and_commit(&mut app, "A");
        end_command(&mut app);
        succeeds(&mut app, |a| a.run_command_line("TEXT"));
        succeeds(&mut app, |a| {
            a.feed_command(StepInput::Point(DVec3::new(10.0, 20.0, 0.0)))
        });
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        let text = app.text_inline.as_ref().unwrap().creation.as_ref().unwrap();
        assert_eq!(
            text.horizontal_alignment,
            codec::entities::TextHorizontalAlignment::Center
        );
        assert_eq!(
            text.vertical_alignment,
            codec::entities::TextVerticalAlignment::Middle
        );
    }

    #[test]
    fn mtext_rectangle_preview_matches_the_committed_boundary_at_survey_coordinates() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        succeeds(&mut app, |a| a.run_command_line("MTEXT"));
        let first = DVec3::new(512345.678, 3456789.123, 0.0);
        let opposite = first + DVec3::new(3.0, -4.0, 0.0);
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(first)));
        let i = app.active_tab;
        let wire = app.tabs[i]
            .active_cmd
            .as_mut()
            .unwrap()
            .on_mouse_move(opposite)
            .expect("rectangle preview");
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(opposite)));
        let _ = app.update(Message::CommandAppendChar("Boundary".into()));
        let _ = app.update(Message::MTextOk);
        let table = app.tabs[i]
            .scene
            .document
            .entities()
            .find_map(|entity| match entity {
                EntityType::MText(text) => Some(text),
                _ => None,
            })
            .expect("committed MTEXT");
        let origin = vec3(table.insertion_point);
        let width = table.rectangle_width;
        let height = table.rectangle_height.expect("picked boundary height");
        let corners = [
            origin,
            origin + DVec3::X * width,
            origin + DVec3::new(width, -height, 0.0),
            origin - DVec3::Y * height,
            origin,
        ];
        assert_eq!(wire.points.len(), corners.len());
        for ((high, low), corner) in wire.points.iter().zip(&wire.points_low).zip(corners) {
            let shown = DVec3::from_array(high.map(f64::from)) + DVec3::from_array(low.map(f64::from));
            // Two f32 halves reconstruct this survey ordinate to about 3.3e-9.
            assert!(shown.abs_diff_eq(corner, 1e-8));
        }
    }

    #[test]
    fn table_cells_use_the_inline_editor_and_tab_session_is_one_undo_group() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.main_window = Some(iced::window::Id::unique());
        let i = app.active_tab;
        let command = crate::modules::annotate::table_cmd::TableCommand::new();
        app.set_active_command(i, Box::new(command));
        // Use the existing table-cell fixture's 2.5-unit columns and 0.25-unit
        // rows, with explicit counts so saved session defaults do not matter.
        for value in ["2", "2", "2.5", "0.25", "Point"] {
            succeeds(&mut app, |a| a.feed_command(StepInput::Text(value.into())));
        }
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
        assert!(app.text_inline.is_some(), "placement opens the first cell");
        let handle = app.text_inline.as_ref().unwrap().editing.unwrap();
        let before = app.tabs[i].history.undo_stack.len();
        let _ = app.update(Message::TextInlineInput("A".into()));
        let _ = app.update(Message::TextInlineTab(false));
        let _ = app.update(Message::TextInlineInput("B".into()));
        let _ = app.update(Message::TextInlineTab(true));
        assert_eq!(app.text_inline.as_ref().unwrap().value, "A");
        let _ = app.update(Message::TextInlineInput("AA".into()));
        let _ = app.update(Message::TextInlineOk);
        assert!(app.text_inline.is_none());
        assert_eq!(app.tabs[i].history.undo_stack.len(), before + 1);
        let Some(EntityType::Table(table)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("table survives editing");
        };
        assert_eq!(table.cell_text(0, 0), Some("AA"));
        assert_eq!(table.cell_text(0, 1), Some("B"));
        app.undo_steps(1);
        let Some(EntityType::Table(table)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("one undo keeps placement");
        };
        assert_eq!(table.cell_text(0, 0).unwrap_or(""), "");
        assert_eq!(table.cell_text(0, 1).unwrap_or(""), "");
        succeeds(&mut app, |a| a.run_command_line("TABLEDIT"));
        // First-cell centre: half of 2.5 by half of the downward 0.25 row.
        succeeds(&mut app, |a| {
            a.feed_command(StepInput::Point(DVec3::new(1.25, -0.125, 0.0)))
        });
        assert!(app.text_inline.is_some(), "TABLEDIT shares the cell editor");
        let _ = app.update(Message::CommandEscape);
        let _ = app.feed_script_line("TABLEDIT");
        let _ = app.feed_script_line("1.25,-0.125");
        assert!(
            app.text_inline.is_none(),
            "scripts keep the command-line route"
        );
        assert_eq!(
            app.tabs[i].active_cmd.as_ref().unwrap().name(),
            "TABLE CELL"
        );
    }

    #[test]
    fn starting_a_command_closes_the_table_cell_undo_group() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.main_window = Some(iced::window::Id::unique());
        let i = app.active_tab;
        app.set_active_command(
            i,
            Box::new(crate::modules::annotate::table_cmd::TableCommand::new()),
        );
        for value in ["2", "2", "2.5", "0.25", "Point"] {
            succeeds(&mut app, |a| a.feed_command(StepInput::Text(value.into())));
        }
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
        let handle = app.text_inline.as_ref().unwrap().editing.unwrap();
        let _ = app.update(Message::TextInlineInput("A".into()));
        let _ = app.update(Message::TextInlineTab(false));
        assert!(app.undo_group_open(i));
        succeeds(&mut app, |a| a.run_command_line("LINE"));
        assert!(!app.undo_group_open(i));
        assert!(app.text_inline.is_none());
        succeeds(&mut app, |a| a.feed_command(StepInput::Escape));
        succeeds(&mut app, |a| a.run_command_line("U"));
        let Some(EntityType::Table(table)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("undo keeps the table placement");
        };
        assert_eq!(table.cell_text(0, 0).unwrap_or(""), "");
        // Two data rows plus the title and header make four rows; the last
        // zero-based cell is [3, 1] in this two-column table.
        assert!(app.open_table_cell_inline(handle, 3, 1));
        let _ = app.update(Message::TextInlineInput("Last".into()));
        let _ = app.update(Message::TextInlineTab(false));
        assert!(app.text_inline.is_none());
        assert!(!app.undo_group_open(i));
        assert!(app.command_line.history.iter().any(|line| line
            .text
            .contains("Adding a table row with Tab is not supported; cell editing ended.")));
    }

    // TEXT on layer A, then TEXT on layer B with Enter at the start point: the
    // continued line is a new TEXT with its own handle, on the current layer, with
    // the style, height and rotation of the text above.
    #[test]
    fn continued_line_is_a_new_text_on_the_current_layer_with_a_unique_handle() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let tab = app.active_tab;
        add_layer(&mut app, "A");
        add_layer(&mut app, "B");

        app.tabs[tab].active_layer = "A".to_string();
        succeeds(&mut app, |a| a.run_command_line("TEXT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(10.0, 50.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        type_and_commit(&mut app, "AAA");
        end_command(&mut app);

        app.tabs[tab].active_layer = "B".to_string();
        succeeds(&mut app, |a| a.run_command_line("TEXT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        type_and_commit(&mut app, "BBB");
        end_command(&mut app);

        let all = texts(&app.tabs[tab].scene.document);
        assert_eq!(all.len(), 2, "two TEXT entities");
        let first = all
            .iter()
            .find(|t| t.value == "AAA")
            .expect("the first text");
        let second = all
            .iter()
            .find(|t| t.value == "BBB")
            .expect("the continued text");
        assert_ne!(
            first.common.handle, second.common.handle,
            "handles are unique"
        );
        assert!(
            !second.common.handle.is_null(),
            "the continued text has a handle"
        );
        assert_eq!(first.common.layer, "A");
        assert_eq!(
            second.common.layer, "B",
            "the continued line takes the current layer"
        );
        assert_eq!(second.style, first.style);
        assert!((second.height - first.height).abs() < 1.0e-9);
        assert!((second.rotation - first.rotation).abs() < 1.0e-9);
        assert!(
            second.insertion_point.y < first.insertion_point.y,
            "placed below"
        );

        // Saved and read back, the two handles stay unique.
        let bytes = codec::DxfWriter::new(&app.tabs[tab].scene.document)
            .write_to_vec()
            .expect("write DXF");
        let read = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
            .expect("open DXF")
            .read()
            .expect("read DXF");
        let read_texts = texts(&read);
        assert_eq!(read_texts.len(), 2, "both texts come back");
        let handles: HashSet<_> = read_texts.iter().map(|t| t.common.handle).collect();
        assert_eq!(handles.len(), 2, "the handles stay unique through DXF");
    }

    // Inside one TEXT command, each committed line opens the next line below it,
    // as before, and each line is its own entity with its own handle.
    #[test]
    fn line_after_line_in_one_command_keeps_opening_below_with_unique_handles() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let tab = app.active_tab;

        succeeds(&mut app, |a| a.run_command_line("TEXT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(10.0, 50.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        type_and_commit(&mut app, "L1");
        assert!(app.text_inline.is_some(), "the next line's editor opens");
        type_and_commit(&mut app, "L2");
        end_command(&mut app);

        let all = texts(&app.tabs[tab].scene.document);
        assert_eq!(all.len(), 2, "two lines");
        let first = all
            .iter()
            .find(|t| t.value == "L1")
            .expect("the first line");
        let second = all
            .iter()
            .find(|t| t.value == "L2")
            .expect("the second line");
        assert_ne!(
            first.common.handle, second.common.handle,
            "handles are unique"
        );
        assert!(
            second.insertion_point.y < first.insertion_point.y,
            "placed below"
        );
    }
}
