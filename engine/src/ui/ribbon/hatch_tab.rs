//! The Hatch Creation tab: the panels HATCH and GRADIENT show while they run. Each
//! control sends its `HatchControl`, and the command turns it into the keystrokes of its
//! own options. The values shown are the command's; nothing here decides what a value
//! means. The tab itself (header, selection, height) is the ribbon's.

use codec::entities::HatchStyleType;
use codec::types::Color as AcadColor;
use iced::advanced::text as advanced_text;
use iced::widget::tooltip::Position as TipPos;
use iced::widget::{
    button, canvas, column, container, row, scrollable, slider, text, text_input, tooltip, Row,
};
use iced::{Element, Length, Padding, Theme};

use super::collapse::Panel;
use super::widgets::{
    automatic_large_button, combo_btn_style, make_icon, make_tip, muted_text_style,
    popup_panel_style, popup_row_style, tip_style, tool_btn_style, LARGE_ICON, SMALL_ICON,
    SMALL_W,
};
use super::{HashMap, Ribbon};
use crate::app::{ColorPickTarget, Message};
use crate::modules::draw::draw::hatch::panel::{
    HatchControl, HatchField, HatchPanel, HatchType, PANEL_COLOURS,
};
use crate::modules::draw::draw::hatch::{gradient_prompt_code, ExtentsCorner, HatchDrawOrder};
use crate::modules::IconKind;
use crate::scene::model::hatch_model::{GradientKind, HatchPattern};
use crate::scene::model::hatch_patterns;
use crate::t;
use crate::ui::icons;
use crate::ui::properties::{acad_color_display, HatchPatternPreview};
use crate::ui::wrap_bar::PosReport;
use crate::ui::ROW_H;

pub(super) const PATTERN_ID: &str = "HATCH_PATTERN_DD";
pub(super) const TYPE_ID: &str = "HATCH_TYPE_DD";
pub(super) const COLOUR_ID: &str = "HATCH_COLOUR_DD";
pub(super) const BACKGROUND_ID: &str = "HATCH_BACKGROUND_DD";
pub(super) const LAYER_ID: &str = "HATCH_LAYER_DD";
pub(super) const CORNER_ID: &str = "HATCH_CORNER_DD";
pub(super) const ISLAND_ID: &str = "HATCH_ISLAND_DD";
pub(super) const DRAW_ORDER_ID: &str = "HATCH_DRAW_ORDER_DD";

/// Width of a text field's box, and of a dropdown list.

const LIST_W: f32 = 180.0;
/// Tallest a dropdown list grows before it scrolls.
const LIST_MAX_H: f32 = 360.0;

/// Swatches the Pattern gallery strip shows at once.
pub(super) const GALLERY_FULL: usize = 6;
/// Swatches the compact gallery shows: the gallery gives up width to this before any other panel.
pub(super) const GALLERY_COMPACT: usize = 3;
/// A gallery swatch's preview: the pattern drawn from its own definition at the gallery scale.
const SWATCH_W: f32 = 52.0;
const SWATCH_H: f32 = 66.0;
/// The expanded gallery's grid: swatches per row, and its width.
const GRID_COLUMNS: usize = 4;
const GRID_W: f32 = GRID_COLUMNS as f32 * (SWATCH_W + 8.0) + 12.0;
/// A gradient swatch's second colour: the accent blue, the first colour being the theme's primary.
const GRADIENT_END: [f32; 4] = [0.427, 0.718, 0.929, 1.0];
/// Height of a gallery scroll arrow and of the expand button.
const ARROW_H: f32 = 22.0;
/// A Properties slider's width.
const SLIDER_W: f32 = 56.0;
/// The dropdown that picks a transparency's mode: ByLayer, ByBlock, or the value in use.
pub(super) const TRANSPARENCY_ID: &str = "HATCH_TRANSPARENCY_DD";

const COLOR_PALETTE: &[u8] = include_bytes!("../../../assets/icons/color_palette.svg");

const TRI_UP: &[u8] = include_bytes!("../../../assets/icons/ui/tri_up.svg");
const TRI_DOWN: &[u8] = include_bytes!("../../../assets/icons/ui/tri_down.svg");
const GALLERY_EXPAND: &[u8] = include_bytes!("../../../assets/icons/hatch/gallery_expand.svg");
const TYPE_SOLID: &[u8] = include_bytes!("../../../assets/icons/hatch/hatch_solid.svg");
const TYPE_GRADIENT: &[u8] = include_bytes!("../../../assets/icons/hatch/hatch_gradient.svg");
const TYPE_PATTERN: &[u8] = include_bytes!("../../../assets/icons/hatch/hatch_lines.svg");
const TYPE_USER: &[u8] = include_bytes!("../../../assets/icons/hatch/hatch_cross.svg");
const ISLAND_NORMAL: &[u8] = include_bytes!("../../../assets/icons/hatch/island_normal.svg");
const ISLAND_OUTER: &[u8] = include_bytes!("../../../assets/icons/hatch/island_outer.svg");
const ISLAND_IGNORE: &[u8] = include_bytes!("../../../assets/icons/hatch/island_ignore.svg");
const ISLAND_NONE: &[u8] = include_bytes!("../../../assets/icons/hatch/island_none.svg");
const ORIGIN_BOTTOM_LEFT: &[u8] = include_bytes!("../../../assets/icons/hatch/origin_bottom_left.svg");
const ORIGIN_BOTTOM_RIGHT: &[u8] = include_bytes!("../../../assets/icons/hatch/origin_bottom_right.svg");
const ORIGIN_TOP_LEFT: &[u8] = include_bytes!("../../../assets/icons/hatch/origin_top_left.svg");
const ORIGIN_TOP_RIGHT: &[u8] = include_bytes!("../../../assets/icons/hatch/origin_top_right.svg");
const ORIGIN_CENTER: &[u8] = include_bytes!("../../../assets/icons/hatch/origin_center.svg");
const ORIGIN_CURRENT: &[u8] = include_bytes!("../../../assets/icons/hatch/origin_current.svg");

/// One swatch of the Pattern gallery: its name, its preview, what a click sends, and whether it is
/// the pattern the hatch uses now.
struct GalleryEntry {
    label: String,
    pattern: HatchPattern,
    control: HatchControl,
    current: bool,
}

/// The gallery's entries for the panel: the catalog patterns (Solid first) for a pattern hatch, and
/// the gradient ramps for a gradient hatch.
pub(super) fn gallery_len(panel: &HatchPanel) -> usize {
    if panel.kind == HatchType::Gradient {
        GradientKind::CHOICES.len()
    } else {
        hatch_patterns::catalog().len() + hatch_patterns::custom_catalog().entries.len()
    }
}

