// In-place MText editor. Opened by the MTEXT command (new text) or by
// DDEDIT / double-click on an existing MText. The text is edited where it sits
// in the drawing, at its real size: `view/overlay.rs` draws the glyph strokes
// (re-tessellated from the structured document on every change), the frame,
// ruler, caret, selection and grips, all projected with the drawing's camera.
// The formatting controls are the Text Editor ribbon tab (ui/ribbon/text_tab.rs). The
// caret and every hit-test use the glyph cells the renderer lays out.

use codec::entities::mtext::AttachmentPoint;
use codec::entities::mtext_format::{
    parse_mtext, MTextColor, MTextDocument, MTextFont, MTextParagraph, MTextParagraphAlignment,
    MTextScalar, MTextSpan, ParagraphProperties, SpanProperties, StackingData, StackingType,
};
use codec::types::Vector3;
use codec::{EntityType, Handle, MText};
use glam::DVec3;
use iced::widget::text_editor;

use crate::entities::common::parse_typed_length;
use super::mtext_fields::{placeholder_id, value_text, EditorField};

/// Character-level format toggles applied to the current selection by the
/// toolbar. Each maps to a DXF MTEXT inline code understood by the renderer
/// in `entities/text_support.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MTextFmt {
    Bold,
    Italic,
    Underline,
    Overline,
    Strike,
    Uppercase,
    Lowercase,
}

/// Paragraph alignment written as `\pxq<l|c|r|j>;`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParaAlign {
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParaNumber {
    FirstIndent,
    LeftIndent,
    RightIndent,
    SpaceBefore,
    SpaceAfter,
}

/// `pick_list`-friendly wrapper for the 9 attachment points.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct JustifyChoice(pub AttachmentPoint);

impl JustifyChoice {
    pub const ALL: [JustifyChoice; 9] = [
        JustifyChoice(AttachmentPoint::TopLeft),
        JustifyChoice(AttachmentPoint::TopCenter),
        JustifyChoice(AttachmentPoint::TopRight),
        JustifyChoice(AttachmentPoint::MiddleLeft),
        JustifyChoice(AttachmentPoint::MiddleCenter),
        JustifyChoice(AttachmentPoint::MiddleRight),
        JustifyChoice(AttachmentPoint::BottomLeft),
        JustifyChoice(AttachmentPoint::BottomCenter),
        JustifyChoice(AttachmentPoint::BottomRight),
    ];
}

impl std::fmt::Display for JustifyChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self.0 {
            AttachmentPoint::TopLeft => "Top Left",
            AttachmentPoint::TopCenter => "Top Center",
            AttachmentPoint::TopRight => "Top Right",
            AttachmentPoint::MiddleLeft => "Middle Left",
            AttachmentPoint::MiddleCenter => "Middle Center",
            AttachmentPoint::MiddleRight => "Middle Right",
            AttachmentPoint::BottomLeft => "Bottom Left",
            AttachmentPoint::BottomCenter => "Bottom Center",
            AttachmentPoint::BottomRight => "Bottom Right",
        };
        f.write_str(s)
    }
}

/// Live state of the open MText editor. Absent (`None`) when no editor is up.
pub struct MTextEditorState {
    /// World insertion point (WCS, same convention the committed entity uses).
    pub pos: DVec3,
    /// The editable text buffer (raw value with inline codes).
    pub content: text_editor::Content,
    /// Structured mirror of `content`, parsed via opencadcodec `parse_mtext` — the
    /// target authority for the editor. Phase 1: passive mirror kept in sync on
    /// every rebuild, cross-checked against the rendered glyph boxes; later
    /// phases make it the source of truth and delete the raw-string path.
    pub doc: MTextDocument,
    /// Text height, edited as a string so partial input is allowed.
    pub height: String,
    /// Text style name (entity field).
    pub style: String,
    /// Global font family applied via a leading `\f<font>;` run ("" = style default).
    pub font: String,
    /// Global colour ACI (256 = ByLayer) applied via a leading `\C<aci>;`.
    pub color_aci: u16,
    /// Global true colour, when one was picked with nothing selected (`None` otherwise).
    pub color_rgb: Option<(u8, u8, u8)>,
    /// Global oblique angle, width factor, char spacing — leading `\Q`/`\W`/`\T`.
    pub oblique: String,
    pub width: String,
    pub char_space: String,
    /// Tessellated strokes of the current text, drawn in the editor's own
    /// preview area (NOT on the drawing canvas).
    pub preview_wires: Vec<WireModel>,
    layout_cache: crate::entities::text_support::MTextLayoutCache,
    /// Paragraph attachment / justification (entity field).
    pub attachment: AttachmentPoint,
    /// Line spacing factor (entity field).
    pub line_spacing: f32,
    /// Fixed MText box width (drawing units). The text wraps within this —
    /// it is NOT derived from the typed content, so adding characters wraps
    /// to the next line instead of stretching the box into one long line.
    pub rect_width: f64,
    pub rect_height: String,
    /// Whether the box height is one the user set (the height grip, the height
    /// field) or the entity already has in the drawing. A height taken from the
    /// picked corners only sets the stored height: the frame then wraps the
    /// content, as AutoCAD's does, until the height is set.
    pub height_defined: bool,
    pub annotative: bool,
    pub column_type: i16,
    pub column_count: String,
    pub column_auto_height: bool,
    pub column_flow_reversed: bool,
    pub column_width: String,
    pub column_gutter: String,
    pub paragraph_first_indent: String,
    pub paragraph_left_indent: String,
    pub paragraph_right_indent: String,
    pub paragraph_space_before: String,
    pub paragraph_space_after: String,
    pub find_text: String,
    pub replace_text: String,
    undo: Vec<String>,
    redo: Vec<String>,
    /// `Some` when editing an existing entity; `None` for a fresh MText.
    pub editing: Option<Handle>,
    /// When true the panel shows the rendered preview; when false the raw
    /// code/text input. Toggled so the two never stack.
    pub show_preview: bool,
    /// Whether the toolbar colour picker popup is open.
    pub color_picker_open: bool,
    /// The Bullets and Numbering menu is open in the Paragraph panel.
    pub list_menu_open: bool,
    /// Auto lists: a Tab or Space after `1.`, `a.`, `A.`, `-` or `*` at a paragraph start
    /// makes the paragraph an item (Allow Auto Bullets and Numbering).
    pub list_auto: bool,
    /// Lists are allowed at all (Allow Bullets and Lists); off disables the menu.
    pub list_allowed: bool,
    /// The Symbol menu is open in the Insert panel.
    pub symbol_menu_open: bool,
    /// The code-point text of "Other..." while its entry is open (`None` when closed).
    pub symbol_other: Option<String>,
    /// Per-visible-character boxes (world XY, world_offset already removed) for
    /// click-to-select in the preview, and the current selection as a visible-
    /// character range `[start, end)`.
    pub glyph_boxes: Vec<crate::entities::text_support::GlyphBox>,
    pub sel: Option<(usize, usize)>,
    /// Anchor offset for an in-progress drag selection.
    pub sel_anchor: usize,
    /// Text caret as a visible-character offset (0..=count). Used for typing
    /// directly into the preview.
    pub caret: usize,
    /// Blink phase — the caret is drawn only when true; reset to true on any
    /// edit/caret move so it's solid right after activity.
    pub caret_blink_on: bool,
    /// The viewport pointer as last reported while the editor is open. A press
    /// that reaches the editor without its canvas (the control routes) is placed
    /// at this point: inside the box it places the caret, outside it commits.
    pub pointer: Option<iced::Point>,
    /// Whether the ruler bar above the box is drawn (the Ruler option).
    pub ruler: bool,
    /// Background mask: the entity's mask bit, set by the Mask control.
    pub mask: bool,
    /// The formatting the Match control took from the selection, waiting for
    /// the next selection it is given to.
    pub match_source: Option<SpanProperties>,
    /// The entity as it was opened, when editing an existing MText. `build_mtext`
    /// starts from this so every field the toolbar doesn't touch — columns,
    /// rotation, normal, background fill, defined height, annotative flag —
    /// survives the edit instead of resetting to `MText::default()`. `None` for
    /// a freshly created MText, which has nothing to preserve.
    pub original: Option<MText>,
    /// The fields the editor text holds (see `mtext_fields`): a placeholder in
    /// the text names an entry here.
    pub(super) fields: Vec<EditorField>,
    /// The LEADER whose annotation this editor opened on, when the LEADER command
    /// has just made that annotation. An empty annotation is then erased on close,
    /// so no orphan MText stays behind.
    pub(super) created_by_leader: Option<Handle>,
    /// The drawing tab the editor was opened in (`DocumentTab::id`). The editor
    /// writes only into that drawing: a commit or apply made while another drawing
    /// is active is refused. `0` is never a tab id; `open_mtext_editor` sets it.
    pub(super) owner_tab: u64,
}

/// The MTEXT prompt a dimension or attdef M option opened, parked while its drawing
/// is left. The text typed so far stays with the drawing, and the prompt comes back
/// when that drawing is shown again.
pub(crate) struct ParkedCommandMText {
    pub(super) owner_tab: u64,
    pub(super) editor: Box<MTextEditorState>,
}

impl MTextEditorState {
    pub fn new(pos: DVec3, initial: &str, height: f64, editing: Option<Handle>) -> Self {
        Self {
            pos,
            content: text_editor::Content::with_text(initial),
            doc: parse_mtext(initial, true),
            height: format!("{:.4}", height)
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_string(),
            style: "Standard".to_string(),
            font: String::new(),
            color_aci: 256,
            color_rgb: None,
            oblique: "0".to_string(),
            width: "1".to_string(),
            char_space: "0".to_string(),
            preview_wires: Vec::new(),
            layout_cache: crate::entities::text_support::MTextLayoutCache::default(),
            show_preview: true,
            color_picker_open: false,
            list_menu_open: false,
            list_auto: true,
            list_allowed: true,
            symbol_menu_open: false,
            symbol_other: None,
            glyph_boxes: Vec::new(),
            sel: None,
            sel_anchor: 0,
            caret: 0,
            caret_blink_on: true,
            attachment: AttachmentPoint::TopLeft,
            line_spacing: 1.0,
            // Default box ~20 characters wide; overwritten with the entity's
            // own width when editing an existing MText.
            rect_width: (height * 20.0).max(1.0),
            rect_height: "0".to_string(),
            height_defined: false,
            annotative: false,
            column_type: 0,
            column_count: "2".to_string(),
            column_auto_height: false,
            column_flow_reversed: false,
            column_width: (height * 10.0).to_string(),
            column_gutter: (height * 5.0).to_string(),
            paragraph_first_indent: "0".to_string(),
            paragraph_left_indent: "0".to_string(),
            paragraph_right_indent: "0".to_string(),
            paragraph_space_before: "0".to_string(),
            paragraph_space_after: "0".to_string(),
            find_text: String::new(),
            replace_text: String::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            editing,
            pointer: None,
            ruler: true,
            mask: false,
            match_source: None,
            original: None,
            fields: Vec::new(),
            created_by_leader: None,
            owner_tab: 0,
        }
    }

    /// The text height the editor writes. The field only ever holds an accepted
    /// positive length (see `mtext_apply_span_number`); the default applies only
    /// to an editor opened on a non-positive height.
    pub fn height_value(&self) -> f64 {
        parse_typed_length(&self.height).filter(|h| *h > 0.0).unwrap_or(0.25)
    }

    /// Rotation (radians) of the edited entity; the editor's text frame is
    /// rotated by it about the insertion point.
    pub fn rotation(&self) -> f64 {
        self.original.as_ref().map_or(0.0, |m| m.rotation)
    }

    /// Entity-local (pre-rotation, insertion-relative) point to world XY.
    pub fn local_to_world(&self, lx: f64, ly: f64) -> (f64, f64) {
        let (sin, cos) = self.rotation().sin_cos();
        (
            self.pos.x + lx * cos - ly * sin,
            self.pos.y + lx * sin + ly * cos,
        )
    }

    /// World XY to entity-local (pre-rotation, insertion-relative) coordinates.
    pub fn world_to_local(&self, wx: f64, wy: f64) -> (f64, f64) {
        let (sin, cos) = self.rotation().sin_cos();
        let (dx, dy) = (wx - self.pos.x, wy - self.pos.y);
        (dx * cos + dy * sin, -dx * sin + dy * cos)
    }

    /// Ink extent of the laid-out text in entity-local units: `(width, height)`
    /// of the union of every glyph cell. `(0, 0)` for empty text.
    pub fn content_extent(&self) -> (f64, f64) {
        let mut bounds: Option<[f64; 4]> = None;
        for b in &self.glyph_boxes {
            let [l, lo, r, t] = b.local.map(f64::from);
            bounds = Some(match bounds {
                None => [l, lo, r, t],
                Some([a, c, d, e]) => [a.min(l), c.min(lo), d.max(r), e.max(t)],
            });
        }
        bounds.map_or((0.0, 0.0), |[l, lo, r, t]| (r - l, t - lo))
    }

    /// The Text Editor tab's snapshot of this editor: the values its controls show.
    /// The app takes it after each update; the controls then send the messages the
    /// editor's handlers take.
    pub fn text_tab(&self, style_names: Vec<String>) -> crate::ui::ribbon::text_tab::TextTab {
        crate::ui::ribbon::text_tab::TextTab {
            style: self.style.clone(),
            style_names,
            annotative: self.annotative,
            height: self.height.clone(),
            mask: self.mask,
            font: self.font.clone(),
            color_aci: self.color_aci,
            color_picker_open: self.color_picker_open,
            list_menu_open: self.list_menu_open,
            list_auto: self.list_auto,
            list_allowed: self.list_allowed,
            symbol_menu_open: self.symbol_menu_open,
            symbol_other: self.symbol_other.clone(),
            oblique: self.oblique.clone(),
            width: self.width.clone(),
            char_space: self.char_space.clone(),
            attachment: self.attachment,
            rect_width: self.rect_width,
            rect_height: self.rect_height.clone(),
            column_mode: match (self.column_type, self.column_auto_height) {
                (1, _) => "Static",
                (2, true) => "Dynamic auto",
                (2, false) => "Dynamic manual",
                _ => "No columns",
            }
            .to_string(),
            column_count: self.column_count.clone(),
            column_width: self.column_width.clone(),
            column_gutter: self.column_gutter.clone(),
            column_flow_reversed: self.column_flow_reversed,
            paragraph: [
                self.paragraph_first_indent.clone(),
                self.paragraph_left_indent.clone(),
                self.paragraph_right_indent.clone(),
                self.paragraph_space_before.clone(),
                self.paragraph_space_after.clone(),
            ],
            find_text: self.find_text.clone(),
            replace_text: self.replace_text.clone(),
            ruler: self.ruler,
            match_armed: self.match_source.is_some(),
        }
    }

    /// The tab stops (positions along the paragraph, drawing units) of the paragraph
    /// the caret is in, as the ruler shows them.
    pub fn caret_tab_stops(&self) -> Vec<f64> {
        let cells = doc_to_cells(&self.doc, &self.fields);
        let index = cells
            .iter()
            .take(self.caret.min(cells.len()))
            .filter(|c| matches!(c, Cell::Break(..)))
            .count();
        self.doc
            .paragraphs
            .get(index)
            .map(|p| p.properties.tab_stops.iter().map(|s| s.position()).collect())
            .unwrap_or_default()
    }

    /// The first-line and left indents (drawing units) of the paragraph the caret
    /// is in, as the ruler's markers show them. Zero where the paragraph sets none.
    pub fn caret_indents(&self) -> (f64, f64) {
        let cells = doc_to_cells(&self.doc, &self.fields);
        let props = para_props_at(&doc_para0(&self.doc), &cells, self.caret);
        (
            props.first_line_indent.unwrap_or(0.0),
            props.left_margin.unwrap_or(0.0),
        )
    }

    /// Where the box sits across the insertion point, as a fraction of its
    /// width: 0 for left attachments, 0.5 for centred, 1 for right.
    pub fn horizontal_anchor(&self) -> f64 {
        match self.attachment {
            AttachmentPoint::TopLeft | AttachmentPoint::MiddleLeft | AttachmentPoint::BottomLeft => 0.0,
            AttachmentPoint::TopCenter
            | AttachmentPoint::MiddleCenter
            | AttachmentPoint::BottomCenter => 0.5,
            AttachmentPoint::TopRight | AttachmentPoint::MiddleRight | AttachmentPoint::BottomRight => 1.0,
        }
    }

    /// Where the box sits up and down from the insertion point, as a fraction
    /// of its height below it: 1 for top attachments, 0.5 for middle, 0 for bottom.
    pub fn vertical_anchor(&self) -> f64 {
        match self.attachment {
            AttachmentPoint::TopLeft | AttachmentPoint::TopCenter | AttachmentPoint::TopRight => 1.0,
            AttachmentPoint::MiddleLeft
            | AttachmentPoint::MiddleCenter
            | AttachmentPoint::MiddleRight => 0.5,
            AttachmentPoint::BottomLeft
            | AttachmentPoint::BottomCenter
            | AttachmentPoint::BottomRight => 0.0,
        }
    }

    /// The editor's text frame in entity-local coordinates: the MTEXT width (the
    /// defined width, or the text's own width when the box is automatic) by the
    /// height the user set, or else the laid-out content's height. Anchored on the
    /// insertion point as the attachment point places it.
    pub fn frame(&self) -> EditFrame {
        let (content_w, content_h) = self.content_extent();
        let width = if self.rect_width > 0.0 {
            self.rect_width
        } else {
            content_w.max(self.height_value())
        };
        let defined_h = if self.height_defined {
            self.rect_height.trim().parse::<f64>().ok().filter(|h| *h > 0.0)
        } else {
            None
        };
        let height = defined_h.unwrap_or_else(|| content_h.max(self.height_value()));
        let (left, right) = match self.attachment {
            AttachmentPoint::TopLeft | AttachmentPoint::MiddleLeft | AttachmentPoint::BottomLeft => {
                (0.0, width)
            }
            AttachmentPoint::TopCenter
            | AttachmentPoint::MiddleCenter
            | AttachmentPoint::BottomCenter => (-width * 0.5, width * 0.5),
            AttachmentPoint::TopRight | AttachmentPoint::MiddleRight | AttachmentPoint::BottomRight => {
                (-width, 0.0)
            }
        };
        let (bottom, top) = match self.attachment {
            AttachmentPoint::TopLeft | AttachmentPoint::TopCenter | AttachmentPoint::TopRight => {
                (-height, 0.0)
            }
            AttachmentPoint::MiddleLeft
            | AttachmentPoint::MiddleCenter
            | AttachmentPoint::MiddleRight => (-height * 0.5, height * 0.5),
            AttachmentPoint::BottomLeft
            | AttachmentPoint::BottomCenter
            | AttachmentPoint::BottomRight => (0.0, height),
        };
        EditFrame { left, bottom, right, top }
    }
}

