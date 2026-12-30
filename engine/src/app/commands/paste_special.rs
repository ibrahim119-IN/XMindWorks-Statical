//! PASTESPEC: the Paste Special dialog. It opens with the system clipboard's text
//! and picture being read, and OK pastes the selected format through the owner that
//! pastes it: PASTECLIP and PASTEBLOCK for the drawing's objects, the text placement
//! and the embedded picture (IMAGEEMBED's placement) for the system clipboard.

use super::*;
use crate::command::CadCommand;
use crate::modules::draw::clipboard::paste_special::{
    picture_from_rgba, PasteFormat, PasteSpecialRead, PasteSpecialState, PasteTextCommand,
};
use crate::ui::window::paste_special_dialog::PasteSpecialMsg;

impl OpenCADStudio {
    /// PASTESPEC: opens the dialog and asks the system clipboard for its text and picture.
    pub(in crate::app) fn open_paste_special(&mut self) -> Task<Message> {
        self.paste_special = Some(PasteSpecialState::new(!self.clipboard.is_empty()));
        self.active_modal = Some(crate::app::ModalKind::PasteSpecial);
        self.reset_modal_geometry();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let text = iced::clipboard::read_text().map(|result| {
                let text = result
                    .ok()
                    .map(|text| (*text).clone())
                    .filter(|text| !text.is_empty());
                Message::PasteSpecialRead(PasteSpecialRead::Text(text))
            });
            let picture = iced::clipboard::read_image().map(|result| {
                let picture = result.ok().and_then(|image| {
                    picture_from_rgba(image.size.width, image.size.height, image.rgba.to_vec()).ok()
                });
                Message::PasteSpecialRead(PasteSpecialRead::Picture(picture))
            });
            Task::batch([text, picture])
        }
        #[cfg(target_arch = "wasm32")]
        {
            Task::batch([
                Task::perform(crate::sys::read_clipboard_text(), |text| {
                    Message::PasteSpecialRead(PasteSpecialRead::Text(
                        text.filter(|text| !text.is_empty()),
                    ))
                }),
                Task::done(Message::PasteSpecialRead(
                    PasteSpecialRead::PictureUnsupported,
                )),
            ])
        }
    }

    /// Records a system clipboard answer in the open dialog.
    pub(in crate::app) fn paste_special_read(&mut self, read: PasteSpecialRead) -> Task<Message> {
        if let Some(state) = self.paste_special.as_mut() {
            state.record(read);
        }
        Task::none()
    }

    /// A press in the Paste Special dialog.
    pub(in crate::app) fn paste_special_msg(&mut self, message: PasteSpecialMsg) -> Task<Message> {
        match message {
            PasteSpecialMsg::Select(format) => {
                if let Some(state) = self.paste_special.as_mut() {
                    state.select(format);
                }
                Task::none()
            }
            PasteSpecialMsg::Cancel => {
                self.close_active_modal();
                Task::none()
            }
            PasteSpecialMsg::Ok => self.paste_special_ok(),
        }
    }

    /// OK: closes the dialog and pastes the selected format.
    fn paste_special_ok(&mut self) -> Task<Message> {
        let i = self.active_tab;
        let Some(state) = self.paste_special.take() else {
            return Task::none();
        };
        self.close_active_modal();
        let Some(format) = state.selected else {
            self.command_line
                .push_error(crate::t!("PASTESPEC: the clipboard holds nothing to paste.").as_ref());
            return Task::none();
        };
        match format {
            PasteFormat::Entities => self.dispatch_command("PASTECLIP"),
            PasteFormat::Block => self.dispatch_command("PASTEBLOCK"),
            PasteFormat::Text => {
                let Some(text) = state.text.as_deref() else {
                    self.command_line
                        .push_error(crate::t!("PASTESPEC: the clipboard holds no text.").as_ref());
                    return Task::none();
                };
                let header = &self.tabs[i].scene.document.header;
                let height = if header.text_height > 0.0 {
                    header.text_height
                } else {
                    2.5
                };
                let cmd =
                    PasteTextCommand::new(text, height, header.current_text_style_name.clone());
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
                Task::none()
            }
            PasteFormat::Image => {
                let Some(picture) = state.picture else {
                    self.command_line.push_error(
                        crate::t!("PASTESPEC: the clipboard holds no picture.").as_ref(),
                    );
                    return Task::none();
                };
                use crate::modules::draw::draw::raster_image::ImageCommand;
                self.command_line.push_output(
                    crate::tf!(
                        "PASTESPEC  \"{name}\": {w}×{h} px (embedded)",
                        name = picture.name.as_str(),
                        w = picture.pixel_width,
                        h = picture.pixel_height,
                    )
                    .as_ref(),
                );
                let cmd = ImageCommand::new_embedded(picture);
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
                Task::none()
            }
        }
    }
}
