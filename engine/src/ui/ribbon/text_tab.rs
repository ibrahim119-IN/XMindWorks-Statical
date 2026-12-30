//! The Text Editor tab: the contextual tab that replaces the ribbon's tabs while the
//! in-place MTEXT editor is open, as the Hatch Creation tab does for HATCH. Its
//! controls are the editor's: each sends the message its editor handler has always
//! taken, and the values it shows come from a snapshot the app takes of the editor
//! after each update.
//!
//! Each panel is laid out as the module panels are: columns of at most three rows
//! within the tool row's height, a title under them, and two renderings (full and
//! compact) plus its collapsed buttons. Style and Formatting give up width first (their
//! compact renderings drop labels), then Close, Options, Tools and Insert from the
//! right. Paragraph is the last to give up width, so its justification, alignment, line
//! spacing and indent fields stay on the ribbon longest.

use codec::entities::mtext::AttachmentPoint;
use codec::types::Color as AcadColor;
use iced::widget::{button, checkbox, column, container, pick_list, row, slider, text, text_input};
use iced::{Element, Length, Padding};

use super::collapse::Panel;
use super::hatch_tab::{collapsed_button, icon_button, small_button};
use super::widgets::{make_icon, muted_text_style, tool_btn_style, TOOL_BAR_H};
use crate::app::mtext_editor::{JustifyChoice, MTextFmt, ParaAlign, ParaNumber};
use crate::app::Message;
use crate::modules::IconKind;
use crate::t;
use crate::ui::color_select::{color_selector, ColorExtras};
use crate::ui::ROW_H;

/// Stroke-font families bundled with the renderer; see scene/lff.rs.
pub(crate) const MTEXT_FONTS: [&str; 10] = [
    "[Style default]",
    "Standard",
    "ISO",
    "Simplex",
    "RomanS",
    "RomanD",
    "ItalicC",
    "ScriptS",
    "GothGBT",
    "RomanC",
];

/// The column modes the Columns control offers.
const COLUMN_MODES: [&str; 4] = ["No columns", "Static", "Dynamic auto", "Dynamic manual"];

/// One entry of the Symbol list: its name, the code AutoCAD inserts for it, and the
/// character the editor puts in the text. The list is AutoCAD's, in its order.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct SymbolChoice {
    pub(crate) label: &'static str,
    pub(crate) code: &'static str,
    pub(crate) glyph: &'static str,
}

pub(crate) const SYMBOLS: [SymbolChoice; 21] = [
    SymbolChoice { label: "Degrees", code: "%%d", glyph: "\u{00B0}" },
    SymbolChoice { label: "Plus/Minus", code: "%%p", glyph: "\u{00B1}" },
    SymbolChoice { label: "Diameter", code: "%%c", glyph: "\u{00D8}" },
    SymbolChoice { label: "Almost Equal", code: "\\U+2248", glyph: "\u{2248}" },
    SymbolChoice { label: "Angle", code: "\\U+2220", glyph: "\u{2220}" },
    SymbolChoice { label: "Boundary Line", code: "\\U+E100", glyph: "\u{E100}" },
    SymbolChoice { label: "Center Line", code: "\\U+2104", glyph: "\u{2104}" },
    SymbolChoice { label: "Delta", code: "\\U+0394", glyph: "\u{0394}" },
    SymbolChoice { label: "Electrical Phase", code: "\\U+0278", glyph: "\u{0278}" },
    SymbolChoice { label: "Flow Line", code: "\\U+E101", glyph: "\u{E101}" },
    SymbolChoice { label: "Identity", code: "\\U+2261", glyph: "\u{2261}" },
    SymbolChoice { label: "Initial Length", code: "\\U+E200", glyph: "\u{E200}" },
    SymbolChoice { label: "Monument Line", code: "\\U+E102", glyph: "\u{E102}" },
    SymbolChoice { label: "Not Equal", code: "\\U+2260", glyph: "\u{2260}" },
    SymbolChoice { label: "Ohm", code: "\\U+2126", glyph: "\u{2126}" },
    SymbolChoice { label: "Omega", code: "\\U+03A9", glyph: "\u{03A9}" },
    SymbolChoice { label: "Property Line", code: "\\U+214A", glyph: "\u{214A}" },
    SymbolChoice { label: "Subscript 2", code: "\\U+2082", glyph: "\u{2082}" },
    SymbolChoice { label: "Squared", code: "\\U+00B2", glyph: "\u{00B2}" },
    SymbolChoice { label: "Cubed", code: "\\U+00B3", glyph: "\u{00B3}" },
    SymbolChoice { label: "Non-breaking Space", code: "Ctrl+Shift+Space", glyph: "\u{00A0}" },
];