/// The in-place editor's frame in entity-local, insertion-relative units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditFrame {
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
    pub top: f64,
}

impl MTextEditorState {

    /// Fold the toolbar's global defaults (font / colour / oblique / width /
    /// char-spacing) onto every span that does not already override them. This
    /// replaces the old hand-built `\f;\C;…` prefix so the value is produced
    /// purely by opencadcodec's `to_mtext_string`.
    fn apply_globals(&self, doc: &mut MTextDocument) {
        let font = self.font.trim();
        let color =
            (self.color_aci != 256 && self.color_aci != 0).then(|| MTextColor::Index(self.color_aci));
        let oblique = parse_non_default(&self.oblique, 0.0);
        let width = parse_non_default(&self.width, 1.0);
        let tracking = parse_non_default(&self.char_space, 0.0);
        for para in &mut doc.paragraphs {
            for span in &mut para.spans {
                let p = &mut span.properties;
                if !font.is_empty() && p.font.is_none() {
                    p.font = Some(MTextFont::from_name(font));
                }
                if p.color.is_none() && p.color_rgb.is_none() {
                    match (self.color_rgb, &color) {
                        (Some(rgb), _) => p.color_rgb = Some(rgb),
                        (None, Some(c)) => p.color = Some(c.clone()),
                        (None, None) => {}
                    }
                }
                if p.oblique_angle.is_none() {
                    p.oblique_angle = oblique;
                }
                if p.width_factor.is_none() {
                    p.width_factor = width;
                }
                if p.tracking.is_none() {
                    p.tracking = tracking;
                }
            }
        }
    }

    /// The committed / previewed MText value: the structured body with the
    /// global toolbar defaults folded in, serialized by opencadcodec.
    pub(super) fn folded_value(&self) -> String {
        let raw = self.content.text();
        let mut doc = parse_mtext(&raw, true);
        // parse_mtext drops a trailing empty paragraph; restore it so Enter at
        // the end keeps its new (empty) line.
        if content_has_trailing_break(&raw) {
            doc.paragraphs.push(MTextParagraph::new());
        }
        self.apply_globals(&mut doc);
        doc.to_mtext_string()
    }

    /// Build the MText entity from the current editor state for preview/commit.
    ///
    /// Starts from the original entity (when editing one) so fields the toolbar
    /// never exposes — columns above all, plus rotation, normal, defined height,
    /// background fill, annotative flag — round-trip untouched. Rebuilding from
    /// `MText::default()` here is what silently stripped a columnar MTEXT's
    /// columns the moment it was edited.
    pub fn build_mtext(&self) -> MText {
        let mut mt = self.original.clone().unwrap_or_default();
        mt.value = value_text(&self.folded_value(), &self.fields);
        mt.insertion_point = Vector3::new(self.pos.x, self.pos.y, self.pos.z);
        mt.height = self.height_value();
        mt.rectangle_width = self.rect_width;
        mt.attachment_point = self.attachment;
        mt.line_spacing_factor = self.line_spacing as f64;
        mt.style = self.style.clone();
        mt.is_annotative = self.annotative;
        let rectangle_height = self.rect_height.trim().parse::<f64>().unwrap_or(0.0);
        mt.rectangle_height = (rectangle_height > 0.0).then_some(rectangle_height);
        // The mask bit is the Mask control; the fill bit (0x01) of the entity is kept
        // unless a mask replaces it.
        mt.background_fill_flags = if self.mask {
            (mt.background_fill_flags & !0x03) | 0x02
        } else {
            mt.background_fill_flags & !0x02
        };
        mt.column_data.column_type = self.column_type;
        if self.column_type == 0 {
            mt.column_data.column_count = 0;
            mt.column_data.heights.clear();
        } else {
            mt.column_data.column_count = crate::entities::text_support::clamp_mtext_column_count(
                self.column_count
                    .trim()
                    .parse::<i32>()
                    .ok()
                    .filter(|count| *count > 0)
                    .unwrap_or(1),
            );
            mt.column_data.auto_height = self.column_auto_height;
            mt.column_data.flow_reversed = self.column_flow_reversed;
            if let Ok(width) = self.column_width.trim().parse::<f64>() {
                if width > 0.0 {
                    mt.column_data.width = width;
                }
            }
            if let Ok(gutter) = self.column_gutter.trim().parse::<f64>() {
                if gutter >= 0.0 {
                    mt.column_data.gutter = gutter;
                }
            }
            // A static column block takes the reference width AutoCAD gives it: the
            // columns and the gutters between them (two 30-wide columns with a 5
            // gutter make 65, the value AutoCAD stores for them).
            if mt.column_data.column_type == 1 && mt.column_data.width > 0.0 {
                let count = f64::from(mt.column_data.column_count.max(1));
                mt.rectangle_width =
                    count * mt.column_data.width + (count - 1.0) * mt.column_data.gutter;
            }
            if !self.column_auto_height && rectangle_height > 0.0 {
                mt.column_data.heights = vec![
                    rectangle_height;
                    mt.column_data.column_count as usize
                ];
            }
        }
        mt
    }

    pub(super) fn record_undo(&mut self) {
        let value = self.content.text();
        // Every step of the session stays undoable: the editor is session-local and
        // a session's text is small enough to keep each step.
        if self.undo.last().is_none_or(|last| last != &value) {
            self.undo.push(value);
        }
        self.redo.clear();
    }
}

/// Parse a numeric field, returning `Some(v)` only when it differs from the
/// control's default (so unchanged fields emit no inline code).
/// The character a code-point entry names: hexadecimal digits, optionally written as
/// `U+2248`, `\U+2248` or `0x2248`. `None` when the text is not one scalar value.
pub(crate) fn symbol_from_code_point(entry: &str) -> Option<char> {
    let trimmed = entry.trim();
    let digits = trimmed
        .strip_prefix("\\U+")
        .or_else(|| trimmed.strip_prefix("U+"))
        .or_else(|| trimmed.strip_prefix("u+"))
        .or_else(|| trimmed.strip_prefix("0x"))
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if digits.is_empty() || digits.len() > 6 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok().and_then(char::from_u32)
}

fn parse_non_default(s: &str, default: f64) -> Option<f64> {
    let v = parse_typed_length(s)?;
    if (v - default).abs() < 1e-9 {
        None
    } else {
        Some(v)
    }
}

/// One editable unit in the MText editor's flat visible-index space — exactly
/// one per caret slot, replacing the raw-string `visible_spans` walker for
/// editing. The editor flattens its `doc` to a `Vec<Cell>`, splices/drains it
/// (trivial), and rebuilds a structured `MTextDocument`; the flat index IS the
/// caret index, so caret/selection stay verbatim.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Cell {
    /// A visible character carrying its span's formatting. Tabs count as a
    /// normal char here (one slot), matching the previous caret model.
    Char(char, SpanProperties),
    /// A paragraph break, carrying the paragraph properties (alignment,
    /// indents…) of the paragraph it opens, so they survive an edit round-trip.
    /// The `bool` is `starts_column`: `true` for a `\N` column break, `false`
    /// for a plain `\P`. Without it every edit flattens `\N` to `\P` and a
    /// columnar MTEXT loses its columns on the first keystroke.
    Break(ParagraphProperties, bool),
    /// One flattened glyph of a stacking (`\S`) span, kept atomic: continuation
    /// cells (`head=false`) extend the run begun by a `head=true` one, and edits
    /// never split a run.
    Stack {
        data: StackingData,
        props: SpanProperties,
        head: bool,
    },
    /// One visible character of a field's value. The run's first cell (`head`)
    /// stands for the field's placeholder in the text; the others are
    /// continuations that edits never split (see `mtext_fields`).
    Field {
        id: usize,
        ch: char,
        props: SpanProperties,
        head: bool,
    },
}

impl Cell {
    pub(super) fn is_run_cont(&self) -> bool {
        matches!(self, Cell::Stack { head: false, .. } | Cell::Field { head: false, .. })
    }
}

/// The flattened `num<sep>den` glyphs of a stacking span, in reading order.
fn flatten_stack(st: &StackingData) -> String {
    let sep = match st.stacking_type {
        StackingType::Limit => '^',
        StackingType::Diagonal => '#',
        StackingType::Horizontal => '/',
    };
    let mut flat = st.numerator.clone();
    if !st.denominator.is_empty() {
        flat.push(sep);
        flat.push_str(&st.denominator);
    }
    flat
}

/// Flatten a document into one cell per visible slot (same order + count as the
/// layout's glyph boxes). This is the editor's caret index space. The first
/// paragraph's properties are the implicit para-0 default (see [`doc_para0`]);
/// each `Break` carries the properties of the paragraph it opens.
pub(super) fn doc_to_cells(doc: &MTextDocument, fields: &[EditorField]) -> Vec<Cell> {
    let mut cells = Vec::new();
    for (pi, para) in doc.paragraphs.iter().enumerate() {
        if pi > 0 {
            cells.push(Cell::Break(para.properties.clone(), para.starts_column));
        }
        for span in &para.spans {
            if let Some(st) = &span.stacking {
                let mut head = true;
                for _ in flatten_stack(st).chars() {
                    cells.push(Cell::Stack {
                        data: st.clone(),
                        props: span.properties.clone(),
                        head,
                    });
                    head = false;
                }
            } else {
                for ch in span.text.chars() {
                    match placeholder_id(ch).and_then(|id| fields.get(id).map(|f| (id, f))) {
                        Some((id, field)) => {
                            for (k, value_ch) in field.value.chars().enumerate() {
                                cells.push(Cell::Field {
                                    id,
                                    ch: value_ch,
                                    props: span.properties.clone(),
                                    head: k == 0,
                                });
                            }
                        }
                        None => cells.push(Cell::Char(ch, span.properties.clone())),
                    }
                }
            }
        }
    }
    cells
}

/// The first paragraph's properties (the para-0 default not carried by any
/// `Break`), or the default for an empty document.
pub(super) fn doc_para0(doc: &MTextDocument) -> ParagraphProperties {
    doc.paragraphs
        .first()
        .map(|p| p.properties.clone())
        .unwrap_or_default()
}

/// Rebuild a document from an edited cell list. Adjacent `Char` cells with equal
/// properties coalesce into one span; a `Break` starts a new paragraph carrying
/// its stored properties; a `Stack` run's head cell re-emits the stacking span.
/// `para0` supplies the first paragraph's properties.
pub(super) fn cells_to_doc(para0: &ParagraphProperties, cells: &[Cell]) -> MTextDocument {
    let mut doc = MTextDocument::new();
    doc.paragraphs.clear();
    let mut para = MTextParagraph::new();
    para.properties = para0.clone();
    for cell in cells {
        match cell {
            Cell::Break(props, starts_column) => {
                doc.paragraphs
                    .push(std::mem::replace(&mut para, MTextParagraph::new()));
                para.properties = props.clone();
                para.starts_column = *starts_column;
            }
            Cell::Char(ch, props) => match para.spans.last_mut() {
                Some(s) if s.stacking.is_none() && &s.properties == props => s.text.push(*ch),
                _ => para.spans.push(MTextSpan::new(ch.to_string(), props.clone())),
            },
            Cell::Stack { data, props, head } => {
                if *head {
                    let mut s = MTextSpan::new(String::new(), props.clone());
                    s.stacking = Some(data.clone());
                    para.spans.push(s);
                }
            }
            Cell::Field { id, props, head, .. } => {
                if *head {
                    let mark = super::mtext_fields::placeholder(*id);
                    match para.spans.last_mut() {
                        Some(s) if s.stacking.is_none() && &s.properties == props => s.text.push(mark),
                        _ => para.spans.push(MTextSpan::new(mark.to_string(), props.clone())),
                    }
                }
            }
        }
    }
    doc.paragraphs.push(para);
    doc
}

/// The paragraph properties in force at flat index `caret` — the last `Break`
/// before it, or the para-0 default. Used so a newly inserted break clones the
/// current paragraph's properties.
fn para_props_at(para0: &ParagraphProperties, cells: &[Cell], caret: usize) -> ParagraphProperties {
    let mut props = para0.clone();
    for cell in cells.iter().take(caret) {
        if let Cell::Break(p, _) = cell {
            props = p.clone();
        }
    }
    props
}

/// Turn an inserted string (which may carry `\P` breaks) into cells, tagging
/// every plain char with `span_props` and every break with `para_props`.
fn str_to_cells(s: &str, span_props: &SpanProperties, para_props: &ParagraphProperties) -> Vec<Cell> {
    let mut cells = Vec::new();
    for (i, seg) in s.split("\\P").enumerate() {
        if i > 0 {
            // A typed / pasted break is a plain `\P`; the editor offers no way to
            // insert a column break, so existing `\N`s are the only columnar ones.
            cells.push(Cell::Break(para_props.clone(), false));
        }
        for ch in seg.chars() {
            cells.push(Cell::Char(ch, span_props.clone()));
        }
    }
    cells
}

/// Properties newly-typed text at `caret` inherits — the cell to its left, or
/// the default at the start of a paragraph / document.
pub(super) fn insert_props(cells: &[Cell], caret: usize) -> SpanProperties {
    match caret.checked_sub(1).and_then(|i| cells.get(i)) {
        Some(Cell::Char(_, p)) | Some(Cell::Stack { props: p, .. }) | Some(Cell::Field { props: p, .. }) => p.clone(),
        _ => SpanProperties::default(),
    }
}

/// Nudge an insertion index out of the interior of a stacking run (never split
/// a fraction): step forward past any continuation cells.
pub(super) fn clamp_insert(cells: &[Cell], mut caret: usize) -> usize {
    while caret < cells.len() && cells[caret].is_run_cont() {
        caret += 1;
    }
    caret
}

/// True when the serialized MText value ends with a hard paragraph break —
/// i.e. a trailing empty paragraph, which `parse_mtext` drops. `to_mtext_string`
/// wraps multi-paragraph output in `{…}`, so strip a trailing `}` first, then
/// require an ODD run of backslashes before a final `P` (an even run is an
/// escaped literal `\\`, not the `\P` break code).
fn content_has_trailing_break(raw: &str) -> bool {
    let s = raw.trim_end();
    let s = s.strip_suffix('}').unwrap_or(s);
    // The empty paragraph a break opens may carry its format (`\P\pxi0,l0,t;`, the
    // reset a list leaves behind); the format is not the break.
    let s = s
        .strip_suffix(';')
        .and_then(|head| head.rfind("\\px").map(|at| &head[..at]))
        .unwrap_or(s);
    match s.strip_suffix('P') {
        Some(rest) => rest.chars().rev().take_while(|&c| c == '\\').count() % 2 == 1,
        None => false,
    }
}

/// Character class for double-click word selection: a word run, a whitespace
/// run, or a paragraph break (each selects a maximal same-class run).
#[derive(PartialEq)]
enum Class {
    Word,
    Space,
    Break,
}

fn cell_class(c: &Cell) -> Class {
    match c {
        Cell::Break(..) => Class::Break,
        Cell::Char(ch, _) if ch.is_whitespace() => Class::Space,
        // A char or an atomic stacking glyph is part of a word.
        _ => Class::Word,
    }
}

/// The `[start, end)` visible range of the word at flat index `off` — the
/// maximal run of the same character class around it. Used for double-click.
fn word_range(cells: &[Cell], off: usize) -> (usize, usize) {
    let n = cells.len();
    if n == 0 {
        return (0, 0);
    }
    // Reference the cell at `off`, or the one before it when past the end.
    let idx = off.min(n - 1);
    let class = cell_class(&cells[idx]);
    if class == Class::Break {
        return (idx, idx + 1);
    }
    let mut a = idx;
    while a > 0 && cell_class(&cells[a - 1]) == class {
        a -= 1;
    }
    let mut b = idx + 1;
    while b < n && cell_class(&cells[b]) == class {
        b += 1;
    }
    (a, b)
}

/// The visible offset of the next (`forward`) or previous word boundary from
/// `caret`: a forward move crosses the word or run under the caret and the
/// spaces after it; a backward move crosses the spaces and the run before it.
fn word_boundary(cells: &[Cell], caret: usize, forward: bool) -> usize {
    let n = cells.len();
    let mut i = caret.min(n);
    if forward {
        if i < n && cell_class(&cells[i]) != Class::Space {
            let class = cell_class(&cells[i]);
            while i < n && cell_class(&cells[i]) == class {
                i += 1;
            }
        }
        while i < n && cell_class(&cells[i]) == Class::Space {
            i += 1;
        }
    } else {
        while i > 0 && cell_class(&cells[i - 1]) == Class::Space {
            i -= 1;
        }
        if i > 0 {
            let class = cell_class(&cells[i - 1]);
            while i > 0 && cell_class(&cells[i - 1]) == class {
                i -= 1;
            }
        }
    }
    i
}

/// The caret slot nearest `caret` that is not inside a field's run: a slot inside
/// a run moves to the run's end when `toward` is positive, to its start when it is
/// negative, and to the nearer edge when it is zero.
fn snap_caret(ed: &MTextEditorState, caret: usize, toward: i32) -> usize {
    let cells = doc_to_cells(&ed.doc, &ed.fields);
    if !cells.get(caret).is_some_and(Cell::is_run_cont) {
        return caret;
    }
    let Some(run) = super::mtext_fields::run_at(&cells, caret) else {
        return caret;
    };
    match toward.signum() {
        1 => run.end,
        -1 => run.start,
        _ if caret - run.start <= run.end - caret => run.start,
        _ => run.end,
    }
}

/// Put the caret at `caret`. An extending move keeps the anchor and selects
/// between it and the caret; a plain move collapses the selection there.
fn place_caret(ed: &mut MTextEditorState, caret: usize, extend_selection: bool) {
    let caret = snap_caret(ed, caret, 0);
    ed.caret = caret;
    if extend_selection {
        ed.sel = Some((ed.sel_anchor.min(caret), ed.sel_anchor.max(caret)));
    } else {
        ed.sel = Some((caret, caret));
        ed.sel_anchor = caret;
    }
    ed.caret_blink_on = true;
}

/// Delete cells `[a, b)`, first widening the range so it never cuts a stacking
/// run in half. Returns the (possibly widened) start index — the new caret.
pub(super) fn cells_delete_range(cells: &mut Vec<Cell>, mut a: usize, mut b: usize) -> usize {
    let n = cells.len();
    a = a.min(n);
    b = b.clamp(a, n);
    // Never start inside a stacking run — back up to its head cell.
    while a < cells.len() && cells[a].is_run_cont() {
        a -= 1;
    }
    // ...and never stop inside one — extend to the run's end.
    while b < cells.len() && cells[b].is_run_cont() {
        b += 1;
    }
    cells.drain(a..b);
    a
}


// ── App-side editor driver ──────────────────────────────────────────────────

use crate::scene::convert::tessellate;
use crate::scene::model::wire_model::WireModel;

