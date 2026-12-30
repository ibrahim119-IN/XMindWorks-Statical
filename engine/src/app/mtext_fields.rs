// Fields inside the in-place MText editor (T6-F).
//
// A field is one run in the editor's text. Its characters are the value the
// field shows, and in the editor's raw text the run is a single placeholder
// character (plane 15 private use, `PLACEHOLDER_BASE + id`). `id` indexes the
// editor's field table, which only grows, so every undo snapshot of the raw
// text still resolves. Editing a field appends a new entry and rewrites the
// run's placeholder, so insert, edit, update and convert are plain text edits
// for the undo stack.
//
// Commit writes the MText value as AutoCAD stores it: the value text with the
// field values, and the fields in the entity's extension dictionary, through
// the codec's `set_text_field` (template `%<\_FldIdx n>%` per field).

use codec::entities::mtext_format::{escape_mtext_text, ParagraphProperties};
use codec::entities::table::CellValue;
use codec::fields::{HostField, NewField};
use codec::types::Handle;
use codec::CadDocument;
use iced::widget::text_editor;

use crate::ui::popup::context_menu::MTextFieldCmd;
use crate::ui::window::field_dialog::FieldTarget;

use super::mtext_editor::{
    cells_delete_range, cells_to_doc, clamp_insert, doc_para0, doc_to_cells, insert_props, Cell,
    MTextEditorState,
};

/// The first placeholder code point (plane 15 private use).
const PLACEHOLDER_BASE: u32 = 0xF0000;

/// Field entries one editor can hold: every private-use code point of plane 15.
pub(super) const MAX_FIELDS: usize = 0xFFFFD - 0xF0000 + 1;

/// The text a field run shows when its evaluation is empty (AutoCAD's "no value").
const NO_VALUE: &str = "----";

/// A field the editor holds: its code, the objects it refers to, its
/// evaluation option, the value it shows and the child value it is stored as.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct EditorField {
    pub code: String,
    pub objects: Vec<Handle>,
    pub evaluation_option: i32,
    /// Never empty: an empty evaluation shows `----`, so the run keeps a character.
    pub value: String,
    /// The child value written for the field: its type (a date, a number or
    /// text) and what it shows (`cell.display()` is `value`).
    pub cell: CellValue,
}

impl EditorField {
    /// A field stored as the typed value `cell` (see
    /// `codec::fields::evaluate_value`).
    pub fn typed(code: String, objects: Vec<Handle>, cell: CellValue) -> Self {
        let cell = if cell.display().is_empty() {
            CellValue::text(NO_VALUE)
        } else {
            cell
        };
        let value = cell.display().to_string();
        let evaluation_option = NewField::with_value(code.clone(), cell.clone()).evaluation_option;
        Self {
            code,
            objects,
            evaluation_option,
            value,
            cell,
        }
    }

    /// The field a host holds, with its stored child value and evaluation option.
    pub fn from_host(field: &HostField) -> Self {
        let mut entry = Self::typed(
            field.code.clone(),
            field.objects.clone(),
            field.value_cell.clone(),
        );
        entry.evaluation_option = field.evaluation_option;
        entry
    }
}

/// The placeholder character of field entry `id`.
pub(super) fn placeholder(id: usize) -> char {
    char::from_u32(PLACEHOLDER_BASE + id as u32).unwrap_or(char::REPLACEMENT_CHARACTER)
}

/// The field entry a placeholder character names, if it is one.
pub(super) fn placeholder_id(ch: char) -> Option<usize> {
    let v = ch as u32;
    (PLACEHOLDER_BASE..PLACEHOLDER_BASE + MAX_FIELDS as u32)
        .contains(&v)
        .then(|| (v - PLACEHOLDER_BASE) as usize)
}

/// The editor text of a host's template: each `%<\_FldIdx n>%` marker becomes
/// the placeholder of field `n`. `Err` when the template names a field the
/// host does not hold, which the editor refuses rather than flattening.
pub(super) fn editor_text(template: &str, fields: &[EditorField]) -> Result<String, String> {
    const MARKER: &str = "%<\\_FldIdx ";
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find(MARKER) {
        out.push_str(&rest[..at]);
        let after = &rest[at + MARKER.len()..];
        let end = after
            .find(">%")
            .ok_or_else(|| "the field template is malformed".to_string())?;
        let n: usize = after[..end]
            .trim()
            .parse()
            .map_err(|_| "the field template is malformed".to_string())?;
        if n >= fields.len() {
            return Err("the field template names a field the text does not hold".into());
        }
        out.push(placeholder(n));
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The stored MText value of serialized editor text: every placeholder becomes
/// its field's value, escaped as literal text is (backslash and braces).
pub(super) fn value_text(text: &str, fields: &[EditorField]) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match placeholder_id(ch).and_then(|id| fields.get(id)) {
            Some(field) => out.push_str(&escape_mtext_text(&field.value)),
            None => out.push(ch),
        }
    }
    out
}

/// The plain text of editor text: every placeholder becomes its field's value,
/// unescaped (what a copy puts on the clipboard).
pub(super) fn plain_value_text(text: &str, fields: &[EditorField]) -> String {
    text.chars()
        .flat_map(
            |ch| match placeholder_id(ch).and_then(|id| fields.get(id)) {
                Some(field) => field.value.chars().collect::<Vec<_>>(),
                None => vec![ch],
            },
        )
        .collect()
}