/// What the Text Editor tab shows: the values of the open in-place editor.
#[derive(Clone, PartialEq)]
pub struct TextTab {
    pub style: String,
    pub style_names: Vec<String>,
    pub annotative: bool,
    pub height: String,
    pub mask: bool,
    /// The global font ("" = the style's own font).
    pub font: String,
    /// The global colour (ACI; 256 = ByLayer).
    pub color_aci: u16,
    pub color_picker_open: bool,
    /// The Symbol menu is open.
    pub symbol_menu_open: bool,
    /// The "Other..." code-point text while its entry is open.
    pub symbol_other: Option<String>,
    /// The Bullets and Numbering menu is open.
    pub list_menu_open: bool,
    /// Allow Auto Bullets and Numbering.
    pub list_auto: bool,
    /// Allow Bullets and Lists (off disables the menu's list choices).
    pub list_allowed: bool,
    pub oblique: String,
    pub width: String,
    pub char_space: String,
    pub attachment: AttachmentPoint,
    /// The box width (drawing units), and the defined box height as typed.
    pub rect_width: f64,
    pub rect_height: String,
    /// The column mode's label, as the Columns control lists it.
    pub column_mode: String,
    pub column_count: String,
    pub column_width: String,
    pub column_gutter: String,
    pub column_flow_reversed: bool,
    /// First-line indent, left, right, space before, space after.
    pub paragraph: [String; 5],
    pub find_text: String,
    pub replace_text: String,
    pub ruler: bool,
    /// Match has its source formatting and waits for the target selection.
    pub match_armed: bool,
}

// Icons: the project's own monochrome set (assets/icons), plus the few the editor
// needed that the set did not have (mt_ruler, mt_columns, mt_symbol, mt_field,
// mt_bullets, mt_mask, mt_annotative).
static TEXT_STYLE: &[u8] = include_bytes!("../../../assets/icons/text_style.svg");
static MT_BOLD: &[u8] = include_bytes!("../../../assets/icons/mt_bold.svg");
static MT_ITALIC: &[u8] = include_bytes!("../../../assets/icons/mt_italic.svg");
static MT_UNDERLINE: &[u8] = include_bytes!("../../../assets/icons/mt_underline.svg");
static MT_OVERLINE: &[u8] = include_bytes!("../../../assets/icons/mt_overline.svg");
static MT_STRIKE: &[u8] = include_bytes!("../../../assets/icons/mt_strike.svg");
static MT_UPPER: &[u8] = include_bytes!("../../../assets/icons/mt_upper.svg");
static MT_LOWER: &[u8] = include_bytes!("../../../assets/icons/mt_lower.svg");
static MT_ALIGN_LEFT: &[u8] = include_bytes!("../../../assets/icons/mt_align_left.svg");
static MT_ALIGN_CENTER: &[u8] = include_bytes!("../../../assets/icons/mt_align_center.svg");
static MT_ALIGN_RIGHT: &[u8] = include_bytes!("../../../assets/icons/mt_align_right.svg");
static MT_ALIGN_JUSTIFY: &[u8] = include_bytes!("../../../assets/icons/mt_align_justify.svg");
static MT_OK: &[u8] = include_bytes!("../../../assets/icons/mt_ok.svg");
static MATCH_PROP: &[u8] = include_bytes!("../../../assets/icons/match_prop.svg");
static FIND: &[u8] = include_bytes!("../../../assets/icons/find.svg");
static UNDO: &[u8] = include_bytes!("../../../assets/icons/ui/undo.svg");
static REDO: &[u8] = include_bytes!("../../../assets/icons/ui/redo.svg");
static MT_RULER: &[u8] = include_bytes!("../../../assets/icons/mt_ruler.svg");
static MT_COLUMNS: &[u8] = include_bytes!("../../../assets/icons/mt_columns.svg");
static MT_SYMBOL: &[u8] = include_bytes!("../../../assets/icons/mt_symbol.svg");
static MT_FIELD: &[u8] = include_bytes!("../../../assets/icons/mt_field.svg");
static MT_BULLETS: &[u8] = include_bytes!("../../../assets/icons/mt_bullets.svg");
static MT_MASK: &[u8] = include_bytes!("../../../assets/icons/mt_mask.svg");
static MT_ANNOTATIVE: &[u8] = include_bytes!("../../../assets/icons/mt_annotative.svg");