/// The gallery entry at `index`. Only the entries the gallery shows are cloned.
fn gallery_entry(panel: &HatchPanel, index: usize) -> Option<GalleryEntry> {
    if panel.kind == HatchType::Gradient {
        let (kind, invert) = *GradientKind::CHOICES.get(index)?;
        return Some(GalleryEntry {
            label: kind.choice_label(invert).to_string(),
            pattern: HatchPattern::Gradient {
                angle_deg: 0.0,
                color2: GRADIENT_END,
                kind,
                invert,
                shift: 0.0,
                tint: None,
            },
            control: HatchControl::GradientName(gradient_prompt_code(kind, invert).to_string()),
            current: false,
        });
    }
    // The built-in catalog first, then the Custom group: the .pat patterns on the search path.
    let catalog = hatch_patterns::catalog();
    let (entry_name, entry_gpu) = match catalog.get(index) {
        Some(entry) => (entry.name.clone(), entry.gpu.clone()),
        None => {
            let custom = hatch_patterns::custom_catalog();
            let entry = custom.entries.get(index.checked_sub(catalog.len())?)?;
            (entry.name.clone(), entry.gpu.clone())
        }
    };
    let current = match panel.kind {
        HatchType::Solid => entry_name == "SOLID",
        HatchType::Pattern | HatchType::Custom => hatch_patterns::is_same_pattern(&entry_name, &panel.pattern),
        HatchType::Gradient | HatchType::UserDefined => false,
    };
    Some(GalleryEntry {
        label: entry_name.clone(),
        pattern: entry_gpu,
        control: HatchControl::Pattern(entry_name),
        current,
    })
}

/// The icon a dropdown item shows: the Type, island style and origin position it names.
fn item_icon(control: &HatchControl) -> Option<IconKind> {
    let bytes = match control {
        HatchControl::Type(HatchType::Solid) => TYPE_SOLID,
        HatchControl::Type(HatchType::Gradient) => TYPE_GRADIENT,
        HatchControl::Type(HatchType::Pattern) => TYPE_PATTERN,
        HatchControl::Type(HatchType::UserDefined) => TYPE_USER,
        HatchControl::Type(HatchType::Custom) => TYPE_PATTERN,
        HatchControl::IslandStyle(HatchStyleType::Normal) => ISLAND_NORMAL,
        HatchControl::IslandStyle(HatchStyleType::Outer) => ISLAND_OUTER,
        HatchControl::IslandStyle(HatchStyleType::Ignore) => ISLAND_IGNORE,
        HatchControl::IslandDetection(false) => ISLAND_NONE,
        HatchControl::OriginCorner(ExtentsCorner::BottomLeft) => ORIGIN_BOTTOM_LEFT,
        HatchControl::OriginCorner(ExtentsCorner::BottomRight) => ORIGIN_BOTTOM_RIGHT,
        HatchControl::OriginCorner(ExtentsCorner::TopLeft) => ORIGIN_TOP_LEFT,
        HatchControl::OriginCorner(ExtentsCorner::TopRight) => ORIGIN_TOP_RIGHT,
        HatchControl::OriginCorner(ExtentsCorner::Center) => ORIGIN_CENTER,
        HatchControl::OriginCurrent => ORIGIN_CURRENT,
        _ => return None,
    };
    Some(IconKind::Svg(bytes))
}

/// What the panels draw from: the open dropdown, and the numbers typed but not applied.
struct Ctx<'a> {
    open: Option<&'a str>,
    drafts: &'a HashMap<HatchField, String>,
    /// The first swatch the Pattern gallery shows.
    gallery_first: usize,
    /// The drawing's layers, with their colours for the layer swatches.
    layers: &'a [super::LayerInfo],
    /// The active layer, which the layer row shows for "use current".
    active_layer: &'a str,
}

impl Ctx<'_> {
    fn open(&self, id: &str) -> bool {
        self.open == Some(id)
    }
}


/// One item of a dropdown list: its label, whether it is the current one, what a click sends, and
/// the swatch or icon it shows.
struct Item {
    label: String,
    checked: bool,
    click: Message,
    swatch: Option<iced::Color>,
    icon: Option<IconKind>,
}

impl Item {
    /// An item whose click sends a Hatch Creation control.
    fn control(label: String, checked: bool, control: HatchControl) -> Self {
        let icon = item_icon(&control);
        Self {
            label,
            checked,
            click: Message::HatchPanelControl(control),
            swatch: None,
            icon,
        }
    }
}

/// The colour rows: the hatch's colour and background, or the two gradient colours.
#[derive(Clone, Copy)]
enum ColourRow {
    Colour,
    Background,
    GradientOne,
    GradientTwo,
}

impl ColourRow {
    /// The control an item of this row sends, for the colour word it answers with.
    fn control(self, word: String) -> HatchControl {
        match self {
            Self::Colour => HatchControl::Colour(word),
            Self::Background => HatchControl::Background(word),
            Self::GradientOne => HatchControl::GradientColour {
                second: false,
                answer: word,
            },
            Self::GradientTwo => HatchControl::GradientColour {
                second: true,
                answer: word,
            },
        }
    }

    /// The colour window's target: "Select colors…" opens it for this row.
    fn window(self) -> ColorPickTarget {
        match self {
            Self::Colour => ColorPickTarget::HatchColour,
            Self::Background => ColorPickTarget::HatchBackground,
            Self::GradientOne => ColorPickTarget::HatchGradientColour(false),
            Self::GradientTwo => ColorPickTarget::HatchGradientColour(true),
        }
    }
}