/// The template of serialized editor text and its child fields: placeholders
/// become `%<\_FldIdx n>%` in order of appearance, and each child carries its
/// field's code, objects, evaluation option and value.
pub(super) fn template_and_children(
    text: &str,
    fields: &[EditorField],
) -> Result<(String, Vec<NewField>), String> {
    let mut template = String::with_capacity(text.len());
    let mut children = Vec::new();
    for ch in text.chars() {
        match placeholder_id(ch) {
            Some(id) => {
                let field = fields
                    .get(id)
                    .ok_or_else(|| "the text holds a field the editor does not know".to_string())?;
                template.push_str(&format!("%<\\_FldIdx {}>%", children.len()));
                let mut child = NewField::with_value(field.code.clone(), field.cell.clone());
                child.objects = field.objects.clone();
                child.evaluation_option = field.evaluation_option;
                children.push(child);
            }
            None => template.push(ch),
        }
    }
    Ok((template, children))
}

/// Give the host of `document` the fields of its editor text. No children
/// removes the host's fields.
pub(super) fn attach(
    document: &mut CadDocument,
    host: Handle,
    template: &str,
    children: Vec<NewField>,
) {
    if children.is_empty() {
        document.remove_text_field(host);
    } else {
        document.set_text_field(host, template, children);
    }
}

/// The run of cells holding field `at` (the cell at `at`, or the one before it
/// when the caret sits just after a run): the cell range `[start, end)`.
pub(super) fn run_at(cells: &[Cell], at: usize) -> Option<std::ops::Range<usize>> {
    let is_field = |i: usize| matches!(cells.get(i), Some(Cell::Field { .. }));
    let index = if is_field(at) {
        at
    } else if at > 0 && is_field(at - 1) {
        at - 1
    } else {
        return None;
    };
    let mut start = index;
    while start > 0 && matches!(cells.get(start), Some(Cell::Field { head: false, .. })) {
        start -= 1;
    }
    let mut end = index + 1;
    while matches!(cells.get(end), Some(Cell::Field { head: false, .. })) {
        end += 1;
    }
    Some(start..end)
}

impl MTextEditorState {
    /// Load a host's fields into the editor: its text becomes the editor text
    /// with each field a single run, and the field table holds the host's fields.
    pub(super) fn load_fields(
        &mut self,
        template: &str,
        fields: Vec<EditorField>,
    ) -> Result<(), String> {
        let text = editor_text(template, &fields)?;
        self.content = text_editor::Content::with_text(&text);
        self.fields = fields;
        Ok(())
    }

    /// The editor text as the control reports it: the MText text with each field
    /// run replaced by its value (never a placeholder), and the fields in order
    /// as (code, value).
    pub(super) fn reported_text(&self) -> (String, Vec<(String, String)>) {
        let raw = self.content.text();
        let fields = raw
            .chars()
            .filter_map(placeholder_id)
            .filter_map(|id| self.fields.get(id))
            .map(|field| (field.code.clone(), field.value.clone()))
            .collect();
        (value_text(&raw, &self.fields), fields)
    }

    /// The stored value, its template and its child fields for the editor text.
    pub(super) fn field_parts(&self) -> Result<(String, String, Vec<NewField>), String> {
        let text = self.folded_value();
        let (template, children) = template_and_children(&text, &self.fields)?;
        Ok((value_text(&text, &self.fields), template, children))
    }

    /// Append a field entry and return its id; `Err` past the table's limit.
    fn push_field(&mut self, field: EditorField) -> Result<usize, String> {
        if self.fields.len() >= MAX_FIELDS {
            return Err("This text holds too many fields to add another.".into());
        }
        self.fields.push(field);
        Ok(self.fields.len() - 1)
    }
}

impl super::OpenCADStudio {
    /// Insert `field` at the editor caret as one run (a selection is replaced).
    /// One undo step.
    pub(super) fn mtext_insert_field(&mut self, field: EditorField) -> Result<(), String> {
        let Some(ed) = self.mtext_editor.as_mut() else {
            return Err("The text editor is not open.".into());
        };
        let id = ed.push_field(field.clone())?;
        ed.record_undo();
        let para0 = doc_para0(&ed.doc);
        let mut cells = doc_to_cells(&ed.doc, &ed.fields);
        let count = cells.len();
        let mut caret = match ed.sel {
            Some((a, b)) if a < b && b <= count => cells_delete_range(&mut cells, a, b),
            _ => ed.caret.min(count),
        };
        caret = clamp_insert(&cells, caret);
        let props = insert_props(&cells, caret);
        let run: Vec<Cell> = field
            .value
            .chars()
            .enumerate()
            .map(|(k, ch)| Cell::Field {
                id,
                ch,
                props: props.clone(),
                head: k == 0,
            })
            .collect();
        let added = run.len();
        cells.splice(caret..caret, run);
        caret += added;
        ed.content =
            text_editor::Content::with_text(&cells_to_doc(&para0, &cells).to_mtext_string());
        ed.caret = caret;
        ed.sel = Some((caret, caret));
        ed.sel_anchor = caret;
        ed.caret_blink_on = true;
        self.rebuild_mtext_preview();
        Ok(())
    }