/// The Text Editor tab's panels, in the order the tab shows them. The titles are the
/// panels' own, as the other tabs title theirs.
pub(super) fn panels<'a>(tab: &'a TextTab) -> Vec<Panel<'a>> {
    vec![
        panel("Style", TEXT_STYLE, true, |c| style_body(tab, c)),
        panel("Formatting", MT_BOLD, true, |c| formatting_body(tab, c)),
        panel("Paragraph", MT_ALIGN_LEFT, false, |c| paragraph_body(tab, c)),
        panel("Insert", MT_COLUMNS, false, |c| insert_body(tab, c)),
        panel("Tools", FIND, false, |c| tools_body(tab, c)),
        panel("Options", MT_RULER, false, |c| options_body(tab, c)),
        panel("Close", MT_OK, false, |_| close_body()),
    ]
}

/// A panel with its full and compact renderings, each titled, and its collapsed
/// buttons. `shrinks_first` panels degrade to their compact rendering before the
/// others when the row is short of width.
fn panel<'a>(
    title: &'static str,
    icon: &'static [u8],
    shrinks_first: bool,
    body: impl Fn(bool) -> Element<'a, Message>,
) -> Panel<'a> {
    Panel {
        id: title.to_string(),
        elements: [
            titled(title, body(false)),
            titled(title, body(true)),
            collapsed_button(title, IconKind::Svg(icon), false),
            collapsed_button(title, IconKind::Svg(icon), true),
        ],
        shrinks_first,
    }
}

/// A panel body in the module panels' frame: the rows above, the title under them.
fn titled<'a>(title: &'static str, body: Element<'a, Message>) -> Element<'a, Message> {
    column![
        container(body).height(Length::Fill),
        container(text(t!(title).into_owned()).size(9).style(muted_text_style))
            .padding([1, 4]),
    ]
    .align_x(iced::Center)
    .spacing(0)
    .padding(Padding {
        top: 3.0,
        right: 4.0,
        bottom: 3.0,
        left: 4.0,
    })
    .height(Length::Fixed(TOOL_BAR_H))
    .into()
}

/// A one-line labelled field that sends its text as the message `on_input` takes. In
/// the compact rendering the label is the field's placeholder.
fn field<'a>(
    label: &'static str,
    value: &str,
    on_input: fn(String) -> Message,
    width: f32,
    compact: bool,
) -> Element<'a, Message> {
    let input = text_input(label, value)
        .on_input(on_input)
        .width(Length::Fixed(width))
        .padding(3)
        .size(12);
    if compact {
        input.into()
    } else {
        row![text(t!(label).into_owned()).size(11), input]
            .spacing(4)
            .align_y(iced::Center)
            .into()
    }
}

/// A paragraph property field: the same, with the paragraph's message.
fn paragraph_field<'a>(
    label: &'static str,
    value: &str,
    which: ParaNumber,
    compact: bool,
) -> Element<'a, Message> {
    let input = text_input("0", value)
        .on_input(move |v| Message::MTextParagraphNumber(which, v))
        .width(Length::Fixed(44.0))
        .padding(3)
        .size(12);
    if compact {
        input.into()
    } else {
        row![text(t!(label).into_owned()).size(11), input]
            .spacing(4)
            .align_y(iced::Center)
            .into()
    }
}

/// The Field button: inserts a field at the MText editor's caret (Insert Field).
fn field_button<'a>(compact: bool) -> Element<'a, Message> {
    let face: Element<'a, Message> = if compact {
        make_icon(IconKind::Svg(MT_FIELD), 16.0)
    } else {
        row![make_icon(IconKind::Svg(MT_FIELD), 16.0), text(t!("Field").into_owned()).size(11)]
            .spacing(4)
            .align_y(iced::Center)
            .into()
    };
    button(face)
        .style(move |theme: &iced::Theme, status| tool_btn_style(theme, false, status))
        .height(Length::Fixed(ROW_H))
        .padding([3, 6])
        .on_press(Message::MTextField(crate::ui::popup::context_menu::MTextFieldCmd::Insert))
        .into()
}

