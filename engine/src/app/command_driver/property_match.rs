#[cfg(test)]
use crate::app::test_outcome::{reply_ok, succeeds};
use super::*;
use crate::entities::match_props::{MatchOpts, MatchProperty};

impl OpenCADStudio {
    /// Remember a Settings change for the rest of the session and re-show the
    /// settings prompt, so the new state is visible at once.
    pub(super) fn handle_match_property_settings(&mut self, opts: MatchOpts) {
        self.match_props_opts = opts;
        let i = self.active_tab;
        if let Some(prompt) = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt()) {
            self.command_line.push_info(&prompt);
        }
    }

    pub(super) fn handle_match_properties(
        &mut self,
        mut dest: Vec<Handle>,
        src: Handle,
    ) -> Option<Task<Message>> {
        let i = self.active_tab;
        self.retain_unlocked_targets(i, &mut dest);
        if dest.is_empty() {
            return Some(Task::none());
        }
        if !self.match_props_opts.any() {
            self.command_line.push_error(
                crate::t!("MATCHPROP: no property is set to copy. Use Settings to choose some.")
                    .as_ref(),
            );
            if let Some(prompt) = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt()) {
                self.command_line.push_info(&prompt);
            }
            return Some(Task::none());
        }
        // The command stays active after each apply so more targets
        // can keep being picked; Enter / Esc ends it (#362).
        let src_clone = self.tabs[i].scene.document.get_entity(src).cloned();
        // This application record is the hatch background colour.
        // Keep the outer Option to distinguish "source is not a
        // hatch" from "source hatch has no background".
        let hatch_background_xdata: Option<Option<Vec<codec::xdata::XDataValue>>> =
            match src_clone.as_ref() {
                Some(codec::EntityType::Hatch(h)) => Some(
                    h.common
                        .extended_data
                        .get_record("HATCHBACKGROUNDCOLOR")
                        .map(|r| r.values.clone()),
                ),
                _ => None,
            };
        // Dimension-style overrides ride the ACAD record, identified
        // by a leading DSTYLE string. Matching replicates that payload
        // (or clears the destination when the source has none).
        let dstyle_xdata: Option<Vec<(i16, codec::xdata::XDataValue)>> = src_clone
            .as_ref()
            .filter(|e| {
                matches!(
                    e,
                    codec::EntityType::Dimension(_) | codec::EntityType::Leader(_)
                )
            })
            .map(|e| crate::entities::dim_override::pairs(&e.common().extended_data));

        if src_clone.is_some() {
            // Entity-level transfer lives in the shared kernel so headless
            // callers share it; the `&mut Document` xdata paths, undo,
            // tessellation, selection and echo stay caller-side here.
            // The session settings decide which families copy; the xdata
            // paths below follow the Hatch and Dimension settings.
            let match_opts = self.match_props_opts;
            self.apply_property_op(i, "MATCHPROP", &dest, |app, handle| {
                let mut is_dim = false;
                let mut is_hatch = false;
                if let Some(se) = &src_clone {
                    if let Some(e) = app.tabs[i].scene.document.get_entity_mut(handle) {
                        is_dim = matches!(e, codec::EntityType::Dimension(_));
                        is_hatch = matches!(e, codec::EntityType::Hatch(_));
                        crate::entities::match_props::match_properties_kernel(se, e, &match_opts);
                    }
                }
                if is_hatch && match_opts.is_on(MatchProperty::Hatch) {
                    if let Some(values) = &hatch_background_xdata {
                        crate::scene::view::dispatch::set_entity_xdata(
                            &mut app.tabs[i].scene.document,
                            handle,
                            "HATCHBACKGROUNDCOLOR",
                            values.clone(),
                        );
                    }
                }
                // Dim-style overrides follow the style for dimension /
                // leader destinations — through set_entity_xdata so no
                // stale raw record survives. Caller-side: needs `&mut Document`.
                // (Collapsed: the old outer `dstyle_xdata.is_some() || dst-is-dim`
                // gate is subsumed — the replace only ever ran when both dst
                // and src are dim/leader.)
                if match_opts.is_on(MatchProperty::Dimension)
                    && matches!(
                        app.tabs[i].scene.document.get_entity(handle),
                        Some(codec::EntityType::Dimension(_) | codec::EntityType::Leader(_))
                    )
                    && matches!(
                        src_clone,
                        Some(codec::EntityType::Dimension(_) | codec::EntityType::Leader(_))
                    )
                {
                    crate::entities::dim_override::replace(
                        &mut app.tabs[i].scene.document,
                        handle,
                        dstyle_xdata.clone().unwrap_or_default(),
                    );
                }
                // A restyled dimension renders from its baked *D block —
                // drop the stale block so the new style shows (#398).
                if is_dim {
                    app.tabs[i].scene.invalidate_dim_block_recorded(handle);
                }
                // Hatch fills render from a prebuilt model (#415).
                app.tabs[i].scene.refresh_fill_model(handle);
            });
            // Color / linetype / lineweight are baked into the cached
            // wires at tessellation time; re-tessellate only the matched
            // objects instead of rebuilding a large drawing.
            let changes: Vec<_> = dest
                .iter()
                .copied()
                .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                .collect();
            self.tabs[i].scene.bump_entities(&changes);
            self.command_line
                .push_info(crate::tf!("Properties matched to {} object(s).", dest.len()).as_ref());
            // Clear the consumed target selection and keep prompting.
            self.tabs[i].scene.deselect_all();
            if let Some(cmd) = &self.tabs[i].active_cmd {
                self.command_line.push_info(&cmd.prompt());
            }
        } else {
            self.command_line
                .push_error(crate::t!("Source object not found.").as_ref());
            self.tabs[i].active_cmd = None;
            self.tabs[i].snap_result = None;
            self.tabs[i].scene.clear_preview_wire();
        }
        None
    }

}

