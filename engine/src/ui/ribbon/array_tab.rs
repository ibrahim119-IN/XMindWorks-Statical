//! The Array tab: the contextual tab that shows an associative array's values while its
//! command waits at the grip prompt ("Array Creation"), and for a selected array
//! ("Array"), as AutoCAD's Array tab does. Each panel is a frame of rows, the way the
//! Hatch tab's panels are, so the row keeps the height of the other tabs' rows: nothing
//! in a panel may fill its height. Number fields and buttons send the messages the app
//! answers through the array command; nothing here edits the array itself.

use rustc_hash::FxHashMap as HashMap;

use iced::widget::{button, column, row, text, text_input, Row};
use iced::{Element, Length, Theme};

use super::collapse::Panel;
use super::hatch_tab::{collapsed_button, frame};
use super::widgets::{make_icon, muted_text_style, tool_btn_style, SMALL_ICON};
use crate::app::Message;
use crate::modules::draw::modify::array_edit::{
    ArrayField, ArrayTabAction, ArrayTabModel, ArrayToggle,
};
use crate::modules::IconKind;
use crate::scene::array_assoc::ArrayKind;
use crate::t;
use crate::ui::ROW_H;

const ICON_RECT: &[u8] = include_bytes!("../../../assets/icons/array_rect.svg");
const ICON_POLAR: &[u8] = include_bytes!("../../../assets/icons/array_polar.svg");
const ICON_PATH: &[u8] = include_bytes!("../../../assets/icons/array_path.svg");
/// The Close panel's picture: the same tab close as the Hatch tab's (B tab frame, A cross).
const ICON_CLOSE: &[u8] = include_bytes!("../../../assets/icons/hatch/close.svg");

/// The width of a number field.
const FIELD_W: f32 = 64.0;

/// The rows of one panel body.
type Rows<'a> = Vec<Element<'a, Message>>;

/// The Array tab's panels in AutoCAD's order: Type, the item panels of the array's
/// kind, Properties, and Close.
pub(crate) fn panels<'a>(
    model: &'a ArrayTabModel,
    drafts: &'a HashMap<ArrayField, String>,
) -> Vec<Panel<'a>> {
    let mut out = vec![type_panel(model)];
    match model.kind {
        ArrayKind::Rectangular => {
            out.push(item_panel(
                "array-columns",
                "Columns",
                ICON_RECT,
                move || {
                    field_rows(
                        model,
                        drafts,
                        &[
                            ("Columns", ArrayField::Columns),
                            ("Between", ArrayField::ColumnBetween),
                            ("Total", ArrayField::ColumnTotal),
                        ],
                    )
                },
            ));
            out.push(item_panel("array-rows", "Rows", ICON_RECT, move || {
                field_rows(
                    model,
                    drafts,
                    &[
                        ("Rows", ArrayField::Rows),
                        ("Between", ArrayField::RowBetween),
                        ("Total", ArrayField::RowTotal),
                    ],
                )
            }));
            out.push(item_panel("array-levels", "Levels", ICON_RECT, move || {
                field_rows(
                    model,
                    drafts,
                    &[
                        ("Levels", ArrayField::Levels),
                        ("Between", ArrayField::LevelBetween),
                        ("Total", ArrayField::LevelTotal),
                    ],
                )
            }));
            out.push(properties_panel(
                model,
                &[&[Toggle::Associative, Toggle::BasePoint]],
            ));
        }
        ArrayKind::Polar => {
            out.push(item_panel("array-items", "Items", ICON_POLAR, move || {
                field_rows(
                    model,
                    drafts,
                    &[
                        ("Items", ArrayField::Items),
                        ("Between", ArrayField::ItemBetween),
                        ("Fill", ArrayField::Fill),
                    ],
                )
            }));
            out.push(item_panel("array-rows", "Rows", ICON_POLAR, move || {
                field_rows(
                    model,
                    drafts,
                    &[
                        ("Rows", ArrayField::Rows),
                        ("Between", ArrayField::RowBetween),
                        ("Total", ArrayField::RowTotal),
                    ],
                )
            }));
            out.push(item_panel(
                "array-levels",
                "Levels",
                ICON_POLAR,
                move || {
                    field_rows(
                        model,
                        drafts,
                        &[
                            ("Levels", ArrayField::Levels),
                            ("Between", ArrayField::LevelBetween),
                            ("Total", ArrayField::LevelTotal),
                        ],
                    )
                },
            ));
            out.push(properties_panel(
                model,
                &[
                    &[Toggle::Associative, Toggle::BasePoint],
                    &[Toggle::RotateItems, Toggle::Direction],
                ],
            ));
        }
        ArrayKind::Path => {
            out.push(item_panel("array-items", "Items", ICON_PATH, move || {
                field_rows(
                    model,
                    drafts,
                    &[
                        ("Items", ArrayField::Items),
                        ("Between", ArrayField::ItemBetween),
                        ("Total", ArrayField::ItemTotal),
                    ],
                )
            }));
            out.push(item_panel("array-rows", "Rows", ICON_PATH, move || {
                field_rows(
                    model,
                    drafts,
                    &[
                        ("Rows", ArrayField::Rows),
                        ("Between", ArrayField::RowBetween),
                        ("Total", ArrayField::RowTotal),
                    ],
                )
            }));
            out.push(item_panel("array-levels", "Levels", ICON_PATH, move || {
                field_rows(
                    model,
                    drafts,
                    &[
                        ("Levels", ArrayField::Levels),
                        ("Between", ArrayField::LevelBetween),
                        ("Total", ArrayField::LevelTotal),
                    ],
                )
            }));
            out.push(properties_panel(
                model,
                &[
                    &[Toggle::Associative, Toggle::BasePoint],
                    &[Toggle::TangentDirection, Toggle::Measure],
                    &[Toggle::AlignItems, Toggle::ZDirection],
                ],
            ));
        }
    }
    out.push(close_panel());
    out
}