/// A text button, for a control with no icon.
fn word_button<'a>(label: &'static str, click: Message) -> Element<'a, Message> {
    button(text(t!(label).into_owned()).size(11))
        .on_press(click)
        .style(move |theme: &iced::Theme, status| tool_btn_style(theme, false, status))
        .height(Length::Fixed(ROW_H))
        .padding([3, 6])
        .into()
}

/// A flat column of rows, the module panels' stacking (no gap between the rows).
fn stack<'a>(rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    column(rows).spacing(1).into()
}

fn style_body<'a>(tab: &'a TextTab, compact: bool) -> Element<'a, Message> {
    let style_pl = pick_list(
        Some(tab.style.clone()),
        tab.style_names.clone(),
        |value: &String| value.to_string(),
    )
    .on_select(Message::MTextStyle)
    .text_size(11)
    .width(Length::Fixed(if compact { 112.0 } else { 150.0 }));
    let annotative = row![
        checkbox(tab.annotative)
            .on_toggle(Message::MTextAnnotative)
            .size(14),
        make_icon(IconKind::Svg(MT_ANNOTATIVE), 16.0),
        label_if(!compact, "Annotative"),
    ]
    .spacing(4)
    .align_y(iced::Center);
    let mask = row![
        checkbox(tab.mask).on_toggle(Message::MTextMask).size(14),
        make_icon(IconKind::Svg(MT_MASK), 16.0),
        label_if(!compact, "Mask"),
    ]
    .spacing(4)
    .align_y(iced::Center);
    row![
        stack(vec![style_pl.into(), annotative.into(), mask.into()]),
        stack(vec![field("Height", &tab.height, Message::MTextHeight, 58.0, compact)]),
    ]
    .spacing(8)
    .into()
}

fn formatting_body<'a>(tab: &'a TextTab, compact: bool) -> Element<'a, Message> {
    let fmt = |bytes: &'static [u8], label: &'static str, kind: MTextFmt| {
        icon_button(t!(label).into_owned(), IconKind::Svg(bytes), Message::MTextFmt(kind), false)
    };
    let font_sel = if tab.font.trim().is_empty() {
        "[Style default]".to_string()
    } else {
        tab.font.clone()
    };
    let font_pl = pick_list(
        Some(font_sel),
        MTEXT_FONTS.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        |value: &String| t!(value).into_owned(),
    )
    .on_select(Message::MTextFont)
    .text_size(11)
    .width(Length::Fixed(if compact { 100.0 } else { 120.0 }));
    let colour = container(color_selector(
        AcadColor::from_index(tab.color_aci as i16),
        tab.color_picker_open,
        ColorExtras {
            by_layer: true,
            by_block: false,
            ..Default::default()
        },
        Message::MTextColorChanged,
        Message::MTextColorPickerToggle,
        Message::OpenColorWindow(
            crate::app::ColorPickTarget::MText,
            AcadColor::from_index(tab.color_aci as i16),
        ),
    ))
    .width(Length::Fixed(150.0));
    let first = row![
        icon_button(
            t!("Match").into_owned(),
            IconKind::Svg(MATCH_PROP),
            Message::MTextMatch,
            tab.match_armed,
        ),
        fmt(MT_BOLD, "Bold", MTextFmt::Bold),
        fmt(MT_ITALIC, "Italic", MTextFmt::Italic),
        fmt(MT_UNDERLINE, "Underline", MTextFmt::Underline),
    ]
    .spacing(2)
    .align_y(iced::Center);
    let second = row![
        fmt(MT_OVERLINE, "Overline", MTextFmt::Overline),
        fmt(MT_STRIKE, "Strikethrough", MTextFmt::Strike),
        fmt(MT_UPPER, "Uppercase", MTextFmt::Uppercase),
        fmt(MT_LOWER, "Lowercase", MTextFmt::Lowercase),
    ]
    .spacing(2)
    .align_y(iced::Center);
    let third = row![
        word_button("Stack", Message::MTextStack),
        word_button("Clear", Message::MTextClearFormatting),
    ]
    .spacing(2);
    row![
        stack(vec![first.into(), second.into(), third.into()]),
        stack(vec![font_pl.into(), colour.into()]),
        stack(vec![
            field("Oblique", &tab.oblique, Message::MTextOblique, 44.0, compact),
            field("Width", &tab.width, Message::MTextWidth, 44.0, compact),
            field("Tracking", &tab.char_space, Message::MTextCharSpace, 44.0, compact),
        ]),
    ]
    .spacing(8)
    .into()
}