    /// Replace the field whose run holds visible index `at` by `field` (Edit
    /// Field, Update Field). One undo step.
    pub(super) fn mtext_replace_field(
        &mut self,
        at: usize,
        field: EditorField,
    ) -> Result<(), String> {
        let Some(ed) = self.mtext_editor.as_mut() else {
            return Err("The text editor is not open.".into());
        };
        let cells = doc_to_cells(&ed.doc, &ed.fields);
        let Some(run) = run_at(&cells, at) else {
            return Err("No field at the caret.".into());
        };
        let Some(Cell::Field { id: old, .. }) = cells.get(run.start) else {
            return Err("No field at the caret.".into());
        };
        let old = placeholder(*old);
        let value_len = field.value.chars().count();
        let new_id = ed.push_field(field)?;
        ed.record_undo();
        let raw = ed
            .content
            .text()
            .replace(old, &placeholder(new_id).to_string());
        ed.content = text_editor::Content::with_text(&raw);
        let caret = run.start + value_len;
        ed.caret = caret;
        ed.sel = Some((caret, caret));
        ed.sel_anchor = caret;
        ed.caret_blink_on = true;
        self.rebuild_mtext_preview();
        Ok(())
    }

    /// Convert the field whose run holds visible index `at` to its value text.
    /// One undo step.
    pub(super) fn mtext_convert_field(&mut self, at: usize) -> Result<(), String> {
        let Some(ed) = self.mtext_editor.as_mut() else {
            return Err("The text editor is not open.".into());
        };
        let mut cells = doc_to_cells(&ed.doc, &ed.fields);
        let Some(run) = run_at(&cells, at) else {
            return Err("No field at the caret.".into());
        };
        ed.record_undo();
        for cell in &mut cells[run.clone()] {
            let plain = match cell {
                Cell::Field { ch, props, .. } => Cell::Char(*ch, props.clone()),
                _ => continue,
            };
            *cell = plain;
        }
        let para0 = doc_para0(&ed.doc);
        ed.content =
            text_editor::Content::with_text(&cells_to_doc(&para0, &cells).to_mtext_string());
        let caret = run.start + run.len();
        ed.caret = caret;
        ed.sel = Some((caret, caret));
        ed.sel_anchor = caret;
        ed.caret_blink_on = true;
        self.rebuild_mtext_preview();
        Ok(())
    }

    /// The field entry of the run holding visible index `at`, if any.
    pub(super) fn mtext_field_entry_at(&self, at: usize) -> Option<EditorField> {
        let ed = self.mtext_editor.as_ref()?;
        let cells = doc_to_cells(&ed.doc, &ed.fields);
        let run = run_at(&cells, at)?;
        match cells.get(run.start)? {
            Cell::Field { id, .. } => ed.fields.get(*id).cloned(),
            _ => None,
        }
    }

    /// The visible index under the editor's pointer (the last reported one).
    pub(super) fn mtext_pointer_offset(&self) -> Option<usize> {
        let point = self.mtext_editor.as_ref()?.pointer?;
        self.mtext_text_offset_at(point)
    }

    /// The field entry under the editor's pointer, if the pointer is on one.
    pub(super) fn mtext_pointer_field(&self) -> Option<EditorField> {
        self.mtext_field_entry_at(self.mtext_pointer_offset()?)
    }

