//! The Structure tab's command values and drawing styles. Edits go to the app;
//! the tool's options and Properties retain validation and geometry ownership.

use codec::types::Color;
use iced::widget::tooltip::Position as TipPos;
use iced::widget::{button, column, pick_list, row, text, text_input, tooltip};
use iced::{Element, Length, Theme};

use super::collapse::Panel;
use super::hatch_tab::{collapsed_button, frame};
use super::widgets::{combo_btn_style, make_tip, muted_text_style, tip_style, tool_btn_style};
use super::Ribbon;
use crate::app::Message;
use crate::modules::structure::ribbon::{
    StructureControl, StructureField, StructureKind, StructurePanel,
};
use crate::modules::IconKind;
use crate::structural::style::{Element as StyleElement, HatchKind, StructStyle};
use crate::structural::{BeamKind, ColumnState, SlabType};
use crate::ui::properties::{acad_color_display, lw_options, LwItem};
use crate::ui::wrap_bar::PosReport;
use crate::ui::ROW_H;

const COLOR_ID: &str = "STRUCTURE_COLOR";
const OPTIONS_ICON: IconKind =
    IconKind::Svg(include_bytes!("../../../assets/icons/structure/column.svg"));
const STYLES_ICON: IconKind =
    IconKind::Svg(include_bytes!("../../../assets/icons/hatch/store_default.svg"));

pub(crate) fn scale_id() -> iced::widget::Id {
    iced::widget::Id::from("structure-style-scale")
}

impl Ribbon {
    pub(crate) fn structure_tab_visible(&self) -> bool {
        !self.hatch_selected && !self.text_selected && !self.array_selected
            && self.modules.get(self.active).is_some_and(|module| module.id() == "structure")
    }

    pub(crate) fn set_structure_panel(&mut self, panel: Option<StructurePanel>) {
        let same_source = match (&self.structure_panel, &panel) {
            (Some(old), Some(new)) => {
                old.kind == new.kind && old.creating == new.creating && old.handles == new.handles
            }
            _ => false,
        };
        if !same_source {
            self.structure_drafts.clear();
        }
        self.structure_panel = panel;
    }

    pub(crate) fn set_structure_source(&mut self, source: Option<(bool, StyleElement)>) {
        if self.structure_source != source {
            if let Some((_, element)) = source {
                self.select_structure_element(element);
            }
            self.structure_source = source;
        }
    }

    pub(crate) fn set_structure_style(
        &mut self,
        style: StructStyle,
        linetypes: Vec<String>,
        shown: Option<bool>,
    ) {
        self.structure_style = style;
        self.structure_linetypes = linetypes;
        self.structure_slab_outlines = shown;
    }

    pub(crate) fn structure_panel(&self) -> Option<&StructurePanel> {
        self.structure_panel.as_ref()
    }

    pub(crate) fn set_structure_draft(&mut self, field: StructureField, text: String) {
        self.structure_drafts.insert(field, text);
    }

    pub(crate) fn take_structure_draft(&mut self, field: StructureField) -> Option<String> {
        self.structure_drafts.remove(&field)
    }

    pub(crate) fn structure_blurred_fields(
        &self,
        focused: Option<&iced::widget::Id>,
    ) -> Vec<StructureField> {
        [
            StructureField::Width,
            StructureField::Depth,
            StructureField::Angle,
            StructureField::Thickness,
            StructureField::Topping,
            StructureField::Band,
            StructureField::Upper,
            StructureField::RibName,
            StructureField::RibWidth,
            StructureField::RibReinforcement,
            StructureField::Level,
        ]
        .into_iter()
        .filter(|field| {
            self.structure_drafts.contains_key(field) && focused != Some(&field.widget_id())
        })
        .collect()
    }

    pub(crate) fn has_structure_drafts(&self) -> bool {
        !self.structure_drafts.is_empty() || self.structure_scale_draft.is_some()
    }

    pub(crate) fn select_structure_element(&mut self, element: StyleElement) {
        self.structure_element = element;
        self.structure_scale_draft = None;
        self.structure_hatch_kind = match element {
            StyleElement::Ribs => HatchKind::RibsX,
            StyleElement::SlabSunk => HatchKind::SlabSunk,
            _ => HatchKind::ColumnContinuous,
        };
        self.close_dropdown();
    }

    pub(crate) fn select_structure_hatch_kind(&mut self, kind: HatchKind) {
        self.structure_hatch_kind = kind;
        self.structure_scale_draft = None;
    }

    pub(crate) fn structure_hatch(&self) -> (HatchKind, &crate::structural::style::HatchStyle) {
        (
            self.structure_hatch_kind,
            self.structure_style.hatch(self.structure_hatch_kind),
        )
    }

    pub(crate) fn set_structure_scale_draft(&mut self, text: String) {
        self.structure_scale_draft = Some(text);
    }