/// The dropdown list a Hatch Creation dropdown opens, placed under its button.
pub(super) fn dropdown_overlay<'a>(
    ribbon: &'a Ribbon,
    open_id: &str,
    win: (f32, f32),
) -> Option<Element<'a, Message>> {
    let panel = ribbon.hatch_panel.as_ref()?;
    if open_id == PATTERN_ID {
        return Some(gallery_grid(ribbon, panel, open_id, win.0));
    }
    let gradient = panel.gradient_colours.is_some();
    let items: Vec<Item> = match open_id {
        TYPE_ID => HatchType::ALL
            .iter()
            // A hatch that exists is not made user-defined: the editor offers the other types.
            .filter(|kind| !panel.editing || match kind {
                // An existing hatch takes its pattern from HATCHEDIT, not a new user definition
                // or a gradient (which only a gradient hatch keeps).
                HatchType::UserDefined => false,
                HatchType::Gradient => panel.kind == HatchType::Gradient,
                _ => true,
            })
            .map(|kind| Item::control(kind.label(), *kind == panel.kind, HatchControl::Type(*kind)))
            .collect(),
        COLOUR_ID => {
            let (colour, _) = colour_rows(panel);
            let row = if gradient { ColourRow::GradientOne } else { ColourRow::Colour };
            colour_items(row, &panel.colour_word, colour.current)
        }
        BACKGROUND_ID => {
            let (_, background) = colour_rows(panel);
            let row = if gradient { ColourRow::GradientTwo } else { ColourRow::Background };
            colour_items(row, &panel.background_word, background.current)
        }
        LAYER_ID => std::iter::once(Item::control(
            t!("Use current").into_owned(),
            panel.layer == t!("use current").as_ref(),
            HatchControl::Layer(".".to_string()),
        ))
        .chain(ribbon.layer_infos.iter().map(|info| Item {
            label: info.name.clone(),
            checked: info.name == panel.layer,
            click: Message::HatchPanelControl(HatchControl::Layer(info.name.clone())),
            swatch: Some(info.color),
            icon: None,
        }))
        .collect(),
        TRANSPARENCY_ID => [
            ("ByLayer", "BYLAYER"),
            ("ByBlock", "BYBLOCK"),
            ("Use current", "."),
        ]
        .into_iter()
        .map(|(label, word)| {
            let checked = panel.transparency.eq_ignore_ascii_case(label);
            Item::control(
                t!(label).into_owned(),
                checked,
                HatchControl::Field(HatchField::Transparency, word.to_string()),
            )
        })
        .collect(),
        CORNER_ID => std::iter::once(Item::control(
            t!("Use current").into_owned(),
            false,
            HatchControl::OriginCurrent,
        ))
        .chain(
            [
                ExtentsCorner::BottomLeft,
                ExtentsCorner::BottomRight,
                ExtentsCorner::TopLeft,
                ExtentsCorner::TopRight,
                ExtentsCorner::Center,
            ]
            .into_iter()
            .map(|corner| Item::control(corner.label(), false, HatchControl::OriginCorner(corner))),
        )
        .collect(),
        ISLAND_ID => {
            let mut items: Vec<Item> = [
                (HatchStyleType::Normal, "Normal"),
                (HatchStyleType::Outer, "Outer"),
                (HatchStyleType::Ignore, "Ignore"),
            ]
            .into_iter()
            .map(|(style, label)| {
                let current = panel.island_detection && panel.island_style == style;
                Item::control(
                    t!(label).into_owned(),
                    current,
                    HatchControl::IslandStyle(style),
                )
            })
            .collect();
            items.push(Item::control(
                t!("No island detection").into_owned(),
                !panel.island_detection,
                HatchControl::IslandDetection(false),
            ));
            items
        }
        DRAW_ORDER_ID => [
            HatchDrawOrder::NotAssigned,
            HatchDrawOrder::SendToBack,
            HatchDrawOrder::BringToFront,
            HatchDrawOrder::BehindBoundary,
            HatchDrawOrder::InFrontOfBoundary,
        ]
        .into_iter()
        .map(|order| {
            Item::control(
                order.label(),
                panel.draw_order == order,
                HatchControl::DrawOrder(order),
            )
        })
        .collect(),
        _ => return None,
    };
    let list_h = (items.len() as f32 * ROW_H).min(LIST_MAX_H);
    let rows: Vec<Element<'a, Message>> = items.into_iter().map(item_row).collect();
    let list = container(scrollable(column(rows)).height(Length::Fixed(list_h)))
        .style(popup_panel_style)
        .width(Length::Fixed(LIST_W));
    Some(ribbon.place_dropdown(open_id, list.into(), LIST_W, win.0))
}

/// A colour dropdown's items: ByLayer and ByBlock (a gradient colour takes neither), or None for a
/// background, then the seven standard colours with their swatches, and Select colors…, which opens
/// the colour window for the row.
fn colour_items(row: ColourRow, current_word: &str, current: AcadColor) -> Vec<Item> {
    let mut items = Vec::new();
    match row {
        ColourRow::Background => items.push(Item::control(
            t!("None").into_owned(),
            current_word == ".",
            row.control(".".to_string()),
        )),
        ColourRow::Colour => {
            items.push(Item::control(
                t!("ByLayer").into_owned(),
                current_word.eq_ignore_ascii_case("BYLAYER"),
                row.control("BYLAYER".to_string()),
            ));
            items.push(Item::control(
                t!("ByBlock").into_owned(),
                current_word.eq_ignore_ascii_case("BYBLOCK"),
                row.control("BYBLOCK".to_string()),
            ));
        }
        ColourRow::GradientOne | ColourRow::GradientTwo => {}
    }
    for (index, word) in PANEL_COLOURS.iter().enumerate() {
        items.push(Item {
            label: title_case(word),
            checked: current_word == *word,
            click: Message::HatchPanelControl(row.control(word.to_string())),
            swatch: Some(acad_color_display(AcadColor::Index(index as u8 + 1)).0),
            icon: None,
        });
    }
    items.push(Item {
        label: t!("Select colors…").into_owned(),
        checked: false,
        click: Message::OpenColorWindow(row.window(), current),
        swatch: None,
        icon: Some(IconKind::Svg(COLOR_PALETTE)),
    });
    items
}

/// The colour a colour word names: ByBlock, a standard colour, an index, or else ByLayer.
fn word_color(word: &str) -> AcadColor {
    let trimmed = word.trim();
    if trimmed.eq_ignore_ascii_case("BYBLOCK") {
        return AcadColor::ByBlock;
    }
    if let Some(index) = PANEL_COLOURS
        .iter()
        .position(|name| name.eq_ignore_ascii_case(trimmed))
    {
        return AcadColor::Index(index as u8 + 1);
    }
    match trimmed.parse::<u8>() {
        Ok(index) if index >= 1 => AcadColor::Index(index),
        _ => AcadColor::ByLayer,
    }
}

fn title_case(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A dropdown row: a check, the swatch or icon it shows, and its label.
fn item_row<'a>(item: Item) -> Element<'a, Message> {
    let mut cells: Vec<Element<'a, Message>> = vec![icons::themed_check_cell::<Message>(item.checked)];
    if let Some(color) = item.swatch {
        cells.push(crate::ui::color_select::swatch(color));
    } else if let Some(icon) = item.icon {
        cells.push(container(make_icon(icon, SMALL_ICON)).width(Length::Fixed(SMALL_W)).into());
    }
    cells.push(text(item.label).size(11).into());
    button(Row::with_children(cells).spacing(4).align_y(iced::Center))
        .on_press(item.click)
        .style(popup_row_style)
        .width(Length::Fill)
        .padding([4, 10])
        .into()
}


/// A panel: its rows of controls, and its title under them.
pub(super) fn frame<'a>(title: Option<&str>, rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    let mut parts: Vec<Element<'a, Message>> = vec![column(rows).spacing(2).into()];
    if let Some(title) = title {
        parts.push(
            text(title.to_string())
                .size(9)
                .style(muted_text_style)
                .into(),
        );
    }
    container(column(parts).spacing(1).align_x(iced::Center))
        .padding([0, 2])
        .into()
}