/// One control of the Properties panel.
#[derive(Clone, Copy)]
enum Toggle {
    Associative,
    BasePoint,
    RotateItems,
    Direction,
    TangentDirection,
    Measure,
    AlignItems,
    ZDirection,
}

impl Toggle {
    fn label(self) -> &'static str {
        match self {
            Toggle::Associative => "Associative",
            Toggle::BasePoint => "Base Point",
            Toggle::RotateItems => "Rotate Items",
            Toggle::Direction => "Direction",
            Toggle::TangentDirection => "Tangent Direction",
            Toggle::Measure => "Measure/Divide",
            Toggle::AlignItems => "Align Items",
            Toggle::ZDirection => "Z Direction",
        }
    }

    fn action(self) -> ArrayTabAction {
        match self {
            Toggle::Associative => ArrayTabAction::Toggle(ArrayToggle::Associative),
            Toggle::BasePoint => ArrayTabAction::BasePoint,
            Toggle::RotateItems => ArrayTabAction::Toggle(ArrayToggle::RotateItems),
            Toggle::Direction => ArrayTabAction::Toggle(ArrayToggle::Direction),
            Toggle::TangentDirection => ArrayTabAction::Toggle(ArrayToggle::TangentDirection),
            Toggle::Measure => ArrayTabAction::Toggle(ArrayToggle::Measure),
            Toggle::AlignItems => ArrayTabAction::Toggle(ArrayToggle::AlignItems),
            Toggle::ZDirection => ArrayTabAction::Toggle(ArrayToggle::ZDirection),
        }
    }

    /// Whether the control shows the property on.
    fn on(self, model: &ArrayTabModel) -> bool {
        match self {
            Toggle::Associative => true,
            Toggle::RotateItems => model.rotate_items,
            Toggle::Direction => model.clockwise,
            Toggle::AlignItems => model.align_items,
            _ => false,
        }
    }
}

/// The Type panel: the array's kind, shown with its icon (the kind cannot be changed
/// from the tab yet).
fn type_panel<'a>(model: &ArrayTabModel) -> Panel<'a> {
    let current = model.kind;
    let icon = match current {
        ArrayKind::Rectangular => ICON_RECT,
        ArrayKind::Polar => ICON_POLAR,
        ArrayKind::Path => ICON_PATH,
    };
    panel("array-type", "Type", icon, move || {
        let kinds = [
            (ArrayKind::Rectangular, "Rectangular", ICON_RECT),
            (ArrayKind::Polar, "Polar", ICON_POLAR),
            (ArrayKind::Path, "Path", ICON_PATH),
        ];
        let items: Vec<Element<'a, Message>> = kinds
            .into_iter()
            .map(|(kind, label, icon)| {
                let active = kind == current;
                button(
                    column![
                        make_icon(IconKind::Svg(icon), SMALL_ICON),
                        text(t!(label).into_owned()).size(9),
                    ]
                    .align_x(iced::Center),
                )
                .style(move |theme: &Theme, status| tool_btn_style(theme, active, status))
                .padding([1, 4])
                .into()
            })
            .collect();
        vec![Row::with_children(items).spacing(2).into()]
    })
}

/// A panel whose body is the rows `rows` builds, shown full and compact, and collapsed to
/// its button.
fn panel<'a>(
    id: &'static str,
    title: &'static str,
    icon: &'static [u8],
    rows: impl Fn() -> Rows<'a>,
) -> Panel<'a> {
    let title = t!(title).into_owned();
    Panel {
        id: id.to_string(),
        elements: [
            frame(Some(title.as_str()), rows()),
            frame(Some(title.as_str()), rows()),
            collapsed_button(id, IconKind::Svg(icon), false),
            collapsed_button(id, IconKind::Svg(icon), true),
        ],
        shrinks_first: false,
    }
}

/// An item panel (Columns, Rows, Levels, Items).
fn item_panel<'a>(
    id: &'static str,
    title: &'static str,
    icon: &'static [u8],
    rows: impl Fn() -> Rows<'a>,
) -> Panel<'a> {
    panel(id, title, icon, rows)
}