/// Entity-local `[left, bottom, right, top]` of a glyph cell: the frame the
/// layout laid the glyph in, before the entity's rotation. Every caret,
/// selection and hit-test in the editor is measured in this frame, so the
/// editor's geometry is the layout's own, never a separate estimate.
pub(in crate::app) fn cell_local(b: &crate::entities::text_support::GlyphBox) -> [f32; 4] {
    b.local
}

/// Caret placement from the laid-out cells: the x of the boundary before the
/// visible character `caret` (its left edge, or its right edge for right-to-left
/// text), spanning the glyph's line height. The boundary after the last character
/// sits on that character's far edge. `None` when there are no cells to measure.
pub(in crate::app) fn caret_local(
    boxes: &[crate::entities::text_support::GlyphBox],
    caret: usize,
) -> Option<(f32, f32, f32)> {
    let at = |index: usize| boxes.iter().find(|item| item.vis == index);
    if let Some(item) = at(caret) {
        let [l, b, r, t] = cell_local(item);
        let x = if item.is_rtl { r } else { l };
        return Some((x, b, t));
    }
    if let Some(item) = caret.checked_sub(1).and_then(at) {
        let [l, b, r, t] = cell_local(item);
        let x = if item.is_rtl { l } else { r };
        return Some((x, b, t));
    }
    let item = boxes.first()?;
    let [l, b, r, t] = cell_local(item);
    let x = if item.is_rtl { r } else { l };
    Some((x, b, t))
}

/// The visible-character offset (0..=count) nearest the entity-local point
/// `(lx, ly)`: the nearest cell, preferring the right line first and taking the
/// far side of a cell when the point lies past its centre.
pub(in crate::app) fn offset_at_local(
    boxes: &[crate::entities::text_support::GlyphBox],
    lx: f32,
    ly: f32,
) -> usize {
    let mut best = 0usize;
    let mut best_d = f32::MAX;
    for item in boxes {
        let [l, b, r, t] = cell_local(item);
        let dx = if lx < l {
            l - lx
        } else if lx > r {
            lx - r
        } else {
            0.0
        };
        let dy = if ly < b {
            b - ly
        } else if ly > t {
            ly - t
        } else {
            0.0
        };
        let d = dy * 1000.0 + dx; // prefer the correct line first
        if d < best_d {
            best_d = d;
            let mid = (l + r) * 0.5;
            best = if item.is_rtl {
                if lx < mid {
                    item.vis + 1
                } else {
                    item.vis
                }
            } else if lx > mid {
                item.vis + 1
            } else {
                item.vis
            };
        }
    }
    best
}

/// The `[start, end)` visible range of the visual line holding `caret`: the cells
/// whose line (centre height) matches the caret's line. Falls back to the whole
/// text when no cell is measured.
pub(in crate::app) fn visual_line_range(
    boxes: &[crate::entities::text_support::GlyphBox],
    caret: usize,
) -> (usize, usize) {
    let reference = boxes
        .iter()
        .find(|item| item.vis == caret)
        .or_else(|| caret.checked_sub(1).and_then(|prev| boxes.iter().find(|i| i.vis == prev)));
    let Some(reference) = reference else {
        return (caret, caret);
    };
    let [_, rb, _, rt] = cell_local(reference);
    let mid = (rb + rt) * 0.5;
    let tolerance = ((rt - rb) * 0.5).max(1e-6);
    let mut start = usize::MAX;
    let mut end = 0usize;
    for item in boxes {
        let [_, b, _, t] = cell_local(item);
        if ((b + t) * 0.5 - mid).abs() <= tolerance {
            start = start.min(item.vis);
            end = end.max(item.vis + 1);
        }
    }
    if start == usize::MAX {
        (caret, caret)
    } else {
        (start, end)
    }
}

fn vertical_caret_target(
    boxes: &[crate::entities::text_support::GlyphBox],
    caret: usize,
    visible_count: usize,
    direction: i8,
) -> usize {
    if boxes.is_empty() || direction == 0 {
        return caret.min(visible_count);
    }

    // The anchor is the caret's own glyph edge; lines are compared by their
    // local bottom edge, so a rotated text moves along its own lines.
    let anchor = caret_local(boxes, caret);
    let Some((anchor_x, anchor_y, anchor_top)) = anchor else {
        return caret.min(visible_count);
    };

    let sign = f32::from(direction.signum());
    let line_epsilon = ((anchor_top - anchor_y).abs() * 0.15).max(1e-5);
    let nearest_line = boxes
        .iter()
        .filter_map(|item| {
            let distance = (cell_local(item)[1] - anchor_y) * sign;
            (distance > line_epsilon).then_some(distance)
        })
        .fold(f32::INFINITY, f32::min);
    if !nearest_line.is_finite() {
        return caret.min(visible_count);
    }

    let line_tolerance = line_epsilon.max(nearest_line * 0.15);
    let mut best = (f32::INFINITY, caret.min(visible_count));
    for item in boxes {
        let [l, b, r, _] = cell_local(item);
        let distance = (b - anchor_y) * sign;
        if (distance - nearest_line).abs() > line_tolerance {
            continue;
        }
        for (x, offset) in [(l, item.vis), (r, item.vis + 1)] {
            let score = (x - anchor_x).abs();
            if score < best.0 {
                best = (score, offset.min(visible_count));
            }
        }
    }
    best.1
}

fn seed_mtext_state(state: &mut MTextEditorState, m: &MText) {
    state.attachment = m.attachment_point;
    state.line_spacing = m.line_spacing_factor as f32;
    state.rect_width = m.rectangle_width.max(0.0);
    state.rect_height = m.rectangle_height.unwrap_or(0.0).max(0.0).to_string();
    state.mask = m.background_fill_flags & 0x02 != 0;
    state.annotative = m.is_annotative;
    state.column_type = m.column_data.column_type;
    state.column_count = crate::entities::text_support::clamp_mtext_column_count(
        m.column_data.column_count,
    )
    .to_string();
    state.column_auto_height = m.column_data.auto_height;
    state.column_flow_reversed = m.column_data.flow_reversed;
    state.column_width = m.column_data.width.max(0.0).to_string();
    state.column_gutter = m.column_data.gutter.max(0.0).to_string();
    if !m.style.trim().is_empty() {
        state.style = m.style.clone();
    }
    state.original = Some(m.clone());
}

impl super::OpenCADStudio {
    /// Open the in-place editor for a new (`handle = None`) or existing MText.
    /// Open the rich MText editor for a new or existing MText / MultiLeader.
    /// The committed slot is chosen by the edited entity's type.
    pub(super) fn open_mtext_editor(
        &mut self,
        pos: DVec3,
        handle: Option<Handle>,
        initial: &str,
        height: f64,
        template: Option<MText>,
    ) {
        if handle.is_some_and(|h| self.tabs[self.active_tab].scene.is_layer_locked(h)) {
            return;
        }
        let mut state = MTextEditorState::new(pos, initial, height, handle);
        state.owner_tab = self.tabs[self.active_tab].id;
        // Seed attachment / line-spacing / box width from the entity being edited.
        if let Some(h) = handle {
            match self.tabs[self.active_tab].scene.document.get_entity(h) {
                Some(EntityType::MText(m)) => {
                    seed_mtext_state(&mut state, m);
                    // A height the drawing already stores is a defined height.
                    state.height_defined = m.rectangle_height.is_some_and(|h| h > 0.0);
                }
                Some(EntityType::MultiLeader(ml)) => {
                    state.line_spacing = ml.context.line_spacing_factor as f32;
                    if ml.context.text_width > 0.0 {
                        state.rect_width = ml.context.text_width;
                    }
                }
                _ => {}
            }
            if let Some((host_template, host_fields)) =
                codec::fields::host_fields(&self.tabs[self.active_tab].scene.document, h)
            {
                let fields = host_fields.iter().map(EditorField::from_host).collect();
                if let Err(e) = state.load_fields(&host_template, fields) {
                    self.command_line.push_error(&e);
                    return;
                }
            }
        } else if let Some(m) = template {
            seed_mtext_state(&mut state, &m);
        } else {
            // New MText inherits the document's current text style (STYLE),
            // not the "Standard" default. See #92.
            let cur_style = self.tabs[self.active_tab]
                .scene
                .document
                .header
                .current_text_style_name
                .clone();
            if !cur_style.trim().is_empty() {
                state.style = cur_style;
            }
        }
        self.mtext_editor = Some(state);
        self.rebuild_mtext_preview();
        // The editor draws the text where the entity sits, so the entity's own
        // drawing is hidden for as long as the editor is open.
        self.mtext_set_edited_hidden(true);
        // Place the caret at the end so typing works without a click first.
        let end = self.mtext_vis_count();
        if let Some(ed) = self.mtext_editor.as_mut() {
            ed.caret = end;
            ed.sel = Some((end, end));
            ed.sel_anchor = end;
        }
    }

    /// Re-tessellate the current editor text into the editor's OWN preview
    /// strokes (stored on the state, drawn in the dedicated preview area —
    /// never on the drawing canvas).
    pub(super) fn rebuild_mtext_preview(&mut self) {
        let i = self.active_tab;
        let Some(mut cache) = self
            .mtext_editor
            .as_mut()
            .map(|ed| std::mem::take(&mut ed.layout_cache))
        else {
            return;
        };
        let Some(ed) = self.mtext_editor.as_ref() else {
            return;
        };
        let mut mt = ed.build_mtext();
        // A trailing empty paragraph (a fresh line after Enter) is dropped by the
        // layout's parser, so it emits no caret box there and the caret would be
        // invisible on that line. Inject a space into the PREVIEW value only
        // (never committed) so the layout lays the line out and the caret gets a
        // box on it. Keyed off the current content — `ed.doc` is only re-synced
        // further down in this function, so it is still stale here.
        if content_has_trailing_break(&ed.content.text()) {
            match mt.value.rfind('}') {
                Some(pos) => mt.value.insert(pos, ' '),
                None => mt.value.push(' '),
            }
        }
        // Lay the preview out at the origin, not at the entity's real insertion.
        // The panel fits the strokes to its own box and never places them on the
        // drawing, so world position is irrelevant here — and a UTM-scale
        // insertion cast to f32 (glyph boxes) or split high/low (strokes, whose
        // low half this 2-D canvas drops) garbles every glyph through
        // catastrophic cancellation. Insertion is a pure translation, so zeroing
        // it keeps the layout's shape, wrapping and alignment identical.
        mt.insertion_point = Vector3::new(0.0, 0.0, 0.0);
        let entity = EntityType::MText(mt.clone());
        let anno = 1.0;
        let bg = self.tabs[i].scene.bg_color;
        let (wires, boxes) = crate::entities::text_support::with_mtext_layout_cache(&mut cache, || {
            let wires: Vec<WireModel> = tessellate::tessellate(
                &self.tabs[i].scene.document,
                ed.editing.unwrap_or(Handle::new(1)),
                &entity,
                false,
                [0.92, 0.92, 0.92, 1.0],
                0.0,
                [0.0; 8],
                1.0,
                anno,
                None,
                None,
                bg,
                // Editor preview draws on a 2D canvas with no SDF shader — force the
                // glyph outline strokes so the text is visible (#308).
                true,
            );
            // Per-character boxes share the preview wires' absolute coordinate frame.
            let boxes = crate::entities::mtext::glyph_boxes(&mt, &self.tabs[i].scene.document);
            (wires, boxes)
        });
        if let Some(ed) = self.mtext_editor.as_mut() {
            ed.layout_cache = cache;
            ed.preview_wires = wires;
            ed.glyph_boxes = boxes;
            // Re-sync the structured doc from the (authoritative) content — the
            // single sync point, since every edit path ends in a rebuild.
            // `parse_mtext` drops a trailing empty paragraph, so restore it when
            // the content ends in a hard break, else Enter at the end would lose
            // the new line.
            let raw = ed.content.text();
            let mut d = parse_mtext(&raw, true);
            if content_has_trailing_break(&raw) {
                d.paragraphs.push(MTextParagraph::new());
            }
            ed.doc = d;
        }
    }

    /// Hide (or show again) the entity being edited. The in-place editor draws
    /// that text itself, so the drawing's copy must not show underneath it. The
    /// hide uses the scene's preview-hide set, which the base render honours.
    pub(super) fn mtext_set_edited_hidden(&mut self, hidden: bool) {
        let i = self.active_tab;
        let Some(handle) = self.mtext_editor.as_ref().and_then(|ed| ed.editing) else {
            return;
        };
        let scene = &mut self.tabs[i].scene;
        if hidden {
            scene.preview_hidden.insert(handle);
        } else {
            scene.preview_hidden.remove(&handle);
        }
        scene.bump_entities(&[(handle, crate::scene::ChangeKind::Modified)]);
    }