/// A one-shot control: it sends its keystrokes when pressed.
fn command_button<'a>(label: String, control: HatchControl, active: bool) -> Element<'a, Message> {
    button(text(label).size(11))
        .on_press(Message::HatchPanelControl(control))
        .style(move |theme: &Theme, status| tool_btn_style(theme, active, status))
        .height(ROW_H)
        .padding([2, 8])
        .into()
}

/// A control whose list opens under it.
fn dropdown_button<'a>(id: &'static str, label: String, open: bool) -> Element<'a, Message> {
    PosReport::new(
        id,
        button(
            row![
                text(label).size(11),
                icons::themed_arrow_down::<Message>(8.0)
            ]
            .spacing(4)
            .align_y(iced::Center),
        )
        .on_press(Message::ToggleRibbonDropdown(id.to_string()))
        .style(move |theme: &Theme, status| combo_btn_style(theme, open, status, 3.0))
        .height(ROW_H)
        .padding([2, 8]),
    )
    .into()
}

/// A dropdown button with an icon before its label.
fn dropdown_button_with_icon<'a>(
    id: &'static str,
    icon: Option<IconKind>,
    label: String,
    open: bool,
) -> Element<'a, Message> {
    let mut cells: Vec<Element<'a, Message>> = Vec::new();
    if let Some(icon) = icon {
        cells.push(make_icon(icon, SMALL_ICON));
    }
    cells.push(text(label).size(11).into());
    cells.push(icons::themed_arrow_down::<Message>(8.0));
    PosReport::new(
        id,
        button(Row::with_children(cells).spacing(4).align_y(iced::Center))
            .on_press(Message::ToggleRibbonDropdown(id.to_string()))
            .style(move |theme: &Theme, status| combo_btn_style(theme, open, status, 3.0))
            .height(ROW_H)
            .padding([2, 8]),
    )
    .into()
}

/// A numeric field: its label and the value, which the user may type over. Enter applies it.
fn field<'a>(
    ctx: &Ctx<'a>,
    which: HatchField,
    label: &'static str,
    value: &'a str,
) -> Element<'a, Message> {
    let shown: &'a str = ctx.drafts.get(&which).map(String::as_str).unwrap_or(value);
    row![
        text(label).size(10).style(muted_text_style),
        text_input("", shown)
            .on_input(move |typed| Message::HatchPanelDraft(which, typed))
            .on_submit(Message::HatchPanelSubmit(which))
            .size(11)
            .padding([2, 4])
            .width(Length::Fixed(field_width(which))),
    ]
    .spacing(4)
    .align_y(iced::Center)
    .into()
}

fn yes_no(on: bool) -> String {
    if on {
        t!("Yes").into_owned()
    } else {
        t!("No").into_owned()
    }
}

/// A value as the panel shows it: "Varies" where the selected hatches differ.
fn shown(panel: &HatchPanel, name: &str, value: String) -> String {
    if panel.varies.contains(&name) {
        t!("Varies").into_owned()
    } else {
        value
    }
}

/// A field's text as the panel shows it: "Varies" where the selected hatches differ.
fn shown_text<'a>(panel: &'a HatchPanel, name: &str, value: &'a str) -> &'a str {
    if panel.varies.contains(&name) {
        "Varies"
    } else {
        value
    }
}


/// The Pattern panel: AutoCAD's pattern gallery, a strip of swatches with scroll arrows and an
/// expand button. The gallery shows the gradient ramps while the Type is Gradient.
fn pattern<'a>(ctx: &Ctx<'a>, panel: &HatchPanel, compact: bool) -> Element<'a, Message> {
    let len = gallery_len(panel);
    let visible = if compact { GALLERY_COMPACT } else { GALLERY_FULL };
    let first = ctx.gallery_first.min(len.saturating_sub(visible));
    let swatches: Vec<Element<'a, Message>> = (first..(first + visible).min(len))
        .filter_map(|index| gallery_entry(panel, index))
        .map(gallery_swatch)
        .collect();
    // A compact panel has no room for the scroll arrows: its expand button opens the whole gallery.
    let arrows = if compact {
        column![expand_button()]
    } else {
        column![
            gallery_arrow(TRI_UP, -1, first > 0),
            gallery_arrow(TRI_DOWN, 1, first + visible < len),
            expand_button(),
        ]
    }
    .spacing(0);
    let title = if panel.kind == HatchType::Gradient {
        t!("Gradient")
    } else {
        t!("Pattern")
    };
    frame(
        Some(title.as_ref()),
        vec![row![Row::with_children(swatches).spacing(3), arrows]
            .spacing(4)
            .align_y(iced::Center)
            .into()],
    )
}

/// A gallery swatch: its preview, a click sends its control, and its name shows on hover.
fn gallery_swatch<'a>(entry: GalleryEntry) -> Element<'a, Message> {
    let current = entry.current;
    let control = entry.control;
    let preview = canvas(HatchPatternPreview {
        pattern: entry.pattern,
    })
    .width(Length::Fixed(SWATCH_W))
    .height(Length::Fixed(SWATCH_H));
    let swatch = button(preview)
        .on_press(Message::HatchPanelControl(control))
        .style(move |theme: &Theme, status| tool_btn_style(theme, current, status))
        .padding(2);
    // The pattern the hatch uses is framed in the accent colour, so it stands out among the swatches.
    let framed = container(swatch).padding(1).style(move |theme: &Theme| container::Style {
        border: iced::Border {
            color: if current {
                theme.palette().primary.base.color
            } else {
                iced::Color::TRANSPARENT
            },
            width: 2.0,
            radius: 2.0.into(),
        },
        ..Default::default()
    });
    tooltip(framed, make_tip(entry.label), TipPos::Bottom)
        .gap(4.0)
        .style(tip_style)
        .into()
}

/// The gallery position the current pattern (or gradient) sits at, when the gallery offers it.
pub(super) fn gallery_current_index(panel: &HatchPanel) -> Option<usize> {
    (0..gallery_len(panel))
        .find(|&index| gallery_entry(panel, index).is_some_and(|entry| entry.current))
}

/// A gallery scroll arrow: it moves the strip one swatch, and is off at either end.
fn gallery_arrow<'a>(bytes: &'static [u8], delta: i32, enabled: bool) -> Element<'a, Message> {
    button(icons::themed::<Message>(bytes, 8.0))
        .on_press_maybe(enabled.then_some(Message::HatchGalleryScroll(delta)))
        .style(|theme: &Theme, status| tool_btn_style(theme, false, status))
        .width(Length::Fixed(SMALL_W))
        .height(Length::Fixed(ARROW_H))
        .padding([4, 4])
        .into()
}