/// The Properties panel: its controls in rows of two.
fn properties_panel<'a>(model: &'a ArrayTabModel, rows: &'static [&'static [Toggle]]) -> Panel<'a> {
    panel("array-properties", "Properties", ICON_RECT, move || {
        rows.iter()
            .map(|line| {
                Row::with_children(
                    line.iter()
                        .map(|&toggle| toggle_button(toggle, model))
                        .collect::<Vec<_>>(),
                )
                .spacing(2)
                .into()
            })
            .collect()
    })
}

/// A Properties control: a button that sends its action, lit while the property is on.
fn toggle_button<'a>(toggle: Toggle, model: &ArrayTabModel) -> Element<'a, Message> {
    let active = toggle.on(model);
    button(text(t!(toggle.label()).into_owned()).size(10))
        .on_press(Message::RibbonArrayControl(toggle.action()))
        .style(move |theme: &Theme, status| tool_btn_style(theme, active, status))
        .height(ROW_H)
        .padding([2, 6])
        .into()
}

/// The Close panel: Close Array ends the command and keeps the array.
fn close_panel<'a>() -> Panel<'a> {
    panel("array-close", "Close", ICON_CLOSE, || {
        vec![button(text(t!("Close Array").into_owned()).size(10))
            .on_press(Message::RibbonArrayControl(ArrayTabAction::Close))
            .style(|theme: &Theme, status| tool_btn_style(theme, false, status))
            .height(ROW_H)
            .padding([2, 6])
            .into()]
    })
}

/// One row per field: its label, then the number field, which shows the typed draft
/// while it is being edited.
fn field_rows<'a>(
    model: &ArrayTabModel,
    drafts: &HashMap<ArrayField, String>,
    fields: &[(&'static str, ArrayField)],
) -> Rows<'a> {
    fields
        .iter()
        .map(|&(label, field)| {
            let shown = drafts
                .get(&field)
                .cloned()
                .unwrap_or_else(|| model.value(field));
            row![
                text(t!(label).into_owned())
                    .size(10)
                    .style(muted_text_style),
                text_input("", &shown)
                    .on_input(move |typed| Message::RibbonArrayDraft(field, typed))
                    .on_submit(Message::RibbonArraySubmit(field))
                    .size(11)
                    .padding([2, 4])
                    .width(Length::Fixed(FIELD_W)),
            ]
            .spacing(4)
            .align_y(iced::Center)
            .into()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::collapse::{CollapseMode, CollapsePanels};
    use super::super::widgets::TOOL_BAR_H;
    use super::*;
    use crate::scene::array_assoc::ArrayParams;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    fn rectangular() -> ArrayParams {
        ArrayParams::Rectangular {
            columns: 4,
            column_spacing: 15.0,
            rows: 3,
            row_spacing: 12.0,
            row_elevation: 0.0,
            levels: 1,
            level_spacing: 1.0,
            angle: std::f64::consts::FRAC_PI_2,
        }
    }

    fn polar() -> ArrayParams {
        ArrayParams::Polar {
            items: 6,
            fill_angle: std::f64::consts::TAU,
            rows: 1,
            row_spacing: 0.0,
            row_elevation: 0.0,
            levels: 1,
            level_spacing: 1.0,
            rotate_items: true,
            axis: glam::DVec3::Z,
        }
    }

    fn path() -> ArrayParams {
        ArrayParams::Path {
            items: 6,
            item_spacing: 6.0,
            rows: 1,
            row_spacing: 0.0,
            row_elevation: 0.0,
            levels: 1,
            level_spacing: 1.0,
            align_items: true,
            divide: false,
            maintain_z: true,
            tangent: 0.0,
            path: codec::Handle::NULL,
        }
    }

    /// Each array kind's tab row is as tall as the other tabs' rows at the 1384 px
    /// ribbon width, and its titles show. A panel that fills its height makes the row
    /// take the whole window, so the height is what this guards.
    #[test]
    fn every_array_kind_tab_row_is_as_tall_as_the_other_tab_rows_at_1384_px() {
        for params in [rectangular(), polar(), path()] {
            let model = ArrayTabModel::of(&params, true);
            let drafts = HashMap::default();
            let height = Arc::new(AtomicU32::new(0));
            let row = CollapsePanels::new(panels(&model, &drafts), None, TOOL_BAR_H)
                .report_height(height.clone())
                .mode(CollapseMode::Auto);
            let mut ui = iced_test::simulator::Simulator::with_size(
                iced_test::core::Settings::default(),
                (1384.0, 200.0),
                row,
            );
            let measured = f32::from_bits(height.load(Ordering::Relaxed));
            assert!(
                measured.is_finite() && measured <= TOOL_BAR_H + 1.0,
                "the Array tab row is {measured} px tall; the other tabs use {TOOL_BAR_H} px"
            );
            assert!(ui.find("Type").is_ok(), "the Type panel shows its title");
            assert!(ui.find("Close").is_ok(), "the Close panel shows its title");
        }
    }
}