    /// Splice text around the preview selection (visible-char range) in the
    /// raw value. `case` optionally transforms the selected slice. Returns
    /// true when a preview selection was present and applied.
    pub(super) fn mtext_undo(&mut self) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            if let Some(previous) = ed.undo.pop() {
                ed.redo.push(ed.content.text());
                ed.content = text_editor::Content::with_text(&previous);
                ed.caret = previous.chars().count();
                ed.sel = Some((ed.caret, ed.caret));
                ed.sel_anchor = ed.caret;
            }
        }
        self.rebuild_mtext_preview();
    }

    pub(super) fn mtext_redo(&mut self) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            if let Some(next) = ed.redo.pop() {
                ed.undo.push(ed.content.text());
                ed.content = text_editor::Content::with_text(&next);
                ed.caret = next.chars().count();
                ed.sel = Some((ed.caret, ed.caret));
                ed.sel_anchor = ed.caret;
            }
        }
        self.rebuild_mtext_preview();
    }

    pub(super) fn mtext_apply_span_number(&mut self, field: &'static str, value: String) {
        let number = parse_typed_length(&value).filter(|number| match field {
            "height" => *number > 0.0,
            "oblique" => (-85.0..=85.0).contains(number),
            "width" => *number > 0.0,
            "tracking" => number.is_finite(),
            _ => false,
        });
        let Some(number) = number else {
            // Refused: the field keeps the last accepted value and nothing changes.
            self.command_line.push_error(
                crate::tf!(
                    "MTEXT: {field} does not accept \"{value}\".",
                    field = field,
                    value = value
                )
                .as_ref(),
            );
            return;
        };
        // The field keeps the accepted number itself, so every reader parses it back.
        let text = number.to_string();
        let has_selection = self
            .mtext_editor
            .as_ref()
            .and_then(|editor| editor.sel)
            .is_some_and(|(start, end)| start < end);
        if let Some(ed) = self.mtext_editor.as_mut() {
            if has_selection {
                let (start, end) = ed.sel.unwrap();
                ed.record_undo();
                let para0 = doc_para0(&ed.doc);
                let mut cells = doc_to_cells(&ed.doc, &ed.fields);
                let end = end.min(cells.len());
                for cell in &mut cells[start.min(end)..end] {
                    if let Cell::Char(_, props) | Cell::Stack { props, .. } | Cell::Field { props, .. } = cell {
                        match field {
                            "height" => props.height = Some(MTextScalar::Absolute(number)),
                            "oblique" => props.oblique_angle = (number != 0.0).then_some(number),
                            "width" => props.width_factor = (number != 1.0).then_some(number),
                            "tracking" => props.tracking = (number != 0.0).then_some(number),
                            _ => {}
                        }
                    }
                }
                ed.content = text_editor::Content::with_text(
                    &cells_to_doc(&para0, &cells).to_mtext_string(),
                );
                ed.sel = Some((start, end));
                ed.caret = end;
            } else {
                match field {
                    "height" => ed.height = text,
                    "oblique" => ed.oblique = text,
                    "width" => ed.width = text,
                    "tracking" => ed.char_space = text,
                    _ => {}
                }
            }
        }
        self.rebuild_mtext_preview();
    }

    pub(super) fn mtext_apply_paragraph_number(&mut self, field: ParaNumber, value: String) {
        let Some(number) = parse_typed_length(&value).filter(|number| number.is_finite()) else {
            self.command_line.push_error(
                crate::tf!(
                    "MTEXT: paragraph value does not accept \"{value}\".",
                    value = value
                )
                .as_ref(),
            );
            return;
        };
        let text = number.to_string();
        if let Some(ed) = self.mtext_editor.as_mut() {
            ed.record_undo();
            match field {
                ParaNumber::FirstIndent => ed.paragraph_first_indent = text,
                ParaNumber::LeftIndent => ed.paragraph_left_indent = text,
                ParaNumber::RightIndent => ed.paragraph_right_indent = text,
                ParaNumber::SpaceBefore => ed.paragraph_space_before = text,
                ParaNumber::SpaceAfter => ed.paragraph_space_after = text,
            }
            let para0 = doc_para0(&ed.doc);
            let cells = doc_to_cells(&ed.doc, &ed.fields);
            let (start, end) = ed
                .sel
                .filter(|(start, end)| start < end)
                .unwrap_or((ed.caret, ed.caret));
            let paragraph_of = |index: usize| {
                cells
                    .iter()
                    .take(index.min(cells.len()))
                    .filter(|cell| matches!(cell, Cell::Break(..)))
                    .count()
            };
            let first = paragraph_of(start);
            let last = paragraph_of(end.saturating_sub((end > start) as usize));
            let mut doc = cells_to_doc(&para0, &cells);
            for paragraph in doc
                .paragraphs
                .iter_mut()
                .skip(first)
                .take(last.saturating_sub(first) + 1)
            {
                let optional = (number != 0.0).then_some(number);
                match field {
                    ParaNumber::FirstIndent => paragraph.properties.first_line_indent = optional,
                    ParaNumber::LeftIndent => paragraph.properties.left_margin = optional,
                    ParaNumber::RightIndent => paragraph.properties.right_margin = optional,
                    ParaNumber::SpaceBefore => paragraph.properties.spacing_before = optional,
                    ParaNumber::SpaceAfter => paragraph.properties.spacing_after = optional,
                }
            }
            ed.content = text_editor::Content::with_text(&doc.to_mtext_string());
        }
        self.rebuild_mtext_preview();
    }

    /// Apply a Bullets and Numbering menu choice to the paragraphs the selection touches
    /// (the caret's paragraph without a selection).
    pub(super) fn mtext_apply_list(&mut self, choice: crate::app::mtext_lists::ListChoice) {
        use crate::app::mtext_lists::{self, ListChoice};
        if let Some(ed) = self.mtext_editor.as_mut() {
            ed.list_menu_open = false;
            if choice != ListChoice::Off && !ed.list_allowed {
                return;
            }
            ed.record_undo();
            let mut para0 = doc_para0(&ed.doc);
            let mut cells = doc_to_cells(&ed.doc, &ed.fields);
            let (a, b) = ed
                .sel
                .filter(|(a, b)| a < b)
                .unwrap_or((ed.caret, ed.caret));
            let first = mtext_lists::paragraph_at(&cells, a);
            let last = mtext_lists::paragraph_at(&cells, b.saturating_sub(1).max(a));
            let indent = mtext_lists::list_indent(ed.height_value());
            let caret = ed.caret.min(cells.len());
            let caret = mtext_lists::apply(&mut para0, &mut cells, caret, first, last, choice, indent);
            ed.content =
                text_editor::Content::with_text(&cells_to_doc(&para0, &cells).to_mtext_string());
            ed.caret = caret;
            ed.sel = Some((caret, caret));
            ed.sel_anchor = caret;
            ed.caret_blink_on = true;
        }
        self.rebuild_mtext_preview();
    }

    pub(super) fn mtext_stack_selection(&mut self) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            let Some((start, end)) = ed.sel.filter(|(start, end)| start < end) else {
                return;
            };
            let para0 = doc_para0(&ed.doc);
            let mut cells = doc_to_cells(&ed.doc, &ed.fields);
            // Clamp both ends: a selection that starts past the text has nothing to stack.
            let end = end.min(cells.len());
            let start = start.min(end);
            if start >= end {
                return;
            }
            // A stack is one run of text: it cannot hold or replace a paragraph break.
            if cells[start..end].iter().any(|cell| matches!(cell, Cell::Break(..))) {
                self.command_line.push_error(
                    crate::t!("A stack cannot cross a paragraph break.").as_ref(),
                );
                return;
            }
            let plain = cells_to_doc(&ParagraphProperties::default(), &cells[start..end])
                .to_plain_text();
            let Some((split, separator)) = plain
                .char_indices()
                .find(|(_, ch)| matches!(ch, '/' | '#' | '^'))
            else {
                return;
            };
            let separator_len = separator.len_utf8();
            let data = StackingData {
                numerator: plain[..split].to_string(),
                denominator: plain[split + separator_len..].to_string(),
                stacking_type: StackingType::from_char(separator),
            };
            if data.numerator.is_empty() || data.denominator.is_empty() {
                return;
            }
            let props = cells[start..end]
                .iter()
                .find_map(|cell| match cell {
                    Cell::Char(_, props) | Cell::Stack { props, .. } | Cell::Field { props, .. } => {
                        Some(props.clone())
                    }
                    Cell::Break(..) => None,
                })
                .unwrap_or_default();
            ed.record_undo();
            let replacement = flatten_stack(&data)
                .chars()
                .enumerate()
                .map(|(index, _)| Cell::Stack {
                    data: data.clone(),
                    props: props.clone(),
                    head: index == 0,
                })
                .collect::<Vec<_>>();
            let replacement_len = replacement.len();
            cells.splice(start..end, replacement);
            let new_end = start + replacement_len;
            ed.content = text_editor::Content::with_text(
                &cells_to_doc(&para0, &cells).to_mtext_string(),
            );
            ed.sel = Some((start, new_end));
            ed.caret = new_end;
            ed.sel_anchor = start;
        }
        self.rebuild_mtext_preview();
    }

    pub(super) fn mtext_clear_formatting(&mut self) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            let para0 = doc_para0(&ed.doc);
            let mut cells = doc_to_cells(&ed.doc, &ed.fields);
            let (start, end) = ed
                .sel
                .filter(|(start, end)| start < end)
                .unwrap_or((0, cells.len()));
            let end = end.min(cells.len());
            ed.record_undo();
            for cell in &mut cells[start.min(end)..end] {
                if let Cell::Char(_, props) | Cell::Stack { props, .. } = cell {
                    *props = SpanProperties::default();
                }
            }
            ed.content = text_editor::Content::with_text(
                &cells_to_doc(&para0, &cells).to_mtext_string(),
            );
            ed.sel = Some((start, end));
            ed.caret = end;
        }
        self.rebuild_mtext_preview();
    }

    pub(super) fn mtext_find_next(&mut self) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            let needle: Vec<char> = ed.find_text.chars().collect();
            if needle.is_empty() {
                return;
            }
            let cells = doc_to_cells(&ed.doc, &ed.fields);
            let chars: Vec<Option<char>> = cells
                .iter()
                .map(|cell| match cell {
                    Cell::Char(ch, _) | Cell::Field { ch, .. } => Some(*ch),
                    Cell::Break(..) => Some('\n'),
                    Cell::Stack { .. } => None,
                })
                .collect();
            if needle.len() > chars.len() {
                return;
            }
            let start = ed.caret.min(chars.len());
            let last_start = chars.len() - needle.len();
            let found = (start..=last_start)
                .chain(0..start.min(last_start + 1))
                .find(|index| {
                    chars[*index..*index + needle.len()]
                        .iter()
                        .zip(&needle)
                        .all(|(actual, expected)| actual == &Some(*expected))
                });
            if let Some(found) = found {
                ed.sel_anchor = found;
                ed.sel = Some((found, found + needle.len()));
                ed.caret = found + needle.len();
                ed.caret_blink_on = true;
            }
        }
    }

    pub(super) fn mtext_replace_next(&mut self) {
        let replacement = self
            .mtext_editor
            .as_ref()
            .map(|editor| editor.replace_text.clone())
            .unwrap_or_default();
        let matches = self.mtext_editor.as_ref().is_some_and(|editor| {
            let Some((start, end)) = editor.sel.filter(|(start, end)| start < end) else {
                return false;
            };
            let cells = doc_to_cells(&editor.doc, &editor.fields);
            cells_to_doc(
                &ParagraphProperties::default(),
                &cells[start.min(cells.len())..end.min(cells.len())],
            )
            .to_plain_text()
                == editor.find_text
        });
        if matches {
            self.mtext_type(&replacement);
        }
        self.mtext_find_next();
    }

    pub(super) fn mtext_replace_all(&mut self) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            let needle: Vec<char> = ed.find_text.chars().collect();
            if needle.is_empty() {
                return;
            }
            let para0 = doc_para0(&ed.doc);
            let mut cells = doc_to_cells(&ed.doc, &ed.fields);
            let replacement = ed.replace_text.clone();
            let mut matches = Vec::new();
            let mut index = 0usize;
            while index + needle.len() <= cells.len() {
                let found = cells[index..index + needle.len()]
                    .iter()
                    .zip(&needle)
                    .all(|(cell, expected)| matches!(cell, Cell::Char(actual, _) if actual == expected));
                if found {
                    matches.push(index);
                    index += needle.len();
                } else {
                    index += 1;
                }
            }
            if matches.is_empty() {
                return;
            }
            ed.record_undo();
            for start in matches.into_iter().rev() {
                let props = insert_props(&cells, start);
                let paragraph = para_props_at(&para0, &cells, start);
                let replacement_cells = str_to_cells(&replacement, &props, &paragraph);
                cells.splice(start..start + needle.len(), replacement_cells);
            }
            ed.content = text_editor::Content::with_text(
                &cells_to_doc(&para0, &cells).to_mtext_string(),
            );
            ed.caret = cells.len();
            ed.sel = Some((ed.caret, ed.caret));
            ed.sel_anchor = ed.caret;
        }
        self.rebuild_mtext_preview();
    }

    /// Match, in two presses: with a selection, the first press takes its character
    /// formatting as the source; the next press with a selection gives that
    /// formatting to the selection. Each press with no selection does nothing.
    pub(super) fn mtext_match(&mut self) {
        let Some(ed) = self.mtext_editor.as_mut() else { return };
        let Some((a, b)) = ed.sel.filter(|&(a, b)| a < b) else { return };
        let para0 = doc_para0(&ed.doc);
        let mut cells = doc_to_cells(&ed.doc, &ed.fields);
        let b = b.min(cells.len());
        if a >= b {
            return;
        }
        match ed.match_source.take() {
            None => {
                ed.match_source = cells[a..b].iter().find_map(|cell| match cell {
                    Cell::Char(_, props) | Cell::Stack { props, .. } | Cell::Field { props, .. } => {
                        Some(props.clone())
                    }
                    Cell::Break(..) => None,
                });
            }
            Some(source) => {
                ed.record_undo();
                for cell in &mut cells[a..b] {
                    if let Cell::Char(_, props) | Cell::Stack { props, .. } | Cell::Field { props, .. } = cell {
                        *props = source.clone();
                    }
                }
                ed.content = text_editor::Content::with_text(
                    &cells_to_doc(&para0, &cells).to_mtext_string(),
                );
                ed.sel = Some((a, b));
                ed.caret = b;
                ed.caret_blink_on = true;
            }
        }
        self.rebuild_mtext_preview();
    }

    /// Toggle a character format over the preview selection, on the structured
    /// span properties. The stroke-font renderer has no true bold, so Bold
    /// switches the run to the heavier "Gothic" face; Italic applies a 15°
    /// oblique; underline / overline / strike flip the stroke flags; case
    /// rewrites the glyphs. All are true ON/OFF toggles.
    pub(super) fn mtext_apply_fmt(&mut self, kind: MTextFmt) {
        // Does every span-carrying cell in the range satisfy `get`?
        fn all_have(cells: &[Cell], get: impl Fn(&SpanProperties) -> bool) -> bool {
            cells.iter().all(|c| match c {
                Cell::Char(_, p) | Cell::Stack { props: p, .. } | Cell::Field { props: p, .. } => get(p),
                Cell::Break(..) => true,
            })
        }
        // Apply `f` to every span-carrying cell's properties in the range.
        fn each(cells: &mut [Cell], mut f: impl FnMut(&mut SpanProperties)) {
            for c in cells {
                match c {
                    Cell::Char(_, p) | Cell::Stack { props: p, .. } | Cell::Field { props: p, .. } => f(p),
                    Cell::Break(..) => {}
                }
            }
        }
        // The effective font name to stamp on bold runs. `to_mtext_string` drops
        // a font code whose name is empty, which would lose the bold flag on the
        // round-trip; stamping the resolved style (or global) font keeps bold AND
        // renders the same font, just with the wider bold pen.
        let bold_font: String = if matches!(kind, MTextFmt::Bold) {
            let doc = &self.tabs[self.active_tab].scene.document;
            self.mtext_editor
                .as_ref()
                .map(|ed| {
                    if !ed.font.trim().is_empty() {
                        ed.font.clone()
                    } else {
                        crate::entities::text_support::resolve_text_style(&ed.style, doc)
                            .font_name
                    }
                })
                .unwrap_or_default()
        } else {
            String::new()
        };
        if let Some(ed) = self.mtext_editor.as_mut() {
            let Some((a, b)) = ed.sel.filter(|&(a, b)| a < b) else {
                return;
            };
            let para0 = doc_para0(&ed.doc);
            let mut cells = doc_to_cells(&ed.doc, &ed.fields);
            let b = b.min(cells.len());
            if a >= b {
                return;
            }
            ed.record_undo();
            match kind {
                MTextFmt::Underline => {
                    let on = !all_have(&cells[a..b], |p| p.underline());
                    each(&mut cells[a..b], |p| p.set_underline(on));
                }
                MTextFmt::Overline => {
                    let on = !all_have(&cells[a..b], |p| p.overline());
                    each(&mut cells[a..b], |p| p.set_overline(on));
                }
                MTextFmt::Strike => {
                    let on = !all_have(&cells[a..b], |p| p.strikethrough());
                    each(&mut cells[a..b], |p| p.set_strikethrough(on));
                }
                MTextFmt::Italic => {
                    // Italic is the editor's canonical 15° oblique. An imported
                    // run may instead carry the font italic flag (`\f…|i1;`);
                    // recognise that as italic too, and clear it on toggle so
                    // the one canonical form is the oblique — otherwise an
                    // imported italic run could never be switched off.
                    let on = !all_have(&cells[a..b], |p| {
                        p.oblique_angle == Some(15.0)
                            || p.font.as_ref().is_some_and(|f| f.italic)
                    });
                    each(&mut cells[a..b], |p| {
                        p.oblique_angle = on.then_some(15.0);
                        if let Some(f) = p.font.as_mut() {
                            f.italic = false;
                        }
                    });
                }
                MTextFmt::Bold => {
                    // Real bold: set the font's bold flag (the SDF renderer bakes
                    // a wider pen), keeping the run's font name + italic.
                    let on = !all_have(&cells[a..b], |p| {
                        p.font.as_ref().is_some_and(|f| f.bold)
                    });
                    each(&mut cells[a..b], |p| {
                        let (name, italic) = p
                            .font
                            .as_ref()
                            .map(|f| (f.name.clone(), f.italic))
                            .unwrap_or_default();
                        // Bold needs a non-empty name to serialize; stamp the
                        // effective font when the run had none.
                        let name = if name.trim().is_empty() {
                            bold_font.clone()
                        } else {
                            name
                        };
                        p.font = if on {
                            Some(MTextFont::with_flags(name, true, italic))
                        } else if !italic && (name.is_empty() || name == bold_font) {
                            None // bold was the only reason for the font override
                        } else {
                            Some(MTextFont::with_flags(name, false, italic))
                        };
                    });
                }
                MTextFmt::Uppercase | MTextFmt::Lowercase => {
                    let up = kind == MTextFmt::Uppercase;
                    for c in &mut cells[a..b] {
                        if let Cell::Char(ch, _) = c {
                            let mapped = if up {
                                ch.to_uppercase().next()
                            } else {
                                ch.to_lowercase().next()
                            };
                            *ch = mapped.unwrap_or(*ch);
                        }
                    }
                }
            }
            ed.content =
                text_editor::Content::with_text(&cells_to_doc(&para0, &cells).to_mtext_string());
            ed.sel = Some((a, b));
            ed.caret = b;
            ed.caret_blink_on = true;
        }
        self.rebuild_mtext_preview();
    }

    /// Set the alignment of every paragraph the selection (or caret) touches.
    pub(super) fn mtext_apply_align(&mut self, align: ParaAlign) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            ed.record_undo();
            let para0 = doc_para0(&ed.doc);
            let cells = doc_to_cells(&ed.doc, &ed.fields);
            let (a, b) = ed
                .sel
                .filter(|&(a, b)| a < b)
                .unwrap_or((ed.caret, ed.caret));
            let a = a.min(cells.len());
            let b = b.min(cells.len());
            let want = Some(match align {
                ParaAlign::Left => MTextParagraphAlignment::Left,
                ParaAlign::Center => MTextParagraphAlignment::Center,
                ParaAlign::Right => MTextParagraphAlignment::Right,
                ParaAlign::Justify => MTextParagraphAlignment::Justified,
            });
            // Paragraph index of a cell = number of breaks before it.
            let para_of =
                |idx: usize| cells.iter().take(idx).filter(|c| matches!(c, Cell::Break(..))).count();
            let last_cell = if b > a { b - 1 } else { a };
            let first = para_of(a);
            let last = para_of(last_cell);
            let mut doc = cells_to_doc(&para0, &cells);
            let end = last.min(doc.paragraphs.len().saturating_sub(1));
            for p in first..=end {
                doc.paragraphs[p].properties.alignment = want;
            }
            ed.content = text_editor::Content::with_text(&doc.to_mtext_string());
            ed.caret_blink_on = true;
        }
        self.rebuild_mtext_preview();
    }

    // ── Caret editing directly on the preview ───────────────────────────────

    /// Insert text (or replace the current selection) at the preview caret.
    pub(super) fn mtext_type(&mut self, s: &str) {
        // MTEXT stores a hard line break as the `\P` code. A literal newline —
        // from Enter or a multi-line paste — is not a break to the layout (only
        // the caret logic honours it), so the preview would stay on one line.
        // Normalise every literal newline to `\P` so it breaks and the saved
        // value stays standard (#308).
        let normalized;
        let s: &str = if s.contains(['\n', '\r']) {
            normalized = s
                .replace("\r\n", "\\P")
                .replace('\n', "\\P")
                .replace('\r', "\\P");
            &normalized
        } else {
            s
        };
        if let Some(ed) = self.mtext_editor.as_mut() {
            ed.record_undo();
            // Edit the structured document as a flat cell list, then serialize
            // it back into the raw content the preview/commit still read.
            let mut para0 = doc_para0(&ed.doc);
            let mut cells = doc_to_cells(&ed.doc, &ed.fields);
            let count = cells.len();
            let mut caret = match ed.sel {
                Some((a, b)) if a < b && b <= count => cells_delete_range(&mut cells, a, b),
                _ => ed.caret.min(count),
            };
            caret = clamp_insert(&cells, caret);
            // Lists first: a Tab or Space after an auto marker makes an item, and Enter on
            // an empty item ends its list. Otherwise the text goes in as typed, and Enter
            // in an item starts the next one.
            let indent = crate::app::mtext_lists::list_indent(ed.height_value());
            let auto = ed.list_allowed && ed.list_auto;
            if let Some(next) =
                crate::app::mtext_lists::type_in_list(&mut para0, &mut cells, caret, s, indent, auto)
            {
                caret = next;
            } else {
                let props = crate::app::mtext_lists::typed_props_after_marker(&cells, caret)
                    .unwrap_or_else(|| insert_props(&cells, caret));
                let para_props = para_props_at(&para0, &cells, caret);
                let ins = str_to_cells(s, &props, &para_props);
                let added = ins.len();
                cells.splice(caret..caret, ins);
                caret += added;
                if s == "\\P" {
                    caret = crate::app::mtext_lists::continue_after_break(&mut cells, caret);
                }
            }
            ed.content =
                text_editor::Content::with_text(&cells_to_doc(&para0, &cells).to_mtext_string());
            ed.caret = caret;
            ed.sel = Some((caret, caret));
            ed.sel_anchor = caret;
            ed.caret_blink_on = true;
        }
        self.rebuild_mtext_preview();
    }

    /// Delete the selection, or the visible character before the caret.
    pub(super) fn mtext_backspace(&mut self) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            ed.record_undo();
            let para0 = doc_para0(&ed.doc);
            let mut cells = doc_to_cells(&ed.doc, &ed.fields);
            let count = cells.len();
            let caret = match ed.sel {
                Some((a, b)) if a < b && b <= count => cells_delete_range(&mut cells, a, b),
                _ if ed.caret > 0 && ed.caret <= count => {
                    cells_delete_range(&mut cells, ed.caret - 1, ed.caret)
                }
                _ => ed.caret.min(count),
            };
            let caret = crate::app::mtext_lists::renumber(&mut cells, caret);
            ed.content =
                text_editor::Content::with_text(&cells_to_doc(&para0, &cells).to_mtext_string());
            ed.caret = caret;
            ed.sel = Some((caret, caret));
            ed.sel_anchor = caret;
            ed.caret_blink_on = true;
        }
        self.rebuild_mtext_preview();
    }

    /// Delete the selection, or the visible character at the caret.
    pub(super) fn mtext_delete(&mut self) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            ed.record_undo();
            let para0 = doc_para0(&ed.doc);
            let mut cells = doc_to_cells(&ed.doc, &ed.fields);
            let count = cells.len();
            let caret = match ed.sel {
                Some((a, b)) if a < b && b <= count => cells_delete_range(&mut cells, a, b),
                _ if ed.caret < count => {
                    cells_delete_range(&mut cells, ed.caret, ed.caret + 1)
                }
                _ => ed.caret.min(count),
            };
            let caret = crate::app::mtext_lists::renumber(&mut cells, caret);
            ed.content =
                text_editor::Content::with_text(&cells_to_doc(&para0, &cells).to_mtext_string());
            ed.caret = caret;
            ed.sel = Some((caret, caret));
            ed.sel_anchor = caret;
            ed.caret_blink_on = true;
        }
        self.rebuild_mtext_preview();
    }

    /// Move the caret horizontally by `delta` visible characters.
    pub(super) fn mtext_caret_move(&mut self, delta: i32, extend_selection: bool) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            let n = doc_to_cells(&ed.doc, &ed.fields).len() as i32;
            let c = if extend_selection {
                (ed.caret as i32 + delta).clamp(0, n) as usize
            } else {
                match ed.sel {
                    Some((start, end)) if start < end && delta < 0 => start.min(n as usize),
                    Some((start, end)) if start < end && delta > 0 => end.min(n as usize),
                    _ => (ed.caret as i32 + delta).clamp(0, n) as usize,
                }
            };
            let c = snap_caret(ed, c, delta);
            ed.caret = c;
            if extend_selection {
                ed.sel = Some((ed.sel_anchor.min(c), ed.sel_anchor.max(c)));
            } else {
                ed.sel = Some((c, c));
                ed.sel_anchor = c;
            }
            ed.caret_blink_on = true;
        }
    }

    /// Move the caret to the visually adjacent text line while preserving its
    /// horizontal position as closely as the laid-out glyph boxes allow.
    pub(super) fn mtext_caret_move_vertical(
        &mut self,
        direction: i8,
        extend_selection: bool,
    ) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            let visible_count = doc_to_cells(&ed.doc, &ed.fields).len();
            let caret = vertical_caret_target(
                &ed.glyph_boxes,
                ed.caret,
                visible_count,
                direction,
            );
            ed.caret = caret;
            if extend_selection {
                ed.sel = Some((ed.sel_anchor.min(caret), ed.sel_anchor.max(caret)));
            } else {
                ed.sel = Some((caret, caret));
                ed.sel_anchor = caret;
            }
            ed.caret_blink_on = true;
        }
    }

    /// The text offset under the viewport point `p` while the editor is open, or
    /// `None` when `p` is outside its box (or no editor is open).
    pub(super) fn mtext_text_offset_at(&self, p: iced::Point) -> Option<usize> {
        let ed = self.mtext_editor.as_ref()?;
        let i = self.active_tab;
        let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
        let tile = self.tabs[i].scene.active_model_tile_bounds(vw, vh);
        let camera = self.tabs[i].scene.camera.borrow();
        super::view::overlay::mtext_text_offset_at(ed, &camera, tile, p)
    }

    /// Keys the open in-place editor takes from the shortcut route: Ctrl+Enter
    /// commits; Home / End (with Ctrl for the whole text, Shift to extend) move
    /// the caret. `None` for every other key, which keeps its normal meaning.
    pub(in crate::app) fn mtext_editor_key(
        &mut self,
        key: &str,
    ) -> Option<iced::Task<crate::app::Message>> {
        let shift = key.split('+').any(|part| part == "SHIFT");
        let ctrl = key.split('+').any(|part| part == "CTRL");
        match key.rsplit('+').next()? {
            "ENTER" if ctrl && !shift => Some(self.update(crate::app::Message::MTextOk)),
            // Tab inserts a tab character; Ctrl+Shift+Space a non-breaking space.
            "TAB" if !ctrl && !shift => {
                self.mtext_type("\t");
                Some(iced::Task::none())
            }
            "SPACE" if ctrl && shift => {
                self.mtext_type("\u{a0}");
                Some(iced::Task::none())
            }
            "F" if ctrl && !shift => {
                let at = self.mtext_editor.as_ref().map_or(0, |ed| ed.caret);
                self.mtext_field_command(crate::ui::popup::context_menu::MTextFieldCmd::Insert, at);
                Some(iced::Task::none())
            }
            base @ ("HOME" | "END") => {
                let end = base == "END";
                if ctrl {
                    self.mtext_caret_text_edge(end, shift);
                } else {
                    self.mtext_caret_line_edge(end, shift);
                }
                Some(iced::Task::none())
            }
            _ => None,
        }
    }

    /// A click on the ruler adds a left tab stop, `position` drawing units along the
    /// paragraph the caret is in. A stop already at that position is kept once.
    pub(super) fn mtext_add_tab_stop(&mut self, position: f64) {
        let Some(ed) = self.mtext_editor.as_mut() else { return };
        if !position.is_finite() || position < 0.0 {
            return;
        }
        let para0 = doc_para0(&ed.doc);
        let cells = doc_to_cells(&ed.doc, &ed.fields);
        let index = cells
            .iter()
            .take(ed.caret.min(cells.len()))
            .filter(|c| matches!(c, Cell::Break(..)))
            .count();
        let mut doc = cells_to_doc(&para0, &cells);
        let Some(paragraph) = doc.paragraphs.get_mut(index) else { return };
        let stops = &mut paragraph.properties.tab_stops;
        // A stop already there changes nothing, so it records no undo step.
        if stops.iter().any(|s| (s.position() - position).abs() < 1e-9) {
            return;
        }
        stops.push(codec::entities::mtext_format::TabStop::Left(position));
        stops.sort_by(|a, b| a.position().total_cmp(&b.position()));
        ed.record_undo();
        ed.content = text_editor::Content::with_text(&doc.to_mtext_string());
        self.rebuild_mtext_preview();
    }

    /// Ctrl+Left / Ctrl+Right: the caret moves to the next word boundary.
    pub(super) fn mtext_caret_word(&mut self, forward: bool, extend_selection: bool) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            let cells = doc_to_cells(&ed.doc, &ed.fields);
            let target = word_boundary(&cells, ed.caret, forward);
            place_caret(ed, target, extend_selection);
        }
    }

    /// Home / End: the caret moves to the start or end of its visual line, as
    /// laid out (a wrapped line counts as a line of its own).
    pub(super) fn mtext_caret_line_edge(&mut self, end: bool, extend_selection: bool) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            let (start, stop) = visual_line_range(&ed.glyph_boxes, ed.caret);
            place_caret(ed, if end { stop } else { start }, extend_selection);
        }
    }

    /// Ctrl+Home / Ctrl+End: the caret moves to the start or end of the text.
    pub(super) fn mtext_caret_text_edge(&mut self, end: bool, extend_selection: bool) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            let n = doc_to_cells(&ed.doc, &ed.fields).len();
            place_caret(ed, if end { n } else { 0 }, extend_selection);
        }
    }

    /// Visible-character count of the current text.
    pub(super) fn mtext_vis_count(&self) -> usize {
        self.mtext_editor
            .as_ref()
            .map(|ed| doc_to_cells(&ed.doc, &ed.fields).len())
            .unwrap_or(0)
    }

    /// Select the whole editor text (Ctrl+A / triple-click).
    pub(super) fn mtext_select_all(&mut self) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            let n = doc_to_cells(&ed.doc, &ed.fields).len();
            ed.sel_anchor = 0;
            ed.sel = Some((0, n));
            ed.caret = n;
            ed.caret_blink_on = true;
        }
    }

    /// Apply a font choice: to the current selection (per-run) when there is
    /// one, otherwise to the whole text via the global font. `font` is a family
    /// name or `"[Style default]"`.
    pub(super) fn mtext_apply_font(&mut self, font: &str) {
        let default = font == "[Style default]";
        // Effective name to stamp — never empty (so bold/italic survive
        // serialization): the picked font, or the resolved style font.
        let name: String = if default {
            let doc = &self.tabs[self.active_tab].scene.document;
            self.mtext_editor
                .as_ref()
                .map(|ed| {
                    crate::entities::text_support::resolve_text_style(&ed.style, doc).font_name
                })
                .unwrap_or_default()
        } else {
            font.to_string()
        };
        let has_sel = self
            .mtext_editor
            .as_ref()
            .and_then(|e| e.sel)
            .is_some_and(|(a, b)| a < b);
        if has_sel {
            if let Some(ed) = self.mtext_editor.as_mut() {
                let (a, b) = ed.sel.unwrap();
                let para0 = doc_para0(&ed.doc);
                let mut cells = doc_to_cells(&ed.doc, &ed.fields);
                let b = b.min(cells.len());
                if a < b {
                    ed.record_undo();
                    for c in &mut cells[a..b] {
                        if let Cell::Char(_, p) | Cell::Stack { props: p, .. } = c {
                            let (bold, italic) = p
                                .font
                                .as_ref()
                                .map(|f| (f.bold, f.italic))
                                .unwrap_or_default();
                            p.font = if default && !bold && !italic {
                                None // reset to inherit the style font
                            } else {
                                Some(MTextFont::with_flags(name.clone(), bold, italic))
                            };
                        }
                    }
                    ed.content = text_editor::Content::with_text(
                        &cells_to_doc(&para0, &cells).to_mtext_string(),
                    );
                    ed.sel = Some((a, b));
                    ed.caret = b;
                    ed.caret_blink_on = true;
                }
            }
        } else if let Some(ed) = self.mtext_editor.as_mut() {
            // No selection: the global font applies to the whole text.
            ed.font = if default { String::new() } else { font.to_string() };
        }
        self.rebuild_mtext_preview();
    }

    /// Apply a colour from the shared Properties-style picker: to the selection
    /// (per-run) when there is one, else the whole text via the global colour.
    /// Closes the picker popup.
    pub(super) fn mtext_apply_color(&mut self, color: codec::types::Color) {
        use codec::types::Color as C;
        let (mcolor, rgb): (Option<MTextColor>, Option<(u8, u8, u8)>) = match color {
            C::Index(i) => (Some(MTextColor::Index(i as u16)), None),
            C::Rgb { r, g, b } => (None, Some((r, g, b))),
            _ => (None, None), // ByLayer / ByBlock → inherit
        };
        let has_sel = self
            .mtext_editor
            .as_ref()
            .and_then(|e| e.sel)
            .is_some_and(|(a, b)| a < b);
        if has_sel {
            if let Some(ed) = self.mtext_editor.as_mut() {
                let (a, b) = ed.sel.unwrap();
                let para0 = doc_para0(&ed.doc);
                let mut cells = doc_to_cells(&ed.doc, &ed.fields);
                let b = b.min(cells.len());
                if a < b {
                    ed.record_undo();
                    for c in &mut cells[a..b] {
                        if let Cell::Char(_, p) | Cell::Stack { props: p, .. } = c {
                            p.color = mcolor.clone();
                            p.color_rgb = rgb;
                        }
                    }
                    ed.content = text_editor::Content::with_text(
                        &cells_to_doc(&para0, &cells).to_mtext_string(),
                    );
                    ed.sel = Some((a, b));
                    ed.caret = b;
                    ed.caret_blink_on = true;
                }
            }
        } else if let Some(ed) = self.mtext_editor.as_mut() {
            // No selection: the colour becomes the global colour of the whole text.
            match color {
                C::Index(i) => {
                    ed.color_aci = i as u16;
                    ed.color_rgb = None;
                }
                C::Rgb { r, g, b } => {
                    ed.color_aci = 256;
                    ed.color_rgb = Some((r, g, b));
                }
                _ => {
                    ed.color_aci = 256;
                    ed.color_rgb = None;
                }
            }
        }
        if let Some(ed) = self.mtext_editor.as_mut() {
            ed.color_picker_open = false;
        }
        self.rebuild_mtext_preview();
    }

    /// Select the word at visible offset `off` (double-click).
    pub(super) fn mtext_select_word(&mut self, off: usize) {
        if let Some(ed) = self.mtext_editor.as_mut() {
            let cells = doc_to_cells(&ed.doc, &ed.fields);
            let (a, b) = word_range(&cells, off);
            ed.sel_anchor = a;
            ed.sel = Some((a, b));
            ed.caret = b;
            ed.caret_blink_on = true;
        }
    }

    /// The currently selected text as plain text (for Ctrl+C), or `None` when
    /// the selection is empty.
    #[cfg(test)]
    pub(super) fn mtext_selected_text(&self) -> Option<String> {
        self.mtext_clip_selection().map(|clip| clip.plain)
    }

    /// Commit the editor — create a new MText or update the edited one. The editor
    /// writes only into the drawing it was opened in, so a commit made while another
    /// drawing is active is refused and nothing changes.
    pub(super) fn mtext_commit(&mut self) -> bool {
        if !self.mtext_owner_is_active() {
            self.refuse_mtext_in_other_drawing();
            return false;
        }
        let i = self.active_tab;
        if let Some(Err(e)) = self.mtext_editor.as_ref().map(|ed| ed.field_parts()) {
            self.command_line.push_error(&e);
            return false;
        }
        let Some(ed) = self.mtext_editor.take() else { return false };
        self.mtext_release_hidden(ed.editing, i);
        if self.command_mtext_input {
            self.pending_command_editor_text = Some(ed.build_mtext().value);
            self.command_mtext_input = false;
            self.refresh_properties();
            return true;
        }
        let body_empty = ed.content.text().trim().is_empty();
        let mut mt = ed.build_mtext();
        // Checked above: the same editor text gives the same parts.
        let parts = ed.field_parts().unwrap_or_default();
        let annotative = mt.is_annotative
            || ed.editing.is_none()
            && crate::scene::annotative::text_style_is_annotative(
                &self.tabs[i].scene.document,
                &mt.style,
            );
        if annotative {
            mt.is_annotative = true;
        }
        if body_empty {
            // Empty content: a new entity is dropped; an edited one is left as it was,
            // and the command line says why. The annotation a LEADER just made is the
            // exception: it is erased, so no empty MText stays behind.
            match (ed.created_by_leader, ed.editing) {
                (Some(leader), Some(text)) => self.drop_empty_leader_text(leader, text, i),
                (None, Some(_)) => self.command_line.push_error(
                    crate::t!("The text is empty, so nothing was changed.").as_ref(),
                ),
                (_, None) => {}
            }
            self.refresh_properties();
            return false;
        }
        if let Some(h) = ed.editing {
            if self.tabs[i].scene.is_layer_locked(h) {
                self.refresh_properties();
                return false;
            }
        }
        self.write_mtext_back(mt, ed.editing, &parts.1, parts.2, annotative);
        self.refresh_properties();
        true
    }

    /// The one write-back Commit and Apply share. An edited entity takes the new
    /// value and settings in place; with no entity yet, a new MText is placed. The
    /// caller has checked the layer lock. Returns the handle written, `None` when the
    /// drawing refused a new entity.
    fn write_mtext_back(
        &mut self,
        mut mt: MText,
        editing: Option<Handle>,
        template: &str,
        children: Vec<codec::fields::NewField>,
        annotative: bool,
    ) -> Option<Handle> {
        let i = self.active_tab;
        if let Some(h) = editing {
            self.push_undo_snapshot(i, "MTEXT");
            match self.tabs[i].scene.document.get_entity_mut(h) {
                Some(EntityType::MText(t)) => {
                    t.value = mt.value;
                    t.height = mt.height;
                    t.style = mt.style;
                    t.attachment_point = mt.attachment_point;
                    t.line_spacing_factor = mt.line_spacing_factor;
                    t.rectangle_width = mt.rectangle_width;
                    t.rectangle_height = mt.rectangle_height;
                    t.column_data = mt.column_data;
                    t.background_fill_flags = mt.background_fill_flags;
                }
                Some(EntityType::MultiLeader(ml)) => {
                    ml.context.text_string = mt.value;
                    ml.context.text_height = mt.height;
                    ml.context.line_spacing_factor = mt.line_spacing_factor;
                    if mt.rectangle_width > 0.0 {
                        ml.context.text_width = mt.rectangle_width;
                    }
                }
                _ => {}
            }
            if matches!(self.tabs[i].scene.document.get_entity(h), Some(EntityType::MText(_))) {
                super::mtext_fields::attach(&mut self.tabs[i].scene.document, h, template, children);
                // Keep the displayed annotation context in sync.
                crate::scene::annotative::set_entity_annotative(
                    &mut self.tabs[i].scene.document,
                    h,
                    annotative,
                );
                if annotative {
                    if let Some(scale) = self.tabs[i].scene.current_annotation_scale_handle() {
                        crate::scene::annotative::create_annotation_context(
                            &mut self.tabs[i].scene.document,
                            h,
                            scale,
                        );
                    }
                }
            }
            if matches!(
                self.tabs[i].scene.document.get_entity(h),
                Some(EntityType::MText(_) | EntityType::MultiLeader(_))
            ) {
                self.tabs[i]
                    .scene
                    .sync_displayed_annotation_context(h);
            }
            self.tabs[i]
                .scene
                .bump_entities(&[(h, crate::scene::ChangeKind::Modified)]);
            self.tabs[i].dirty = true;
            Some(h)
        } else {
            let plane = if self.tabs[i].editing_model_space() {
                self.tabs[i].ucs_xform().working_plane()
            } else {
                crate::command::WorkingPlane::default()
            };
            let position = plane.to_local(glam::DVec3::new(
                mt.insertion_point.x,
                mt.insertion_point.y,
                mt.insertion_point.z,
            ));
            mt.insertion_point = codec::types::Vector3::new(
                position.x,
                position.y,
                position.z,
            );
            self.push_undo_snapshot(i, "MTEXT");
            let handle = self.commit_entity_handle(plane.place_entity(EntityType::MText(mt)));
            if let Some(h) = handle {
                super::mtext_fields::attach(&mut self.tabs[i].scene.document, h, template, children);
            }
            self.tabs[i].dirty = true;
            if annotative {
                let scale = self.tabs[i].scene.current_annotation_scale_handle();
                if let (Some(handle), Some(scale)) = (handle, scale) {
                    crate::scene::annotative::create_annotation_context(
                        &mut self.tabs[i].scene.document,
                        handle,
                        scale,
                    );
                }
            }
            handle
        }
    }

    /// Apply the buffer to the drawing but keep the editor open — the
    /// style-manager model, where **Apply** commits and the dialog stays up
    /// (closing is the ✕). A brand-new MText is created on the first apply and
    /// then updated in place on later applies, so repeated Apply never leaves
    /// duplicate entities behind.
    pub(super) fn mtext_apply(&mut self) {
        if !self.mtext_owner_is_active() {
            self.refuse_mtext_in_other_drawing();
            return;
        }
        if self.command_mtext_input {
            self.rebuild_mtext_preview();
            return;
        }
        let i = self.active_tab;
        let (mut mt, editing, body_empty) = match self.mtext_editor.as_ref() {
            Some(ed) => (
                ed.build_mtext(),
                ed.editing,
                ed.content.text().trim().is_empty(),
            ),
            None => return,
        };
        let parts = match self.mtext_editor.as_ref().map(|ed| ed.field_parts()) {
            Some(Ok(parts)) => parts,
            Some(Err(e)) => {
                self.command_line.push_error(&e);
                return;
            }
            None => return,
        };
        let annotative = mt.is_annotative
            || editing.is_none()
            && crate::scene::annotative::text_style_is_annotative(
                &self.tabs[i].scene.document,
                &mt.style,
            );
        if annotative {
            mt.is_annotative = true;
        }
        if body_empty {
            if editing.is_some() {
                self.command_line.push_error(
                    crate::t!("The text is empty, so nothing was changed.").as_ref(),
                );
            }
            return;
        }
        if editing.is_some_and(|h| self.tabs[i].scene.is_layer_locked(h)) {
            return;
        }
        let written = self.write_mtext_back(mt, editing, &parts.1, parts.2, annotative);
        if editing.is_none() {
            // Bind the editor to the fresh entity so the next Apply updates it,
            // and hide that entity: the editor keeps drawing the text in place.
            if let (Some(h), Some(ed)) = (written, self.mtext_editor.as_mut()) {
                ed.editing = Some(h);
                if let Some(EntityType::MText(mtext)) =
                    self.tabs[i].scene.document.get_entity(h)
                {
                    ed.original = Some(mtext.clone());
                }
            }
            self.mtext_set_edited_hidden(true);
        }
        self.refresh_properties();
    }

    /// Discard the editor without changing the drawing.
    pub(crate) fn mtext_cancel(&mut self) {
        // The editor's hidden copy and any LEADER annotation live in its own drawing,
        // which is not necessarily the active one. A drawing that has closed has none.
        let owner = self.mtext_editor.as_ref().and_then(|ed| {
            Some((self.owner_tab_index(ed.owner_tab)?, ed.editing, ed.created_by_leader))
        });
        if let Some((i, editing, leader)) = owner {
            self.mtext_release_hidden(editing, i);
            // A LEADER's annotation that is still empty in the drawing is erased rather
            // than left as an orphan; text an earlier Apply wrote stays.
            if let (Some(leader), Some(text)) = (leader, editing) {
                let empty = matches!(
                    self.tabs[i].scene.document.get_entity(text),
                    Some(EntityType::MText(m)) if m.value.trim().is_empty()
                );
                if empty {
                    self.drop_empty_leader_text(leader, text, i);
                }
            }
        }
        self.mtext_editor = None;
        self.command_mtext_input = false;
        self.pending_command_editor_text = None;
    }

    /// Erase the empty MText a LEADER made for its annotation and unlink it from the
    /// leader, in one undo step. The leader stays, without an annotation, as the
    /// None option leaves it. `i` is the drawing both entities are in.
    fn drop_empty_leader_text(&mut self, leader: Handle, text: Handle, i: usize) {
        self.push_undo_snapshot(i, "LEADER");
        if let Some(EntityType::Leader(l)) = self.tabs[i].scene.document.get_entity_mut(leader) {
            l.annotation_handle = Handle::NULL;
        }
        self.tabs[i].scene.erase_entities(&[text]);
        self.tabs[i].scene.sync_displayed_annotation_context(leader);
        self.tabs[i]
            .scene
            .bump_entities(&[(leader, crate::scene::ChangeKind::Modified)]);
        self.tabs[i].dirty = true;
    }

    /// Show the entity an editor was drawing in place once that editor closes,
    /// and refresh its drawing. Commit and cancel both end here.
    fn mtext_release_hidden(&mut self, editing: Option<Handle>, i: usize) {
        if let Some(handle) = editing {
            let scene = &mut self.tabs[i].scene;
            scene.preview_hidden.remove(&handle);
            scene.bump_entities(&[(handle, crate::scene::ChangeKind::Modified)]);
        }
    }

    /// The index of the open drawing tab whose id is `owner`, if it is still open.
    pub(super) fn owner_tab_index(&self, owner: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == owner)
    }

    /// Whether no MText editor is open, or the open one was opened in the active drawing.
    fn mtext_owner_is_active(&self) -> bool {
        self.mtext_editor
            .as_ref()
            .is_none_or(|ed| self.tabs[self.active_tab].id == ed.owner_tab)
    }

    fn refuse_mtext_in_other_drawing(&mut self) {
        self.command_line.push_error(
            crate::t!("This text was typed in another drawing. Switch back to that drawing to finish it.")
                .as_ref(),
        );
    }

    /// Park the MTEXT prompt a dimension or attdef M option opened, because its drawing
    /// is being left. The text typed so far is kept with the drawing. Returns `false`
    /// when no such prompt is open, so the caller can cancel an ordinary editor instead.
    pub(super) fn park_command_mtext(&mut self) -> bool {
        if !self.command_mtext_input {
            return false;
        }
        self.command_mtext_input = false;
        self.pending_command_editor_text = None;
        let Some(editor) = self.mtext_editor.take() else {
            return false;
        };
        let owner_tab = editor.owner_tab;
        self.prune_parked_command_mtext();
        self.parked_command_mtext.retain(|p| p.owner_tab != owner_tab);
        self.parked_command_mtext.push(ParkedCommandMText {
            owner_tab,
            editor: Box::new(editor),
        });
        true
    }

    /// Bring back the MTEXT prompt parked in the drawing at tab index `idx`, now that
    /// the drawing is shown again. The prompt is dropped when its command has gone.
    pub(super) fn restore_parked_command_mtext(&mut self, idx: usize) {
        self.prune_parked_command_mtext();
        let Some(owner_tab) = self.tabs.get(idx).map(|t| t.id) else {
            return;
        };
        if self.mtext_editor.is_some() {
            return;
        }
        let Some(pos) = self
            .parked_command_mtext
            .iter()
            .position(|p| p.owner_tab == owner_tab)
        else {
            return;
        };
        let parked = self.parked_command_mtext.remove(pos);
        if self.tabs[idx].suspended_cmd.is_none() {
            return;
        }
        self.mtext_editor = Some(*parked.editor);
        self.command_mtext_input = true;
    }

    /// Forget parked prompts whose drawing has closed.
    pub(super) fn prune_parked_command_mtext(&mut self) {
        let open: Vec<u64> = self.tabs.iter().map(|t| t.id).collect();
        self.parked_command_mtext.retain(|p| open.contains(&p.owner_tab));
    }
}