fn paragraph_body<'a>(tab: &'a TextTab, compact: bool) -> Element<'a, Message> {
    let justify = pick_list(
        Some(JustifyChoice(tab.attachment)),
        JustifyChoice::ALL,
        |value: &JustifyChoice| value.to_string(),
    )
    .on_select(|c: JustifyChoice| Message::MTextJustify(c.0))
    .text_size(11)
    .width(Length::Fixed(if compact { 96.0 } else { 112.0 }));
    let align = |bytes: &'static [u8], label: &'static str, align: ParaAlign| {
        icon_button(t!(label).into_owned(), IconKind::Svg(bytes), Message::MTextAlign(align), false)
    };
    let spacing = |label: &'static str, value: f32| word_button(label, Message::MTextLineSpacing(value));
    let aligns = row![
        align(MT_ALIGN_LEFT, "Align left", ParaAlign::Left),
        align(MT_ALIGN_CENTER, "Align center", ParaAlign::Center),
        align(MT_ALIGN_RIGHT, "Align right", ParaAlign::Right),
        align(MT_ALIGN_JUSTIFY, "Justify", ParaAlign::Justify),
    ]
    .spacing(2)
    .align_y(iced::Center);
    let line_spacing = row![
        spacing("1", 1.0),
        spacing("1.5", 1.5),
        spacing("2", 2.0),
        list_control(tab, compact),
    ]
    .spacing(2)
    .align_y(iced::Center);
    let width_max = (tab.height.trim().parse::<f64>().unwrap_or(0.0).max(0.0) * 40.0)
        .max(tab.rect_width * 2.0)
        .max(2e-6);
    let box_width = row![
        label_if(!compact, "Box width"),
        slider(
            1e-6..=width_max,
            tab.rect_width.clamp(1e-6, width_max),
            Message::MTextRectWidth,
        )
        .step((width_max * 0.01).max(1e-6))
        .width(Length::Fixed(if compact { 90.0 } else { 120.0 })),
    ]
    .spacing(4)
    .align_y(iced::Center);
    row![
        stack(vec![justify.into(), aligns.into(), line_spacing.into()]),
        stack(vec![
            paragraph_field("First", &tab.paragraph[0], ParaNumber::FirstIndent, compact),
            paragraph_field("Left", &tab.paragraph[1], ParaNumber::LeftIndent, compact),
            paragraph_field("Right", &tab.paragraph[2], ParaNumber::RightIndent, compact),
        ]),
        stack(vec![
            paragraph_field("Before", &tab.paragraph[3], ParaNumber::SpaceBefore, compact),
            paragraph_field("After", &tab.paragraph[4], ParaNumber::SpaceAfter, compact),
            box_width.into(),
        ]),
        stack(vec![field("Box height", &tab.rect_height, Message::MTextColumnHeight, 56.0, compact)]),
    ]
    .spacing(8)
    .into()
}