    /// A field command of the open MText editor, on the field at visible index
    /// `at` (Insert ignores it: the field goes at the caret). Refused, with a
    /// message, for a multileader text, whose fields are not stored.
    pub(crate) fn mtext_field_command(&mut self, cmd: MTextFieldCmd, at: usize) {
        let Some(editing) = self.mtext_editor.as_ref().map(|ed| ed.editing) else {
            return;
        };
        let document = &self.tabs[self.active_tab].scene.document;
        if editing.is_some_and(|h| {
            matches!(
                document.get_entity(h),
                Some(codec::EntityType::MultiLeader(_))
            )
        }) {
            self.command_line
                .push_error(crate::t!("Fields are not supported in multileader text.").as_ref());
            return;
        }
        match cmd {
            MTextFieldCmd::Insert => self.open_field_dialog(FieldTarget::MtextInsert),
            MTextFieldCmd::Edit => {
                let Some(entry) = self.mtext_field_entry_at(at) else {
                    self.command_line
                        .push_error(crate::t!("No field at the caret.").as_ref());
                    return;
                };
                self.open_field_dialog(FieldTarget::MtextEdit(at));
                if let Err(e) = self.fill_field_dialog_from_code(&entry.code, &entry.objects) {
                    self.field_dialog = None;
                    self.close_active_modal();
                    self.command_line.push_error(&e);
                }
            }
            MTextFieldCmd::Update => {
                let Some(entry) = self.mtext_field_entry_at(at) else {
                    self.command_line
                        .push_error(crate::t!("No field at the caret.").as_ref());
                    return;
                };
                let document = &self.tabs[self.active_tab].scene.document;
                match crate::entities::field::evaluate_value(
                    document,
                    &entry.code,
                    &entry.objects,
                    editing,
                ) {
                    Some(cell) => {
                        let field = EditorField::typed(entry.code, entry.objects, cell);
                        if let Err(e) = self.mtext_replace_field(at, field) {
                            self.command_line.push_error(&e);
                        }
                    }
                    None => self.command_line.push_error(
                        crate::t!("This field cannot be evaluated; it keeps its value.").as_ref(),
                    ),
                }
            }
            MTextFieldCmd::Convert => {
                if let Err(e) = self.mtext_convert_field(at) {
                    self.command_line.push_error(&e);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Message, OpenCADStudio};
    use crate::ui::window::field_dialog::FieldDialogMsg;
    use codec::EntityType;
    use glam::DVec3;

    /// An app with the MText editor open on `initial`, caret at the end.
    fn editor(initial: &str) -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.open_mtext_editor(DVec3::ZERO, None, initial, 2.5, None);
        assert!(app.mtext_editor.is_some(), "the in-place editor opens");
        app
    }

    // A field value is stored as MText text, so braces in it are escaped the way
    // typed text is: the stored value reads back as the same characters.
    #[test]
    fn a_field_value_with_braces_is_stored_as_the_same_characters() {
        let mut app = editor("");
        let field = EditorField::typed(
            "\\AcVar Date".to_string(),
            Vec::new(),
            CellValue::text("A{1}"),
        );
        app.mtext_insert_field(field).expect("the field is inserted");
        let value = app.mtext_editor.as_ref().unwrap().build_mtext().value;
        assert_eq!(
            codec::entities::mtext_format::parse_mtext(&value, true).to_plain_text(),
            "A{1}",
            "stored value {value:?}"
        );
    }

    /// Insert a date field the way the user does: Ctrl+F, then OK in the dialog.
    fn insert_date_field(app: &mut OpenCADStudio) {
        assert!(
            app.mtext_editor_key("CTRL+F").is_some(),
            "Ctrl+F is an editor key"
        );
        let _ = app.update(Message::FieldDialog(FieldDialogMsg::Ok));
    }

    /// Visible character count of the open editor (its caret space).
    fn visible(app: &OpenCADStudio) -> usize {
        let ed = app.mtext_editor.as_ref().expect("editor open");
        doc_to_cells(&ed.doc, &ed.fields).len()
    }

    /// The value text the editor's first field run shows.
    fn field_value(app: &OpenCADStudio) -> String {
        let ed = app.mtext_editor.as_ref().expect("editor open");
        ed.fields.first().expect("a field").value.clone()
    }

    /// The handle of the first MText in the active drawing.
    fn first_mtext(app: &OpenCADStudio) -> codec::types::Handle {
        app.tabs[app.active_tab]
            .scene
            .document
            .entities()
            .find_map(|e| match e {
                EntityType::MText(m) => Some(m.common.handle),
                _ => None,
            })
            .expect("an MText")
    }

    #[test]
    fn ctrl_f_dialog_ok_inserts_one_run_the_caret_steps_over() {
        let mut app = editor("Due ");
        insert_date_field(&mut app);
        let value = field_value(&app);
        assert!(!value.is_empty(), "the field shows its value");
        assert_eq!(
            visible(&app),
            4 + value.chars().count(),
            "the run takes the value's characters"
        );
        let end = visible(&app);
        assert_eq!(
            app.mtext_editor.as_ref().unwrap().caret,
            end,
            "the caret lands after the field"
        );
        // One step left crosses the whole run, not one of its characters.
        app.mtext_caret_move(-1, false);
        assert_eq!(
            app.mtext_editor.as_ref().unwrap().caret,
            4,
            "the caret steps over the field"
        );
        app.mtext_caret_move(1, false);
        assert_eq!(
            app.mtext_editor.as_ref().unwrap().caret,
            end,
            "and back over it"
        );
    }

    #[test]
    fn backspace_and_delete_remove_the_whole_field() {
        let mut app = editor("Due ");
        insert_date_field(&mut app);
        app.mtext_backspace();
        assert_eq!(
            visible(&app),
            4,
            "Backspace after the field removes all of it"
        );
        assert!(!app
            .mtext_editor
            .as_ref()
            .unwrap()
            .content
            .text()
            .chars()
            .any(|c| placeholder_id(c).is_some()));

        let mut app = editor("Due ");
        insert_date_field(&mut app);
        app.mtext_caret_move(-1, false);
        app.mtext_delete();
        assert_eq!(
            visible(&app),
            4,
            "Delete at the field's start removes all of it"
        );
    }

    #[test]
    fn one_undo_step_reverts_the_insert() {
        let mut app = editor("Due ");
        insert_date_field(&mut app);
        assert!(visible(&app) > 4);
        app.mtext_undo();
        assert_eq!(visible(&app), 4, "undo removes the field in one step");
    }

    #[test]
    fn commit_stores_the_field_as_autocad_does_and_reopening_keeps_it_one_run() {
        let mut app = editor("Due ");
        insert_date_field(&mut app);
        let value = field_value(&app);
        let _ = app.update(Message::MTextOk);
        let h = first_mtext(&app);
        let doc = &app.tabs[app.active_tab].scene.document;
        let Some(EntityType::MText(m)) = doc.get_entity(h) else {
            panic!("MText")
        };
        assert_eq!(
            m.value,
            format!("Due {value}"),
            "the MText holds the evaluated text"
        );
        let (template, fields) =
            codec::fields::host_fields(doc, h).expect("the MText holds a field");
        assert_eq!(template, "Due %<\\_FldIdx 0>%");
        assert_eq!(fields.len(), 1);
        assert!(
            fields[0].code.starts_with("\\AcVar Date"),
            "the field code is kept: {}",
            fields[0].code
        );

        // Reopen the entity: its field is one run, and a second commit keeps it.
        let stored = m.value.clone();
        app.open_mtext_editor(DVec3::ZERO, Some(h), &stored, 2.5, None);
        assert_eq!(
            visible(&app),
            4 + value.chars().count(),
            "reopened as one run"
        );
        let _ = app.update(Message::MTextOk);
        let doc = &app.tabs[app.active_tab].scene.document;
        assert!(
            codec::fields::host_fields(doc, h).is_some(),
            "the field survives an edit"
        );
    }

    #[test]
    fn convert_field_to_text_removes_the_field() {
        let mut app = editor("Due ");
        insert_date_field(&mut app);
        let value = field_value(&app);
        // The caret sits just after the run: Convert names the field before it.
        let _ = app.update(Message::MTextField(MTextFieldCmd::Convert));
        assert_eq!(
            visible(&app),
            4 + value.chars().count(),
            "the text keeps its value"
        );
        let _ = app.update(Message::MTextOk);
        let h = first_mtext(&app);
        let doc = &app.tabs[app.active_tab].scene.document;
        assert!(
            codec::fields::host_fields(doc, h).is_none(),
            "no field is left"
        );
    }

    #[test]
    fn edit_field_opens_the_dialog_and_replaces_the_run() {
        let mut app = editor("Due ");
        insert_date_field(&mut app);
        let _ = app.update(Message::MTextField(MTextFieldCmd::Edit));
        assert!(
            app.field_dialog.is_some(),
            "Edit Field opens the Field dialog"
        );
        let _ = app.update(Message::FieldDialog(FieldDialogMsg::DateFormat(
            "MMMM d, yyyy".into(),
        )));
        let _ = app.update(Message::FieldDialog(FieldDialogMsg::Ok));
        let ed = app.mtext_editor.as_ref().unwrap();
        let shown = ed.fields.last().expect("the replacement entry");
        assert_eq!(
            shown.code, "\\AcVar Date \\f \"MMMM d, yyyy\"",
            "the field's code is the edited one"
        );
        assert_eq!(
            ed.fields
                .iter()
                .filter(|f| f.code.contains("MMMM d, yyyy"))
                .count(),
            1
        );
    }

    #[test]
    fn editor_copy_puts_the_value_text_on_the_clipboard() {
        let mut app = editor("Due ");
        insert_date_field(&mut app);
        let value = field_value(&app);
        app.mtext_select_all();
        let text = app.mtext_selected_text().expect("a selection");
        assert_eq!(
            text,
            format!("Due {value}"),
            "copy takes the field's value, not its placeholder"
        );
    }
}

impl MTextEditorState {
    /// The frame `[left, bottom, right, top]` (layout's local frame, as the glyph
    /// cells) of each field run: the gray background FIELDDISPLAY draws behind it.
    pub(super) fn field_frames(&self) -> Vec<[f32; 4]> {
        let cells = doc_to_cells(&self.doc, &self.fields);
        let mut frames = Vec::new();
        let mut i = 0;
        while i < cells.len() {
            if !matches!(cells[i], Cell::Field { head: true, .. }) {
                i += 1;
                continue;
            }
            let Some(run) = run_at(&cells, i) else {
                i += 1;
                continue;
            };
            let mut frame: Option<[f32; 4]> = None;
            for item in self
                .glyph_boxes
                .iter()
                .filter(|b| b.vis >= run.start && b.vis < run.end)
            {
                let [l, b, r, t] = item.local;
                frame = Some(match frame {
                    None => [l, b, r, t],
                    Some([fl, fb, fr, ft]) => [fl.min(l), fb.min(b), fr.max(r), ft.max(t)],
                });
            }
            frames.extend(frame);
            i = run.end;
        }
        frames
    }
}

#[cfg(test)]
mod autocad_fields_tests {
    use crate::app::{Message, OpenCADStudio};
    use codec::EntityType;
    use glam::DVec3;

    /// An MText AutoCAD wrote with fields stays fields through an edit: typed text
    /// goes outside the field runs and the commit writes the fields back.
    /// Reads `OPENCAD_T6F_AUTOCAD_FIELDS_DXF` (an AutoCAD-written drawing with an
    /// MText that holds fields); ignored without it.
    #[test]
    #[ignore = "Set OPENCAD_T6F_AUTOCAD_FIELDS_DXF to an AutoCAD-written drawing with an MText that holds fields"]
    fn autocad_written_fields_stay_fields_through_an_edit() {
        let path = std::env::var("OPENCAD_T6F_AUTOCAD_FIELDS_DXF").expect("drawing path");
        let doc = codec::DxfReader::from_file(std::path::Path::new(&path))
            .unwrap()
            .read()
            .unwrap();
        let host = doc
            .entities()
            .filter_map(|e| match e {
                EntityType::MText(m) => Some(m.common.handle),
                _ => None,
            })
            .find(|h| codec::fields::host_fields(&doc, *h).is_some())
            .expect("an MText that holds fields");
        let (_, before) = codec::fields::host_fields(&doc, host).unwrap();
        let mut app = OpenCADStudio::new_for_test();
        let i = app.active_tab;
        app.tabs[i].scene.document = doc;
        let value = match app.tabs[i].scene.document.get_entity(host) {
            Some(EntityType::MText(m)) => m.value.clone(),
            _ => panic!("MText"),
        };
        app.open_mtext_editor(DVec3::ZERO, Some(host), &value, 2.5, None);
        assert!(
            app.mtext_editor.is_some(),
            "the editor opens on the AutoCAD MText"
        );
        app.mtext_caret_move(-1000, false);
        app.mtext_type("X");
        let _ = app.update(Message::MTextOk);
        let doc = &app.tabs[i].scene.document;
        let (template, after) =
            codec::fields::host_fields(doc, host).expect("the edit keeps the fields");
        assert_eq!(after.len(), before.len(), "no field is flattened");
        assert!(
            template.starts_with('X'),
            "typed text stays outside the fields: {template}"
        );
        for (a, b) in after.iter().zip(&before) {
            assert_eq!(a.code, b.code, "each field keeps its code");
            assert_eq!(a.objects, b.objects, "and its objects");
        }
    }
}

#[cfg(test)]
mod field_menu_tests {
    use crate::app::{Message, OpenCADStudio};
    use crate::ui::popup::context_menu::{build_context_menu, MenuAction, MenuContext, MenuRow};
    use glam::DVec3;

    /// The editor's menu offers Insert Field, and the field rows only on a field.
    #[test]
    fn the_editor_menu_has_field_rows_only_on_a_field() {
        let rows = |on_field: bool| -> Vec<MenuAction> {
            build_context_menu(&MenuContext::MTextEditor { on_field }, None)
                .rows
                .iter()
                .filter_map(|row| match row {
                    MenuRow::Item(item) => Some(item.action.clone()),
                    _ => None,
                })
                .collect()
        };
        let off = rows(false);
        assert!(off.contains(&MenuAction::MTextField(
            crate::ui::popup::context_menu::MTextFieldCmd::Insert
        )));
        assert!(!off.contains(&MenuAction::MTextField(
            crate::ui::popup::context_menu::MTextFieldCmd::Convert
        )));
        let on = rows(true);
        assert!(on.contains(&MenuAction::MTextField(
            crate::ui::popup::context_menu::MTextFieldCmd::Edit
        )));
        assert!(on.contains(&MenuAction::MTextField(
            crate::ui::popup::context_menu::MTextFieldCmd::Update
        )));
        assert!(on.contains(&MenuAction::MTextField(
            crate::ui::popup::context_menu::MTextFieldCmd::Convert
        )));
    }

    /// Update Field re-evaluates the field under the caret; the run keeps its place.
    #[test]
    fn update_field_keeps_the_field_and_its_place() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.open_mtext_editor(DVec3::ZERO, None, "Due ", 2.5, None);
        assert!(app.mtext_editor_key("CTRL+F").is_some());
        let _ = app.update(Message::FieldDialog(
            crate::ui::window::field_dialog::FieldDialogMsg::Ok,
        ));
        let before = app.mtext_editor.as_ref().unwrap().fields.len();
        let _ = app.update(Message::MTextField(
            crate::ui::popup::context_menu::MTextFieldCmd::Update,
        ));
        let ed = app.mtext_editor.as_ref().unwrap();
        assert_eq!(
            ed.fields.len(),
            before + 1,
            "the update adds the refreshed entry"
        );
        assert!(ed.fields.last().unwrap().code.starts_with("\\AcVar Date"));
        assert!(!ed.fields.last().unwrap().value.is_empty());
        let _ = app.update(Message::MTextOk);
        let h = app.tabs[app.active_tab]
            .scene
            .document
            .entities()
            .find_map(|e| match e {
                codec::EntityType::MText(m) => Some(m.common.handle),
                _ => None,
            })
            .expect("an MText");
        assert!(codec::fields::host_fields(&app.tabs[app.active_tab].scene.document, h).is_some());
    }
}

#[cfg(test)]
mod typed_value_tests {
    use crate::app::{Message, OpenCADStudio};
    use crate::ui::window::field_dialog::FieldDialogMsg;
    use codec::entities::table::CellValueType;
    use codec::EntityType;
    use glam::DVec3;