#[cfg(test)]
mod cell_tests {
    use super::*;

    fn rt(s: &str) -> String {
        let doc = parse_mtext(s, true);
        cells_to_doc(&doc_para0(&doc), &doc_to_cells(&doc, &[])).to_mtext_string()
    }
    fn paras(s: &str) -> Vec<String> {
        parse_mtext(s, true)
            .paragraphs
            .iter()
            .map(|p| p.spans.iter().map(|sp| sp.text.clone()).collect())
            .collect()
    }
    fn cells_of(s: &str) -> Vec<Cell> {
        doc_to_cells(&parse_mtext(s, true), &[])
    }

    #[test]
    fn roundtrip_idempotent() {
        for s in ["hello", "a b c", "one\\Ptwo", "a\\Pb\\Pc", "trailing\\P", "a  b", "\\S1/2;"] {
            let once = rt(s);
            let twice = rt(&once);
            assert_eq!(once, twice, "not idempotent for {s:?}: {once:?} vs {twice:?}");
        }
    }

    #[test]
    fn cell_count_matches_plain() {
        assert_eq!(cells_of("ab\\Pcd").len(), 5); // a b Break c d
        // parse_mtext drops the trailing empty paragraph; the app restores it in
        // rebuild() (raw.ends_with("\\P")), so this pure-parse count is 2.
        assert_eq!(cells_of("ab\\P").len(), 2);
    }