/// The Bullets and Numbering control: a button that opens AutoCAD's menu of list choices
/// and the two Allow switches. The choices are disabled while Allow Bullets and Lists is
/// off; the switches stay live.
fn list_control<'a>(tab: &'a TextTab, compact: bool) -> Element<'a, Message> {
    use crate::app::mtext_lists::ListChoice;
    let open = tab.list_menu_open;
    let allowed = tab.list_allowed;
    let face: Element<'a, Message> = if compact {
        make_icon(IconKind::Svg(MT_BULLETS), 16.0)
    } else {
        row![
            make_icon(IconKind::Svg(MT_BULLETS), 16.0),
            text(t!("Bullets and Numbering").into_owned()).size(11),
        ]
        .spacing(4)
        .align_y(iced::Center)
        .into()
    };
    let head = button(face)
        .on_press(Message::MTextListMenu(!open))
        .style(move |theme: &iced::Theme, status| tool_btn_style(theme, open, status))
        .height(Length::Fixed(ROW_H))
        .padding([3, 6]);

    let mut menu = column![].spacing(0);
    let choices: [(&'static str, ListChoice); 7] = [
        ("Off", ListChoice::Off),
        ("Numbered", ListChoice::Numbered),
        ("Lettered Uppercase", ListChoice::UpperLetters),
        ("Lettered Lowercase", ListChoice::LowerLetters),
        ("Bulleted", ListChoice::Bulleted),
        ("Start", ListChoice::Start),
        ("Continue", ListChoice::Continue),
    ];
    for (label, choice) in choices {
        let mut item = button(text(t!(label).into_owned()).size(11))
            .style(move |theme: &iced::Theme, status| tool_btn_style(theme, false, status))
            .width(Length::Fill)
            .padding([3, 8]);
        if allowed {
            item = item.on_press(Message::MTextList(choice));
        }
        menu = menu.push(item);
    }
    let switch = |label: &'static str, on: bool, message: fn(bool) -> Message| {
        row![
            checkbox(on).on_toggle(message).size(14),
            text(t!(label).into_owned()).size(11),
        ]
        .spacing(6)
        .align_y(iced::Center)
        .padding([3, 8])
    };
    menu = menu.push(switch(
        "Allow Auto Bullets and Numbering",
        tab.list_auto,
        Message::MTextListAuto,
    ));
    menu = menu.push(switch("Allow Bullets and Lists", allowed, Message::MTextListAllowed));

    let popup = container(menu.width(Length::Fixed(240.0)))
        .padding(4)
        .style(|theme: &iced::Theme| {
            let palette = theme.palette();
            container::Style {
                background: Some(iced::Background::Color(palette.background.weak.color)),
                border: iced::Border {
                    color: palette.background.neutral.color,
                    width: 1.0,
                    radius: 2.0.into(),
                },
                ..Default::default()
            }
        });
    iced_aw::DropDown::new(head, popup, open)
        .width(Length::Fixed(240.0))
        .alignment(iced_aw::drop_down::Alignment::Bottom)
        .offset(2.0)
        .on_dismiss(Message::MTextListMenu(false))
        .into()
}

/// The Symbol control: a button that opens AutoCAD's symbol menu (each symbol with its
/// code, then "Other..." for any Unicode code point). An open "Other..." entry sits
/// beside it and inserts the character its code point names.
fn symbol_control<'a>(tab: &'a TextTab, compact: bool) -> Element<'a, Message> {
    let open = tab.symbol_menu_open;
    let face: Element<'a, Message> = if compact {
        make_icon(IconKind::Svg(MT_SYMBOL), 16.0)
    } else {
        row![
            make_icon(IconKind::Svg(MT_SYMBOL), 16.0),
            text(t!("Symbol").into_owned()).size(11),
        ]
        .spacing(4)
        .align_y(iced::Center)
        .into()
    };
    let head = button(face)
        .on_press(Message::MTextSymbolMenu(!open))
        .style(move |theme: &iced::Theme, status| tool_btn_style(theme, open, status))
        .height(Length::Fixed(ROW_H))
        .padding([3, 6]);

    let mut menu = column![].spacing(0);
    for choice in SYMBOLS.iter() {
        menu = menu.push(
            button(
                row![
                    text(choice.label).size(11).width(Length::Fill),
                    text(choice.code).size(10),
                ]
                .spacing(8)
                .align_y(iced::Center),
            )
            .on_press(Message::MTextInsert(choice.glyph.to_string()))
            .style(move |theme: &iced::Theme, status| tool_btn_style(theme, false, status))
            .width(Length::Fill)
            .padding([3, 8]),
        );
    }
    menu = menu.push(
        button(text(t!("Other...").into_owned()).size(11))
            .on_press(Message::MTextSymbolOther)
            .style(move |theme: &iced::Theme, status| tool_btn_style(theme, false, status))
            .width(Length::Fill)
            .padding([3, 8]),
    );
    let popup = container(menu.width(Length::Fixed(260.0)))
        .padding(4)
        .style(|theme: &iced::Theme| {
            let palette = theme.palette();
            container::Style {
                background: Some(iced::Background::Color(palette.background.weak.color)),
                border: iced::Border {
                    color: palette.background.neutral.color,
                    width: 1.0,
                    radius: 2.0.into(),
                },
                ..Default::default()
            }
        });
    let menu_button = iced_aw::DropDown::new(head, popup, open)
        .width(Length::Fixed(260.0))
        .alignment(iced_aw::drop_down::Alignment::Bottom)
        .offset(2.0)
        .on_dismiss(Message::MTextSymbolMenu(false));

    let mut control = row![menu_button].spacing(4).align_y(iced::Center);
    if let Some(entry) = tab.symbol_other.as_deref() {
        control = control
            .push(
                text_input("Code point, e.g. 2248", entry)
                    .on_input(Message::MTextSymbolOtherInput)
                    .on_submit(Message::MTextSymbolOtherInsert)
                    .size(11)
                    .width(Length::Fixed(140.0)),
            )
            .push(
                button(text(t!("Insert").into_owned()).size(11))
                    .on_press(Message::MTextSymbolOtherInsert)
                    .style(move |theme: &iced::Theme, status| tool_btn_style(theme, false, status))
                    .height(Length::Fixed(ROW_H))
                    .padding([3, 6]),
            )
            .push(
                button(text("\u{00D7}").size(11))
                    .on_press(Message::MTextSymbolOtherClose)
                    .style(move |theme: &iced::Theme, status| tool_btn_style(theme, false, status))
                    .height(Length::Fixed(ROW_H))
                    .padding([3, 6]),
            );
    }
    control.into()
}