    /// A date the Field dialog inserts is stored as a date value, not as text.
    #[test]
    fn a_dialog_date_is_stored_as_a_date_value() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.open_mtext_editor(DVec3::ZERO, None, "Due ", 2.5, None);
        assert!(app.mtext_editor_key("CTRL+F").is_some());
        let _ = app.update(Message::FieldDialog(FieldDialogMsg::Ok));
        let _ = app.update(Message::MTextOk);
        let doc = &app.tabs[app.active_tab].scene.document;
        let host = doc
            .entities()
            .find_map(|e| match e {
                EntityType::MText(m) => Some(m.common.handle),
                _ => None,
            })
            .expect("an MText");
        let (_, fields) = codec::fields::host_fields(doc, host).expect("a field");
        assert_eq!(fields[0].value_cell.value_type, CellValueType::Date);
        assert_eq!(fields[0].value_cell.binary_value.len(), 16);
        assert_eq!(fields[0].value_cell.formatted_value, fields[0].value);
    }
}

#[cfg(test)]
mod control_state_tests {
    use super::*;
    use crate::app::{Message, OpenCADStudio};
    use crate::ui::window::field_dialog::FieldDialogMsg;
    use glam::DVec3;

    /// The control's state reports a field run by its value and its code, never
    /// by the placeholder character the editor holds.
    #[test]
    fn the_control_state_reports_field_values_not_placeholders() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.open_mtext_editor(DVec3::ZERO, None, "Due ", 2.5, None);
        assert!(app.mtext_editor_key("CTRL+F").is_some());
        let _ = app.update(Message::FieldDialog(FieldDialogMsg::Ok));
        let state = app.automation_op(r#"{"protocol":1,"op":"state"}"#);
        let editor = &state["mtext_editor"];
        let text = editor["text"].as_str().expect("the editor text");
        let fields = editor["fields"].as_array().expect("the fields");
        assert_eq!(fields.len(), 1, "one field run");
        assert_eq!(fields[0]["code"], r#"\AcVar Date \f "M/d/yyyy""#);
        let shown = fields[0]["value"].as_str().expect("the value");
        assert!(!shown.is_empty());
        assert_eq!(
            text,
            format!("Due {shown}"),
            "the text shows the field's value"
        );
        assert!(
            !text.chars().any(|c| placeholder_id(c).is_some()),
            "no placeholder in the text"
        );
    }
}

/// What the editor last copied or cut: the plain text it put on the clipboard,
/// and the cells it took, with the fields those cells hold (a field's id indexes
/// `fields`). Pasting that text back restores the fields.
#[derive(Clone, Debug)]
pub(super) struct MTextClip {
    pub(super) plain: String,
    pub(super) cells: Vec<Cell>,
    pub(super) fields: Vec<EditorField>,
}

/// The cell range `[a, b)` widened to whole field runs and stacks: a copy or a
/// cut never splits a run.
fn whole_runs(cells: &[Cell], a: usize, b: usize) -> (usize, usize) {
    let n = cells.len();
    let mut a = a.min(n);
    let mut b = b.clamp(a, n);
    while a > 0 && a < n && cells[a].is_run_cont() {
        a -= 1;
    }
    while b < n && cells[b].is_run_cont() {
        b += 1;
    }
    (a, b)
}

impl super::OpenCADStudio {
    /// The selection as a clip, widened to whole field runs. `None` without a
    /// selection.
    pub(super) fn mtext_clip_selection(&self) -> Option<MTextClip> {
        let ed = self.mtext_editor.as_ref()?;
        let (a, b) = ed.sel.filter(|&(a, b)| a < b)?;
        let cells = doc_to_cells(&ed.doc, &ed.fields);
        let (a, b) = whole_runs(&cells, a, b);
        let mut slice = cells.get(a..b)?.to_vec();
        let plain_doc = cells_to_doc(&ParagraphProperties::default(), &slice).to_plain_text();
        let plain = plain_value_text(&plain_doc, &ed.fields);
        // The clip's own field table: the fields the selection holds, renumbered from 0.
        let mut ids: Vec<usize> = Vec::new();
        let mut fields: Vec<EditorField> = Vec::new();
        for cell in &mut slice {
            if let Cell::Field { id, .. } = cell {
                let old = *id;
                let local = match ids.iter().position(|&known| known == old) {
                    Some(k) => k,
                    None => {
                        fields.push(ed.fields.get(old)?.clone());
                        ids.push(old);
                        ids.len() - 1
                    }
                };
                *id = local;
            }
        }
        Some(MTextClip {
            plain,
            cells: slice,
            fields,
        })
    }

