//! Shared helpers for fitting text into width-constrained widgets.
//!
//! iced has no built-in ellipsis, so long user content (file names, layer
//! names, paths, property values) would otherwise wrap and break row
//! heights or spill past fixed-width panels. `elide` trims to a character
//! budget and marks the cut with a single ellipsis.

/// Truncate `s` to at most `max` characters, replacing the overflow with a
/// trailing ellipsis. `max` includes the ellipsis character; `max == 0`
/// yields an empty string. Counts by `char` so multi-byte text is safe.
pub fn elide(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::elide;

    #[test]
    fn short_unchanged() {
        assert_eq!(elide("abc", 8), "abc");
        assert_eq!(elide("abc", 3), "abc");
    }

    #[test]
    fn long_truncated() {
        assert_eq!(elide("abcdef", 4), "abc…");
        assert_eq!(elide("abcdef", 1), "…");
        assert_eq!(elide("abcdef", 0), "");
    }

    #[test]
    fn multibyte_safe() {
        // No panic on a char boundary and the budget counts chars.
        assert_eq!(elide("çağrışım", 4), "çağ…");
    }
}

use crate::app::Message;
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{self, Widget};
use iced::advanced::{mouse, overlay, renderer, Shell};
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector};

/// Preserve the two CAD text inputs' Escape meaning before Iced unfocuses
/// their native text widget. Other fields consume Escape only in the widget.
/// All normal editing and IME events continue through the existing input.
pub(crate) struct CadInput<'a> {
    child: Element<'a, Message>,
    command_submit: bool,
    /// `Some(input_empty)`: a Ctrl or Cmd chord with a letter is a drawing shortcut
    /// (see [`chord_is_shortcut`]) and never reaches the native field, which would
    /// otherwise type the letter (winit reports Ctrl+Z as the text "z").
    shortcut_chords: Option<bool>,
}

/// The key a press stands for, for shortcuts and text chords. A Ctrl or Cmd chord
/// names its letter by the physical key: on a non-Latin layout (Arabic) the Z key
/// under Ctrl reports the layout's own letter (`ئ`), or no key at all, while the
/// physical key is still `Code::KeyZ`. Typed text, and a Latin key that is identified,
/// keep their own meaning.
pub(crate) fn chord_key(
    key: iced::keyboard::Key,
    physical: iced::keyboard::key::Physical,
    modifiers: iced::keyboard::Modifiers,
) -> iced::keyboard::Key {
    let names_by_physical_key = match &key {
        iced::keyboard::Key::Unidentified => true,
        iced::keyboard::Key::Character(text) => {
            modifiers.command() && !text.chars().all(|c| c.is_ascii_alphanumeric())
        }
        _ => false,
    };
    if !names_by_physical_key {
        return key;
    }
    let iced::keyboard::key::Physical::Code(code) = physical else {
        return key;
    };
    // The code's name is its letter or digit: `KeyZ` -> z, `Digit5` -> 5.
    let name = format!("{code:?}");
    let symbol = name
        .strip_prefix("Key")
        .or_else(|| name.strip_prefix("Digit"))
        .filter(|rest| rest.len() == 1)
        .and_then(|rest| rest.chars().next());
    match symbol {
        Some(c) => iced::keyboard::Key::Character(c.to_ascii_lowercase().to_string().into()),
        None => key,
    }
}

/// Whether a key press with a Ctrl or Cmd chord is a drawing shortcut rather than
/// text for a focused field. Ctrl+letter is a shortcut (Ctrl+Z, Ctrl+Y, Ctrl+S, ...),
/// as in AutoCAD, except that in a field holding text the text chords A, C, V and X
/// keep their text meaning (select all, copy, paste, cut). Alt chords are not
/// shortcuts: they are how AltGr and Option type glyphs. Named keys keep their own
/// path.
pub(crate) fn chord_is_shortcut(
    key: &iced::keyboard::Key,
    modifiers: iced::keyboard::Modifiers,
    input_empty: bool,
) -> bool {
    if !modifiers.command() || modifiers.alt() {
        return false;
    }
    match key {
        iced::keyboard::Key::Character(letter) => {
            let text_chord = matches!(letter.to_lowercase().as_str(), "a" | "c" | "v" | "x");
            !(text_chord && !input_empty)
        }
        _ => false,
    }
}

impl<'a> CadInput<'a> {
    pub(crate) fn new(child: impl Into<Element<'a, Message>>) -> Self {
        Self {
            child: child.into(),
            command_submit: false,
            shortcut_chords: None,
        }
    }

    pub(crate) fn command_submit(mut self, enabled: bool) -> Self {
        self.command_submit = enabled;
        self
    }

    /// Ctrl and Cmd letters go to the drawing as shortcuts (see [`chord_is_shortcut`]).
    /// `input_empty` is whether the field holds no text: an empty command line gives
    /// its A, C, V and X chords to the drawing too.
    pub(crate) fn shortcut_chords(mut self, input_empty: bool) -> Self {
        self.shortcut_chords = Some(input_empty);
        self
    }
}

#[derive(Default)]
struct FocusedInput(bool);