fn insert_body<'a>(tab: &'a TextTab, compact: bool) -> Element<'a, Message> {
    let columns = pick_list(
        Some(tab.column_mode.clone()),
        COLUMN_MODES.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        |value: &String| t!(value).into_owned(),
    )
    .on_select(Message::MTextColumnMode)
    .text_size(11)
    .width(Length::Fixed(112.0));
    let symbol = symbol_control(tab, compact);
    let reverse = row![
        checkbox(tab.column_flow_reversed)
            .on_toggle(Message::MTextColumnFlowReversed)
            .size(14),
        text(t!("Reverse").into_owned()).size(11),
    ]
    .spacing(4)
    .align_y(iced::Center);
    row![
        stack(vec![
            row![text(t!("Columns").into_owned()).size(11), columns]
                .spacing(4)
                .align_y(iced::Center)
                .into(),
            symbol.into(),
            field_button(compact),
        ]),
        stack(vec![
            field("Count", &tab.column_count, Message::MTextColumnCount, 42.0, compact),
            field("Width", &tab.column_width, Message::MTextColumnWidth, 56.0, compact),
            field("Gutter", &tab.column_gutter, Message::MTextColumnGutter, 56.0, compact),
        ]),
        stack(vec![reverse.into()]),
    ]
    .spacing(8)
    .into()
}

fn tools_body<'a>(tab: &'a TextTab, compact: bool) -> Element<'a, Message> {
    let width = if compact { 96.0 } else { 150.0 };
    let find = row![
        text_input(&t!("Find"), &tab.find_text)
            .on_input(Message::MTextFindText)
            .width(Length::Fixed(width))
            .padding(3)
            .size(12),
        word_button("Next", Message::MTextFindNext),
    ]
    .spacing(4)
    .align_y(iced::Center);
    let replace = row![
        text_input(&t!("Replace"), &tab.replace_text)
            .on_input(Message::MTextReplaceText)
            .width(Length::Fixed(width))
            .padding(3)
            .size(12),
        word_button("Replace", Message::MTextReplaceNext),
    ]
    .spacing(4)
    .align_y(iced::Center);
    row![
        stack(vec![
            text(t!("Find & Replace").into_owned()).size(10).style(muted_text_style).into(),
            find.into(),
            replace.into(),
        ]),
        stack(vec![word_button("Replace All", Message::MTextReplaceAll)]),
    ]
    .spacing(8)
    .into()
}

