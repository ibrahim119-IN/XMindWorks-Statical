use super::*;

impl OpenCADStudio {
    pub(super) fn handle_open_mtext_editor(&mut self, result: CmdResult) {
        let i = self.active_tab;
        let CmdResult::OpenMTextEditor {
            pos,
            handle,
            initial,
            height,
            template,
        } = result
        else {
            unreachable!("router only routes the matching variant");
        };
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.open_mtext_editor(pos, handle, &initial, height, template.map(|m| *m));
    }

    pub(super) fn handle_suspend_for_mtext_input(&mut self, pos: glam::DVec3, initial: String, height: f64) {
        let i = self.active_tab;
        // A dimension's text is edited at the height it will be drawn: the
        // style's DIMTXT times its scale (the annotation scale when annotative).
        let height = if self.tabs[i].active_cmd.as_ref().is_some_and(|command| {
            matches!(
                command.name(),
                "DIM"
                    | "DIMLINEAR"
                    | "DIMALIGNED"
                    | "DIMANGULAR"
                    | "DIMRADIUS"
                    | "DIMDIAMETER"
                    | "DIMJOGGED"
                    | "DIMARC"
                    | "DIMORDINATE"
            )
        }) {
            let scene = &self.tabs[i].scene;
            let defaults = crate::scene::creation_style::current_dimension_defaults(&scene.document);
            let annotation = if defaults.annotative { scene.creation_annotation_multiplier() } else { 1.0 };
            let height = defaults.text_height * defaults.scale * annotation;
            if !height.is_finite() || height <= 0.0 {
                self.command_line.push_error(
                    crate::t!("Dimension text height times overall scale must be finite and positive.").as_ref(),
                );
                return;
            }
            height
        } else {
            height
        };
        self.suspend_active_command(i);
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
        self.command_mtext_input = true;
        self.pending_command_editor_text = None;
        self.open_mtext_editor(pos, None, &initial, height, None);
    }

    pub(super) fn handle_open_text_editor(&mut self, result: CmdResult) {
        let i = self.active_tab;
        let CmdResult::OpenTextEditor {
            pos,
            handle,
            initial,
            height,
        } = result
        else {
            unreachable!("router only routes the matching variant");
        };
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.open_text_inline(
            pos,
            handle,
            &initial,
            height,
            super::super::text_inline::TextEntityField::Text,
            None,
        );
    }

    pub(super) fn handle_suspend_for_text_input(
        &mut self,
        pos: glam::DVec3,
        entity: codec::entities::Text,
    ) {
        let i = self.active_tab;
        self.suspend_active_command(i);
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
        let height = entity.height;
        self.open_text_inline(
            pos,
            None,
            "",
            height,
            super::super::text_inline::TextEntityField::Text,
            Some(entity),
        );
    }

    /// DDEDIT picked `handle`. A pick that cannot be edited is refused with a message
    /// and DDEDIT keeps waiting. Otherwise the editor opens with DDEDIT suspended, and
    /// DDEDIT prompts for the next object when the editor closes.
    pub(super) fn handle_edit_text_entity(&mut self, handle: Handle) -> Task<Message> {
        let i = self.active_tab;
        if self.reject_locked_edit(i, handle) {
            return Task::none();
        }
        if !crate::app::text_inline::can_edit_text(handle, &self.tabs[i].scene.document) {
            self.command_line
                .push_error(crate::t!("DDEDIT: selected entity is not text.").as_ref());
            return Task::none();
        }
        self.suspend_active_command(i);
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
        self.ribbon.deactivate_tool();
        self.begin_text_edit(handle)
    }