    /// Paste `text` as the clip when it is the text the editor last copied or cut
    /// and that clip holds fields: the cells come back with their fields, as new
    /// entries of the open editor. `false` leaves the text to be pasted as text.
    pub(super) fn mtext_paste_clip(&mut self, text: &str) -> bool {
        let Some(clip) = self.mtext_clip.clone() else {
            return false;
        };
        if clip.fields.is_empty() || clip.plain != text {
            return false;
        }
        let Some(held) = self.mtext_editor.as_ref().map(|ed| ed.fields.len()) else {
            return false;
        };
        if held + clip.fields.len() > MAX_FIELDS {
            self.command_line
                .push_error(crate::t!("This text holds too many fields to paste them.").as_ref());
            return true;
        }
        let Some(ed) = self.mtext_editor.as_mut() else {
            return false;
        };
        ed.record_undo();
        let base = ed.fields.len();
        ed.fields.extend(clip.fields.iter().cloned());
        let para0 = doc_para0(&ed.doc);
        let mut cells = doc_to_cells(&ed.doc, &ed.fields);
        let count = cells.len();
        let mut caret = match ed.sel {
            Some((a, b)) if a < b && b <= count => cells_delete_range(&mut cells, a, b),
            _ => ed.caret.min(count),
        };
        caret = clamp_insert(&cells, caret);
        let run: Vec<Cell> = clip
            .cells
            .iter()
            .map(|cell| match cell {
                Cell::Field {
                    id,
                    ch,
                    props,
                    head,
                } => Cell::Field {
                    id: base + id,
                    ch: *ch,
                    props: props.clone(),
                    head: *head,
                },
                other => other.clone(),
            })
            .collect();
        let added = run.len();
        cells.splice(caret..caret, run);
        caret += added;
        ed.content =
            text_editor::Content::with_text(&cells_to_doc(&para0, &cells).to_mtext_string());
        ed.caret = caret;
        ed.sel = Some((caret, caret));
        ed.sel_anchor = caret;
        ed.caret_blink_on = true;
        true
    }
}

#[cfg(test)]
mod clipboard_tests {
    use super::*;
    use crate::app::{Message, OpenCADStudio};
    use crate::ui::window::field_dialog::FieldDialogMsg;
    use codec::EntityType;
    use glam::DVec3;