/// The expand button under the scroll arrows: it opens the whole gallery as a grid.
fn expand_button<'a>() -> Element<'a, Message> {
    PosReport::new(
        PATTERN_ID,
        button(make_icon(IconKind::Svg(GALLERY_EXPAND), SMALL_ICON))
            .on_press(Message::ToggleRibbonDropdown(PATTERN_ID.to_string()))
            .style(|theme: &Theme, status| tool_btn_style(theme, false, status))
            .width(Length::Fixed(SMALL_W))
            .height(Length::Fixed(ARROW_H))
            .padding([4, 4]),
    )
    .into()
}

/// The expanded gallery: every swatch, in rows that scroll.
fn gallery_grid<'a>(
    ribbon: &'a Ribbon,
    panel: &HatchPanel,
    open_id: &str,
    win_w: f32,
) -> Element<'a, Message> {
    let len = gallery_len(panel);
    // The built-in patterns, then the Custom group under its own heading. A gradient's
    // ramps are one group.
    let catalog_len = if panel.kind == HatchType::Gradient {
        len
    } else {
        hatch_patterns::catalog().len().min(len)
    };
    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    for (range, heading) in [
        (0..catalog_len, None),
        (catalog_len..len, Some(t!("Custom").into_owned())),
    ] {
        if range.is_empty() {
            continue;
        }
        if let Some(heading) = heading {
            rows.push(text(heading).size(11).into());
        }
        for start in range.clone().step_by(GRID_COLUMNS) {
            let cells: Vec<Element<'a, Message>> = (start..(start + GRID_COLUMNS).min(range.end))
                .filter_map(|index| gallery_entry(panel, index))
                .map(gallery_swatch)
                .collect();
            rows.push(Row::with_children(cells).spacing(4).into());
        }
    }
    let list_h = (rows.len() as f32 * (SWATCH_H + 10.0)).min(LIST_MAX_H * 1.5);
    let grid = container(scrollable(column(rows).spacing(4)).height(Length::Fixed(list_h)))
        .style(popup_panel_style)
        .padding(6)
        .width(Length::Fixed(GRID_W));
    ribbon.place_dropdown(open_id, grid.into(), GRID_W, win_w)
}

/// A colour row as the Properties panel shows it: its value's name and swatch, and the
/// colour the colour window starts from.
struct ColourShown {
    name: String,
    swatch: Option<iced::Color>,
    current: AcadColor,
}

/// The colour and background rows: the hatch's, or the two gradient colours while the Type is
/// Gradient.
fn colour_rows(panel: &HatchPanel) -> (ColourShown, ColourShown) {
    match &panel.gradient_colours {
        Some((first, second)) => (
            gradient_shown(Some(first)),
            gradient_shown(second.as_ref()),
        ),
        None => (
            ColourShown {
                name: shown(panel, "colour", panel.colour.clone()),
                swatch: word_swatch(&panel.colour_word),
                current: word_color(&panel.colour_word),
            },
            ColourShown {
                name: shown(panel, "background", panel.background.clone()),
                swatch: word_swatch(&panel.background_word),
                current: word_color(&panel.background_word),
            },
        ),
    }
}

fn gradient_shown(colour: Option<&AcadColor>) -> ColourShown {
    match colour {
        Some(colour) => ColourShown {
            name: crate::ui::color_select::color_display_name(colour.clone()),
            swatch: Some(acad_color_display(colour.clone()).0),
            current: colour.clone(),
        },
        None => ColourShown {
            name: t!("None").into_owned(),
            swatch: None,
            current: AcadColor::ByLayer,
        },
    }
}

/// The swatch a colour word shows: its standard colour or index. ByLayer, ByBlock and "use current"
/// show none.
fn word_swatch(word: &str) -> Option<iced::Color> {
    match word_color(word) {
        AcadColor::Index(index) => Some(acad_color_display(AcadColor::Index(index)).0),
        _ => None,
    }
}

/// The Properties panel: the Type, the colours, the layer, the transparency, the angle and the
/// scale (or the spacing and double, for a user-defined pattern). Each control edits the hatch
/// through the path its typed option takes; a slider applies when it is released.
fn properties<'a>(ctx: &Ctx<'a>, panel: &'a HatchPanel) -> Element<'a, Message> {
    let user = panel.kind == HatchType::UserDefined;
    let type_label = if panel.varies.contains(&"kind") {
        t!("Varies").into_owned()
    } else {
        panel.kind.label()
    };
    let (colour, background) = colour_rows(panel);
    // "Use current" shows the active layer: its name, and its colour as the swatch.
    let layer = if panel.layer == t!("use current").as_ref() {
        ctx.active_layer.to_string()
    } else {
        shown(panel, "layer", panel.layer.clone())
    };
    let layer_swatch = ctx
        .layers
        .iter()
        .find(|info| info.name == layer)
        .map(|info| info.color);
    let mut rows: Vec<Element<'a, Message>> = vec![
        row![
            dropdown_button_with_icon(
                TYPE_ID,
                item_icon(&HatchControl::Type(panel.kind)),
                type_label,
                ctx.open(TYPE_ID),
            ),
            swatch_dropdown_button(COLOUR_ID, colour.swatch, colour.name, ctx.open(COLOUR_ID)),
            swatch_dropdown_button(
                BACKGROUND_ID,
                background.swatch,
                background.name,
                ctx.open(BACKGROUND_ID),
            ),
        ]
        .spacing(4)
        .into(),
        row![
            swatch_dropdown_button(LAYER_ID, layer_swatch, layer, ctx.open(LAYER_ID)),
            transparency(ctx, panel),
        ]
        .spacing(4)
        .into(),
    ];
    if user {
        let double = shown(panel, "double", yes_no(panel.double));
        rows.push(
            row![
                angle(ctx, panel),
                field(ctx, HatchField::Spacing, "Spacing", shown_text(panel, "spacing", &panel.spacing)),
                spinner(HatchField::Spacing),
                command_button(
                    format!("{}: {double}", t!("Double")),
                    HatchControl::UserDouble(!panel.double),
                    false,
                ),
            ]
            .spacing(4)
            .into(),
        );
    } else {
        rows.push(
            row![
                angle(ctx, panel),
                field(ctx, HatchField::Scale, "Scale", shown_text(panel, "scale", &panel.scale)),
                spinner(HatchField::Scale),
            ]
            .spacing(4)
            .into(),
        );
    }
    frame(Some(t!("Properties").as_ref()), rows)
}