fn options_body<'a>(tab: &'a TextTab, compact: bool) -> Element<'a, Message> {
    let ruler = row![
        checkbox(tab.ruler).on_toggle(Message::MTextRuler).size(14),
        label_if(!compact, "Ruler"),
    ]
    .spacing(4)
    .align_y(iced::Center);
    let history = |bytes: &'static [u8], label: &'static str, click: Message| {
        icon_button(t!(label).into_owned(), IconKind::Svg(bytes), click, false)
    };
    row![
        stack(vec![ruler.into()]),
        stack(vec![row![
            history(UNDO, "Undo", Message::MTextUndo),
            history(REDO, "Redo", Message::MTextRedo),
        ]
        .spacing(2)
        .into()]),
    ]
    .spacing(8)
    .into()
}

fn close_body<'a>() -> Element<'a, Message> {
    stack(vec![
        small_button(
            t!("Apply").into_owned(),
            IconKind::Svg(MT_OK),
            Message::MTextApply,
            false,
        ),
        small_button(
            t!("Close Text Editor").into_owned(),
            IconKind::Svg(MT_OK),
            Message::MTextOk,
            false,
        ),
    ])
}

/// A label shown only when `show` is true: the compact renderings drop the words and
/// keep the controls, so the row keeps its shape.
fn label_if<'a>(show: bool, label: &'static str) -> Element<'a, Message> {
    if show {
        text(t!(label).into_owned()).size(11).into()
    } else {
        iced::widget::Space::new().width(0).into()
    }
}

#[cfg(test)]
mod layout_tests {
    use super::super::collapse::{CollapseMode, CollapsePanels};
    use super::{panels, AttachmentPoint, TextTab, TOOL_BAR_H};

    fn sample() -> TextTab {
        TextTab {
            style: "Standard".into(),
            style_names: vec!["Standard".into()],
            annotative: false,
            height: "2.5".into(),
            mask: false,
            font: String::new(),
            color_aci: 256,
            color_picker_open: false,
            symbol_menu_open: false,
            symbol_other: None,
            list_menu_open: false,
            list_auto: true,
            list_allowed: true,
            oblique: "0".into(),
            width: "1".into(),
            char_space: "0".into(),
            attachment: AttachmentPoint::TopLeft,
            rect_width: 40.0,
            rect_height: "0".into(),
            column_mode: "No columns".into(),
            column_count: "2".into(),
            column_width: "5".into(),
            column_gutter: "2".into(),
            column_flow_reversed: false,
            paragraph: ["0".into(), "0".into(), "0".into(), "0".into(), "0".into()],
            find_text: String::new(),
            replace_text: String::new(),
            ruler: true,
            match_armed: false,
        }
    }

    /// Every panel shows its title, at any width.
    #[test]
    fn every_panel_shows_its_title() {
        let tab = sample();
        let row = CollapsePanels::new(panels(&tab), None, TOOL_BAR_H).mode(CollapseMode::Auto);
        let mut ui = iced_test::simulator::Simulator::with_size(
            iced_test::core::Settings::default(),
            (1384.0, 200.0),
            row,
        );
        for title in ["Style", "Formatting", "Paragraph", "Insert", "Tools", "Options", "Close"] {
            assert!(ui.find(title).is_ok(), "the panel shows its title {title}");
        }
    }

    /// At the 1384 px row the Insert and Close panels stay expanded, while Formatting
    /// and Paragraph give up their labels for their compact renderings.
    #[test]
    fn insert_and_close_stay_expanded_at_1384_px() {
        let tab = sample();
        let row = CollapsePanels::new(panels(&tab), None, TOOL_BAR_H).mode(CollapseMode::Auto);
        let mut ui = iced_test::simulator::Simulator::with_size(
            iced_test::core::Settings::default(),
            (1384.0, 200.0),
            row,
        );
        assert!(ui.find("Columns").is_ok(), "Insert stays expanded (Columns)");
        assert!(ui.find("Close Text Editor").is_ok(), "Close stays expanded");
        assert!(ui.find("Oblique").is_err(), "Formatting is compact at 1384 px");
        assert!(ui.find("Box width").is_err(), "Paragraph is compact at 1384 px");
        // Paragraph keeps its compact body at this width, with its line spacing buttons.
        assert!(ui.find("1.5").is_ok(), "Paragraph keeps its line spacing buttons at 1384 px");
    }
}