    fn editor(initial: &str) -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.open_mtext_editor(DVec3::ZERO, None, initial, 2.5, None);
        assert!(app.mtext_editor.is_some(), "the in-place editor opens");
        app
    }

    fn insert_date_field(app: &mut OpenCADStudio) {
        assert!(
            app.mtext_editor_key("CTRL+F").is_some(),
            "Ctrl+F is an editor key"
        );
        let _ = app.update(Message::FieldDialog(FieldDialogMsg::Ok));
    }

    fn visible(app: &OpenCADStudio) -> usize {
        let ed = app.mtext_editor.as_ref().expect("editor open");
        doc_to_cells(&ed.doc, &ed.fields).len()
    }

    fn value(app: &OpenCADStudio) -> String {
        app.mtext_editor.as_ref().unwrap().fields[0].value.clone()
    }

    /// The MText entities of the active drawing that hold a field.
    fn mtexts_with_fields(app: &OpenCADStudio) -> Vec<codec::types::Handle> {
        let doc = &app.tabs[app.active_tab].scene.document;
        doc.entities()
            .filter_map(|e| match e {
                EntityType::MText(m) => Some(m.common.handle),
                _ => None,
            })
            .filter(|h| codec::fields::host_fields(doc, *h).is_some())
            .collect()
    }