    #[test]
    fn trailing_break_survives_doc_roundtrip() {
        // A trailing Break must round-trip at the DOC level (the level the ops
        // work at) even though to_mtext_string+parse would drop it.
        let cells = vec![
            Cell::Char('a', SpanProperties::default()),
            Cell::Char('b', SpanProperties::default()),
            Cell::Break(ParagraphProperties::default(), false),
        ];
        let back = doc_to_cells(&cells_to_doc(&ParagraphProperties::default(), &cells), &[]);
        assert_eq!(back, cells);
        // Typing after the trailing break lands on the new (empty) paragraph.
        let mut c2 = cells.clone();
        c2.splice(3..3, str_to_cells("x", &SpanProperties::default(), &ParagraphProperties::default()));
        assert_eq!(
            paras(&cells_to_doc(&ParagraphProperties::default(), &c2).to_mtext_string()),
            vec!["ab", "x"]
        );
    }

    #[test]
    fn insert_break_splits_paragraph() {
        let mut cells = cells_of("abcd");
        cells.splice(2..2, str_to_cells("\\P", &SpanProperties::default(), &ParagraphProperties::default()));
        assert_eq!(paras(&cells_to_doc(&ParagraphProperties::default(), &cells).to_mtext_string()), vec!["ab", "cd"]);
    }

    #[test]
    fn backspace_break_merges_paragraphs() {
        let mut cells = cells_of("ab\\Pcd"); // [a,b,Break,c,d]
        let caret = cells_delete_range(&mut cells, 2, 3); // delete the Break slot
        assert_eq!(caret, 2);
        assert_eq!(paras(&cells_to_doc(&ParagraphProperties::default(), &cells).to_mtext_string()), vec!["abcd"]);
    }

    #[test]
    fn delete_range_across_paragraphs() {
        let mut cells = cells_of("abc\\Pdef"); // [a,b,c,Break,d,e,f]
        cells_delete_range(&mut cells, 1, 5); // b c Break d
        assert_eq!(paras(&cells_to_doc(&ParagraphProperties::default(), &cells).to_mtext_string()), vec!["aef"]);
    }

    #[test]
    fn stacking_is_atomic() {
        let cells = cells_of("\\S1/2;");
        assert_eq!(cells.len(), 3);
        assert!(matches!(cells[0], Cell::Stack { head: true, .. }));
        assert!(cells[1].is_run_cont() && cells[2].is_run_cont());
        let mut c2 = cells.clone();
        let start = cells_delete_range(&mut c2, 1, 2); // interior delete widens to whole run
        assert_eq!(start, 0);
        assert!(c2.is_empty());
    }

    fn centred_para(text: &str) -> MTextParagraph {
        let mut p = MTextParagraph::new();
        p.properties.alignment = Some(MTextParagraphAlignment::Center);
        p.spans.push(MTextSpan::plain(text));
        p
    }

    #[test]
    fn paragraph_props_survive_edit() {
        // Two paragraphs, the 2nd centre-aligned; round-trip through the cell
        // model (as every edit does) must keep the alignment.
        let mut doc = MTextDocument::new();
        doc.paragraphs.clear();
        let mut p0 = MTextParagraph::new();
        p0.spans.push(MTextSpan::plain("ab"));
        doc.paragraphs.push(p0);
        doc.paragraphs.push(centred_para("cd"));
        let cells = doc_to_cells(&doc, &[]);
        let back = cells_to_doc(&doc_para0(&doc), &cells);
        assert_eq!(
            back.paragraphs[1].properties.alignment,
            Some(MTextParagraphAlignment::Center),
            "alignment must survive the cell round-trip"
        );

        // A newly inserted break clones the current paragraph's alignment.
        let mut doc2 = MTextDocument::new();
        doc2.paragraphs.clear();
        doc2.paragraphs.push(centred_para("abc"));
        let p0 = doc_para0(&doc2);
        let mut cells2 = doc_to_cells(&doc2, &[]);
        let pp = para_props_at(&p0, &cells2, 2);
        cells2.splice(2..2, str_to_cells("\\P", &SpanProperties::default(), &pp));
        let out = cells_to_doc(&p0, &cells2);
        assert_eq!(out.paragraphs.len(), 2);
        assert_eq!(
            out.paragraphs[0].properties.alignment,
            Some(MTextParagraphAlignment::Center)
        );
        assert_eq!(
            out.paragraphs[1].properties.alignment,
            Some(MTextParagraphAlignment::Center),
            "split paragraph inherits alignment"
        );
    }

    #[test]
    fn word_range_selection() {
        let cells = cells_of("hello world"); // h e l l o _ w o r l d
        assert_eq!(word_range(&cells, 2), (0, 5)); // inside "hello"
        assert_eq!(word_range(&cells, 8), (6, 11)); // inside "world"
        assert_eq!(word_range(&cells, 5), (5, 6)); // the space itself
        assert_eq!(word_range(&cells, 11), (6, 11)); // past end → last word
        // Double-click does not cross a paragraph break.
        let c2 = cells_of("ab\\Pcd"); // a b Break c d
        assert_eq!(word_range(&c2, 0), (0, 2)); // "ab"
        assert_eq!(word_range(&c2, 2), (2, 3)); // the break alone
        assert_eq!(word_range(&c2, 3), (3, 5)); // "cd"
    }

    // Per-selection colour/font must survive the doc → to_mtext_string → parse
    // round-trip so the renderer actually sees them.
    #[test]
    fn per_run_color_and_font_persist() {
        use codec::entities::mtext_format::{MTextColor, MTextFont};
        let mut p = SpanProperties::default();
        p.color = Some(MTextColor::Index(1)); // red
        p.font = Some(MTextFont::with_flags("Arial".to_string(), true, false)); // bold Arial
        let cells = vec![Cell::Char('X', p)];
        let s = cells_to_doc(&ParagraphProperties::default(), &cells).to_mtext_string();
        let back = parse_mtext(&s, true);
        let sp = &back.paragraphs[0].spans[0];
        assert_eq!(sp.properties.color, Some(MTextColor::Index(1)));
        let f = sp.properties.font.as_ref().unwrap();
        assert_eq!(f.name, "Arial");
        assert!(f.bold);
    }

    // The global toolbar defaults fold onto the text as real span properties
    // (replacing the old hand-built `\f;\C;…` prefix), and survive serialization.
    #[test]
    fn global_defaults_fold_into_spans() {
        let mut ed = MTextEditorState::new(DVec3::ZERO, "hello world", 2.5, None);
        ed.font = "Arial".to_string();
        ed.color_aci = 1; // red
        ed.oblique = "15".to_string();
        ed.width = "2".to_string();
        let doc = parse_mtext(&ed.folded_value(), true);
        assert_eq!(doc.to_plain_text(), "hello world");
        let p = &doc.paragraphs[0].spans[0].properties;
        assert_eq!(p.font.as_ref().map(|f| f.name.as_str()), Some("Arial"));
        assert_eq!(p.color, Some(MTextColor::Index(1)));
        assert_eq!(p.oblique_angle, Some(15.0));
        assert_eq!(p.width_factor, Some(2.0));
    }

    #[test]
    fn trailing_break_detection() {
        assert!(content_has_trailing_break("{ab\\P}")); // braced (to_mtext_string form)
        assert!(content_has_trailing_break("ab\\P")); // unbraced
        assert!(!content_has_trailing_break("{a\\Pb}")); // break in the middle
        assert!(!content_has_trailing_break("ab"));
        assert!(!content_has_trailing_break("{x\\\\P}")); // escaped literal backslash + P
    }

    #[test]
    fn enter_at_end_survives_rebuild() {
        // Type "ab", Enter at end -> cells [a, b, Break].
        let cells = vec![
            Cell::Char('a', SpanProperties::default()),
            Cell::Char('b', SpanProperties::default()),
            Cell::Break(ParagraphProperties::default(), false),
        ];
        let raw = cells_to_doc(&ParagraphProperties::default(), &cells).to_mtext_string();
        // rebuild() re-parses + restores the trailing empty paragraph.
        let mut d = parse_mtext(&raw, true);
        if content_has_trailing_break(&raw) {
            d.paragraphs.push(MTextParagraph::new());
        }
        assert_eq!(doc_to_cells(&d, &[]).len(), 3, "trailing break must survive rebuild");
    }
}

#[cfg(test)]
mod numeric_field_tests {
    use crate::app::{Message, OpenCADStudio};
    use glam::DVec3;

    fn open_editor() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.open_mtext_editor(DVec3::ZERO, None, "Note", 2.5, None);
        assert!(app.mtext_editor.is_some(), "the MText editor opens");
        app
    }

    // A height typed with a decimal comma is the height the text takes, as
    // it is everywhere else a length is typed.
    #[test]
    fn decimal_comma_height_is_the_height_the_text_takes() {
        let mut app = open_editor();
        let _ = app.update(Message::MTextHeight("0,5".into()));
        let built = app.mtext_editor.as_ref().unwrap().build_mtext();
        assert!((built.height - 0.5).abs() < 1e-12, "height {}", built.height);
    }

    // A field that is not a number is refused with a message; the editor
    // keeps the last valid value instead of quietly using a default.
    #[test]
    fn non_numeric_height_is_refused_with_a_message() {
        let mut app = open_editor();
        app.command_line.last_error = None;
        let _ = app.update(Message::MTextHeight("abc".into()));
        assert!(app.command_line.last_error.is_some(), "the refusal is reported");
        let editor = app.mtext_editor.as_ref().unwrap();
        assert_eq!(editor.height, "2.5", "the field keeps its last valid height");
        assert!((editor.build_mtext().height - 2.5).abs() < 1e-9);
    }

    #[test]
    fn non_numeric_width_is_refused_with_a_message() {
        let mut app = open_editor();
        app.command_line.last_error = None;
        let _ = app.update(Message::MTextWidth("wide".into()));
        assert!(app.command_line.last_error.is_some(), "the refusal is reported");
        assert_eq!(app.mtext_editor.as_ref().unwrap().width, "1");
    }

    #[test]
    fn decimal_comma_width_is_the_width_the_text_takes() {
        let mut app = open_editor();
        let _ = app.update(Message::MTextWidth("0,5".into()));
        let value = app.mtext_editor.as_ref().unwrap().build_mtext().value;
        assert!(value.contains(r"\W0.5;"), "width factor 0.5 in {value:?}");
    }
}

#[cfg(test)]
mod inplace_tests {
    use crate::app::{Message, OpenCADStudio};
    use codec::entities::mtext_format::parse_mtext;
    use codec::{EntityType, Handle, MText};
    use glam::DVec3;