    pub(crate) fn take_structure_scale_draft(&mut self) -> Option<String> {
        self.structure_scale_draft.take()
    }

    pub(crate) fn clear_structure_drafts(&mut self) {
        self.structure_drafts.clear();
        self.structure_scale_draft = None;
    }

    #[cfg(test)]
    pub(crate) fn structure_element(&self) -> StyleElement {
        self.structure_element
    }

    #[cfg(test)]
    pub(crate) fn structure_slab_outlines(&self) -> bool {
        self.structure_slab_outlines.unwrap_or(false)
    }

    #[cfg(test)]
    pub(crate) fn structure_slab_outlines_state(&self) -> Option<bool> {
        self.structure_slab_outlines
    }
}

fn panel<'a>(
    id: &str,
    icon: IconKind,
    full: Element<'a, Message>,
    compact: Element<'a, Message>,
) -> Panel<'a> {
    Panel {
        id: id.to_owned(),
        elements: [
            full,
            compact,
            collapsed_button(id, icon, false),
            collapsed_button(id, icon, true),
        ],
        shrinks_first: false,
    }
}

pub(super) fn options_panel<'a>(ribbon: &'a Ribbon, values: &StructurePanel) -> Panel<'a> {
    panel(
        "Options",
        OPTIONS_ICON,
        options(ribbon, values),
        options(ribbon, values),
    )
}

fn field<'a>(
    ribbon: &'a Ribbon,
    values: &StructurePanel,
    which: StructureField,
    label: &str,
) -> Element<'a, Message> {
    let stored = values.shown(which).unwrap_or_default();
    let shown = ribbon.structure_drafts.get(&which).cloned().unwrap_or(stored);
    // A size is a few digits; the rib type's name and reinforcement are text.
    let mut input = text_input("", &shown)
        .id(which.widget_id())
        .size(11)
        .padding([2, 4])
        .width(Length::Fixed(if which.is_text() { 110.0 } else { 46.0 }));
    if values.field_editable(which) {
        input = input
            .on_input(move |typed| Message::StructurePanelDraft(which, typed))
            .on_submit(Message::StructurePanelSubmit(which));
    }
    let value: Element<'a, Message> = if let Some(tip) = values.field_tooltip(which) {
        tooltip(input, make_tip(tip.to_owned()), TipPos::Bottom).style(tip_style).into()
    } else {
        input.into()
    };
    row![text(label.to_owned()).size(10).style(muted_text_style), value]
        .spacing(4)
        .align_y(iced::Center)
        .into()
}

fn choice<'a>(label: &str, control: StructureControl, active: bool) -> Element<'a, Message> {
    button(text(label.to_owned()).size(11))
        .on_press(Message::StructurePanelControl(control))
        .style(move |theme: &Theme, status| tool_btn_style(theme, active, status))
        .height(ROW_H)
        .padding([2, 8])
        .into()
}

