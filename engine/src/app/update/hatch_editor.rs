//! The Hatch Editor: the contextual tab for a selection of hatches. Each control edits the selected
//! hatches through the owner that already holds that edit. The Properties palette edits the whole
//! selection (pattern name, colour, layer, angle, scale, spacing, island style), one undo step per
//! edit. HATCHEDIT edits one hatch, so its options take a single selected hatch; each option ends
//! as one HATCHEDIT apply, one undo step. Nothing here changes a hatch itself.

use crate::app::{Message, OpenCADStudio};
use crate::modules::draw::draw::hatch::panel::{
    editor_panel, hatchedit_keys, HatchControl, HatchField, HatchPanel, HatchType, PANEL_COLOURS,
};
use crate::t;
use codec::types::Color as AcadColor;
use codec::Handle;
use iced::Task;

impl OpenCADStudio {
    /// The hatches the Hatch Editor edits: the selection, when it holds only hatches. Only HATCHEDIT
    /// may run meanwhile (it edits the selected hatch); any other command takes the tab away.
    pub(in crate::app) fn hatch_editor_targets(&self, i: usize) -> Vec<Handle> {
        let tab = &self.tabs[i];
        if tab.is_start {
            return Vec::new();
        }
        if tab
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.name() != "HATCHEDIT")
        {
            return Vec::new();
        }
        let selected = tab.scene.selected_entities();
        if selected.is_empty()
            || !selected
                .iter()
                .all(|(_, entity)| matches!(entity, codec::EntityType::Hatch(_)))
            || selected.iter().any(|(_, entity)| matches!(
                crate::structural::StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(crate::structural::StructRecord::Piece { .. }))
            ))
        {
            return Vec::new();
        }
        selected.into_iter().map(|(handle, _)| handle).collect()
    }

    /// The Hatch Editor's values for the selected hatches, or `None` when the tab is not on show.
    pub(in crate::app) fn hatch_editor_panel(&self, i: usize) -> Option<HatchPanel> {
        let doc = &self.tabs[i].scene.document;
        let targets: Vec<(&codec::entities::Hatch, bool)> = self
            .hatch_editor_targets(i)
            .into_iter()
            .filter_map(|handle| {
                let entity = doc.get_entity(handle)?;
                let codec::EntityType::Hatch(hatch) = entity else {
                    return None;
                };
                Some((hatch, crate::scene::annotative::is_annotative(doc, entity)))
            })
            .collect();
        editor_panel(&targets)
    }

    /// A Hatch Editor control, applied to the selected hatches.
    pub(in crate::app) fn on_hatch_editor_control(&mut self, control: HatchControl) -> Task<Message> {
        let i = self.active_tab;
        self.ribbon.close_dropdown();
        let handles = self.hatch_editor_targets(i);
        if handles.is_empty() {
            return Task::none();
        }
        // The Properties palette edits the objects it lists, so it lists the selection first,
        // as the viewport does when the selection changes.
        self.refresh_properties();
        let single = handles.len() == 1;
        match control {
            HatchControl::Close => {
                if self
                    .tabs[i]
                    .active_cmd
                    .as_ref()
                    .is_some_and(|command| command.name() == "HATCHEDIT")
                {
                    let _ = self.update(Message::CommandEscape);
                }
                self.tabs[i].scene.deselect_all();
                Task::none()
            }
            HatchControl::Pattern(name) => self.update(Message::PropHatchPatternChanged(name)),
            HatchControl::Type(HatchType::Solid) => {
                self.update(Message::PropHatchPatternChanged("SOLID".to_string()))
            }
            HatchControl::Type(HatchType::Pattern) => {
                let solid_or_gradient = self
                    .hatch_editor_panel(i)
                    .is_some_and(|panel| panel.kind != HatchType::Pattern);
                if solid_or_gradient {
                    self.update(Message::PropHatchPatternChanged("ANSI31".to_string()))
                } else {
                    Task::none()
                }
            }
            HatchControl::Type(HatchType::Custom) => {
                let already = self
                    .hatch_editor_panel(i)
                    .is_some_and(|panel| panel.kind == HatchType::Custom);
                let first = crate::scene::model::hatch_patterns::custom_catalog()
                    .entries
                    .first()
                    .map(|entry| entry.name.clone());
                match first {
                    _ if already => Task::none(),
                    Some(name) => self.update(Message::PropHatchPatternChanged(name)),
                    None => {
                        self.refuse_hatch_editor(
                            t!("No custom patterns are on the hatch pattern search path.").as_ref(),
                        );
                        Task::none()
                    }
                }
            }
            HatchControl::Type(_) => {
                self.refuse_hatch_editor(t!("An existing hatch changes to a gradient with HATCH, not here.").as_ref());
                Task::none()
            }
            HatchControl::Colour(word) => match self.hatch_editor_colour(i, &word) {
                Some(colour) => self.update(Message::PropColorChanged(colour)),
                None => {
                    self.refuse_hatch_editor(t!("Colour: use a standard colour name or . for the current colour.").as_ref());
                    Task::none()
                }
            },
            HatchControl::Background(word) => {
                if word == "." {
                    self.hatch_editor_background_off(i, &handles)
                } else {
                    self.refuse_hatch_editor(t!("Set a background colour in the Properties palette.").as_ref());
                    Task::none()
                }
            }
            HatchControl::Layer(name) => {
                let layer = if name == "." {
                    self.tabs[i].scene.document.header.current_layer_name.clone()
                } else {
                    name
                };
                self.update(Message::PropLayerChanged(layer))
            }
            HatchControl::Field(HatchField::Angle, text) => {
                self.update_hatch_editor_geometry("pattern_angle", text)
            }
            HatchControl::Field(HatchField::Scale, text) => {
                self.update_hatch_editor_geometry("pattern_scale", text)
            }
            HatchControl::Field(HatchField::Spacing, text) => {
                self.update_hatch_editor_geometry("spacing", text)
            }
            HatchControl::Field(HatchField::Gap, _) => {
                self.refuse_hatch_editor(t!("The gap tolerance is set when a hatch is made.").as_ref());
                Task::none()
            }
            HatchControl::IslandStyle(style) => {
                let value = match style {
                    codec::entities::HatchStyleType::Normal => "Normal",
                    codec::entities::HatchStyleType::Outer => "Outer",
                    codec::entities::HatchStyleType::Ignore => "Ignore",
                };
                self.update(Message::PropGeomChoiceChanged {
                    field: "style",
                    value: value.to_string(),
                })
            }
            HatchControl::UserDouble(on) => {
                if !single {
                    self.refuse_hatch_editor(t!("Select one hatch to change its double.").as_ref());
                    return Task::none();
                }
                let double = matches!(self.tabs[i].scene.document.get_entity(handles[0]),
                    Some(codec::EntityType::Hatch(hatch)) if hatch.is_double);
                if double == on {
                    Task::none()
                } else {
                    self.update(Message::PropBoolToggle("double"))
                }
            }
            HatchControl::Match | HatchControl::IslandDetection(_) => {
                self.refuse_hatch_editor(t!("This option is not offered on a selected hatch.").as_ref());
                Task::none()
            }
            control => match hatchedit_keys(&control) {
                Some(keys) if single => self.run_hatchedit_keys(i, &control, keys),
                Some(_) => {
                    self.refuse_hatch_editor(t!("Select one hatch to change its boundaries, origin or associativity.").as_ref());
                    Task::none()
                }
                None => {
                    self.refuse_hatch_editor(t!("This option is not offered on a selected hatch.").as_ref());
                    Task::none()
                }
            },
        }
    }

    /// The colour a colour word names: `.` is the drawing's current colour, a name is a standard colour.
    fn hatch_editor_colour(&self, i: usize, word: &str) -> Option<AcadColor> {
        if word == "." {
            return Some(self.tabs[i].scene.document.header.current_entity_color.clone());
        }
        PANEL_COLOURS
            .iter()
            .position(|name| *name == word)
            .map(|index| AcadColor::Index(index as u8 + 1))
    }

    /// Background off: the Properties toggle, when every selected hatch has a background.
    fn hatch_editor_background_off(&mut self, i: usize, handles: &[Handle]) -> Task<Message> {
        let with_background = handles.iter().filter(|handle| {
            matches!(self.tabs[i].scene.document.get_entity(**handle),
                Some(codec::EntityType::Hatch(hatch)) if crate::entities::hatch::background_color(hatch).is_some())
        }).count();
        if with_background == 0 {
            Task::none()
        } else if with_background == handles.len() {
            self.update(Message::PropBoolToggle("bg_enabled"))
        } else {
            self.refuse_hatch_editor(t!("The selected hatches differ in background: set each in the Properties palette.").as_ref());
            Task::none()
        }
    }

    /// A geometry value the Properties palette commits to the selected hatches, as its field is typed.
    fn update_hatch_editor_geometry(&mut self, field: &'static str, text: String) -> Task<Message> {
        let input = self.update(Message::PropGeomInput {
            field,
            value: text,
        });
        let commit = self.update(Message::PropGeomCommit(field));
        Task::batch([input, commit])
    }

    /// HATCHEDIT's keystrokes for a control: started on the selected hatch when HATCHEDIT is not
    /// running, then fed one at a time through the chip path. A control whose option is waiting for
    /// an answer is refused.
    fn run_hatchedit_keys(
        &mut self,
        i: usize,
        control: &HatchControl,
        keys: Vec<String>,
    ) -> Task<Message> {
        let mut tasks = Vec::new();
        if self.tabs[i].active_cmd.is_none() {
            tasks.push(self.update(Message::Command("HATCHEDIT".to_string())));
        }
        let state = self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.hatchedit_input());
        let allowed = match (state, control) {
            (Some(None), _) => true,
            (Some(Some("origin-store")), HatchControl::StoreOrigin(_)) => true,
            _ => false,
        };
        if !allowed {
            let reason = if matches!(control, HatchControl::StoreOrigin(_)) {
                t!("Set an origin first: Set origin or a corner, then Store as default.")
            } else {
                t!("The command is waiting for an answer: answer it on the command line first.")
            };
            self.refuse_hatch_editor(reason.as_ref());
            return Task::batch(tasks);
        }
        for key in keys {
            tasks.push(self.update(Message::CommandOptionPick(key)));
        }
        Task::batch(tasks)
    }

    fn refuse_hatch_editor(&mut self, reason: &str) {
        self.command_line.push_info(reason);
    }
}