    pub(super) fn handle_suspend_for_text_edit(&mut self, handle: Handle) -> Task<Message> {
        let i = self.active_tab;
        let is_editable =
            crate::app::text_inline::can_edit_text(handle, &self.tabs[i].scene.document);
        if !is_editable {
            self.command_line
                .push_error(crate::t!("TEXTEDIT: selected entity is not text.").as_ref());
            let prompt = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt());
            if let Some(p) = prompt {
                self.command_line.push_info(&p);
            }
            return Task::none();
        }
        self.suspend_active_command(i);
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
        self.ribbon.deactivate_tool();
        self.begin_text_edit(handle)
    }

    pub(super) fn handle_set_textedit_mode(&mut self, val: bool) {
        let i = self.active_tab;
        self.texteditmode = val;
        let display_val = if val { 1 } else { 0 };
        self.command_line.push_output(
            crate::tf!(
                "TEXTEDITMODE set to {display_val}",
                display_val = display_val
            )
            .as_ref(),
        );
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
    }

    pub(super) fn handle_edit_dimensions(
        &mut self,
        mut handles: Vec<Handle>,
        operation: crate::command::DimensionEditOperation,
    ) {
        let i = self.active_tab;
        let is_dimension = |app: &Self, handle: &Handle| {
            matches!(
                app.tabs[i].scene.document.get_entity(*handle),
                Some(codec::EntityType::Dimension(_))
            )
        };
        let locked = handles
            .iter()
            .filter(|handle| {
                is_dimension(self, *handle) && self.tabs[i].scene.is_layer_locked(**handle)
            })
            .count();
        // OBLIQUE bends linear and aligned dimensions only. Anything else in the
        // unlocked selection is left as it is, and counted so the report says so.
        let oblique_direction = match operation {
            crate::command::DimensionEditOperation::Oblique(degrees) => Some(degrees.map(f64::to_radians)),
            _ => None,
        };
        let oblique = oblique_direction.is_some();
        let bendable = |app: &Self, handle: &Handle| {
            matches!(
                app.tabs[i].scene.document.get_entity(*handle),
                Some(codec::EntityType::Dimension(
                    codec::entities::Dimension::Linear(_) | codec::entities::Dimension::Aligned(_)
                ))
            )
        };
        // Extension lines typed along a dimension's own line cannot be drawn.
        let parallel = |app: &Self, handle: &Handle| {
            oblique_direction.flatten().is_some_and(|direction| {
                matches!(
                    app.tabs[i].scene.document.get_entity(*handle),
                    Some(codec::EntityType::Dimension(dimension))
                        if oblique_rotation(dimension, direction).is_none()
                )
            })
        };
        let not_bendable = if oblique {
            handles
                .iter()
                .filter(|handle| {
                    !self.tabs[i].scene.is_layer_locked(**handle) && !bendable(self, *handle)
                })
                .count()
        } else {
            0
        };
        let along_line = if oblique {
            handles
                .iter()
                .filter(|handle| {
                    !self.tabs[i].scene.is_layer_locked(**handle)
                        && bendable(self, *handle)
                        && parallel(self, *handle)
                })
                .count()
        } else {
            0
        };
        handles.retain(|handle| {
            !self.tabs[i].scene.is_layer_locked(*handle)
                && is_dimension(self, handle)
                && (!oblique || (bendable(self, handle) && !parallel(self, handle)))
        });
        self.report_locked_layer_skips(locked);
        let mut skip_notes = Vec::new();
        if not_bendable > 0 {
            skip_notes.push(
                crate::tf!(
                    "DIMEDIT: {not_bendable} object(s) could not be obliqued; only linear and aligned dimensions can be.", not_bendable = not_bendable
                )
                .into_owned(),
            );
        }
        if along_line > 0 {
            skip_notes.push(
                crate::tf!(
                    "DIMEDIT: {count} dimension(s) left unchanged; their extension lines would run along the dimension line.",
                    count = along_line
                )
                .into_owned(),
            );
        }
        if handles.is_empty() {
            if skip_notes.is_empty() {
                self.command_line
                    .push_error(crate::t!("DIMEDIT: no editable dimensions were selected.").as_ref());
            }
            for note in &skip_notes {
                self.command_line.push_error(note);
            }
        } else {
            self.push_undo_snapshot(i, "DIMEDIT");
            for handle in &handles {
                if let Some(codec::EntityType::Dimension(dimension)) =
                    self.tabs[i].scene.document.get_entity_mut(*handle)
                {
                    use crate::command::DimensionEditOperation as Operation;
                    match &operation {
                        Operation::Home => {
                            let base = dimension.base_mut();
                            base.text_middle_point = codec::types::Vector3::ZERO;
                            base.insertion_point = codec::types::Vector3::ZERO;
                            base.text_user_positioned = false;
                            base.text_rotation = 0.0;
                        }
                        Operation::NewText(text) => {
                            dimension
                                .base_mut()
                                .set_text_override((!text.is_empty()).then_some(text.clone()));
                        }
                        Operation::Rotate(degrees) => {
                            dimension.base_mut().text_rotation = degrees.to_radians();
                        }
                        Operation::Oblique(degrees) => {
                            let rotation = match degrees {
                                Some(degrees) => oblique_rotation(dimension, degrees.to_radians()),
                                None => Some(0.0),
                            };
                            if let Some(rotation) = rotation {
                                match dimension {
                                    codec::entities::Dimension::Linear(value) => {
                                        value.ext_line_rotation = rotation;
                                    }
                                    codec::entities::Dimension::Aligned(value) => {
                                        value.ext_line_rotation = rotation;
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                self.tabs[i].scene.invalidate_dim_block_recorded(*handle);
            }
            let changes: Vec<_> = handles
                .iter()
                .copied()
                .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                .collect();
            self.tabs[i].scene.bump_entities(&changes);
            self.tabs[i].dirty = true;
            if oblique {
                self.command_line.push_output(
                    crate::tf!("DIMEDIT: obliqued {} dimension(s).", handles.len()).as_ref(),
                );
            } else {
                self.command_line.push_output(
                    crate::tf!("DIMEDIT: updated {} dimension(s).", handles.len()).as_ref(),
                );
            }
            for note in &skip_notes {
                self.command_line.push_error(note);
            }
        }
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
    }

    pub(super) fn handle_ddedit_entity(&mut self, handle: Handle, new_text: String) -> Option<Task<Message>> {
        let i = self.active_tab;
        if self.reject_locked_edit(i, handle) {
            self.tabs[i].active_cmd = None;
            return Some(Task::none());
        }
        self.push_undo_snapshot(i, "DDEDIT");
        let mut updated = false;
        let mut is_dim = false;
        if let Some(entity) = self.tabs[i].scene.document.get_entity_mut(handle) {
            match entity {
                codec::EntityType::Text(t) => {
                    t.value = new_text;
                    updated = true;
                }
                codec::EntityType::MText(t) => {
                    t.value = new_text;
                    updated = true;
                }
                codec::EntityType::AttributeDefinition(a) => {
                    a.default_value = new_text;
                    updated = true;
                }
                codec::EntityType::AttributeEntity(a) => {
                    a.set_value(new_text);
                    updated = true;
                }
                codec::EntityType::Dimension(d) => {
                    // Empty text resets to the measured value; otherwise the text
                    // is the override the dimension displays and saves.
                    let override_text = (!new_text.trim().is_empty()).then_some(new_text);
                    crate::entities::dimension::set_dimension_text_override(
                        d.base_mut(),
                        override_text,
                    );
                    updated = true;
                    is_dim = true;
                }
                _ => {}
            }
        }
        if is_dim {
            // The edited override changed the dimension text; drop its
            // stale *D block so save re-bakes it. (#181)
            self.tabs[i].scene.invalidate_dim_block_recorded(handle);
        }
        if updated {
            self.tabs[i].dirty = true;
            self.command_line
                .push_output(crate::t!("DDEDIT: text updated.").as_ref());
        } else {
            self.discard_last_undo_entry(i);
            self.command_line
                .push_error(crate::t!("DDEDIT: entity type not supported.").as_ref());
        }
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
        None
    }
}

#[cfg(test)]
mod leader_text_tests {
    use crate::app::test_outcome::{reply_ok, succeeds};
    use crate::app::OpenCADStudio;
    use crate::command::StepInput;
    use codec::EntityType;
    use glam::DVec3;

    fn app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        app
    }

    /// LEADER with two points, then Enter to the annotation prompt.
    fn start_annotation(app: &mut OpenCADStudio) {
        succeeds(app, |a| a.run_command_line("LEADER"));
        succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 0.0, 0.0))));
        succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(10.0, 0.0, 0.0))));
        succeeds(app, |a| a.feed_command(StepInput::Enter));
    }

    fn mtexts(app: &OpenCADStudio) -> Vec<codec::MText> {
        app.tabs[app.active_tab]
            .scene
            .document
            .entities()
            .filter_map(|e| match e {
                EntityType::MText(m) => Some(m.clone()),
                _ => None,
            })
            .collect()
    }

    // Typed annotation lines are one MText: lines are paragraphs (\P), and a
    // backslash or brace in a line is escaped as MText text is.
    #[test]
    fn typed_annotation_lines_are_stored_as_mtext_paragraphs() {
        let mut app = app();
        start_annotation(&mut app);
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("A".into())));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("B\\C{}".into())));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        let texts = mtexts(&app);
        assert_eq!(texts.len(), 1, "one annotation");
        assert_eq!(texts[0].value, "A\\PB\\\\C\\{\\}", "stored value {:?}", texts[0].value);
    }

    // Escape in the LEADER's MText editor leaves no empty MText behind: the leader
    // is kept without an annotation, as the None option leaves it.
    #[test]
    fn cancelling_the_leader_text_editor_leaves_no_empty_mtext() {
        let mut app = app();
        start_annotation(&mut app);
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("M".into())));
        assert!(app.mtext_editor.is_some(), "the MTEXT editor opens");
        app.mtext_cancel();
        assert!(mtexts(&app).is_empty(), "no empty MText remains");
        let leader = app.tabs[app.active_tab]
            .scene
            .document
            .entities()
            .find_map(|e| match e {
                EntityType::Leader(l) => Some(l.clone()),
                _ => None,
            })
            .expect("the leader stays");
        assert!(leader.annotation_handle.is_null(), "the leader no longer links the MText");
    }
}

