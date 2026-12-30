//! `FONTALT`, the font a missing SHX font is drawn with. It is an application
//! preference kept with the settings (AutoCAD's default is `simplex.shx`). It
//! answers to its bare name (prompting for the value) and to
//! `SETVAR FONTALT value`.

use crate::app::{Message, OpenCADStudio};
use iced::Task;

/// The variables this family answers for, for the command registry and the
/// `SETVAR ?` listing.
pub(super) const FONT_SYSVARS: &[&str] = &["FONTALT"];

/// The `SETVAR ?` line for this family.
pub(super) fn setvar_listing() -> String {
    format!("SETVAR (font): {}", FONT_SYSVARS.join(" "))
}

impl OpenCADStudio {
    pub(super) fn dispatch_fontvars(&mut self, cmd: &str, _i: usize) -> Option<Task<Message>> {
        let rest = cmd.strip_prefix("SETVAR ").map(str::trim).unwrap_or(cmd);
        let mut parts = rest.splitn(2, char::is_whitespace);
        let name = parts.next().unwrap_or("").to_ascii_uppercase();
        if !FONT_SYSVARS.contains(&name.as_str()) {
            return None;
        }
        let value = parts.next().map(str::trim).filter(|v| !v.is_empty());
        match value {
            None => {
                self.command_line
                    .push_output(&format!("Enter new value for {name} <{}>:", self.font_alt));
                self.pending_setvar = Some(name);
            }
            Some(v) => {
                let v = v.trim_matches('"');
                if v.contains(';') {
                    self.command_line
                        .push_error("FONTALT: a font name, not a list of folders.");
                    return Some(Task::none());
                }
                self.font_alt = v.to_string();
                crate::io::font_repo::set_font_alt(&self.font_alt);
                self.refresh_text_fonts();
                self.persist_settings_if_changed();
                self.command_line
                    .push_output(&format!("{name} = {}", self.font_alt));
            }
        }
        Some(Task::none())
    }
}