    fn app_with_editor(initial: &str) -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.open_mtext_editor(DVec3::ZERO, None, initial, 2.5, None);
        assert!(app.mtext_editor.is_some(), "the in-place editor opens");
        app
    }

    fn assert_editor_layout_matches_fresh(app: &mut OpenCADStudio) {
        let i = app.active_tab;
        let ed = app.mtext_editor.as_mut().unwrap();
        let mut text = ed.build_mtext();
        text.insertion_point = codec::types::Vector3::new(0.0, 0.0, 0.0);
        for boxes in [false, true] {
            let cached =
                crate::entities::text_support::with_mtext_layout_cache(&mut ed.layout_cache, || {
                    crate::entities::mtext::layout_for_test(&text, &app.tabs[i].scene.document, boxes)
                });
            let fresh =
                crate::entities::mtext::layout_for_test(&text, &app.tabs[i].scene.document, boxes);
            assert_eq!(cached.line_widths, fresh.line_widths);
            assert_eq!(cached.line_count, fresh.line_count);
            assert_eq!(cached.line_height, fresh.line_height);
            assert_eq!(cached.v_offset, fresh.v_offset);
            assert_eq!(cached.line_baselines, fresh.line_baselines);
            assert_eq!(cached.line_lefts, fresh.line_lefts);
            assert_eq!(cached.stroke_lines, fresh.stroke_lines);
            assert_eq!(cached.local_bounds, fresh.local_bounds);
            assert_eq!(cached.strokes.len(), fresh.strokes.len());
            for (cached, fresh) in cached.strokes.iter().zip(&fresh.strokes) {
                assert_eq!(cached.strokes, fresh.strokes);
                assert_eq!(cached.origin, fresh.origin);
                assert_eq!(cached.color, fresh.color);
                assert_eq!(cached.fill_tris, fresh.fill_tris);
                assert_eq!(format!("{:?}", cached.run), format!("{:?}", fresh.run));
                assert_eq!(format!("{:?}", cached.plane), format!("{:?}", fresh.plane));
            }
            assert_eq!(cached.glyph_boxes.len(), fresh.glyph_boxes.len());
            for (cached, fresh) in cached.glyph_boxes.iter().zip(&fresh.glyph_boxes) {
                assert_eq!(
                    (
                        cached.vis,
                        cached.xmin,
                        cached.xmax,
                        cached.ymin,
                        cached.ymax,
                        cached.is_rtl,
                        cached.local
                    ),
                    (
                        fresh.vis,
                        fresh.xmin,
                        fresh.xmax,
                        fresh.ymin,
                        fresh.ymax,
                        fresh.is_rtl,
                        fresh.local
                    )
                );
            }
        }
    }

    #[test]
    fn a_keystroke_lays_out_one_paragraph_and_matches_fresh_layout_after_edits() {
        let mut app = app_with_editor("one\\Ptwo\\Pthree");
        {
            let ed = app.mtext_editor.as_mut().unwrap();
            ed.rect_width = ed.height_value();
            // Three characters and a paragraph break precede "two"; offset 5
            // lies after its first character, so typing changes only paragraph 2.
            ed.caret = 5;
            ed.sel = Some((5, 5));
            ed.sel_anchor = 5;
        }
        app.rebuild_mtext_preview();
        crate::entities::text_support::take_paragraph_layout_count();
        type_text(&mut app, "X");
        assert_eq!(
            crate::entities::text_support::take_paragraph_layout_count(),
            1
        );
        assert_editor_layout_matches_fresh(&mut app);
        for text in [" wide words", " more", " text"] {
            type_text(&mut app, text);
            assert_editor_layout_matches_fresh(&mut app);
        }
    }

    /// Type through the same messages the keyboard produces: printable glyphs
    /// as typed text, Enter as the Enter shortcut.
    fn type_text(app: &mut OpenCADStudio, text: &str) {
        for ch in text.chars() {
            if ch == '\n' {
                let _ = app.update(Message::ShortcutPressed("ENTER".into()));
            } else {
                let _ = app.update(Message::CommandAppendChar(ch.to_string()));
            }
        }
    }

    /// Paragraph texts of the editor's current value.
    fn paragraphs(app: &OpenCADStudio) -> Vec<String> {
        let value = app.mtext_editor.as_ref().unwrap().build_mtext().value;
        parse_mtext(&value, true)
            .paragraphs
            .iter()
            .map(|p| p.spans.iter().map(|s| s.text.clone()).collect())
            .collect()
    }

    fn add_mtext(app: &mut OpenCADStudio, value: &str, width: f64) -> Handle {
        let mut m = MText::default();
        m.value = value.to_string();
        m.height = 2.5;
        m.rectangle_width = width;
        m.insertion_point = codec::types::Vector3::new(10.0, 20.0, 0.0);
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(EntityType::MText(m))
    }

    fn mtext_of(app: &OpenCADStudio, h: Handle) -> MText {
        match app.tabs[app.active_tab].scene.document.get_entity(h) {
            Some(EntityType::MText(m)) => m.clone(),
            other => panic!("expected an MText, got {other:?}"),
        }
    }

    fn entity_count(app: &mut OpenCADStudio) -> u64 {
        app.automation_op(r#"{"op":"entities"}"#)["total"].as_u64().unwrap()
    }

    // The caret and the click come from the laid-out glyph cells: a caret sits on
    // a cell edge, a click on a cell's left half lands before it, and neighbouring
    // cells abut.
    #[test]
    fn caret_and_click_use_the_laid_out_glyph_cells() {
        use super::{caret_local, offset_at_local};
        let app = app_with_editor("Hello");
        let ed = app.mtext_editor.as_ref().unwrap();
        let boxes = &ed.glyph_boxes;
        assert_eq!(boxes.len(), 5, "one measured cell per visible character");
        for (k, item) in boxes.iter().enumerate() {
            let [l, b, r, t] = item.local;
            let (x, cb, ct) = caret_local(boxes, k).expect("caret");
            assert_eq!(x, l, "caret {k} sits on the left edge of glyph {k}");
            assert_eq!((cb, ct), (b, t), "caret {k} is as tall as the glyph line");
            let mid_y = (b + t) * 0.5;
            let inside = (r - l) * 0.2;
            assert_eq!(offset_at_local(boxes, l + inside, mid_y), k, "left half of {k} is before it");
            assert_eq!(offset_at_local(boxes, r - inside, mid_y), k + 1, "right half of {k} is after it");
        }
        let (x_end, _, _) = caret_local(boxes, 5).expect("caret at the end");
        assert_eq!(x_end, boxes[4].local[2], "the end caret sits on the last glyph's far edge");
        for k in 1..boxes.len() {
            let prev_right = boxes[k - 1].local[2];
            let next_left = boxes[k].local[0];
            assert!(
                (prev_right - next_left).abs() < 1e-3,
                "glyphs {} and {k} abut: {prev_right} vs {next_left}",
                k - 1
            );
        }
    }

    // Typing, Enter and Backspace edit the structured text as the keys say.
    #[test]
    fn keyboard_sequence_builds_the_expected_text() {
        let mut app = app_with_editor("");
        type_text(&mut app, "AB\nCDE");
        let _ = app.update(Message::ShortcutPressed("BACKSPACE".into()));
        assert_eq!(paragraphs(&app), vec!["AB".to_string(), "CD".to_string()]);
        type_text(&mut app, " x");
        assert_eq!(paragraphs(&app), vec!["AB".to_string(), "CD x".to_string()]);
    }

    // Selection with the pointer, then Ctrl+X and Ctrl+V through the clipboard
    // owners: the selected text leaves, and pasted text keeps its line breaks.
    #[test]
    fn selection_cut_and_paste_edit_the_text() {
        let mut app = app_with_editor("");
        type_text(&mut app, "hello world");
        let _ = app.update(Message::MTextSelStart(6));
        let _ = app.update(Message::MTextSelTo(11));
        assert_eq!(app.mtext_selected_text().as_deref(), Some("world"));
        let _ = app.update(Message::ShortcutPressed("CTRL+X".into()));
        assert_eq!(paragraphs(&app), vec!["hello ".to_string()], "the selection is cut");
        let _ = app.update(Message::MTextPasteClip(Some("big\nworld".into())));
        assert_eq!(
            paragraphs(&app),
            vec!["hello big".to_string(), "world".to_string()],
            "paste keeps the line break as a paragraph"
        );
    }

    // Ctrl+Left moves by word; Home and End move to the line's ends; Ctrl+Home
    // goes to the start of the text; Shift extends the selection.
    #[test]
    fn word_and_line_keys_move_the_caret() {
        use crate::app::ArrowKey;
        let mut app = app_with_editor("");
        type_text(&mut app, "one two");
        let caret = |app: &OpenCADStudio| app.mtext_editor.as_ref().unwrap().caret;
        assert_eq!(caret(&app), 7);
        let _ = app.update(Message::ArrowKeyPressed {
            direction: ArrowKey::Left,
            shortcut: "CTRL+LEFT".into(),
            extend_selection: false,
        });
        assert_eq!(caret(&app), 4, "Ctrl+Left goes to the start of the word two");
        let _ = app.update(Message::ShortcutPressed("HOME".into()));
        assert_eq!(caret(&app), 0, "Home goes to the line start");
        let _ = app.update(Message::ShortcutPressed("END".into()));
        assert_eq!(caret(&app), 7, "End goes to the line end");
        let _ = app.update(Message::ShortcutPressed("CTRL+HOME".into()));
        assert_eq!(caret(&app), 0, "Ctrl+Home goes to the start of the text");
        let _ = app.update(Message::ShortcutPressed("SHIFT+END".into()));
        assert_eq!(app.mtext_editor.as_ref().unwrap().sel, Some((0, 7)), "Shift+End extends");
    }

    // A second click on the same spot selects the word under the pointer.
    #[test]
    fn double_click_selects_the_word() {
        let mut app = app_with_editor("");
        type_text(&mut app, "alpha beta");
        let _ = app.update(Message::MTextSelStart(8));
        let _ = app.update(Message::MTextSelStart(8));
        assert_eq!(app.mtext_editor.as_ref().unwrap().sel, Some((6, 10)));
    }

    // The width and height grips set the box, and the commit writes exactly that
    // box and the text the last preview showed.
    #[test]
    fn width_and_height_grips_change_the_committed_box() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let h = add_mtext(&mut app, "Hello in place", 10.0);
        let _ = app.begin_text_edit(h);
        let _ = app.update(Message::MTextRectWidth(4.5));
        let _ = app.update(Message::MTextRectHeight(3.0));
        let preview = app.mtext_editor.as_ref().unwrap().build_mtext();
        assert!((preview.rectangle_width - 4.5).abs() < 1e-12);
        assert_eq!(preview.rectangle_height, Some(3.0));
        let _ = app.update(Message::MTextOk);
        assert!(app.mtext_editor.is_none(), "the commit closes the editor");
        let committed = mtext_of(&app, h);
        assert!((committed.rectangle_width - 4.5).abs() < 1e-12, "committed width");
        assert_eq!(committed.rectangle_height, Some(3.0), "committed height");
        assert_eq!(committed.value, preview.value, "commit = last preview");
        assert_eq!(committed.insertion_point.x, 10.0, "insertion point unchanged");
    }

    // Esc discards: the drawing, its history and its dirty flag stay as they were,
    // and the entity is drawn again.
    #[test]
    fn escape_leaves_the_model_and_history_unchanged() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let h = add_mtext(&mut app, "Keep me", 10.0);
        let before = mtext_of(&app, h);
        let undo_before = app.tabs[0].history.undo_stack.len();
        let dirty_before = app.tabs[0].dirty;
        let _ = app.begin_text_edit(h);
        type_text(&mut app, " changed");
        assert!(
            app.tabs[0].scene.preview_hidden.contains(&h),
            "the drawing's own copy is hidden while the editor is open"
        );
        let _ = app.update(Message::CommandEscape);
        assert!(app.mtext_editor.is_none(), "Esc closes the editor");
        assert_eq!(mtext_of(&app, h), before, "the entity is unchanged");
        assert_eq!(app.tabs[0].history.undo_stack.len(), undo_before, "no history step");
        assert_eq!(app.tabs[0].dirty, dirty_before, "the drawing is not dirtied");
        assert!(!app.tabs[0].scene.preview_hidden.contains(&h), "the entity is shown again");
    }

    // One commit is one undo step, and that undo removes the whole new text.
    #[test]
    fn commit_is_one_undo_step() {
        let mut app = app_with_editor("");
        type_text(&mut app, "Note");
        let undo_before = app.tabs[0].history.undo_stack.len();
        let count_before = entity_count(&mut app);
        let _ = app.update(Message::MTextOk);
        assert_eq!(app.tabs[0].history.undo_stack.len(), undo_before + 1, "one undo step");
        assert_eq!(entity_count(&mut app), count_before + 1, "the text is created");
        let _ = app.update(Message::Undo);
        assert_eq!(entity_count(&mut app), count_before, "one undo removes the whole edit");
    }

    // Ctrl+Enter commits the open editor.
    #[test]
    fn ctrl_enter_commits() {
        let mut app = app_with_editor("");
        type_text(&mut app, "done");
        let _ = app.update(Message::ShortcutPressed("CTRL+ENTER".into()));
        assert!(app.mtext_editor.is_none(), "Ctrl+Enter closes the editor");
        assert_eq!(entity_count(&mut app), 1, "and creates the text");
    }

    // A press on the drawing outside the box commits the text.
    #[test]
    fn press_outside_the_box_commits() {
        let mut app = app_with_editor("");
        type_text(&mut app, "outside");
        let _ = app.update(Message::ViewportLeftPress);
        assert!(app.mtext_editor.is_none(), "the press commits");
        assert_eq!(entity_count(&mut app), 1);
    }

    // Typed letters go to the open editor, never to the command line.
    #[test]
    fn typed_letters_do_not_reach_the_command_line() {
        let mut app = app_with_editor("");
        type_text(&mut app, "Qz");
        assert_eq!(app.command_line.input, "", "the command line stays empty");
        assert_eq!(paragraphs(&app), vec!["Qz".to_string()]);
    }

    // A Unicode-injected space is inserted in the editor exactly as Space is.
    #[test]
    fn unicode_space_is_inserted_in_the_mtext_editor() {
        let mut app = app_with_editor("");
        type_text(&mut app, "TYREX");
        let _ = app.update(Message::ShortcutPressed("SPACE".into()));
        type_text(&mut app, "CAD");
        assert_eq!(paragraphs(&app), vec!["TYREX CAD".to_string()]);
    }

    // The same holds for the in-place TEXT field.
    #[test]
    fn unicode_space_is_inserted_in_the_text_field() {
        use crate::app::text_inline::TextEntityField;
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.open_text_inline(DVec3::ZERO, None, "", 1.0, TextEntityField::Text, None);
        let _ = app.update(Message::CommandAppendChar("A".into()));
        let _ = app.update(Message::ShortcutPressed("SPACE".into()));
        let _ = app.update(Message::CommandAppendChar("B".into()));
        assert_eq!(app.text_inline.as_ref().unwrap().value, "A B");
    }

    // A press inside the box (as a control route delivers it, without the editor's
    // canvas) places the caret on the glyph under it; a press outside commits.
    #[test]
    fn press_inside_the_box_places_the_caret_and_outside_commits() {
        use crate::app::view::overlay::mtext_local_to_viewport;
        use iced::Point;
        let mut app = app_with_editor("");
        type_text(&mut app, "abcdef");
        let (vw, vh) = (800.0_f32, 600.0_f32);
        app.tabs[0].scene.selection.borrow_mut().view.vp_size = (vw, vh);
        let tile = app.tabs[0].scene.active_model_tile_bounds(vw, vh);
        let camera = app.tabs[0].scene.camera.borrow().clone();
        let ed = app.mtext_editor.as_ref().unwrap();
        let [l, b, r, t] = ed.glyph_boxes[2].local;
        let on_glyph = mtext_local_to_viewport(ed, &camera, tile, f64::from(l + r) * 0.5, f64::from(b + t) * 0.5)
            .expect("the glyph is on screen");
        let _ = app.update(Message::ViewportMove(on_glyph));
        let _ = app.update(Message::ViewportLeftPress);
        assert!(app.mtext_editor.is_some(), "a press inside the box does not commit");
        assert_eq!(app.mtext_editor.as_ref().unwrap().caret, 2, "the caret lands on glyph 2");

        let _ = app.update(Message::ViewportMove(Point::new(5.0, 5.0)));
        let _ = app.update(Message::ViewportLeftPress);
        assert!(app.mtext_editor.is_none(), "a press outside the box commits");
        assert_eq!(entity_count(&mut app), 1);
    }

    // The corner height is stored, but the frame wraps the content until the
    // height is set: the height grip sets it, and zero makes it automatic again.
    #[test]
    fn the_frame_wraps_the_content_until_the_height_is_set() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let mut template = MText::default();
        template.height = 5.0;
        template.rectangle_width = 60.0;
        template.rectangle_height = Some(40.0);
        app.open_mtext_editor(DVec3::ZERO, None, "Line one\\PLine two", 5.0, Some(template));
        let frame_height = |app: &OpenCADStudio| {
            let f = app.mtext_editor.as_ref().unwrap().frame();
            f.top - f.bottom
        };
        assert!(frame_height(&app) < 20.0, "two 5-unit lines do not fill the 40-unit corner: {}", frame_height(&app));
        assert_eq!(
            app.mtext_editor.as_ref().unwrap().build_mtext().rectangle_height,
            Some(40.0),
            "the corner height is still the stored height"
        );
        let _ = app.update(Message::MTextRectHeight(12.0));
        assert!((frame_height(&app) - 12.0).abs() < 1e-9, "the height grip sets the frame height");
        let _ = app.update(Message::MTextRectHeight(0.0));
        assert!(frame_height(&app) < 20.0, "zero makes the height automatic again");
    }

    // A real click in the model layout arrives as the pane's move, press and
    // release, with the pointer in the pane's own coordinates. Outside the box it
    // commits; inside it places the caret and the editor stays open.
    fn pane_setup(app: &mut OpenCADStudio) -> (usize, iced::Point) {
        let (vw, vh) = (800.0_f32, 600.0_f32);
        app.tabs[0].scene.selection.borrow_mut().view.vp_size = (vw, vh);
        app.tabs[0].scene.sync_tiles_from_panes(vw, vh);
        let idx = app.tabs[0].scene.active_model_tile.get();
        let origin = app.tabs[0].scene.pane_origin_px(idx, vw, vh);
        (idx, origin)
    }

    #[test]
    fn a_pane_click_outside_the_box_commits() {
        use iced::Point;
        let mut app = app_with_editor("");
        type_text(&mut app, "outside");
        let (idx, _) = pane_setup(&mut app);
        let _ = app.update(Message::PaneMove(idx, Point::new(5.0, 5.0)));
        let _ = app.update(Message::PanePress(idx));
        let _ = app.update(Message::PaneRelease(idx));
        assert!(app.mtext_editor.is_none(), "a press outside the box commits the text");
        assert_eq!(entity_count(&mut app), 1, "and creates it");
    }

    #[test]
    fn a_pane_click_inside_the_box_places_the_caret() {
        use crate::app::view::overlay::mtext_local_to_viewport;
        use iced::Point;
        let mut app = app_with_editor("");
        type_text(&mut app, "abcdef");
        let (idx, origin) = pane_setup(&mut app);
        let (vw, vh) = (800.0_f32, 600.0_f32);
        let tile = app.tabs[0].scene.active_model_tile_bounds(vw, vh);
        let camera = app.tabs[0].scene.camera.borrow().clone();
        let ed = app.mtext_editor.as_ref().unwrap();
        let [l, b, r, t] = ed.glyph_boxes[2].local;
        let on_glyph = mtext_local_to_viewport(ed, &camera, tile, f64::from(l + r) * 0.5, f64::from(b + t) * 0.5)
            .expect("the glyph is on screen");
        let local = Point::new(on_glyph.x - origin.x, on_glyph.y - origin.y);
        let _ = app.update(Message::PaneMove(idx, local));
        let _ = app.update(Message::PanePress(idx));
        let _ = app.update(Message::PaneRelease(idx));
        assert!(app.mtext_editor.is_some(), "a press inside the box keeps the editor open");
        assert_eq!(app.mtext_editor.as_ref().unwrap().caret, 2, "and places the caret on glyph 2");
    }

    // The editor takes only its own navigation and commit keys; every other key
    // keeps its meaning (Enter is a line break in the text, not a commit).
    #[test]
    fn only_the_editors_own_keys_are_taken() {
        let mut app = app_with_editor("");
        assert!(app.mtext_editor_key("F5").is_none());
        assert!(app.mtext_editor_key("CTRL+Z").is_none());
        assert!(app.mtext_editor_key("ENTER").is_none(), "Enter is a line break, not a commit");
    }

    // A stack that would cross a paragraph break is refused with a message: the
    // break stays and nothing is stacked.
    #[test]
    fn stacking_across_a_paragraph_break_is_refused() {
        let mut app = app_with_editor("");
        type_text(&mut app, "Total\n12/34");
        app.mtext_select_all();
        let before = app.mtext_editor.as_ref().unwrap().build_mtext().value;
        app.mtext_stack_selection();
        let value = app.mtext_editor.as_ref().unwrap().build_mtext().value;
        assert_eq!(value, before, "nothing is stacked across the break");
        assert_eq!(paragraphs(&app).len(), 2, "both paragraphs remain");
        assert!(app.command_line.last_error.is_some(), "the refusal is reported");
    }

    // Clearing an existing MText and pressing OK says the text is empty and keeps
    // it, rather than ignoring the edit silently.
    #[test]
    fn clearing_an_existing_mtext_says_so_and_keeps_it() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let h = add_mtext(&mut app, "Keep me", 10.0);
        let _ = app.begin_text_edit(h);
        app.mtext_select_all();
        app.mtext_delete();
        let revision = app.command_line.error_revision;
        let _ = app.update(Message::MTextOk);
        assert_ne!(app.command_line.error_revision, revision, "the empty text is reported");
        assert_eq!(mtext_of(&app, h).value, "Keep me", "the text is unchanged");
    }

    // A true colour picked with nothing selected colours the whole text.
    #[test]
    fn a_true_colour_with_no_selection_colours_the_whole_text() {
        let mut app = app_with_editor("");
        type_text(&mut app, "red");
        app.mtext_apply_color(codec::types::Color::Rgb { r: 255, g: 0, b: 0 });
        let value = app.mtext_editor.as_ref().unwrap().build_mtext().value;
        let doc = parse_mtext(&value, true);
        assert_eq!(
            doc.paragraphs[0].spans[0].properties.color_rgb,
            Some((255, 0, 0)),
            "value {value:?}"
        );
    }

    // Undo within one editor session restores every step of it, however many there
    // were.
    #[test]
    fn undo_restores_every_step_of_the_session() {
        let mut app = app_with_editor("");
        for _ in 0..150 {
            app.mtext_type("a");
        }
        for _ in 0..150 {
            app.mtext_undo();
        }
        assert!(
            app.mtext_editor.as_ref().unwrap().content.text().trim().is_empty(),
            "every typed step is undone"
        );
    }
}