/// Transparency: a slider from 0 to 90 and its field, and the choice of ByLayer, ByBlock or a value.
fn transparency<'a>(ctx: &Ctx<'a>, panel: &'a HatchPanel) -> Element<'a, Message> {
    let text = ctx
        .drafts
        .get(&HatchField::Transparency)
        .map_or(panel.transparency.as_str(), String::as_str);
    let choice = if panel.transparency.eq_ignore_ascii_case("ByBlock") {
        t!("ByBlock").into_owned()
    } else if panel.transparency.eq_ignore_ascii_case("ByLayer") {
        t!("ByLayer").into_owned()
    } else {
        t!("Use current").into_owned()
    };
    row![
        slider(0.0..=90.0, leading_number(text, 0.0).clamp(0.0, 90.0), |value| {
            Message::HatchPanelDraft(HatchField::Transparency, format!("{}", value.round() as i32))
        })
        .on_release(Message::HatchPanelSubmit(HatchField::Transparency))
        .step(1.0)
        .width(Length::Fixed(SLIDER_W)),
        field(
            ctx,
            HatchField::Transparency,
            "",
            transparency_value(panel),
        ),
        dropdown_button(TRANSPARENCY_ID, choice, ctx.open(TRANSPARENCY_ID)),
    ]
    .spacing(4)
    .align_y(iced::Center)
    .into()
}

/// A transparency's field text: its percentage, "Varies", or nothing when it is ByLayer, ByBlock or
/// the current value, which the choice beside the field names.
fn transparency_value(panel: &HatchPanel) -> &str {
    if panel.varies.contains(&"transparency") {
        return "Varies";
    }
    let text = panel.transparency.trim();
    if text.trim_end_matches('%').trim().parse::<f64>().is_ok() {
        text
    } else {
        // "Use current" shows the value it takes; ByLayer and ByBlock show none (the choice names them).
        panel.transparency_effective.as_deref().unwrap_or("")
    }
}

/// Angle: a slider from 0 to 359 degrees and its field.
fn angle<'a>(ctx: &Ctx<'a>, panel: &'a HatchPanel) -> Element<'a, Message> {
    let text = ctx
        .drafts
        .get(&HatchField::Angle)
        .map_or(panel.angle.as_str(), String::as_str);
    row![
        slider(0.0..=359.0, leading_number(text, 0.0).clamp(0.0, 359.0), |value| {
            Message::HatchPanelDraft(HatchField::Angle, format!("{}", value.round() as i32))
        })
        .on_release(Message::HatchPanelSubmit(HatchField::Angle))
        .step(1.0)
        .width(Length::Fixed(SLIDER_W)),
        field(ctx, HatchField::Angle, "Angle", shown_text(panel, "angle", &panel.angle)),
    ]
    .spacing(4)
    .align_y(iced::Center)
    .into()
}

/// A spinner: its up and down arrows step the field's value, and apply at once.
fn spinner<'a>(which: HatchField) -> Element<'a, Message> {
    column![spin_arrow(TRI_UP, which, 1), spin_arrow(TRI_DOWN, which, -1)]
        .spacing(0)
        .into()
}

fn spin_arrow<'a>(bytes: &'static [u8], which: HatchField, steps: i32) -> Element<'a, Message> {
    button(icons::themed::<Message>(bytes, 7.0))
        .on_press(Message::HatchPanelStep(which, steps))
        .style(|theme: &Theme, status| tool_btn_style(theme, false, status))
        .width(Length::Fixed(SMALL_W * 0.6))
        .height(Length::Fixed(ROW_H / 2.0))
        .padding([0, 2])
        .into()
}

/// A dropdown button led by a colour swatch when its value has one.
fn swatch_dropdown_button<'a>(
    id: &'static str,
    swatch: Option<iced::Color>,
    label: String,
    open: bool,
) -> Element<'a, Message> {
    let mut cells: Vec<Element<'a, Message>> = Vec::new();
    if let Some(color) = swatch {
        cells.push(crate::ui::color_select::swatch(color));
    }
    cells.push(text(label).size(11).into());
    cells.push(icons::themed_arrow_down::<Message>(8.0));
    PosReport::new(
        id,
        button(Row::with_children(cells).spacing(4).align_y(iced::Center))
            .on_press(Message::ToggleRibbonDropdown(id.to_string()))
            .style(move |theme: &Theme, status| combo_btn_style(theme, open, status, 3.0))
            .height(ROW_H)
            .padding([2, 8]),
    )
    .into()
}

/// The number a value text starts with ("35.0", "40"), or the fallback when it starts with none
/// (ByLayer).
fn leading_number(text: &str, fallback: f64) -> f64 {
    let trimmed = text.trim();
    let end = trimmed
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit() || *c == '.' || *c == ',' || *c == '-')
        .last()
        .map_or(0, |(index, c)| index + c.len_utf8());
    trimmed[..end].replace(',', ".").parse::<f64>().unwrap_or(fallback)
}



const PICK_POINTS_ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/hatch/pick_points.svg"));
const SELECT_ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/hatch/select_objects.svg"));
const REMOVE_ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/hatch/remove_loop.svg"));
const RECREATE_ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/hatch/recreate.svg"));
const ORIGIN_SET_ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/hatch/origin_set.svg"));
const STORE_DEFAULT_ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/hatch/store_default.svg"));
const ASSOCIATIVE_ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/hatch/associative.svg"));
const ASSOCIATIVE_OFF_ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/hatch/associative_off.svg"));
/// The Associative button's picture: the solid link while the hatch is associative, the dashed link with a slash while not.
fn associative_icon(on: bool) -> IconKind {
    if on {
        ASSOCIATIVE_ICON
    } else {
        ASSOCIATIVE_OFF_ICON
    }
}
const ANNOTATIVE_ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/hatch/annotative.svg"));
const MATCH_ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/hatch/match_properties.svg"));
const SEPARATE_ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/hatch/separate.svg"));
const DRAW_ORDER_ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/hatch/draw_order.svg"));
const CLOSE_ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/hatch/close.svg"));
const PROPERTIES_ICON: IconKind = IconKind::Svg(COLOR_PALETTE);
/// A panel's rows of buttons: three rows of the ribbon, under which the panel's title sits.
const PANEL_ROW_H: f32 = ROW_H * 3.0;

/// Width of a numeric field: the widest value it shows (a percentage, an angle, a scale, a gap).
fn field_width(which: HatchField) -> f32 {
    match which {
        HatchField::Transparency => 34.0,
        HatchField::Angle => 44.0,
        HatchField::Scale | HatchField::Spacing => 46.0,
        HatchField::Gap => 42.0,
    }
}