#[cfg(test)]
mod ddedit_tests {
    use crate::app::test_outcome::{refused, succeeds};
    use crate::app::{Message, OpenCADStudio};
    use crate::command::StepInput;
    use codec::entities::{Line, Text};
    use codec::types::Vector3;
    use codec::EntityType;
    use glam::DVec3;

    fn drawing() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    // A pick that is not text is reported, and DDEDIT keeps waiting for a text pick.
    #[test]
    fn a_pick_that_is_not_text_is_reported_and_the_command_waits() {
        let mut app = drawing();
        let i = app.active_tab;
        let line = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::ZERO,
            Vector3::new(1.0, 0.0, 0.0),
        )));
        succeeds(&mut app, |a| a.run_command_line("DDEDIT"));
        let revision = app.command_line.error_revision;
        refused(&mut app, "DDEDIT: selected entity is not text.", |a| a.feed_command(StepInput::EntityPick(line, DVec3::ZERO)));
        assert_ne!(app.command_line.error_revision, revision, "the refusal is reported");
        assert!(app.tabs[i].active_cmd.is_some(), "DDEDIT keeps waiting for a text entity");
    }

    // DDEDIT keeps prompting for the next annotation object after an edit, until
    // Enter or Escape.
    #[test]
    fn ddedit_keeps_prompting_after_an_edit() {
        let mut app = drawing();
        let i = app.active_tab;
        let text = Text::with_value("A", Vector3::new(0.0, 0.0, 0.0));
        let h = app.tabs[i].scene.add_entity(EntityType::Text(text));
        succeeds(&mut app, |a| a.run_command_line("DDEDIT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(h, DVec3::ZERO)));
        assert!(app.text_inline.is_some(), "the editor opens on the text");
        app.text_inline.as_mut().expect("editor").value = "B".into();
        let _ = app.update(Message::TextInlineOk);
        let prompt = app.tabs[i].active_cmd.as_ref().map(|c| c.prompt()).unwrap_or_default();
        assert!(prompt.starts_with("DDEDIT"), "DDEDIT is waiting again: {prompt:?}");
    }
}

#[cfg(test)]
mod typed_angle_tests {
    use crate::app::test_outcome::{refused, succeeds};
    use crate::app::OpenCADStudio;
    use crate::command::StepInput;
    use codec::entities::{Dimension, DimensionLinear, DimensionRadius};
    use codec::types::Vector3;
    use codec::EntityType;
    use glam::DVec3;
    use std::f64::consts::FRAC_PI_2;

    fn drawing() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    fn linear_at_origin() -> Dimension {
        Dimension::Linear(DimensionLinear::horizontal(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
        ))
    }

    fn radius_at_origin() -> Dimension {
        Dimension::Radius(DimensionRadius::new(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(5.0, 0.0, 0.0),
        ))
    }

    /// A drawing whose angles are in grads, the way `AUNITS 2` leaves them.
    fn grads_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.document.header.angular_unit_format = 2;
        crate::entities::common::set_unit_context(
            crate::entities::common::UnitContext::from_header(
                &app.tabs[i].scene.document.header,
            ),
        );
        app
    }

    // A typed TEXT rotation is an angle in the drawing's AUNITS: 100 grads is
    // a quarter turn, not 100 degrees.
    #[test]
    fn typed_text_rotation_is_read_in_the_drawing_angle_units() {
        let mut app = grads_app();
        succeeds(&mut app, |a| a.dispatch_command("TEXT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("2.5".into())));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("100".into())));
        let entity = app
            .text_inline
            .as_ref()
            .and_then(|state| state.creation.clone())
            .expect("the TEXT editor opens with the prepared entity");
        assert!(
            (entity.rotation - FRAC_PI_2).abs() < 1e-9,
            "rotation {} rad",
            entity.rotation
        );
    }

    // DIMTEDIT ANGLE reads the text angle in the drawing's AUNITS too.
    #[test]
    fn dimtedit_angle_is_read_in_the_drawing_angle_units() {
        let mut app = grads_app();
        let i = app.active_tab;
        let dim = DimensionLinear::horizontal(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
        );
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::Dimension(Dimension::Linear(dim)));
        succeeds(&mut app, |a| a.dispatch_command("DIMTEDIT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(handle, DVec3::new(5.0, 1.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("A".into())));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("100".into())));
        let Some(EntityType::Dimension(updated)) =
            app.tabs[i].scene.document.get_entity(handle).cloned()
        else {
            panic!("the dimension survives the edit")
        };
        assert!(
            (updated.base().text_rotation - FRAC_PI_2).abs() < 1e-9,
            "text rotation {} rad",
            updated.base().text_rotation
        );
    }

    // OBLIQUE bends the linear dimension it is given. The radius it is given
    // too cannot be bent: it is left alone and counted, not reported as done.
    #[test]
    fn dimedit_oblique_reports_only_the_dimensions_it_changed() {
        let mut app = drawing();
        let i = app.active_tab;
        let linear = app.tabs[i]
            .scene
            .add_entity(EntityType::Dimension(linear_at_origin()));
        let radius = app.tabs[i]
            .scene
            .add_entity(EntityType::Dimension(radius_at_origin()));
        succeeds(&mut app, |a| a.dispatch_command("DIMEDIT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("O".into())));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("30".into())));
        refused(&mut app, "DIMEDIT: 1 object(s) could not be obliqued; only linear and aligned dimensions can be.", |a| a.feed_command(StepInput::SelectionComplete(vec![linear, radius])));
        let Some(EntityType::Dimension(Dimension::Linear(updated))) =
            app.tabs[i].scene.document.get_entity(linear).cloned()
        else {
            panic!("the linear dimension survives the edit")
        };
        // A 30° direction on a horizontal dimension is stored as -60° from
        // the perpendicular of its line.
        assert!(
            (updated.ext_line_rotation + 60f64.to_radians()).abs() < 1e-9,
            "obliquing {} rad",
            updated.ext_line_rotation
        );
        assert!(matches!(
            app.tabs[i].scene.document.get_entity(radius),
            Some(EntityType::Dimension(Dimension::Radius(_)))
        ));
        let history = app.command_line.history_plain_text();
        assert!(history.contains("obliqued 1 dimension(s)"), "{history}");
        assert!(history.contains("1 object(s) could not be obliqued"), "{history}");
    }

    // With no linear or aligned dimension in the selection, OBLIQUE changes
    // nothing, says so, and writes no undo step.
    #[test]
    fn dimedit_oblique_with_nothing_it_can_bend_changes_nothing() {
        let mut app = drawing();
        let i = app.active_tab;
        let radius = app.tabs[i]
            .scene
            .add_entity(EntityType::Dimension(radius_at_origin()));
        let undo_before = app.tabs[i].history.undo_stack.len();
        succeeds(&mut app, |a| a.dispatch_command("DIMEDIT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("O".into())));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("30".into())));
        refused(&mut app, "DIMEDIT: 1 object(s) could not be obliqued; only linear and aligned dimensions can be.", |a| a.feed_command(StepInput::SelectionComplete(vec![radius])));
        let history = app.command_line.history_plain_text();
        assert!(history.contains("1 object(s) could not be obliqued"), "{history}");
        assert!(!history.contains("obliqued 0"), "{history}");
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
        assert!(matches!(
            app.tabs[i].scene.document.get_entity(radius),
            Some(EntityType::Dimension(Dimension::Radius(_)))
        ));
    }

    // A DIMEDIT ROTATE angle that is not an angle is reported at the prompt, and
    // the command waits for another angle; the dimension is not touched.
    #[test]
    fn dimedit_rotate_invalid_angle_is_reported_and_asked_again() {
        let mut app = drawing();
        let i = app.active_tab;
        let linear = app.tabs[i]
            .scene
            .add_entity(EntityType::Dimension(linear_at_origin()));
        succeeds(&mut app, |a| a.dispatch_command("DIMEDIT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("R".into())));
        refused(&mut app, "\"abc\" is not an angle.", |a| a.feed_command(StepInput::Text("abc".into())));
        let history = app.command_line.history_plain_text();
        assert!(history.contains("abc"), "{history}");
        assert!(app.tabs[i].active_cmd.is_some(), "DIMEDIT still waits for an angle");
        let Some(EntityType::Dimension(dimension)) =
            app.tabs[i].scene.document.get_entity(linear).cloned()
        else {
            panic!("the dimension survives")
        };
        assert_eq!(dimension.base().text_rotation, 0.0);
    }

    // A DIMTEDIT text angle that is not an angle is reported, and the dimension
    // keeps the text angle it had.
    #[test]
    fn dimtedit_invalid_angle_is_reported_and_keeps_the_old_angle() {
        let mut app = drawing();
        let i = app.active_tab;
        let mut dimension = linear_at_origin();
        dimension.base_mut().text_rotation = 0.25;
        let handle = app.tabs[i].scene.add_entity(EntityType::Dimension(dimension));
        succeeds(&mut app, |a| a.dispatch_command("DIMTEDIT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(handle, DVec3::new(5.0, 1.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("A".into())));
        refused(&mut app, "\"abc\" is not an angle.", |a| a.feed_command(StepInput::Text("abc".into())));
        let history = app.command_line.history_plain_text();
        assert!(history.contains("abc"), "{history}");
        assert!(app.tabs[i].active_cmd.is_some(), "DIMTEDIT still waits for an angle");
        let Some(EntityType::Dimension(kept)) =
            app.tabs[i].scene.document.get_entity(handle).cloned()
        else {
            panic!("the dimension survives")
        };
        assert_eq!(kept.base().text_rotation, 0.25);
    }
}

/// The stored obliquing angle, measured from the perpendicular of the
/// dimension line, for extension lines typed as a world direction: AutoCAD's
/// DIMEDIT Oblique 30 draws a horizontal dimension's extension lines at 30°.
/// `None` for a dimension that cannot be obliqued, or a direction along its line.
fn oblique_rotation(dimension: &codec::entities::Dimension, direction: f64) -> Option<f64> {
    // A dimension off world XY keeps its rotation in its own OCS: the typed
    // direction is carried into that plane and measured there.
    let local = crate::entities::dimension::linear_dimension_in_ocs(dimension);
    let (dimension, direction) = match &local {
        Some((local, normal)) => {
            let (x, y, _) = crate::scene::view::transform::wcs_point_to_ocs(
                (direction.cos(), direction.sin(), 0.0),
                (normal.x, normal.y, normal.z),
            );
            if x.hypot(y) <= 1.0e-9 {
                return None;
            }
            (local, y.atan2(x))
        }
        None => (dimension, direction),
    };
    let axis = match dimension {
        codec::entities::Dimension::Linear(value) => value.rotation,
        codec::entities::Dimension::Aligned(value) => (value.second_point.y - value.first_point.y)
            .atan2(value.second_point.x - value.first_point.x),
        _ => return None,
    };
    let relative = direction - axis - std::f64::consts::FRAC_PI_2;
    // A line points both ways: fold into [-90°, 90°].
    let folded = relative - std::f64::consts::PI * (relative / std::f64::consts::PI).round();
    (folded.is_finite() && folded.cos() >= 1.0e-6).then_some(folded)
}