#[cfg(test)]
mod round3_tests {
    use crate::app::{Message, OpenCADStudio};
    use crate::ui::ribbon::text_tab::SYMBOLS;
    use codec::entities::mtext_format::{parse_mtext, TabStop};
    use glam::DVec3;

    fn editor(initial: &str) -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.open_mtext_editor(DVec3::ZERO, None, initial, 2.5, None);
        assert!(app.mtext_editor.is_some(), "the in-place editor opens");
        app
    }

    fn plain(app: &OpenCADStudio) -> String {
        let value = app.mtext_editor.as_ref().expect("editor open").build_mtext().value;
        parse_mtext(&value, true).to_plain_text()
    }

    // Tab inserts a tab character at the caret, as the Tab key does in the editor.
    #[test]
    fn tab_key_inserts_a_tab_character() {
        let mut app = editor("");
        let _ = app.update(Message::CommandAppendChar("a".into()));
        let _ = app.update(Message::ShortcutPressed("TAB".into()));
        assert_eq!(plain(&app), "a\t", "Tab inserts a tab after the letter");
    }

    // Ctrl+Shift+Space inserts a non-breaking space, as AutoCAD's Symbol list says.
    #[test]
    fn ctrl_shift_space_inserts_a_non_breaking_space() {
        let mut app = editor("");
        let _ = app.update(Message::CommandAppendChar("a".into()));
        let _ = app.update(Message::ShortcutPressed("CTRL+SHIFT+SPACE".into()));
        assert_eq!(plain(&app), "a\u{a0}");
    }

    // A click on the ruler adds a left tab stop to the caret's paragraph; the stops
    // are kept in order, once per position, and round-trip through the MTEXT value.
    #[test]
    fn ruler_click_adds_a_tab_stop_to_the_paragraph() {
        let mut app = editor("");
        let _ = app.update(Message::CommandAppendChar("a".into()));
        let _ = app.update(Message::MTextAddTabStop(12.0));
        let _ = app.update(Message::MTextAddTabStop(4.0));
        let _ = app.update(Message::MTextAddTabStop(12.0));
        assert_eq!(app.mtext_editor.as_ref().unwrap().caret_tab_stops(), vec![4.0, 12.0]);
        let value = app.mtext_editor.as_ref().unwrap().build_mtext().value;
        let stops: Vec<f64> = parse_mtext(&value, true).paragraphs[0]
            .properties
            .tab_stops
            .iter()
            .map(|s| s.position())
            .collect();
        assert_eq!(stops, vec![4.0, 12.0], "the stops are in the MTEXT value");
        assert!(matches!(
            parse_mtext(&value, true).paragraphs[0].properties.tab_stops[0],
            TabStop::Left(_)
        ));
        let _ = app.update(Message::MTextUndo);
        assert_eq!(
            app.mtext_editor.as_ref().unwrap().caret_tab_stops(),
            vec![12.0],
            "one undo step takes back the last stop added; the repeat added none"
        );
    }

    // Every symbol of the Symbol list inserts its character.
    #[test]
    fn every_symbol_inserts_its_character() {
        assert_eq!(SYMBOLS.len(), 21, "AutoCAD's list, the non-breaking space last");
        assert_eq!(SYMBOLS[0].label, "Degrees");
        assert_eq!(SYMBOLS[2].label, "Diameter");
        assert_eq!(SYMBOLS[SYMBOLS.len() - 1].label, "Non-breaking Space");
        for choice in SYMBOLS {
            let mut app = editor("");
            let _ = app.update(Message::MTextInsert(choice.glyph.to_string()));
            assert_eq!(plain(&app), choice.glyph, "{} inserts its character", choice.label);
        }
    }

    // The control codes AutoCAD inserts decode to the same characters the Symbol
    // list puts in the text, so a code and its symbol show the same.
    #[test]
    fn control_codes_decode_to_their_symbol() {
        for choice in SYMBOLS.iter().filter(|c| c.code.starts_with("%%")) {
            let decoded = parse_mtext(&format!("{{{}}}", choice.code), false).to_plain_text();
            assert_eq!(decoded, choice.glyph, "{} decodes to its symbol", choice.code);
        }
    }
}

#[cfg(test)]
mod tab_advance_tests {
    use crate::app::OpenCADStudio;
    use glam::DVec3;

    // A tab in the text moves the next letter right: the glyph boxes of "Item\tA"
    // leave a gap between the m and the A.
    #[test]
    fn a_tab_leaves_a_gap_before_the_next_glyph() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.open_mtext_editor(DVec3::ZERO, None, "Item\tA", 2.5, None);
        let boxes = &app.mtext_editor.as_ref().unwrap().glyph_boxes;
        let m = boxes.iter().find(|b| b.vis == 3).expect("the m has a box");
        let a = boxes.iter().find(|b| b.vis == 5).expect("the A has a box");
        assert!(
            a.local[0] - m.local[2] > 0.5,
            "the tab leaves a gap: m ends at {}, A starts at {}",
            m.local[2],
            a.local[0]
        );
    }

    // The committed entity keeps the tab, and its drawn glyphs leave the same gap.
    #[test]
    fn a_committed_tab_is_drawn_with_its_gap() {
        use codec::EntityType;
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.open_mtext_editor(DVec3::ZERO, None, "Item\tA", 2.5, None);
        let _ = app.update(crate::app::Message::MTextOk);
        let i = app.active_tab;
        let (value, boxes) = match app.tabs[i].scene.document.entities().find_map(|e| match e {
            EntityType::MText(m) => Some(m.clone()),
            _ => None,
        }) {
            Some(m) => (m.value.clone(), crate::entities::mtext::glyph_boxes(&m, &app.tabs[i].scene.document)),
            None => panic!("the committed MText exists"),
        };
        assert!(value.contains('\t') || value.contains("^I"), "the value keeps the tab: {value:?}");
        let m = boxes.iter().find(|b| b.vis == 3).expect("m box");
        let a = boxes.iter().find(|b| b.vis == 5).expect("A box");
        assert!(a.local[0] - m.local[2] > 0.5, "drawn gap: m ends {} A starts {}", m.local[2], a.local[0]);
    }
}

#[cfg(test)]
mod owner_tab_tests {
    use crate::app::{Message, OpenCADStudio};
    use crate::command::{CadCommand, CmdResult};
    use codec::{EntityType, MText};
    use glam::DVec3;
    use std::sync::{Arc, Mutex};

    /// Takes the MTEXT prompt's text the way the dimension and attdef M options do,
    /// and keeps it for the test to read.
    struct TextSink(Arc<Mutex<Option<String>>>);

    impl CadCommand for TextSink {
        fn name(&self) -> &'static str {
            "TEST_TEXT_SINK"
        }
        fn prompt(&self) -> String {
            "Enter text".to_string()
        }
        fn on_point(&mut self, _pt: DVec3) -> CmdResult {
            CmdResult::NeedPoint
        }
        fn on_enter(&mut self) -> CmdResult {
            CmdResult::Cancel
        }
        fn on_editor_text(&mut self, value: String) {
            *self.0.lock().unwrap() = Some(value);
        }
    }

    fn typed(app: &mut OpenCADStudio, text: &str) {
        for ch in text.chars() {
            let _ = app.update(Message::CommandAppendChar(ch.to_string()));
        }
    }

    fn entity_count(app: &OpenCADStudio, tab: usize) -> usize {
        app.tabs[tab].scene.document.entities().count()
    }

    /// UI2-001: the MTEXT prompt a dimension or attdef M option opens belongs to the
    /// drawing it opened in. Switching drawings keeps the prompt with its text, the
    /// keys typed in the other drawing do not reach it, and committing returns the text
    /// to the command in the first drawing. The second drawing is unchanged.
    #[test]
    fn a_command_text_prompt_survives_a_tab_switch_and_returns_to_its_own_drawing() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let first = app.active_tab;
        let sink = Arc::new(Mutex::new(None));
        app.tabs[first].active_cmd = Some(Box::new(TextSink(sink.clone())));
        let _ = app.apply_cmd_result(CmdResult::SuspendForMTextInput {
            pos: DVec3::ZERO,
            initial: String::new(),
            height: 2.5,
        });
        assert!(app.mtext_editor.is_some(), "the M-option prompt opens");
        typed(&mut app, "ABC");

        let _ = app.update(Message::TabNew);
        let second = app.active_tab;
        assert_ne!(first, second);
        assert!(app.mtext_editor.is_none(), "the prompt is parked, not shown, in the other drawing");
        typed(&mut app, "X");

        let _ = app.update(Message::TabSwitch(first));
        assert_eq!(app.active_tab, first);
        assert!(app.mtext_editor.is_some(), "the prompt comes back with its text");
        let _ = app.update(Message::MTextOk);
        assert_eq!(sink.lock().unwrap().as_deref(), Some("ABC"), "the text reaches the command");
        assert_eq!(entity_count(&app, second), 0, "the second drawing gets nothing");
        assert!(!app.tabs[second].dirty, "the second drawing stays clean");
    }

    /// UI2-001: an MText editor writes only into the drawing it was opened in. When
    /// another drawing is active (a path that changed tabs without handing the editor
    /// over), commit refuses and changes nothing, and cancel closes it without writing.
    #[test]
    fn an_mtext_editor_writes_only_into_its_own_drawing() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let first = app.active_tab;
        let mut m = MText::default();
        m.value = "before".to_string();
        m.height = 2.5;
        m.rectangle_width = 50.0;
        let h = app.tabs[first].scene.add_entity(EntityType::MText(m));
        app.open_mtext_editor(DVec3::ZERO, Some(h), "before", 2.5, None);
        let _ = app.update(Message::TabNew);
        let second = app.active_tab;
        app.active_tab = first;
        app.open_mtext_editor(DVec3::ZERO, Some(h), "before", 2.5, None);
        assert!(app.mtext_editor.is_some());
        // The drawing's copy is hidden under the editor, as an Apply leaves it.
        app.tabs[first].scene.preview_hidden.insert(h);
        // A path that changed the active drawing without handing the editor over.
        app.active_tab = second;
        typed(&mut app, "X");
        let _ = app.update(Message::MTextOk);
        assert!(app.mtext_editor.is_some(), "a commit from the other drawing is refused");
        match app.tabs[first].scene.document.get_entity(h) {
            Some(EntityType::MText(m)) => assert_eq!(m.value, "before", "the owner is unchanged"),
            other => panic!("expected the MText, got {other:?}"),
        }
        assert_eq!(entity_count(&app, second), 0);

        let _ = app.update(Message::MTextCancel);
        assert!(app.mtext_editor.is_none());
        assert!(!app.tabs[first].scene.preview_hidden.contains(&h), "the owner shows its text again");
        assert_eq!(entity_count(&app, second), 0);
    }

    fn index_of(app: &OpenCADStudio, id: u64) -> usize {
        app.tabs.iter().position(|t| t.id == id).expect("the tab is open")
    }

    /// Opens the MTEXT prompt a dimension or attdef M option opens in the active
    /// drawing, with `sink` as the command that takes its text.
    fn open_text_prompt(app: &mut OpenCADStudio, sink: &Arc<Mutex<Option<String>>>) {
        let active = app.active_tab;
        app.tabs[active].active_cmd = Some(Box::new(TextSink(sink.clone())));
        let _ = app.apply_cmd_result(CmdResult::SuspendForMTextInput {
            pos: DVec3::ZERO,
            initial: String::new(),
            height: 2.5,
        });
        assert!(app.mtext_editor.is_some(), "the M-option prompt opens");
    }

    /// UI2-001: closing a background drawing leaves the active drawing alone. Its
    /// MTEXT prompt stays shown with its text, and the text still reaches the command.
    #[test]
    fn closing_a_background_tab_keeps_the_active_drawings_text_prompt() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let first_id = app.tabs[app.active_tab].id;
        let _ = app.update(Message::TabNew);
        let b_id = app.tabs[app.active_tab].id;
        let _ = app.update(Message::TabNew);
        let c_id = app.tabs[app.active_tab].id;

        let sink = Arc::new(Mutex::new(None));
        let _ = app.update(Message::TabSwitch(index_of(&app, first_id)));
        open_text_prompt(&mut app, &sink);
        typed(&mut app, "ABC");
        let _ = app.update(Message::TabSwitch(index_of(&app, b_id)));
        let _ = app.update(Message::TabSwitch(index_of(&app, first_id)));
        assert!(app.mtext_editor.is_some(), "the prompt comes back after the round trip");

        let _ = app.update(Message::TabClose(c_id));
        assert_eq!(app.tabs[app.active_tab].id, first_id, "the active drawing is unchanged");
        assert!(app.mtext_editor.is_some(), "the prompt stays shown after a background close");
        let _ = app.update(Message::MTextOk);
        assert_eq!(sink.lock().unwrap().as_deref(), Some("ABC"), "the text reaches the command");
    }

    /// UI2-001: closing a drawing whose MTEXT prompt is parked prunes that prompt. The
    /// drawing before the active one closes, and the active drawing stays active even
    /// though it is not the last tab.
    #[test]
    fn closing_a_drawing_with_a_parked_text_prompt_prunes_it_and_keeps_the_active_drawing() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let first_id = app.tabs[app.active_tab].id;
        let sink = Arc::new(Mutex::new(None));
        open_text_prompt(&mut app, &sink);
        typed(&mut app, "ABC");
        let _ = app.update(Message::TabNew);
        let b_id = app.tabs[app.active_tab].id;
        let _ = app.update(Message::TabNew);
        assert_eq!(app.parked_command_mtext.len(), 1, "the prompt is parked in its drawing");
        let _ = app.update(Message::TabSwitch(index_of(&app, b_id)));
        assert_eq!(app.tabs[app.active_tab].id, b_id);
        let open_before = app.tabs.len();

        let _ = app.update(Message::TabClose(first_id));
        assert_eq!(app.tabs.len(), open_before - 1, "the drawing with the parked prompt closes");
        assert!(app.parked_command_mtext.is_empty(), "its parked prompt is pruned");
        assert_eq!(app.tabs[app.active_tab].id, b_id, "the drawing that was active stays active");
        assert!(app.mtext_editor.is_none(), "no prompt is shown in the active drawing");
    }

    /// UI2-001: closing the active drawing makes the drawing before it active again, and
    /// that drawing's parked MTEXT prompt comes back with its text.
    #[test]
    fn closing_the_active_drawing_brings_back_the_prompt_of_the_drawing_that_takes_over() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let first_id = app.tabs[app.active_tab].id;
        let sink = Arc::new(Mutex::new(None));
        open_text_prompt(&mut app, &sink);
        typed(&mut app, "ABC");
        let _ = app.update(Message::TabNew);
        let b_id = app.tabs[app.active_tab].id;
        assert!(app.mtext_editor.is_none(), "the prompt is parked while B is active");

        let _ = app.update(Message::TabClose(b_id));
        assert_eq!(app.tabs[app.active_tab].id, first_id, "A becomes the active drawing");
        assert!(app.mtext_editor.is_some(), "A's prompt comes back");
        let _ = app.update(Message::MTextOk);
        assert_eq!(sink.lock().unwrap().as_deref(), Some("ABC"), "the text reaches the command");
    }
}