/// The tab's panels, each in the four renderings the adaptive ribbon row degrades through: full,
/// compact, collapsed to a button, and tight. A gradient hatch shows only Boundaries and Close.
pub(super) fn panels<'a>(ribbon: &'a Ribbon, panel: &'a HatchPanel) -> Vec<Panel<'a>> {
    let ctx = Ctx {
        open: ribbon.open_dropdown.as_deref(),
        drafts: &ribbon.hatch_drafts,
        gallery_first: ribbon.hatch_gallery_first,
        layers: &ribbon.layer_infos,
        active_layer: &ribbon.active_layer,
    };
    let mut panels = vec![hatch_panel(
        "Boundaries",
        PICK_POINTS_ICON,
        boundaries(panel, false),
        boundaries(panel, true),
    )];
    if !panel.gradient {
        let mut gallery = hatch_panel(
            "Pattern",
            IconKind::Svg(TYPE_PATTERN),
            pattern(&ctx, panel, false),
            pattern(&ctx, panel, true),
        );
        // The gallery gives up width first: fewer swatches before any other panel collapses.
        gallery.shrinks_first = true;
        panels.push(gallery);
        panels.push(hatch_panel(
            "Properties",
            PROPERTIES_ICON,
            properties(&ctx, panel),
            properties(&ctx, panel),
        ));
        panels.push(hatch_panel(
            "Origin",
            ORIGIN_SET_ICON,
            origin(&ctx, panel, false),
            origin(&ctx, panel, true),
        ));
        panels.push(hatch_panel(
            "Options",
            ASSOCIATIVE_ICON,
            options(&ctx, panel, false),
            options(&ctx, panel, true),
        ));
    }
    panels.push(hatch_panel("Close", CLOSE_ICON, close(panel, false), close(panel, true)));
    panels
}

/// A panel with its four renderings: its full and compact rows, and its collapsed buttons.
fn hatch_panel<'a>(
    id: &str,
    icon: IconKind,
    full: Element<'a, Message>,
    compact: Element<'a, Message>,
) -> Panel<'a> {
    Panel {
        id: id.to_string(),
        elements: [
            full,
            compact,
            collapsed_button(id, icon, false),
            collapsed_button(id, icon, true),
        ],
        shrinks_first: false,
    }
}

/// A panel collapsed to a button: its icon and title, which opens the panel's flyout. The tight
/// form is the icon alone.
pub(super) fn collapsed_button<'a>(id: &str, icon: IconKind, tight: bool) -> Element<'a, Message> {
    let click = Message::ToggleRibbonPanel(id.to_string());
    if tight {
        return button(make_icon(icon, SMALL_ICON))
            .on_press(click)
            .style(|theme: &Theme, status| tool_btn_style(theme, false, status))
            .width(Length::Fixed(SMALL_W))
            .height(Length::Fixed(ROW_H))
            .padding([4, 4])
            .into();
    }
    large_button(t!(id).into_owned(), icon, click, false)
}

/// A large button: its icon above its label, at the Draw tab's large size, its width the label's.
pub(super) fn large_button<'a>(label: String, icon: IconKind, click: Message, active: bool) -> Element<'a, Message> {
    let face = button(
        column![
            container(make_icon(icon, LARGE_ICON))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(iced::Center)
                .align_y(iced::Center),
            text(label.clone())
                .size(10)
                .width(Length::Fill)
                .align_x(iced::Center)
                .wrapping(advanced_text::Wrapping::Word),
        ]
        .align_x(iced::Center)
        .spacing(0)
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .on_press(click)
    .style(move |theme: &Theme, status| tool_btn_style(theme, active, status))
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(Padding {
        top: 4.0,
        right: 4.0,
        bottom: 4.0,
        left: 4.0,
    });
    // The face fills its row, which is bounded here: an unbounded fill would lay the panel out
    // off screen.
    container(automatic_large_button(label, face.into()))
        .height(Length::Fixed(PANEL_ROW_H))
        .into()
}

/// A small button with its label beside its icon.
pub(super) fn small_button<'a>(label: String, icon: IconKind, click: Message, active: bool) -> Element<'a, Message> {
    button(
        row![
            container(make_icon(icon, SMALL_ICON)).width(Length::Fixed(SMALL_W)),
            text(label).size(10).wrapping(advanced_text::Wrapping::None),
        ]
        .spacing(3)
        .align_y(iced::Center),
    )
    .on_press(click)
    .style(move |theme: &Theme, status| tool_btn_style(theme, active, status))
    .width(Length::Shrink)
    .height(Length::Fixed(ROW_H))
    .padding([3, 4])
    .into()
}

/// A small icon-only button, its label shown as a tip.
pub(super) fn icon_button<'a>(label: String, icon: IconKind, click: Message, active: bool) -> Element<'a, Message> {
    let btn = button(make_icon(icon, SMALL_ICON))
        .on_press(click)
        .style(move |theme: &Theme, status| tool_btn_style(theme, active, status))
        .width(Length::Fixed(SMALL_W))
        .height(Length::Fixed(ROW_H))
        .padding([4, 4]);
    tooltip(btn, make_tip(label), TipPos::Bottom)
        .gap(4.0)
        .style(tip_style)
        .into()
}

/// A dropdown button showing only its icon and arrow, for the compact rows.
fn dropdown_icon_button<'a>(id: &'static str, icon: IconKind, open: bool) -> Element<'a, Message> {
    PosReport::new(
        id,
        button(
            row![make_icon(icon, SMALL_ICON), icons::themed_arrow_down::<Message>(8.0)]
                .spacing(2)
                .align_y(iced::Center),
        )
        .on_press(Message::ToggleRibbonDropdown(id.to_string()))
        .style(move |theme: &Theme, status| combo_btn_style(theme, open, status, 3.0))
        .height(ROW_H)
        .padding([2, 4]),
    )
    .into()
}

/// A panel's rows of buttons, its title under them, as the Draw tab's panels have.
fn boundaries<'a>(panel: &HatchPanel, compact: bool) -> Element<'a, Message> {
    let select = HatchControl::SelectObjects;
    let remove = HatchControl::RemoveBoundaries;
    let recreate = HatchControl::Recreate;
    if compact {
        let mut icons = vec![
            icon_button(t!("Pick Points").into_owned(), PICK_POINTS_ICON, Message::HatchPanelControl(HatchControl::PickPoints), panel.at_top),
            icon_button(t!("Select").into_owned(), SELECT_ICON, Message::HatchPanelControl(select), false),
            icon_button(t!("Remove").into_owned(), REMOVE_ICON, Message::HatchPanelControl(remove), false),
        ];
        if panel.editing {
            icons.push(icon_button(t!("Recreate").into_owned(), RECREATE_ICON, Message::HatchPanelControl(recreate), false));
        }
        return frame(Some(t!("Boundaries").as_ref()), vec![Row::with_children(icons).spacing(2).into()]);
    }
    let mut small = vec![
        small_button(t!("Select").into_owned(), SELECT_ICON, Message::HatchPanelControl(select), false),
        small_button(t!("Remove").into_owned(), REMOVE_ICON, Message::HatchPanelControl(remove), false),
    ];
    // The editor adds Recreate, so its controls take a third row.
    if panel.editing {
        small.push(small_button(t!("Recreate").into_owned(), RECREATE_ICON, Message::HatchPanelControl(recreate), false));
    }
    let pick = large_button(
        t!("Pick Points").into_owned(),
        PICK_POINTS_ICON,
        Message::HatchPanelControl(HatchControl::PickPoints),
        panel.at_top,
    );
    frame(
        Some(t!("Boundaries").as_ref()),
        vec![row![pick, column(small).spacing(0)]
            .spacing(4)
            .align_y(iced::Center)
            .into()],
    )
}