#[cfg(test)]
mod tests {
    use crate::app::test_outcome::{refused};
    use super::*;
    use crate::command::StepInput;
    use crate::entities::match_props::{MatchOpts, MatchProperty};
    use codec::EntityType;

    fn line_on(app: &mut OpenCADStudio, layer: &str, color: i16) -> Handle {
        let mut line = codec::entities::Line::new();
        line.common.layer = layer.to_string();
        line.common.color = codec::types::Color::from_index(color);
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(EntityType::Line(line))
    }

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        app
    }

    #[test]
    fn settings_step_chooses_what_matchprop_copies_and_keeps_the_choice() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let src = line_on(&mut app, "WALLS", 1);
        let dst = line_on(&mut app, "0", 3);

        succeeds(&mut app, |a| a.run_command_line("MATCHPROP"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(src, glam::DVec3::ZERO)));
        let _ = app.feed_active_cmd("settings");
        let prompt = app.tabs[i].active_cmd.as_ref().map(|c| c.prompt()).unwrap_or_default();
        assert!(prompt.contains("LAYER"), "settings must list the properties: {prompt}");

        let _ = app.feed_active_cmd("layer");
        assert!(!app.match_props_opts.is_on(MatchProperty::Layer), "the toggle must be kept");

        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        assert!(app.tabs[i].active_cmd.is_some(), "Enter leaves settings, not MATCHPROP");

        succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dst])));
        let common = app.tabs[i].scene.document.get_entity(dst).unwrap().common().clone();
        assert_eq!(common.layer, "0", "an unchecked LAYER must not be copied");
        assert_eq!(common.color, codec::types::Color::from_index(1), "a checked COLOR is copied");

        succeeds(&mut app, |a| a.feed_command(StepInput::Escape));
        assert!(app.tabs[i].active_cmd.is_none());
        assert!(
            !app.match_props_opts.is_on(MatchProperty::Layer),
            "the choice is remembered for the next MATCHPROP"
        );
    }

    #[test]
    fn unknown_settings_name_is_refused_by_name_and_changes_nothing() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let src = line_on(&mut app, "WALLS", 1);

        succeeds(&mut app, |a| a.run_command_line("MATCHPROP"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(src, glam::DVec3::ZERO)));
        let _ = app.feed_active_cmd("s");
        let _ = app.feed_active_cmd("bogus");

        assert_eq!(app.match_props_opts, MatchOpts::all(), "a refused name toggles nothing");
        let error = app.command_line.last_error.clone().unwrap_or_default();
        assert!(error.contains("BOGUS"), "the refusal must name the input: {error}");
        assert!(app.tabs[i].active_cmd.is_some(), "the settings prompt stays up");
    }

    #[test]
    fn matchprop_refuses_when_no_property_is_checked() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let src = line_on(&mut app, "WALLS", 1);
        let dst = line_on(&mut app, "0", 3);
        app.match_props_opts = MatchOpts::none();

        succeeds(&mut app, |a| a.run_command_line("MATCHPROP"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(src, glam::DVec3::ZERO)));
        refused(&mut app, "MATCHPROP: no property is set to copy. Use Settings to choose some.", |a| a.feed_command(StepInput::SelectionComplete(vec![dst])));

        let common = app.tabs[i].scene.document.get_entity(dst).unwrap().common().clone();
        assert_eq!(common.color, codec::types::Color::from_index(3), "nothing may be copied");
        let error = app.command_line.last_error.clone().unwrap_or_default();
        assert!(error.starts_with("MATCHPROP"), "the refusal must name the command: {error}");
    }

    /// A hatch with `lines` as its pattern and, when given, the origin recorded
    /// as the ACAD origin point.
    fn patterned_hatch(
        app: &mut OpenCADStudio,
        name: &str,
        origin: Option<(f64, f64)>,
        lines: &[[f64; 2]],
    ) -> Handle {
        let mut pattern = codec::entities::HatchPattern::new(name);
        for &[x, y] in lines {
            pattern.add_line(codec::entities::HatchPatternLine {
                angle: 0.0,
                base_point: codec::types::Vector2::new(x, y),
                offset: codec::types::Vector2::new(0.0, 1.0),
                dash_lengths: vec![2.0, -1.0],
            });
        }
        let mut hatch = codec::entities::Hatch::with_pattern(pattern);
        hatch.pattern_scale = 1.0;
        if let Some((x, y)) = origin {
            assert!(hatch.record_pattern_origin(codec::types::Vector2::new(x, y)));
        }
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(EntityType::Hatch(hatch))
    }

    fn hatch_of(app: &OpenCADStudio, handle: Handle) -> codec::entities::Hatch {
        match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(EntityType::Hatch(hatch)) => hatch.clone(),
            other => panic!("expected a HATCH, found {other:?}"),
        }
    }

    #[test]
    fn matchprop_hatch_carries_the_source_origin_so_scale_pivots_about_it() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let source_lines = [[3.5, 4.25], [4.0, 6.5]];
        let src = patterned_hatch(&mut app, "BRICK", Some((3.0, 4.0)), &source_lines);
        let dst = patterned_hatch(&mut app, "DOTS", None, &[[10.0, 10.0]]);

        succeeds(&mut app, |a| a.run_command_line("MATCHPROP"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(src, glam::DVec3::ZERO)));
        succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dst])));
        succeeds(&mut app, |a| a.feed_command(StepInput::Escape));
        let matched = hatch_of(&app, dst);
        assert_eq!(matched.pattern.name, "BRICK", "the pattern definition is copied");
        assert_eq!(
            matched.pattern_origin(),
            codec::types::Vector2::new(3.0, 4.0),
            "the origin record is copied with the pattern"
        );

        // Properties: a pattern scale of 2 pivots the lines about the origin (3,4).
        app.tabs[i].scene.deselect_all();
        app.tabs[i].scene.select_entity(dst, false);
        app.refresh_properties();
        let _ = app.update(Message::PropGeomInput {
            field: "pattern_scale",
            value: "2".to_string(),
        });
        let _ = app.update(Message::PropGeomCommit("pattern_scale"));

        let scaled = hatch_of(&app, dst);
        assert_eq!(scaled.pattern.lines.len(), source_lines.len());
        for (line, [x, y]) in scaled.pattern.lines.iter().zip(source_lines) {
            let expected_x = 3.0 + (x - 3.0) * 2.0;
            let expected_y = 4.0 + (y - 4.0) * 2.0;
            assert_eq!(line.base_point, codec::types::Vector2::new(expected_x, expected_y));
            assert_eq!(line.offset, codec::types::Vector2::new(0.0, 2.0));
            assert_eq!(line.dash_lengths, vec![4.0, -2.0]);
        }
        assert_eq!(scaled.pattern_origin(), codec::types::Vector2::new(3.0, 4.0));
    }
}