impl widget::Operation for FocusedInput {
    fn focusable(
        &mut self,
        _id: Option<&widget::Id>,
        _bounds: Rectangle,
        state: &mut dyn widget::operation::Focusable,
    ) {
        self.0 |= state.is_focused();
    }

    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn widget::Operation)) {
        operate(self);
    }
}
impl<'a> Widget<Message, Theme, Renderer> for CadInput<'a> {
    fn diff(&mut self, tree: &mut widget::Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.child));
    }

    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut widget::Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.child
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        // A drawing shortcut chord is not given to the native field: it stays
        // uncaptured, so the app's key subscription runs it.
        if let (
            Some(input_empty),
            Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key,
                physical_key,
                modifiers,
                ..
            }),
        ) = (self.shortcut_chords, event)
        {
            let key = chord_key(key.clone(), *physical_key, *modifiers);
            if chord_is_shortcut(&key, *modifiers, input_empty) {
                return;
            }
        }
        let escape = matches!(
            event,
            Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                ..
            })
        );
        let mut focused = FocusedInput::default();
        let submit = if self.command_submit {
            match event {
                Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter),
                    modifiers, ..
                }) => Some(modifiers.shift()),
                _ => None,
            }
        } else {
            None
        };
        if escape {
            self.child.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                &mut focused,
            );
        }
        if let Some(shift) = submit {
            // Let the native input decide whether Enter submits (including its
            // IME handling), then attach the modifier to that one message.
            let mut messages = Vec::new();
            let mut local = shell.local(&mut messages);
            self.child.as_widget_mut().update(
                &mut tree.children[0], event, layout, cursor, renderer, &mut local, viewport,
            );
            shell.merge(local, |message| match message {
                Message::CommandLineSubmit => Message::CommandLineSubmitModified(shift),
                other => other,
            });
        } else {
            self.child.as_widget_mut().update(
                &mut tree.children[0], event, layout, cursor, renderer, shell, viewport,
            );
        }
        if escape && focused.0 {
            shell.publish(Message::CommandEscape);
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &widget::Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.child.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn operate(
        &mut self,
        tree: &mut widget::Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.child
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn draw(
        &self,
        tree: &widget::Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.child.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut widget::Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.child.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a> From<CadInput<'a>> for Element<'a, Message> {
    fn from(w: CadInput<'a>) -> Self {
        Element::new(w)
    }
}

#[cfg(test)]
mod cad_input_tests {
    use super::*;

    #[test]
    fn focused_cad_input_publishes_escape_once_and_keeps_native_editing() {
        let input = iced::widget::text_input("", "").on_input(Message::CommandInput);
        let mut ui = iced_test::simulator(CadInput::new(input));
        ui.point_at(iced::Point::new(10.0, 10.0));
        ui.simulate(iced_test::simulator::click());
        assert_eq!(ui.typewrite("Mixed"), iced::event::Status::Captured);
        assert_eq!(
            ui.tap_key(iced::keyboard::key::Named::Escape),
            iced::event::Status::Captured
        );
        let messages: Vec<_> = ui.into_messages().collect();
        assert_eq!(
            messages
                .iter()
                .filter(|m| matches!(m, Message::CommandEscape))
                .count(),
            1
        );
        assert!(messages
            .iter()
            .any(|m| matches!(m, Message::CommandInput(_))));
    }

    #[test]
    fn unfocused_cad_input_does_not_claim_canvas_escape() {
        let input = iced::widget::text_input("", "").on_input(Message::CommandInput);
        let mut ui = iced_test::simulator(CadInput::new(input));
        assert_eq!(
            ui.tap_key(iced::keyboard::key::Named::Escape),
            iced::event::Status::Ignored
        );
        assert_eq!(ui.into_messages().count(), 0);
    }
}

#[cfg(test)]
mod chord_tests {
    use super::{chord_is_shortcut, chord_key, CadInput};
    use crate::app::Message;
    use iced::keyboard::key::{Code, Physical};
    use iced::keyboard::{key::Named, Key, Modifiers};
    use iced::{event::Status, Event};

    fn letter(c: &str) -> Key {
        Key::Character(c.into())
    }

    // On an Arabic layout the Z key under Ctrl reports the layout's letter, not z; the
    // physical key still names the chord. Typed text and an identified Latin key keep
    // their own meaning.
    #[test]
    fn a_ctrl_chord_is_named_by_its_physical_letter() {
        let z = Physical::Code(Code::KeyZ);
        assert_eq!(chord_key(letter("ئ"), z, Modifiers::CTRL), letter("z"), "Arabic layout Ctrl+Z");
        assert_eq!(chord_key(Key::Unidentified, z, Modifiers::CTRL), letter("z"));
        assert_eq!(chord_key(letter("ئ"), z, Modifiers::default()), letter("ئ"), "a typed letter stays text");
        assert_eq!(
            chord_key(letter("v"), Physical::Code(Code::KeyK), Modifiers::CTRL),
            letter("v"),
            "an identified Latin key keeps its own name (Dvorak)"
        );
    }

    // Ctrl+letter is a shortcut; the text chords keep their meaning in a field that
    // holds text; Alt chords (AltGr, Option) and named keys are not shortcuts here.
    #[test]
    fn chord_policy_follows_the_field_content() {
        assert!(chord_is_shortcut(&letter("z"), Modifiers::CTRL, false));
        assert!(chord_is_shortcut(&letter("y"), Modifiers::CTRL, false));
        assert!(chord_is_shortcut(&letter("s"), Modifiers::CTRL, true));
        assert!(chord_is_shortcut(&letter("a"), Modifiers::CTRL, true), "empty field: select-all is the drawing's");
        assert!(!chord_is_shortcut(&letter("a"), Modifiers::CTRL, false), "text field: select-all is the text's");
        assert!(!chord_is_shortcut(&letter("v"), Modifiers::CTRL, false), "text field: paste is the text's");
        assert!(chord_is_shortcut(&letter("v"), Modifiers::CTRL, true), "empty field: paste is the drawing's");
        assert!(!chord_is_shortcut(&letter("q"), Modifiers::ALT | Modifiers::CTRL, true), "AltGr types");
        assert!(!chord_is_shortcut(&letter("z"), Modifiers::default(), true), "a plain letter types");
        assert!(!chord_is_shortcut(&Key::Named(Named::ArrowLeft), Modifiers::CTRL, true));
    }

    fn ctrl_letter(letter: &str) -> Event {
        Event::Keyboard(iced::keyboard::Event::KeyPressed {
            key: letter_key(letter),
            modified_key: letter_key(letter),
            physical_key: iced::keyboard::key::Physical::Unidentified(
                iced::keyboard::key::NativeCode::Unidentified,
            ),
            location: iced::keyboard::Location::Standard,
            modifiers: Modifiers::CTRL,
            // winit reports a Ctrl chord's text as the bare letter.
            text: Some(letter.into()),
            repeat: false,
        })
    }

    fn letter_key(letter: &str) -> Key {
        Key::Character(letter.into())
    }

    /// The command line's input, focused by a click, as the app builds it.
    fn command_line(value: &str, empty: bool) -> iced::Element<'static, Message> {
        let input = iced::widget::text_input("", value)
            .id(iced::widget::Id::new(crate::ui::command_line::CMD_INPUT_ID))
            .on_input(Message::CommandInput)
            .on_submit(Message::CommandLineSubmit);
        CadInput::new(input).shortcut_chords(empty).into()
    }

    // The focused command line with no text does not type Ctrl+Z: the chord is left
    // to the app's shortcut route (the status stays Ignored) and no letter reaches
    // the command input.
    #[test]
    fn ctrl_z_with_the_empty_command_line_focused_is_a_shortcut() {
        let mut ui = iced_test::simulator(command_line("", true));
        ui.point_at(iced::Point::new(10., 10.));
        ui.simulate(iced_test::simulator::click());
        let statuses = ui.simulate([
            Event::Keyboard(iced::keyboard::Event::ModifiersChanged(Modifiers::CTRL)),
            ctrl_letter("z"),
        ]);
        assert_eq!(statuses.last(), Some(&Status::Ignored), "the chord is not captured");
        let typed = ui
            .into_messages()
            .into_iter()
            .any(|m| matches!(m, Message::CommandInput(_)));
        assert!(!typed, "Ctrl+Z does not type the letter z into the command line");
    }

    // With text in the field, Ctrl+A keeps its text meaning: the field captures it.
    #[test]
    fn ctrl_a_with_text_in_the_command_line_selects_the_text() {
        let mut ui = iced_test::simulator(command_line("LINE", false));
        ui.point_at(iced::Point::new(10., 10.));
        ui.simulate(iced_test::simulator::click());
        let statuses = ui.simulate([
            Event::Keyboard(iced::keyboard::Event::ModifiersChanged(Modifiers::CTRL)),
            ctrl_letter("a"),
        ]);
        assert_eq!(statuses.last(), Some(&Status::Captured), "the field selects its text");
    }

    // The cause, as the native field alone does it: winit reports Ctrl+Z with the text
    // "z", and the focused field types it and captures the chord, so the drawing's
    // Ctrl+Z never runs. Kept as the reason the chord policy exists.
    #[test]
    fn without_the_policy_the_field_types_ctrl_z() {
        let input: iced::widget::TextInput<'static, Message> = iced::widget::text_input("", "")
            .id(iced::widget::Id::new(crate::ui::command_line::CMD_INPUT_ID))
            .on_input(Message::CommandInput)
            .on_submit(Message::CommandLineSubmit);
        let mut ui = iced_test::simulator(input);
        ui.point_at(iced::Point::new(10., 10.));
        ui.simulate(iced_test::simulator::click());
        let statuses = ui.simulate([
            Event::Keyboard(iced::keyboard::Event::ModifiersChanged(Modifiers::CTRL)),
            ctrl_letter("z"),
        ]);
        assert_eq!(statuses.last(), Some(&Status::Captured), "the native field captures the chord");
        let typed = ui
            .into_messages()
            .into_iter()
            .any(|m| matches!(m, Message::CommandInput(ref s) if s == "z"));
        assert!(typed, "and types the letter");
    }
}