/// The Origin panel: Set Origin large, the position dropdown with its icons, and Store as default.
fn origin<'a>(ctx: &Ctx<'a>, panel: &HatchPanel, compact: bool) -> Element<'a, Message> {
    let set = Message::HatchPanelControl(HatchControl::OriginSet);
    if compact {
        return frame(
            Some(t!("Origin").as_ref()),
            vec![row![
                icon_button(t!("Set origin").into_owned(), ORIGIN_SET_ICON, set, panel.at_top),
                dropdown_icon_button(CORNER_ID, ORIGIN_SET_ICON, ctx.open(CORNER_ID)),
            ]
            .spacing(2)
            .align_y(iced::Center)
            .into()],
        );
    }
    let mut stack = vec![dropdown_button_with_icon(
        CORNER_ID,
        Some(ORIGIN_SET_ICON),
        t!("Position").into_owned(),
        ctx.open(CORNER_ID),
    )];
    if panel.store_pending {
        stack.push(small_button(
            t!("Don't store").into_owned(),
            STORE_DEFAULT_ICON,
            Message::HatchPanelControl(HatchControl::StoreOrigin(false)),
            false,
        ));
    } else {
        stack.push(small_button(
            t!("Store as default").into_owned(),
            STORE_DEFAULT_ICON,
            Message::HatchPanelControl(HatchControl::StoreOrigin(true)),
            false,
        ));
    }
    frame(
        Some(t!("Origin").as_ref()),
        vec![row![
            large_button(t!("Set Origin").into_owned(), ORIGIN_SET_ICON, set, panel.at_top),
            column(stack).spacing(0),
        ]
        .spacing(4)
        .align_y(iced::Center)
        .into()],
    )
}

/// The Options panel: Associative, Annotative and Match Properties as large toggles that show
/// their state; the gap tolerance, Create Separate Hatches, the island detection and the draw
/// order beside them. The editor offers the associative, annotative, separate, island and draw
/// order options only.
fn options<'a>(ctx: &Ctx<'a>, panel: &'a HatchPanel, compact: bool) -> Element<'a, Message> {
    let island_icon = if panel.island_detection {
        item_icon(&HatchControl::IslandStyle(panel.island_style))
    } else {
        item_icon(&HatchControl::IslandDetection(false))
    };
    let island = if !panel.island_detection {
        t!("No island detection").into_owned()
    } else if panel.varies.contains(&"island") {
        t!("Varies").into_owned()
    } else {
        let style = match panel.island_style {
            HatchStyleType::Normal => t!("Normal"),
            HatchStyleType::Outer => t!("Outer"),
            HatchStyleType::Ignore => t!("Ignore"),
        };
        style.into_owned()
    };
    let associative_click = Message::HatchPanelControl(HatchControl::Associative(!panel.associative));
    let annotative_click = Message::HatchPanelControl(HatchControl::Annotative(!panel.annotative));
    if compact {
        let mut icons = vec![
            icon_button(t!("Associative").into_owned(), associative_icon(panel.associative), associative_click, panel.associative),
            icon_button(t!("Annotative").into_owned(), ANNOTATIVE_ICON, annotative_click, panel.annotative),
        ];
        if !panel.editing {
            icons.push(icon_button(
                t!("Match properties").into_owned(),
                MATCH_ICON,
                Message::HatchPanelControl(HatchControl::Match),
                false,
            ));
        }
        let island_face = match island_icon {
            Some(icon) => dropdown_icon_button(ISLAND_ID, icon, ctx.open(ISLAND_ID)),
            None => dropdown_icon_button(ISLAND_ID, ISLAND_NONE_ICON, ctx.open(ISLAND_ID)),
        };
        icons.push(island_face);
        icons.push(dropdown_icon_button(DRAW_ORDER_ID, DRAW_ORDER_ICON, ctx.open(DRAW_ORDER_ID)));
        return frame(Some(t!("Options").as_ref()), vec![Row::with_children(icons).spacing(2).into()]);
    }
    let mut large = vec![
        large_button(t!("Associative").into_owned(), associative_icon(panel.associative), associative_click, panel.associative),
        large_button(t!("Annotative").into_owned(), ANNOTATIVE_ICON, annotative_click, panel.annotative),
    ];
    if !panel.editing {
        large.push(large_button(
            t!("Match Properties").into_owned(),
            MATCH_ICON,
            Message::HatchPanelControl(HatchControl::Match),
            false,
        ));
    }
    let separate = if panel.editing {
        small_button(t!("Separate hatches").into_owned(), SEPARATE_ICON, Message::HatchPanelControl(HatchControl::Separate(true)), false)
    } else {
        small_button(
            t!("Separate hatches").into_owned(),
            SEPARATE_ICON,
            Message::HatchPanelControl(HatchControl::Separate(!panel.separate)),
            panel.separate,
        )
    };
    let mut first_column = vec![];
    if !panel.editing {
        first_column.push(row![field(ctx, HatchField::Gap, "Gap tolerance", &panel.gap)].into());
    }
    first_column.push(separate);
    let island_button = match island_icon {
        Some(icon) => dropdown_button_with_icon(ISLAND_ID, Some(icon), island, ctx.open(ISLAND_ID)),
        None => dropdown_button_with_icon(ISLAND_ID, Some(ISLAND_NONE_ICON), island, ctx.open(ISLAND_ID)),
    };
    let draw_order = dropdown_button_with_icon(
        DRAW_ORDER_ID,
        Some(DRAW_ORDER_ICON),
        t!("Draw order").into_owned(),
        ctx.open(DRAW_ORDER_ID),
    );
    frame(
        Some(t!("Options").as_ref()),
        vec![row![
            Row::with_children(large).spacing(2),
            column(first_column).spacing(2),
            column![island_button, draw_order].spacing(2),
        ]
        .spacing(4)
        .align_y(iced::Center)
        .into()],
    )
}

/// The Close panel: a large button that closes the Hatch Creation or Hatch Editor tab.
fn close<'a>(panel: &HatchPanel, compact: bool) -> Element<'a, Message> {
    let label = if panel.editing {
        t!("Close Hatch Editor").into_owned()
    } else {
        t!("Close Hatch Creation").into_owned()
    };
    let click = Message::HatchPanelControl(HatchControl::Close);
    if compact {
        return small_button(t!("Close").into_owned(), CLOSE_ICON, click, false);
    }
    large_button(label, CLOSE_ICON, click, false)
}

const ISLAND_NONE_ICON: IconKind = IconKind::Svg(ISLAND_NONE);