fn options<'a>(ribbon: &'a Ribbon, values: &StructurePanel) -> Element<'a, Message> {
    let mut fields = Vec::new();
    if values.has_field(StructureField::Width) {
        fields.push(field(ribbon, values, StructureField::Width, "Width (cm)"));
        fields.push(field(ribbon, values, StructureField::Depth, "Depth (cm)"));
    }
    // An inverted beam's upper part: the third row of the beam's numeric stack.
    if values.has_field(StructureField::Upper) {
        fields.push(field(ribbon, values, StructureField::Upper, "Upper (cm)"));
    }
    if values.has_field(StructureField::Angle) {
        fields.push(field(ribbon, values, StructureField::Angle, "Angle (°)"));
    }
    if values.has_field(StructureField::Thickness) {
        let thickness = field(ribbon, values, StructureField::Thickness, "Thickness (cm)");
        // A hollow slab's topping sits beside its thickness, so the numeric stack stays
        // within the ribbon's three rows.
        if values.has_field(StructureField::Topping) {
            let topping = field(ribbon, values, StructureField::Topping, "Topping (cm)");
            fields.push(row![thickness, topping].spacing(8).align_y(iced::Center).into());
        } else {
            fields.push(thickness);
        }
    }
    if values.has_field(StructureField::Band) {
        fields.push(field(ribbon, values, StructureField::Band, "Band (cm)"));
    }
    // A drawn slab's level against the floor, in metres with its sign (a new slab has none).
    if values.has_field(StructureField::Level) {
        fields.push(field(ribbon, values, StructureField::Level, "Level (m)"));
    }
    // The numeric stack and the choices each stay within the ribbon's three rows. A
    // slab's rib type (name, width, reinforcement) is the third column.
    let rib: Element<'a, Message> = if values.has_field(StructureField::RibName) {
        column![
            field(ribbon, values, StructureField::RibName, "Rib type"),
            field(ribbon, values, StructureField::RibWidth, "Rib width (cm)"),
            field(ribbon, values, StructureField::RibReinforcement, "Rib reinforcement"),
        ]
        .spacing(2)
        .into()
    } else {
        column![].into()
    };
    let toggles: Element<'a, Message> = match values.kind {
        _ if values.has_state() => column![
            text("State").size(10).style(muted_text_style),
            row![choice("Continuous", StructureControl::State(ColumnState::Continuous), values.state == Some(ColumnState::Continuous)),
                 choice("Stopped", StructureControl::State(ColumnState::Stopped), values.state == Some(ColumnState::Stopped))],
            row![choice("Planted", StructureControl::State(ColumnState::Planted), values.state == Some(ColumnState::Planted)),
                 choice("Rotated", StructureControl::State(ColumnState::Rotated), values.state == Some(ColumnState::Rotated))],
        ].into(),
        StructureKind::Beam => column![
            text("Kind").size(10).style(muted_text_style),
            row![choice("Dropped", StructureControl::Kind(BeamKind::Dropped), values.beam_kind == Some(BeamKind::Dropped)),
                 choice("Hidden", StructureControl::Kind(BeamKind::Hidden), values.beam_kind == Some(BeamKind::Hidden))],
            row![choice("Rib under wall", StructureControl::Kind(BeamKind::RibUnderWall), values.beam_kind == Some(BeamKind::RibUnderWall)),
                 choice("Inverted", StructureControl::Kind(BeamKind::Inverted), values.beam_kind == Some(BeamKind::Inverted))],
            row![choice("Strap", StructureControl::Kind(BeamKind::Strap), values.beam_kind == Some(BeamKind::Strap))],
        ].into(),
        StructureKind::Slab => column![
            text("Type").size(10).style(muted_text_style),
            pick_list(values.slab_type, SlabType::ALL.to_vec(), |value: &SlabType| match value {
                SlabType::HollowX => "X",
                SlabType::HollowY => "Y",
                SlabType::HollowXY => "XY",
                SlabType::Solid => "Solid",
                SlabType::Flat => "Flat",
            }.to_owned())
                .on_select(|value| Message::StructurePanelControl(StructureControl::Type(value)))
                .text_size(11).padding([2, 4]),
        ].into(),
        _ => column![].into(),
    };
    let justification: Element<'a, Message> = if matches!(values.kind, StructureKind::Beam | StructureKind::Wall) && values.creating {
        use codec::entities::MLineJustification::{Bottom, Top, Zero};
        column![
            text("Justify").size(10).style(muted_text_style),
            row![choice("Top", StructureControl::Justify(Top), values.beam_justification == Some(Top)),
                 choice("Zero", StructureControl::Justify(Zero), values.beam_justification == Some(Zero))],
            choice("Bottom", StructureControl::Justify(Bottom), values.beam_justification == Some(Bottom)),
        ].into()
    } else if values.kind == StructureKind::Column && values.creating {
        use crate::modules::structure::column::ColumnBasePoint;
        column![
            text("Base Point").size(10).style(muted_text_style),
            pick_list(values.column_base_point, ColumnBasePoint::ALL.to_vec(), |value: &ColumnBasePoint| value.label().to_owned())
                .on_select(|value| Message::StructurePanelControl(StructureControl::BasePoint(value)))
                .text_size(11).padding([2, 4]),
        ].into()
    } else {
        column![].into()
    };
    frame(
        Some("Options"),
        vec![row![column(fields).spacing(2), toggles, rib, justification]
            .spacing(4)
            .align_y(iced::Center)
            .into()],
    )
}

pub(super) fn styles_panel(ribbon: &Ribbon) -> Panel<'_> {
    panel("Styles", STYLES_ICON, styles(ribbon), styles(ribbon))
}

