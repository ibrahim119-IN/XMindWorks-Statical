//! PASTESPEC: the formats the Paste Special dialog offers for the clipboard, what
//! each one pastes, and the placement of pasted text. The dialog is in
//! `ui::window::paste_special_dialog`; its command is in `app::commands::paste_special`.
//!
//! Objects are pasted by the PASTECLIP and PASTEBLOCK owners; a picture is embedded
//! by the IMAGEEMBED owner (`ImageCommand::new_embedded`); plain text becomes an
//! MTEXT placed here.

use codec::types::Vector3;
use codec::{EntityType, MText};
use glam::DVec3;

use crate::command::{CadCommand, CmdResult};
use crate::io::ole_embed::EmbeddedImage;
use crate::t;

/// The formats the dialog lists, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteFormat {
    /// The objects on the clipboard, pasted as they are (PASTECLIP).
    Entities,
    /// The objects on the clipboard, pasted as one new block (PASTEBLOCK).
    Block,
    /// The clipboard's plain text, placed as a multiline text object.
    Text,
    /// The clipboard's picture, embedded in the drawing.
    Image,
}

impl PasteFormat {
    /// Every format, in the order the dialog lists them.
    pub const ALL: [PasteFormat; 4] = [
        PasteFormat::Entities,
        PasteFormat::Block,
        PasteFormat::Text,
        PasteFormat::Image,
    ];

    /// The name the dialog shows for the format.
    pub fn label(self) -> &'static str {
        match self {
            PasteFormat::Entities => "AutoCAD Entities",
            PasteFormat::Block => "AutoCAD Block",
            PasteFormat::Text => "Text",
            PasteFormat::Image => "Bitmap Image",
        }
    }
}

/// What the dialog knows about the clipboard: read when it opens.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PasteSpecialState {
    /// Whether the drawing's own clipboard holds objects.
    pub objects: bool,
    /// The clipboard's plain text, when it has some.
    pub text: Option<String>,
    /// The clipboard's picture, encoded for embedding, when it has one.
    pub picture: Option<EmbeddedImage>,
    /// Whether the system clipboard's text has been read.
    pub text_read: bool,
    /// Whether the system clipboard's picture has been read.
    pub picture_read: bool,
    /// Whether this build cannot read a picture from the clipboard (the browser build).
    pub picture_unsupported: bool,
    /// The format OK pastes: always one the clipboard can supply.
    pub selected: Option<PasteFormat>,
}

/// What the system clipboard answered when the Paste Special dialog asked for it.
#[derive(Clone, Debug)]
pub enum PasteSpecialRead {
    /// The clipboard's text, or `None` when it holds none.
    Text(Option<String>),
    /// The clipboard's picture, encoded for embedding, or `None` when it holds none.
    Picture(Option<EmbeddedImage>),
    /// This build cannot read a picture from the clipboard.
    PictureUnsupported,
}

impl PasteSpecialState {
    /// The dialog's state while the system clipboard is still being read.
    pub fn new(objects: bool) -> Self {
        let mut state = Self {
            objects,
            ..Self::default()
        };
        state.selected = state.first_available();
        state
    }

    /// Records one answer of the system clipboard and settles the selection.
    pub fn record(&mut self, read: PasteSpecialRead) {
        match read {
            PasteSpecialRead::Text(text) => {
                self.text = text;
                self.text_read = true;
            }
            PasteSpecialRead::Picture(picture) => {
                self.picture = picture;
                self.picture_read = true;
            }
            PasteSpecialRead::PictureUnsupported => {
                self.picture_unsupported = true;
                self.picture_read = true;
            }
        }
        self.settle_selection();
    }

    /// Whether the clipboard can supply `format`.
    pub fn available(&self, format: PasteFormat) -> bool {
        match format {
            PasteFormat::Entities | PasteFormat::Block => self.objects,
            PasteFormat::Text => self.text.is_some(),
            PasteFormat::Image => self.picture.is_some(),
        }
    }

    /// Why the clipboard cannot supply `format`, for the row's tooltip; `None` when it can.
    pub fn unavailable_reason(&self, format: PasteFormat) -> Option<&'static str> {
        if self.available(format) {
            return None;
        }
        Some(match format {
            PasteFormat::Entities | PasteFormat::Block => {
                "Copy objects first (COPYCLIP), then paste them as they were copied."
            }
            PasteFormat::Text if !self.text_read => "Reading the clipboard.",
            PasteFormat::Text => "The clipboard holds no text.",
            PasteFormat::Image if self.picture_unsupported => {
                "This build cannot read a picture from the clipboard."
            }
            PasteFormat::Image if !self.picture_read => "Reading the clipboard.",
            PasteFormat::Image => "The clipboard holds no picture.",
        })
    }

    /// Selects `format` when the clipboard can supply it.
    pub fn select(&mut self, format: PasteFormat) {
        if self.available(format) {
            self.selected = Some(format);
        }
    }

    /// Keeps the selection on a format the clipboard supplies, once it has been read.
    pub fn settle_selection(&mut self) {
        if !self.selected.is_some_and(|format| self.available(format)) {
            self.selected = self.first_available();
        }
    }

    fn first_available(&self) -> Option<PasteFormat> {
        PasteFormat::ALL
            .into_iter()
            .find(|format| self.available(*format))
    }
}

/// The clipboard's picture, from its RGBA pixels, encoded as PNG for embedding.
pub fn picture_from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Result<EmbeddedImage, String> {
    let buffer = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| "the clipboard picture is malformed".to_string())?;
    let mut png = std::io::Cursor::new(Vec::new());
    buffer
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    EmbeddedImage::from_bytes("Clipboard".to_string(), png.into_inner())
}

/// The MTEXT value that shows `text` as it was copied: line breaks become
/// paragraph breaks, and the MTEXT control characters `\`, `{` and `}` are escaped.
pub fn mtext_value(text: &str) -> String {
    let mut value = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                value.push_str("\\P");
            }
            '\n' => value.push_str("\\P"),
            '\\' => value.push_str("\\\\"),
            '{' => value.push_str("\\{"),
            '}' => value.push_str("\\}"),
            other => value.push(other),
        }
    }
    value
}

/// PASTESPEC's Text format: picks the insertion point and places the text as a
/// multiline text object, in the drawing's current text style and height.
pub struct PasteTextCommand {
    value: String,
    height: f64,
    style: String,
}

impl PasteTextCommand {
    pub fn new(text: &str, height: f64, style: String) -> Self {
        Self {
            value: mtext_value(text),
            height,
            style,
        }
    }
}

impl CadCommand for PasteTextCommand {
    fn name(&self) -> &'static str {
        "PASTESPEC"
    }

    fn prompt(&self) -> String {
        t!("PASTESPEC  Pick insertion point:").into_owned()
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        let mut mtext = MText::with_value(self.value.clone(), Vector3::new(pt.x, pt.y, pt.z))
            .with_height(self.height);
        mtext.style = self.style.clone();
        CmdResult::CommitAndExit(EntityType::MText(mtext))
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}