    #[test]
    fn copying_a_field_and_pasting_it_makes_a_field() {
        let mut app = editor("Due ");
        insert_date_field(&mut app);
        let shown = value(&app);
        app.mtext_select_all();
        let _ = app.update(Message::ShortcutPressed("CTRL+C".into()));
        let clip = app.mtext_clip.clone().expect("the editor keeps its clip");
        assert_eq!(clip.fields.len(), 1, "the clip holds the field");
        assert_eq!(clip.plain, format!("Due {shown}"));
        app.mtext_caret_move(1000, false);
        let _ = app.update(Message::MTextPasteClip(Some(clip.plain.clone())));
        assert_eq!(
            app.mtext_editor.as_ref().unwrap().fields.len(),
            2,
            "the paste adds the field"
        );
        assert_eq!(
            visible(&app),
            2 * (4 + shown.chars().count()),
            "two runs, each one field"
        );
        let _ = app.update(Message::MTextOk);
        let host = mtexts_with_fields(&app)[0];
        let doc = &app.tabs[app.active_tab].scene.document;
        let (_, fields) = codec::fields::host_fields(doc, host).expect("the MText holds fields");
        assert_eq!(fields.len(), 2, "both fields are stored");
        assert!(fields
            .iter()
            .all(|f| f.code == r#"\AcVar Date \f "M/d/yyyy""#));
    }

    #[test]
    fn cutting_and_pasting_back_keeps_the_field() {
        let mut app = editor("Due ");
        insert_date_field(&mut app);
        let shown = value(&app);
        app.mtext_select_all();
        let _ = app.update(Message::ShortcutPressed("CTRL+X".into()));
        assert_eq!(visible(&app), 0, "the selection is cut");
        let clip = app.mtext_clip.clone().expect("the cut is kept");
        let _ = app.update(Message::MTextPasteClip(Some(clip.plain)));
        assert_eq!(
            visible(&app),
            4 + shown.chars().count(),
            "the text comes back with its field"
        );
        let _ = app.update(Message::MTextOk);
        let host = mtexts_with_fields(&app)[0];
        let doc = &app.tabs[app.active_tab].scene.document;
        let (template, fields) = codec::fields::host_fields(doc, host).expect("a field");
        assert_eq!(template, r"Due %<\_FldIdx 0>%");
        assert_eq!(fields.len(), 1);
    }

    #[test]
    fn other_pasted_text_stays_text() {
        let mut app = editor("Due ");
        insert_date_field(&mut app);
        let shown = value(&app);
        app.mtext_select_all();
        let _ = app.update(Message::ShortcutPressed("CTRL+C".into()));
        app.mtext_caret_move(1000, false);
        let _ = app.update(Message::MTextPasteClip(Some("Other".into())));
        assert_eq!(
            app.mtext_editor.as_ref().unwrap().fields.len(),
            1,
            "no field comes with other text"
        );
        assert_eq!(visible(&app), 4 + shown.chars().count() + 5);
    }

    #[test]
    fn the_clip_pastes_into_another_editor_session() {
        let mut app = editor("Due ");
        insert_date_field(&mut app);
        let _ = app.update(Message::MTextOk);
        let source = mtexts_with_fields(&app)[0];
        let stored = match app.tabs[app.active_tab].scene.document.get_entity(source) {
            Some(EntityType::MText(m)) => m.value.clone(),
            _ => panic!("MText"),
        };
        // Copy the field out of its own entity's editor, then leave that editor.
        app.open_mtext_editor(DVec3::ZERO, Some(source), &stored, 2.5, None);
        app.mtext_select_all();
        let _ = app.update(Message::ShortcutPressed("CTRL+C".into()));
        let _ = app.update(Message::MTextOk);
        // A new editor session pastes it: the new MText holds the field.
        app.open_mtext_editor(DVec3::new(10.0, 10.0, 0.0), None, "", 2.5, None);
        let clip = app
            .mtext_clip
            .clone()
            .expect("the clip outlives the session");
        let _ = app.update(Message::MTextPasteClip(Some(clip.plain)));
        let _ = app.update(Message::MTextOk);
        let holders = mtexts_with_fields(&app);
        assert_eq!(
            holders.len(),
            2,
            "the pasted field makes a second field-holding MText"
        );
        assert!(holders.contains(&source));
    }
}