fn styles(ribbon: &Ribbon) -> Element<'_, Message> {
    let element = ribbon.structure_element;
    let look = ribbon.structure_style.layer(element);
    let (swatch, _) = acad_color_display(look.color);
    let label = crate::ui::color_select::color_display_name(look.color);
    let color = PosReport::new(COLOR_ID, button(row![
        crate::ui::color_select::swatch(swatch), text(label).size(11),
        crate::ui::icons::themed_arrow_down::<Message>(8.0),
    ].spacing(4).align_y(iced::Center))
        .on_press(Message::ToggleRibbonDropdown(COLOR_ID.to_owned()))
        .style(move |theme: &Theme, status| combo_btn_style(theme, ribbon.open_dropdown.as_deref() == Some(COLOR_ID), status, 3.0))
        .height(ROW_H).padding([2, 8]));
    let weights: Vec<LwItem> = lw_options()
        .into_iter()
        .filter(|item| {
            !matches!(item.0, codec::types::LineWeight::ByLayer | codec::types::LineWeight::ByBlock)
        })
        .collect();
    let primary = column![
        pick_list(Some(element), StyleElement::ALL.to_vec(), |value: &StyleElement| value.to_string())
            .on_select(Message::StructureStyleElement).text_size(11).padding([2, 4]),
        color,
        pick_list(Some(look.linetype.clone()), ribbon.structure_linetypes.clone(), |value: &String| value.to_string())
            .on_select(move |name| Message::StructuralStyleLinetype(element, name)).text_size(11).padding([2, 4]),
    ].spacing(2);
    let actions = column![
        pick_list(Some(LwItem(look.lineweight)), weights, |value: &LwItem| value.to_string())
            .on_select(move |item: LwItem| Message::StructuralStyleLineweight(element, item.0)).text_size(11).padding([2, 4]),
        style_button("Save as my default", Message::StructuralStyleSaveDefault, false),
        style_button("Reset to my default", Message::StructuralStyleReset, false),
    ].spacing(2);
    let mut content = row![primary, actions].spacing(4).align_y(iced::Center);
    if matches!(
        element,
        StyleElement::ColumnHatch | StyleElement::Ribs | StyleElement::SlabSunk
    ) {
        // Each element owns its own hatch kinds, named so that a kind added later cannot
        // fall into the wrong list.
        let kinds = match element {
            StyleElement::ColumnHatch => HatchKind::COLUMN.to_vec(),
            StyleElement::Ribs => HatchKind::RIBS.to_vec(),
            _ => HatchKind::SUNK.to_vec(),
        };
        let (kind, hatch) = ribbon.structure_hatch();
        let patterns: Vec<String> = crate::ui::properties::filtered_hatch_patterns("")
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        let scale = ribbon.structure_scale_draft.clone()
            .unwrap_or_else(|| hatch.scale.map(|value| value.to_string()).unwrap_or_default());
        let mut scale_input = text_input("", &scale).id(scale_id())
            .on_submit(Message::StructureStyleScaleSubmit)
            .size(11).padding([2, 4]).width(Length::Fixed(46.0));
        if !hatch.pattern.eq_ignore_ascii_case("SOLID") {
            scale_input = scale_input.on_input(Message::StructureStyleScaleDraft);
        }
        content = content.push(column![
            pick_list(Some(kind), kinds, |value: &HatchKind| value.to_string())
                .on_select(Message::StructureStyleHatchKind).text_size(11).padding([2, 4]),
            pick_list(Some(hatch.pattern.clone()), patterns, |value: &String| value.to_string())
                .on_select(Message::StructureStylePattern).text_size(11).padding([2, 4]),
            row![text("Scale").size(10).style(muted_text_style), scale_input].spacing(4).align_y(iced::Center),
        ].spacing(2));
    }
    let shown = ribbon.structure_slab_outlines.unwrap_or(false);
    content = content.push(button(text("Slab outlines").size(11))
        .on_press_maybe(ribbon.structure_slab_outlines.map(|on| Message::StructuralSlabOutlines(!on)))
        .style(move |theme: &Theme, status| tool_btn_style(theme, shown, status))
        .height(ROW_H).padding([2, 8]));
    content = content.push(column![
        text("Units").size(10).style(muted_text_style),
        pick_list(
            matches!(ribbon.structure_insunits, 4 | 5 | 6).then_some(ribbon.structure_insunits),
            vec![6_i16, 5, 4],
            |code: &i16| match code {
                6 => "Metres",
                5 => "Centimetres",
                _ => "Millimetres",
            }.to_owned(),
        ).on_select(Message::SetDrawingUnits).text_size(11).padding([2, 4]),
    ].spacing(2));
    frame(Some("Styles"), vec![content.into()])
}

fn style_button(label: &str, message: Message, active: bool) -> Element<'static, Message> {
    button(text(label.to_owned()).size(11))
        .on_press(message)
        .style(move |theme: &Theme, status| tool_btn_style(theme, active, status))
        .height(ROW_H)
        .padding([2, 8])
        .into()
}

pub(super) fn dropdown_overlay<'a>(
    ribbon: &'a Ribbon,
    id: &str,
    win: (f32, f32),
    recent: &[Color],
) -> Option<Element<'a, Message>> {
    if id != COLOR_ID {
        return None;
    }
    let element = ribbon.structure_element;
    let current = ribbon.structure_style.layer(element).color;
    let picker = super::color_dropdown::color_dropdown_panel(current, recent).map(move |message| match message {
        Message::RibbonColorChanged(color) => Message::StructuralStyleColor(element, color),
        Message::OpenColorWindow(_, color) => Message::StructureStyleColorWindow(element, color),
        message => message,
    });
    Some(ribbon.place_dropdown(id, picker, super::color_dropdown::PANEL_W, win.0))
}
