use super::*;

fn selected_edge_body(app: &OpenCADStudio, tab: usize) -> Option<codec::Handle> {
    let scene = &app.tabs.get(tab)?.scene;
    let selected = scene.selected_handles_in_order();
    let [handle] = selected.as_slice() else {
        return None;
    };

    if matches!(
        scene.document.get_entity(*handle),
        Some(codec::EntityType::Solid3D(_) | codec::EntityType::Surface(_))
    ) {
        Some(*handle)
    } else {
        None
    }
}

fn solid_edge_sources(
    app: &mut OpenCADStudio,
    tab: usize,
) -> Vec<(codec::Handle, kernel::brep::Body)> {
    let handles = app.tabs[tab]
        .scene
        .document
        .entities()
        .filter_map(|entity| {
            matches!(
                entity,
                codec::EntityType::Solid3D(_) | codec::EntityType::Surface(_)
            )
                .then_some(entity.common().handle)
        })
        .collect::<Vec<_>>();
    app.tabs[tab].scene.restore_solid_models(&handles);
    handles
        .into_iter()
        .filter_map(|handle| {
            app.tabs[tab]
                .scene
                .solid_models
                .get(&handle)
                .cloned()
                .map(|body| (handle, body))
        })
        .collect()
}

impl OpenCADStudio {
    pub(super) fn dispatch_dim(&mut self, cmd: &str, i: usize) -> Option<Task<Message>> {
        match cmd {
            // DIMDISASSOCIATE, DIMREASSOCIATE and DIMINSPECT gather dimensions and
            // apply one association or inspection edit when Enter ends the gather.
            "DIMDISASSOCIATE" => {
                use crate::modules::annotate::dim_assoc_cmds::DimDisassociateCommand;
                let cmd = DimDisassociateCommand::new();
                self.command_line
                    .push_info(crate::t!("Select dimensions to disassociate ...").as_ref());
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "DIMREASSOCIATE" => {
                use crate::modules::annotate::dim_assoc_cmds::DimReassociateCommand;
                let cmd = DimReassociateCommand::new();
                self.command_line
                    .push_info(crate::t!("Select dimensions to reassociate ...").as_ref());
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            // DIMOVERRIDE: the name, value and selection prompts (see
            // modules/annotate/dim_override_cmd). Its inline form below makes the change.
            "DIMOVERRIDE" => {
                use crate::entities::dim_override::DimVarNames;
                use crate::modules::annotate::dim_override_cmd::DimOverrideCommand;
                let doc = &self.tabs[i].scene.document;
                let current: Vec<(String, String)> = doc
                    .dim_styles
                    .get(&doc.header.current_dimstyle_name)
                    .map(|style| {
                        super::dash_dimstyle::dim_status_values(style)
                            .into_iter()
                            .map(|(name, value)| (name.to_string(), value))
                            .collect()
                    })
                    .unwrap_or_default();
                let cmd = DimOverrideCommand::new(current, DimVarNames::of(doc));
                self.command_line.push_info(&cmd.prompt());
                self.command_line.set_step_options(cmd.options());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }
            cmd if cmd.starts_with("DIMOVERRIDE ") => {
                let args = cmd["DIMOVERRIDE ".len()..].to_string();
                self.dim_override_line(i, &args);
            }

            "DIMINSPECT" => {
                use crate::modules::annotate::dim_assoc_cmds::DimInspectCommand;
                let cmd = DimInspectCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            // DIM: the smart command. An object picked at its prompt chooses the
            // dimension construction; the prompt repeats until Enter.
            "DIM" => {
                use crate::modules::annotate::dim_smart::DimSmartCommand;
                let defaults = crate::scene::creation_style::current_dimension_defaults(
                    &self.tabs[i].scene.document,
                );
                let multiplier = self.tabs[i].scene.creation_annotation_multiplier();
                let cmd = DimSmartCommand::new(defaults, multiplier);
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "DIMALIGNED" => {
                use crate::modules::annotate::aligned_dim::AlignedDimensionCommand;
                let cmd = AlignedDimensionCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "DIMDIAMETER" => {
                use crate::modules::annotate::diameter_dim::DiameterDimensionCommand;
                let cmd = DiameterDimensionCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "DIMLINEAR" => {
                use crate::modules::annotate::linear_dim::LinearDimensionCommand;
                let new_cmd = LinearDimensionCommand::new();
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "DIMRADIUS" => {
                use crate::modules::annotate::radius_dim::RadiusDimensionCommand;
                let new_cmd = RadiusDimensionCommand::new();
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "DIMJOGGED" | "DIMJOG" => {
                use crate::modules::annotate::jogged_radius_dim::JoggedRadiusDimensionCommand;
                let defaults = crate::scene::creation_style::current_dimension_defaults(
                    &self.tabs[i].scene.document,
                );
                let multiplier = self.tabs[i].scene.creation_annotation_multiplier();
                let new_cmd = JoggedRadiusDimensionCommand::new(defaults, multiplier);
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "DIMANGULAR" => {
                use crate::modules::annotate::angular_dim::AngularDimensionCommand;
                let new_cmd = AngularDimensionCommand::new();
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "DIMARC" => {
                use crate::modules::annotate::arc_length_dim::ArcLengthDimensionCommand;
                let new_cmd = ArcLengthDimensionCommand::new();
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "DIMORDINATE" => {
                use crate::modules::annotate::ordinate_dim::OrdinateDimCommand;
                let new_cmd = OrdinateDimCommand::new();
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            // LEADER draws a leader line with an annotation; QLEADER is the same
            // quick leader-plus-annotation operation.
            "LEADER" | "QLEADER" => {
                use crate::modules::annotate::leader_cmd::LeaderCommand;
                let defaults = crate::scene::creation_style::current_dimension_defaults(
                    &self.tabs[i].scene.document,
                );
                let multiplier = self.tabs[i].scene.creation_annotation_multiplier();
                let new_cmd = LeaderCommand::with_defaults(defaults, multiplier);
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            // JUSTIFYTEXT <option> — change the justification of selected text and
            // multiline-text objects.
            "JUSTIFYTEXT" => {
                use crate::command::SelectThenKeywordCommand;
                let has_sel = !self.tabs[i].scene.selected_entities().is_empty();
                let c = SelectThenKeywordCommand::new(
                    "JUSTIFYTEXT",
                    "JUSTIFYTEXT  [Left / Center / Right / Middle / Aligned / Fit]:",
                    vec![
                        ("Left", "LEFT", None),
                        ("Center", "CENTER", None),
                        ("Right", "RIGHT", None),
                        ("Middle", "MIDDLE", None),
                        ("Aligned", "ALIGN", None),
                        ("Fit", "FIT", None),
                    ],
                    has_sel,
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("JUSTIFYTEXT ") => {
                let opt = cmd.split_whitespace().nth(1).unwrap_or("").to_uppercase();
                let Some(handles) = self.selected_edit_targets(i, |entity| {
                    matches!(
                        entity,
                        codec::EntityType::Text(_) | codec::EntityType::MText(_)
                    )
                }) else {
                    self.command_line
                        .push_error(crate::t!("JUSTIFYTEXT: select text objects first.").as_ref());
                    return Some(Task::none());
                };
                if handles.is_empty() {
                    return Some(Task::none());
                }
                if opt.is_empty() {
                    self.command_line.push_info(
                        crate::t!("Usage: JUSTIFYTEXT <Left|Center|Right|Middle|TL|TC|TR|ML|MC|MR|BL|BC|BR>").as_ref(),
                    );
                    return Some(Task::none());
                }
                use codec::entities::{
                    AttachmentPoint as AP, TextHorizontalAlignment as TH,
                    TextVerticalAlignment as TV,
                };
                let text_align = match opt.as_str() {
                    "L" | "LEFT" | "TL" | "ML" | "BL" => Some(TH::Left),
                    "C" | "CENTER" | "TC" | "BC" => Some(TH::Center),
                    "R" | "RIGHT" | "TR" | "MR" | "BR" => Some(TH::Right),
                    "M" | "MIDDLE" | "MC" => Some(TH::Middle),
                    "A" | "ALIGN" | "ALIGNED" => Some(TH::Aligned),
                    "F" | "FIT" => Some(TH::Fit),
                    _ => None,
                };
                // Vertical band for single-line TEXT. Bare L/C/R (and Aligned/Fit
                // and the special Middle) keep the baseline; the T*/M*/B* codes
                // pin the top/middle/bottom of the text box.
                let text_valign = match opt.as_str() {
                    "TL" | "TC" | "TR" => Some(TV::Top),
                    "ML" | "MC" | "MR" => Some(TV::Middle),
                    "BL" | "BC" | "BR" => Some(TV::Bottom),
                    _ => None,
                };
                let mtext_ap = match opt.as_str() {
                    "TL" => Some(AP::TopLeft),
                    "TC" => Some(AP::TopCenter),
                    "TR" => Some(AP::TopRight),
                    "ML" | "L" | "LEFT" => Some(AP::MiddleLeft),
                    "MC" | "M" | "MIDDLE" | "C" | "CENTER" => Some(AP::MiddleCenter),
                    "MR" | "R" | "RIGHT" => Some(AP::MiddleRight),
                    "BL" => Some(AP::BottomLeft),
                    "BC" => Some(AP::BottomCenter),
                    "BR" => Some(AP::BottomRight),
                    _ => None,
                };
                if text_align.is_none() && mtext_ap.is_none() {
                    self.command_line
                        .push_error(crate::t!("JUSTIFYTEXT: unknown justification option.").as_ref());
                    return Some(Task::none());
                }
                self.push_undo_snapshot(i, "JUSTIFYTEXT");
                let mut n = 0usize;
                for h in &handles {
                    if let Some(e) = self.tabs[i]
                        .scene
                        .document
                        .entities_mut()
                        .find(|e| e.common().handle == *h)
                    {
                        match e {
                            codec::EntityType::Text(t) => {
                                let mut changed = false;
                                if let Some(a) = text_align {
                                    t.horizontal_alignment = a;
                                    changed = true;
                                }
                                if let Some(v) = text_valign {
                                    t.vertical_alignment = v;
                                    changed = true;
                                }
                                if changed {
                                    crate::entities::text::sync_text_alignment_point(t);
                                    n += 1;
                                }
                            }
                            codec::EntityType::MText(m) => {
                                if let Some(a) = mtext_ap {
                                    m.attachment_point = a;
                                    n += 1;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                self.tabs[i].dirty = true;
                let changes: Vec<_> = handles
                    .into_iter()
                    .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                    .collect();
                self.tabs[i].scene.bump_entities(&changes);
                self.command_line.push_output(
                    crate::tf!("JUSTIFYTEXT: updated {n} text object(s).", n = n).as_ref(),
                );
            }

            // TCASE <Upper|Lower|Sentence|Title> — change the case of the text in
            // selected text and multiline-text objects.
            "TCASE" => {
                use crate::command::SelectThenKeywordCommand;
                let has_sel = !self.tabs[i].scene.selected_entities().is_empty();
                let c = SelectThenKeywordCommand::new(
                    "TCASE",
                    "TCASE  [Upper / Lower / Sentence / Title]:",
                    vec![
                        ("Upper", "UPPER", None),
                        ("Lower", "LOWER", None),
                        ("Sentence", "SENTENCE", None),
                        ("Title", "TITLE", None),
                    ],
                    has_sel,
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("TCASE ") => {
                let opt = cmd.split_whitespace().nth(1).unwrap_or("").to_uppercase();
                let Some(handles) = self.selected_edit_targets(i, |entity| {
                    matches!(
                        entity,
                        codec::EntityType::Text(_) | codec::EntityType::MText(_)
                    )
                }) else {
                    self.command_line
                        .push_error(crate::t!("TCASE: select text objects first.").as_ref());
                    return Some(Task::none());
                };
                if handles.is_empty() {
                    return Some(Task::none());
                }
                if !matches!(
                    opt.as_str(),
                    "U" | "UPPER"
                        | "UPPERCASE"
                        | "L"
                        | "LOWER"
                        | "LOWERCASE"
                        | "S"
                        | "SENTENCE"
                        | "T"
                        | "TITLE"
                ) {
                    self.command_line
                        .push_info(crate::t!("Usage: TCASE <Upper|Lower|Sentence|Title>").as_ref());
                    return Some(Task::none());
                }
                let conv = move |s: &str| -> String {
                    match opt.as_str() {
                        "U" | "UPPER" | "UPPERCASE" => s.to_uppercase(),
                        "L" | "LOWER" | "LOWERCASE" => s.to_lowercase(),
                        "S" | "SENTENCE" => sentence_case(s),
                        _ => title_case(s),
                    }
                };
                self.push_undo_snapshot(i, "TCASE");
                let mut n = 0usize;
                for h in &handles {
                    if let Some(e) = self.tabs[i]
                        .scene
                        .document
                        .entities_mut()
                        .find(|e| e.common().handle == *h)
                    {
                        match e {
                            codec::EntityType::Text(t) => {
                                t.value = conv(&t.value);
                                n += 1;
                            }
                            codec::EntityType::MText(m) => {
                                m.value = conv(&m.value);
                                n += 1;
                            }
                            _ => {}
                        }
                    }
                }
                self.tabs[i].dirty = true;
                let changes: Vec<_> = handles
                    .into_iter()
                    .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                    .collect();
                self.tabs[i].scene.bump_entities(&changes);
                self.command_line
                    .push_output(crate::tf!("TCASE: updated {n} text object(s).", n = n).as_ref());
            }

            // TEXTMASK — place a wipeout mask sized to each selected text object's
            // extent and bring the text in front, so the mask hides whatever is
            // underneath while the text stays readable. (Same world-XY coordinate
            // space the WIPEOUT command uses.)
            "TEXTMASK" => {
                use crate::command::SelectThenValueCommand;
                let has_sel = !self.tabs[i].scene.selected_entities().is_empty();
                let c = SelectThenValueCommand::new(
                    "TEXTMASK",
                    "TEXTMASK  press Enter to mask the selected text:",
                    has_sel,
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("TEXTMASK ") => {
                let Some(handles) = self.selected_edit_targets(i, |entity| {
                    matches!(
                        entity,
                        codec::EntityType::Text(_) | codec::EntityType::MText(_)
                    )
                }) else {
                    self.command_line
                        .push_error(crate::t!("TEXTMASK: select text objects first.").as_ref());
                    return Some(Task::none());
                };
                if handles.is_empty() {
                    return Some(Task::none());
                }
                self.push_undo_snapshot(i, "TEXTMASK");
                let mut n = 0usize;
                for h in &handles {
                    let wires = self.tabs[i].scene.wire_models_for(&[*h]);
                    let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
                    for w in &wires {
                        for p in &w.points {
                            for k in 0..3 {
                                min[k] = min[k].min(p[k]);
                                max[k] = max[k].max(p[k]);
                            }
                        }
                    }
                    if min[0] > max[0] {
                        continue; // no geometry for this object
                    }
                    let pad = ((max[1] - min[1]) * 0.15).max(0.0);
                    let c1 = codec::types::Vector3::new(
                        (min[0] - pad) as f64,
                        (min[1] - pad) as f64,
                        min[2] as f64,
                    );
                    let c2 = codec::types::Vector3::new(
                        (max[0] + pad) as f64,
                        (max[1] + pad) as f64,
                        min[2] as f64,
                    );
                    self.tabs[i]
                        .scene
                        .add_entity_clone(codec::EntityType::Wipeout(
                            codec::entities::Wipeout::from_corners(c1, c2),
                        ));
                    n += 1;
                }
                // Draw the text in front of its newly-added masks.
                self.tabs[i]
                    .scene
                    .replace_selection(handles.iter().cloned().collect());
                self.tabs[i].dirty = true;
                self.command_line.push_output(
                    crate::tf!("TEXTMASK: masked {n} text object(s).", n = n).as_ref(),
                );
                return self.dispatch_view("DRAWORDER FRONT", i);
            }

            // (text width fit)
            // TEXTFIT <width> — adjust the width factor of selected single-line
            // text so its rendered width matches the target.
            "TEXTFIT" => {
                use crate::command::SelectThenValueCommand;
                let has_sel = !self.tabs[i].scene.selected_entities().is_empty();
                let c =
                    SelectThenValueCommand::new("TEXTFIT", "TEXTFIT  target width:", has_sel);
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("TEXTFIT ") => {
                let target: f64 = match cmd.split_whitespace().nth(1).and_then(|s| s.parse().ok()) {
                    Some(v) if v > 0.0 => v,
                    _ => {
                        self.command_line.push_info(
                            crate::t!("Usage: TEXTFIT <target width>   (fits selected text to that width)").as_ref(),
                        );
                        return Some(Task::none());
                    }
                };
                let Some(handles) = self.selected_edit_targets(i, |entity| {
                    matches!(entity, codec::EntityType::Text(_))
                }) else {
                    self.command_line
                        .push_error(crate::t!("TEXTFIT: select single-line text first.").as_ref());
                    return Some(Task::none());
                };
                if handles.is_empty() {
                    return Some(Task::none());
                }
                self.push_undo_snapshot(i, "TEXTFIT");
                let mut n = 0usize;
                for h in &handles {
                    let wires = self.tabs[i].scene.wire_models_for(&[*h]);
                    let (mut minx, mut maxx) = (f32::MAX, f32::MIN);
                    for w in &wires {
                        for p in &w.points {
                            minx = minx.min(p[0]);
                            maxx = maxx.max(p[0]);
                        }
                    }
                    let cur_w = (maxx - minx) as f64;
                    if cur_w <= 1e-9 {
                        continue;
                    }
                    if let Some(codec::EntityType::Text(t)) = self.tabs[i]
                        .scene
                        .document
                        .entities_mut()
                        .find(|e| e.common().handle == *h)
                    {
                        let old = if t.width_factor.abs() > 1e-9 {
                            t.width_factor
                        } else {
                            1.0
                        };
                        t.width_factor = old * target / cur_w;
                        n += 1;
                    }
                }
                self.tabs[i].dirty = true;
                let changes: Vec<_> = handles
                    .into_iter()
                    .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                    .collect();
                self.tabs[i].scene.bump_entities(&changes);
                self.command_line.push_output(
                    crate::tf!(
                        "TEXTFIT: fitted {n} text object(s) to width {target}.",
                        n = n,
                        target = target
                    )
                    .as_ref(),
                );
            }

            // (text sequential numbering)
            // TCOUNT [start] — prefix selected single-line text with sequential
            // numbers in reading order (top-to-bottom, then left-to-right).
            "TCOUNT" => {
                use crate::command::TCountCommand;

                let has_sel = !self.tabs[i].scene.selected_entities().is_empty();
                let c = TCountCommand::new(has_sel);

                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("TCOUNT ") => {
                let mut args = cmd.split_whitespace().skip(1);

                let start: i64 = match args.next() {
                    None => 1,
                    Some(text) => match text.parse() {
                        Ok(value) => value,
                        Err(_) => {
                            self.command_line.push_error(
                                crate::t!("TCOUNT: starting number must be a whole number.")
                                    .as_ref(),
                            );
                            return Some(Task::none());
                        }
                    },
                };

                let increment: i64 = match args.next() {
                    None => 1,
                    Some(text) => match text.parse() {
                        Ok(value) => value,
                        Err(_) => {
                            self.command_line.push_error(
                                crate::t!("TCOUNT: increment must be a whole number.").as_ref(),
                            );
                            return Some(Task::none());
                        }
                    },
                };

                let placement = args
                    .next()
                    .unwrap_or("O")
                    .to_uppercase();

                let placement = match placement.as_str() {
                    "O" | "OVERWRITE" => "O",
                    "P" | "PREFIX" => "P",
                    "S" | "SUFFIX" => "S",
                    _ => {
                        self.command_line.push_error(
                            crate::t!("TCOUNT: placement must be Overwrite, Prefix, or Suffix.")
                                .as_ref(),
                        );
                        return Some(Task::none());
                    }
                };

                let Some(handles) = self.selected_edit_targets(i, |entity| {
                    matches!(entity, codec::EntityType::Text(_))
                }) else {
                    self.command_line
                        .push_error(crate::t!("TCOUNT: select single-line text first.").as_ref());
                    return Some(Task::none());
                };
                let mut texts: Vec<(codec::Handle, f64, f64)> = handles
                    .into_iter()
                    .filter_map(|h| match self.tabs[i].scene.document.get_entity(h) {
                        Some(codec::EntityType::Text(t)) => {
                            Some((h, t.insertion_point.x, t.insertion_point.y))
                        }
                        _ => None,
                    })
                    .collect();

                if texts.is_empty() {
                    return Some(Task::none());
                }

                // Keep the existing reading order:
                // higher Y first, then smaller X.
                texts.sort_by(|a, b| {
                    b.2.partial_cmp(&a.2)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then(
                            a.1.partial_cmp(&b.1)
                                .unwrap_or(std::cmp::Ordering::Equal),
                        )
                });

                self.push_undo_snapshot(i, "TCOUNT");

                let mut num = start;

                for (h, _, _) in &texts {
                    if let Some(codec::EntityType::Text(t)) = self.tabs[i]
                        .scene
                        .document
                        .entities_mut()
                        .find(|e| e.common().handle == *h)
                    {
                        t.value = match placement {
                            "P" => format!("{num} {}", t.value),
                            "S" => format!("{} {num}", t.value),
                            _ => num.to_string(),
                        };

                        num += increment;
                    }
                }

                self.tabs[i].dirty = true;

                let changes: Vec<_> = texts
                    .iter()
                    .map(|(handle, _, _)| {
                        (*handle, crate::scene::ChangeKind::Modified)
                    })
                    .collect();

                self.tabs[i].scene.bump_entities(&changes);

                let placement_name = crate::t!(match placement {
                    "P" => "Prefix",
                    "S" => "Suffix",
                    _ => "Overwrite",
                });
                let n = texts.len();
                self.command_line.push_output(
                    crate::tf!(
                        "TCOUNT: numbered {n} text object(s) from {start} by {increment} ({placement_name}).", n = n, start = start, increment = increment, placement_name = placement_name
                    )
                    .as_ref(),
                );
            }

            "MLEADER" => {
                use crate::modules::annotate::mleader_cmd::MLeaderCommand;
                let name = self.tabs[i]
                    .scene
                    .document
                    .header
                    .current_mleader_style_name
                    .clone();
                let style = self.tabs[i]
                    .scene
                    .document
                    .objects
                    .iter()
                    .find_map(|(handle, object)| match object {
                        codec::objects::ObjectType::MultiLeaderStyle(style)
                            if style.name.eq_ignore_ascii_case(&name) =>
                        {
                            let mut style = style.clone();
                            style.handle = *handle;
                            Some(style)
                        }
                        _ => None,
                    });
                let multiplier = self.tabs[i].scene.creation_annotation_multiplier();
                let block_sources = self.tabs[i]
                    .scene
                    .document
                    .block_records
                    .iter()
                    .filter(|block| !block.name.is_empty() && !block.name.starts_with('*'))
                    .map(|block| (block.name.clone(), block.handle))
                    .collect();
                let layers = self.tabs[i]
                    .scene
                    .document
                    .layers
                    .iter()
                    .map(|layer| layer.name.clone())
                    .collect();
                let text_styles = self.tabs[i]
                    .scene
                    .document
                    .text_styles
                    .iter()
                    .map(|style| (style.name.clone(), style.handle))
                    .collect();
                let new_cmd = style.map_or_else(MLeaderCommand::new, |style| {
                    MLeaderCommand::with_style(style, multiplier)
                }).with_drawing_resources(block_sources, layers, text_styles);
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "TOLERANCE" => {
                self.open_tolerance_dialog(None);
            }

            "TABLE" => {
                self.open_table_insert();
            }

            "TABLEDIT" => {
                use crate::modules::annotate::table_cmd::TableditCommand;
                let cmd = TableditCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "DIMCONTINUE" => {
                use crate::modules::annotate::dim_continue::DimContinueCommand;
                let scene = &self.tabs[i].scene;
                let recent = scene
                    .last_created_dimension
                    .filter(|handle| scene.entity_belongs_to_active_space(*handle))
                    .and_then(|handle| scene.document.get_entity(handle))
                    .cloned();
                let cmd = DimContinueCommand::new(
                    recent,
                    self.dimension_continue_mode == 1,
                );
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "DIMBASELINE" => {
                use crate::modules::annotate::dim_baseline::DimBaselineCommand;
                let scene = &self.tabs[i].scene;
                let recent = scene
                    .last_created_dimension
                    .filter(|handle| scene.entity_belongs_to_active_space(*handle))
                    .and_then(|handle| scene.document.get_entity(handle))
                    .cloned();
                let cmd = match DimBaselineCommand::new(
                    recent,
                    &scene.document,
                    scene.creation_annotation_multiplier(),
                    self.dimension_continue_mode == 1,
                ) {
                    Ok(command) => command,
                    Err(message) => {
                        self.command_line.push_error(&message);
                        return Some(Task::none());
                    }
                };
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "QDIM" => {
                use crate::modules::annotate::qdim::QdimCommand;
                let scene = &self.tabs[i].scene;
                let mut current = codec::entities::DimensionLinear::new(
                    codec::types::Vector3::ZERO,
                    codec::types::Vector3::ZERO,
                );
                current.base.style_name = scene.document.header.current_dimstyle_name.clone();
                let dim_spacing = crate::modules::annotate::dim_baseline::dimension_auto_spacing(
                    &scene.document,
                    &codec::entities::Dimension::Linear(current),
                    scene.creation_annotation_multiplier(),
                );
                let selection = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(handle, entity)| crate::command::SelectionEntity {
                        handle,
                        entity: entity.clone(),
                        surface_area: None,
                    })
                    .collect();
                let cmd = match QdimCommand::new(
                    selection,
                    dim_spacing,
                    self.quick_dimension_snap_priority,
                ) {
                    Ok(command) => command,
                    Err(message) => {
                        self.command_line.push_error(&message);
                        return Some(Task::none());
                    }
                };
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "DIMEDIT" => {
                use crate::modules::annotate::dimedit::DimEditCommand;
                let cmd = DimEditCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "DIMTEDIT" | "DIMTED" => {
                use crate::modules::annotate::dimtedit::DimTeditCommand;
                let cmd = DimTeditCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "DIMBREAK" => {
                use crate::modules::annotate::dimbreak::DimBreakCommand;
                let cmd = DimBreakCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "DIMSPACE" | "DSPACE" => {
                use crate::modules::annotate::dimspace::DimSpaceCommand;
                let cmd = DimSpaceCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "DIMJOGLINE" => {
                use crate::modules::annotate::dimjogline::DimJogLineCommand;
                let cmd = DimJogLineCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "MLEADERADD" => {
                use crate::modules::annotate::mleader_edit::MLeaderAddCommand;
                let cmd = MLeaderAddCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "MLEADERREMOVE" => {
                use crate::modules::annotate::mleader_edit::MLeaderRemoveCommand;
                let cmd = MLeaderRemoveCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "MLEADERALIGN" => {
                use crate::modules::annotate::mleader_edit::MLeaderAlignCommand;
                let cmd = MLeaderAlignCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "MLEADERCOLLECT" => {
                use crate::modules::annotate::mleader_edit::MLeaderCollectCommand;
                let cmd = MLeaderCollectCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "ZOOM EXTENTS ALL" | "ZOOM EXTENTS ALL VIEWPORTS" | "ZOOM EA" | "ZEA" => {
                self.tabs[i].scene.remember_current_view();
                self.tabs[i].scene.fit_all_model_viewports();
                self.command_line.push_output(crate::t!("Zoom Extents — All Viewports").as_ref());
            }

            "ZOOM EXTENTS" | "ZOOM E" | "ZOOMEXTENTS" | "ZE" => {
                self.tabs[i].scene.remember_current_view();
                self.tabs[i].scene.fit_all();
                self.command_line.push_output(crate::t!("Zoom Extents").as_ref());
            }

            "ZOOM IN" | "ZOOM I" | "ZI" => {
                self.tabs[i].scene.remember_current_view();
                self.tabs[i].scene.zoom_camera(1.0 / 1.5);
                self.command_line.push_output(crate::t!("Zoom In").as_ref());
            }

            "ZOOM OUT" | "ZO" => {
                self.tabs[i].scene.remember_current_view();
                self.tabs[i].scene.zoom_camera(1.5);
                self.command_line.push_output(crate::t!("Zoom Out").as_ref());
            }

            // ZOOM ALL — fit the configured drawing limits.
            "ZOOM ALL" | "ZOOM A" | "ZA" => {
                self.tabs[i].scene.remember_current_view();
                self.tabs[i].scene.fit_all_with_limits();
                self.command_line.push_output(crate::t!("Zoom All").as_ref());
            }

            "ZOOM PREVIOUS" | "ZOOM P" | "ZP" => {
                if self.tabs[i].scene.restore_previous_view() {
                    self.command_line.push_output(crate::t!("Zoom Previous").as_ref());
                } else {
                    self.command_line
                        .push_error(crate::t!("ZOOM: no previous view.").as_ref());
                }
            }

            "ZOOM OBJECT" | "ZOOM O" | "ZOBJ" => {
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(handle, _)| handle)
                    .collect();
                if handles.is_empty() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    let command = SelectObjectsCommand::new("ZOOM OBJECT");
                    self.command_line.push_info(&command.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(command));
                } else {
                    self.tabs[i].scene.remember_current_view();
                    if self.tabs[i].scene.zoom_to_entities(&handles) {
                        self.command_line.push_output(crate::t!("Zoom Object").as_ref());
                    } else {
                        self.command_line.push_error(
                            crate::t!("ZOOM: selected objects have no visible bounds.").as_ref(),
                        );
                    }
                }
            }

            "ZOOM DYNAMIC" | "ZOOM D" | "ZD" => {
                self.tabs[i].zoom_dynamic_mode = true;
                self.clear_navigation_hover(i);
                self.command_line.push_output(
                    crate::t!(
                        "ZOOM Dynamic: drag horizontally to pan and vertically to zoom. Press Esc to exit."
                    )
                    .as_ref(),
                );
            }

            // ZOOM CENTER — a centre point, then a magnification or height (the
            // command asks for both).
            "ZOOM CENTER" => {
                use crate::modules::view::zoom_window::ZoomCenterCommand;
                let cmd = ZoomCenterCommand::new(self.tabs[i].scene.view_height());
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            // ZOOM SCALE — set zoom factor (e.g. "ZOOM SCALE 2" or "ZS 0.5")
            cmd if cmd.starts_with("ZOOM SCALE ")
                || cmd.starts_with("ZOOM S ")
                || cmd.starts_with("ZS ") =>
            {
                let rest = cmd
                    .strip_prefix("ZOOM SCALE ")
                    .or_else(|| cmd.strip_prefix("ZOOM S "))
                    .or_else(|| cmd.strip_prefix("ZS "))
                    .unwrap_or("1");
                // nXP scales the active viewport against paper space, nX the
                // current view, and a plain n is read against the drawing limits
                // as AutoCAD reads it (#1465). n may be an expression such as 1/50.
                let rest = rest.trim().to_ascii_uppercase();
                let relative = rest.ends_with('X') || rest.ends_with("XP");
                let (number, xp) = match rest.strip_suffix("XP") {
                    Some(n) => (n, true),
                    None => (rest.strip_suffix('X').unwrap_or(&rest), false),
                };
                let factor = crate::app::expr_eval::eval_number(number.trim())
                    .filter(|f| f.is_finite() && *f > 0.0);
                let limits = if relative {
                    None
                } else {
                    self.tabs[i].scene.limits_view_height()
                };
                match factor {
                    Some(factor) if xp => match self.tabs[i].scene.set_viewport_scale_factor(factor) {
                        Ok(()) => {
                            self.tabs[i].dirty = true;
                            self.command_line
                                .push_output(crate::tf!("Zoom Scale ×{factor:.3}", factor = factor).as_ref());
                        }
                        Err(refusal) => {
                            // No viewport takes the scale: nXP scales the current view
                            // (paper or model) relative to its paper or model units, as
                            // AutoCAD does. A view-locked viewport is refused first.
                            if refusal == crate::scene::ViewportScaleRefusal::Locked {
                                self.command_line.push_info(
                                    crate::t!("Viewport is view-locked. Switching to Paper space.")
                                        .as_ref(),
                                );
                            }
                            self.tabs[i].scene.remember_current_view();
                            self.tabs[i].scene.zoom_camera(1.0 / factor as f32);
                            self.command_line
                                .push_output(crate::tf!("Zoom Scale ×{factor:.3}", factor = factor).as_ref());
                        }
                    },
                    Some(factor) => match limits {
                        // Magnification 1 shows the limits; n shows 1/n of that height.
                        Some(limits) => {
                            match self.tabs[i].scene.distance_for_view_height(limits / factor) {
                                Ok(distance) => {
                                    self.tabs[i].scene.remember_current_view();
                                    self.tabs[i].scene.set_view(None, distance);
                                    self.command_line.push_output(
                                        crate::tf!("Zoom Scale ×{factor:.3}", factor = factor)
                                            .as_ref(),
                                    );
                                }
                                Err(message) => self.command_line.push_error(&message),
                            }
                        }
                        None => {
                            // nX, or a drawing with no valid limits: relative to the current view.
                            if !relative {
                                self.command_line.push_info(
                                    crate::t!("ZOOM: the drawing has no valid limits; the scale is relative to the current view.")
                                        .as_ref(),
                                );
                            }
                            self.tabs[i].scene.remember_current_view();
                            self.tabs[i].scene.zoom_camera(1.0 / factor as f32);
                            self.command_line.push_output(
                                crate::tf!("Zoom Scale ×{factor:.3}", factor = factor).as_ref(),
                            );
                        }
                    },
                    None => {}
                }
            }

            "PLOTWINDOW" => {
                use crate::modules::view::plot_window::PlotWindowCommand;
                let cmd = PlotWindowCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "QUICKPRINT" => {
                use crate::modules::view::quick_print::QuickPrintCommand;
                let cmd = QuickPrintCommand::new();
                self.command_line.push_info(&cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "ZOOM" | "ZOOM WINDOW" | "ZOOM W" | "ZW" => {
                use crate::modules::view::zoom_window::ZoomWindowCommand;
                let new_cmd = ZoomWindowCommand::new();
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "STRETCH" => {
                // With a prior selection the window only marks which points
                // move. With none, the crossing window itself selects the
                // objects — one round instead of a separate object-selection
                // step (#338); the command emits StretchWindow for the host
                // to resolve.
                use crate::modules::draw::modify::stretch::{StretchCommand, StretchRegion};
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                let wires = if handles.is_empty() {
                    Vec::new()
                } else {
                    self.tabs[i].scene.wire_models_for(&handles)
                };
                // Selected by a crossing window just before: stretch through
                // that window, no second one asked for (#1068). Every picked
                // object must touch it, or the selection was changed since.
                let window = self.tabs[i].last_crossing_window.and_then(|(lo, hi)| {
                    let touches = |wire: &crate::scene::WireModel| {
                        let [x0, y0, x1, y1] = wire.aabb.map(f64::from);
                        x0 <= hi[0] && x1 >= lo[0] && y0 <= hi[1] && y1 >= lo[1]
                    };
                    (!handles.is_empty()
                        && handles.iter().all(|h| {
                            self.tabs[i].scene.wire_models_for(&[*h]).iter().any(touches)
                        }))
                    .then(|| StretchRegion::Window {
                        min: glam::DVec3::new(lo[0], lo[1], f64::NEG_INFINITY),
                        max: glam::DVec3::new(hi[0], hi[1], f64::INFINITY),
                    })
                });
                let sources = crate::modules::draw::modify::stretch::stretch_sources(
                    &self.tabs[i].scene.document,
                    &handles,
                );
                let new_cmd = match window {
                    Some(window) => StretchCommand::preselected(handles, wires, window),
                    None => StretchCommand::new(handles, wires),
                }
                .with_sources(sources);
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "FILLETEDGE" | "SOLIDFILLET" => {
                use crate::modules::model::edge_cmd::{EdgeOperation, SolidEdgeCommand};
                let target = selected_edge_body(self, i);
                let bodies = solid_edge_sources(self, i);
                let command = SolidEdgeCommand::new(
                    EdgeOperation::Fillet,
                    target,
                    bodies,
                    crate::scene::WireModel::SELECTED,
                );
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
            }

            "FILLET" if selected_edge_body(self, i).is_some() => {
                use crate::modules::model::edge_cmd::{EdgeOperation, SolidEdgeCommand};
                let target = selected_edge_body(self, i);
                let bodies = solid_edge_sources(self, i);
                let command = SolidEdgeCommand::new(
                    EdgeOperation::Fillet,
                    target,
                    bodies,
                    crate::scene::WireModel::SELECTED,
                );
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
            }

            "FILLET" => {
                use crate::modules::draw::modify::fillet::FilletCommand;
                let entities: Vec<_> = self.tabs[i]
                    .scene
                    .entity_wires()
                    .iter()
                    .filter_map(|w| {
                        let h = Scene::handle_from_wire_name(&w.source_name())?;
                        self.tabs[i]
                            .scene
                            .document
                            .get_entity(h)
                            .cloned()
                            .map(|e| (h, e))
                    })
                    .collect();
                let all_entities: Vec<_> = entities.into_iter().map(|(_, e)| e).collect();
                let new_cmd = FilletCommand::new(
                    self.tabs[i].scene.document.header.fillet_radius,
                    all_entities,
                );
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "BLEND" | "BLE" => {
                use crate::modules::draw::modify::blend::BlendCommand;
                let all_entities: Vec<_> = self.tabs[i]
                    .scene
                    .entity_wires()
                    .iter()
                    .filter_map(|wire| {
                        let handle = Scene::handle_from_wire_name(&wire.source_name())?;
                        self.tabs[i].scene.document.get_entity(handle).cloned()
                    })
                    .collect();
                let new_cmd = BlendCommand::new(all_entities);
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "ARRAY" => {
                use crate::modules::draw::modify::array::ArrayTypeCommand;
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(handle, _)| handle)
                    .collect();
                if handles.is_empty() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    let command = SelectObjectsCommand::new("ARRAY");
                    self.command_line.push_info(&command.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(command));
                } else {
                    let command = ArrayTypeCommand::new(handles);
                    self.command_line.push_info(&command.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(command));
                }
            }

            "-ARRAY" | "ARRAYRECT" => {
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                if handles.is_empty() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    let cmd = SelectObjectsCommand::new("ARRAYRECT");
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    use crate::modules::draw::modify::array::{rectangular_array_result, source_entities};
                    let entities = source_entities(&self.tabs[i].scene.document, &handles);
                    let plane = self.array_working_plane(i);
                    let associative = crate::modules::draw::defaults::get_array_associative();
                    self.array_type_line(i, "Rectangular", associative);
                    let result = rectangular_array_result(&handles, &entities, plane, associative);
                    self.tabs[i].active_cmd = None;
                    return Some(self.apply_cmd_result(result));
                }
            }

            "ARRAYEDIT" => {
                use crate::modules::draw::modify::array_edit::ArrayEditPick;
                let cmd = ArrayEditPick;
                self.command_line.push_info(&crate::command::CadCommand::prompt(&cmd));
                self.tabs[i].active_cmd = Some(Box::new(cmd));
            }

            "ARRAYPOLAR" => {
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                if handles.is_empty() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    let cmd = SelectObjectsCommand::new("ARRAYPOLAR");
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    use crate::modules::draw::modify::array::{source_entities, ArrayPolarCommand};
                    let sources = source_entities(&self.tabs[i].scene.document, &handles);
                    self.array_type_line(i, "Polar", crate::modules::draw::defaults::get_array_associative());
                    let new_cmd = ArrayPolarCommand::new(handles).with_sources(&sources);
                    self.command_line.push_info(&new_cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(new_cmd));
                }
            }

            "ARRAYPATH" => {
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                if handles.is_empty() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    let cmd = SelectObjectsCommand::new("ARRAYPATH");
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    use crate::modules::draw::modify::array::{source_entities, ArrayPathCommand};
                    let sources = source_entities(&self.tabs[i].scene.document, &handles);
                    let all_entities: Vec<_> = self.tabs[i]
                        .scene
                        .entity_wires()
                        .iter()
                        .filter_map(|w| {
                            let h = Scene::handle_from_wire_name(&w.source_name())?;
                            self.tabs[i].scene.document.get_entity(h).cloned()
                        })
                        .collect();
                    self.array_type_line(i, "Path", crate::modules::draw::defaults::get_array_associative());
                    let new_cmd = ArrayPathCommand::new(handles, all_entities).with_sources(&sources);
                    self.command_line.push_info(&new_cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(new_cmd));
                }
            }

            "ARRAY3D" | "3DARRAY" => {
                let handles: Vec<_> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .map(|(h, _)| h)
                    .collect();
                if handles.is_empty() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    let cmd = SelectObjectsCommand::new("ARRAY3D");
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else {
                    use crate::modules::draw::modify::array::Array3DCommand;
                    let new_cmd = Array3DCommand::new(handles);
                    self.command_line.push_info(&new_cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(new_cmd));
                }
            }

            "CHAMFEREDGE" | "SOLIDCHAMFER" => {
                use crate::modules::model::edge_cmd::SolidEdgeCommand;
                let target = selected_edge_body(self, i);
                let header = &self.tabs[i].scene.document.header;
                let distances = (header.chamfer_distance_a, header.chamfer_distance_b);
                let bodies = solid_edge_sources(self, i);
                let command = SolidEdgeCommand::new_chamfer(
                    target,
                    bodies,
                    crate::scene::WireModel::SELECTED,
                    distances,
                );
                let distances = command.chamfer_distances();
                self.command_line.push_output(
                    crate::tf!(
                        "Distance1 = {:.4}, Distance2 = {:.4}",
                        distances.0,
                        distances.1
                    )
                    .as_ref(),
                );
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
            }

            "CHAMFER" if selected_edge_body(self, i).is_some() => {
                use crate::modules::model::edge_cmd::SolidEdgeCommand;
                let target = selected_edge_body(self, i);
                let header = &self.tabs[i].scene.document.header;
                let distances = (header.chamfer_distance_a, header.chamfer_distance_b);
                let bodies = solid_edge_sources(self, i);
                let command = SolidEdgeCommand::new_chamfer(
                    target,
                    bodies,
                    crate::scene::WireModel::SELECTED,
                    distances,
                );
                let distances = command.chamfer_distances();
                self.command_line.push_output(
                    crate::tf!(
                        "Distance1 = {:.4}, Distance2 = {:.4}",
                        distances.0,
                        distances.1
                    )
                    .as_ref(),
                );
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
            }

            "CHAMFER" => {
                use crate::modules::draw::modify::fillet::{ChamferCommand, ChamferSizes};
                let entities: Vec<_> = self.tabs[i]
                    .scene
                    .entity_wires()
                    .iter()
                    .filter_map(|w| {
                        let h = Scene::handle_from_wire_name(&w.source_name())?;
                        self.tabs[i]
                            .scene
                            .document
                            .get_entity(h)
                            .cloned()
                            .map(|e| (h, e))
                    })
                    .collect();
                let all_entities: Vec<_> = entities.into_iter().map(|(_, e)| e).collect();
                let header = &self.tabs[i].scene.document.header;
                let sizes = ChamferSizes {
                    distance_a: header.chamfer_distance_a,
                    distance_b: header.chamfer_distance_b,
                    length: header.chamfer_length,
                    angle: header.chamfer_angle,
                };
                let new_cmd =
                    ChamferCommand::new(sizes.distance_a, all_entities).with_drawing_sizes(sizes);
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "EXPLODE" => {
                use crate::modules::draw::modify::explode::{
                    apply_explode_replacements, plan_explode_at,
                };
                let targets = self.selected_edit_targets(i, |_| true);
                if targets.is_none() {
                    use crate::modules::draw::select::SelectObjectsCommand;
                    let cmd = SelectObjectsCommand::new("EXPLODE");
                    self.command_line.push_info(&cmd.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(cmd));
                } else if targets.as_ref().is_some_and(|handles| handles.is_empty()) {
                    // Every selected object is on a locked layer; the skip is reported.
                } else {
                    let selected: Vec<_> = targets
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|handle| {
                            self.tabs[i]
                                .scene
                                .document
                                .get_entity(handle)
                                .map(|entity| (handle, entity))
                        })
                        .collect();
                    // EXPLMODE 0 keeps references that are not uniformly and
                    // positively scaled whole.
                    let selected: Vec<_> = if super::blockvars::explmode(&self.tabs[i].scene.document) == 0 {
                        selected
                            .into_iter()
                            .filter(|(_, entity)| match entity {
                                codec::EntityType::Insert(ins) => {
                                    let (x, y, z) = (ins.x_scale(), ins.y_scale(), ins.z_scale());
                                    let uniform = x > 0.0 && (x - y).abs() <= 1e-10 && (x - z).abs() <= 1e-10;
                                    if !uniform {
                                        self.command_line
                                            .push_output("The object is not uniformly and positively scaled.");
                                    }
                                    uniform
                                }
                                _ => true,
                            })
                            .collect()
                    } else {
                        selected
                    };
                    // A hatch explodes to its pattern pieces, or is refused with the reason; the
                    // other objects plan as before.
                    let had_objects = !selected.is_empty();
                    let mut replacements = Vec::new();
                    let mut others = Vec::new();
                    let mut hatch_exploded = false;
                    for (handle, entity) in &selected {
                        match entity {
                            codec::EntityType::Hatch(hatch) => {
                                match crate::modules::draw::modify::explode::explode_hatch(hatch) {
                                    Ok(pieces) => {
                                        hatch_exploded = true;
                                        replacements.push((*handle, pieces));
                                    }
                                    Err(message) => self.command_line.push_error(&message),
                                }
                            }
                            _ => others.push((*handle, *entity)),
                        }
                    }
                    if hatch_exploded {
                        self.command_line
                            .push_output(crate::t!("Hatch boundary associativity removed.").as_ref());
                    }
                    // A dimension with DIMSCALE 0 is exploded at the annotation scale the renderer
                    // draws it at: the model's scale in model space, the viewport's in a paper
                    // layout.
                    let (anno, anno_handle) =
                        crate::modules::draw::modify::explode::drawn_annotation_context(
                            &self.tabs[i].scene,
                        );
                    replacements.extend(plan_explode_at(
                        &others,
                        &self.tabs[i].scene.document,
                        anno,
                        anno_handle,
                    ));
                    // Objects that do not explode are said so, as AutoCAD words it: rays and
                    // xlines by type, anything else as "not able to be exploded".
                    let exploded_handles: rustc_hash::FxHashSet<codec::Handle> =
                        replacements.iter().map(|(h, _)| *h).collect();
                    // Each refusal names the object's type and the reason, so no input is
                    // dropped without a word.
                    let refusals: Vec<String> = others
                        .iter()
                        .filter(|(handle, _)| !exploded_handles.contains(handle))
                        .map(|(_, entity)| match entity {
                            codec::EntityType::XLine(_) => "Cannot explode XLINE".to_owned(),
                            codec::EntityType::Ray(_) => "Cannot explode RAY".to_owned(),
                            codec::EntityType::Tolerance(_) => "Cannot explode TOLERANCE".to_owned(),
                            other => format!(
                                "Cannot explode {}: EXPLODE does not break this object into primitives.",
                                crate::entities::traits::entity_type_name(other)
                            ),
                        })
                        .collect();
                    for message in refusals {
                        self.command_line.push_info(&message);
                    }
                    let exploded = replacements.len();
                    if exploded > 0 {
                        self.push_undo_snapshot(i, "EXPLODE");
                    }
                    apply_explode_replacements(&mut self.tabs[i].scene, replacements);
                    if exploded > 0 {
                        self.tabs[i].dirty = true;
                        self.refresh_properties();
                        self.command_line.push_output(
                            crate::tf!("{exploded} object(s) exploded.", exploded = exploded)
                                .as_ref(),
                        );
                    } else if !had_objects {
                        self.command_line
                            .push_info(crate::t!("EXPLODE: no explodable objects selected.").as_ref());
                    }
                }
            }

            "OFFSET" => {
                use crate::modules::draw::modify::offset::{
                    join_style_for_gap_type, OffsetCommand,
                };
                self.tabs[i].scene.deselect_all();
                let join = join_style_for_gap_type(self.offset_gap_type);
                let new_cmd = OffsetCommand::new().with_join(join);
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "TRIM" => {
                use crate::modules::draw::modify::trim::TrimCommand;
                let entities: Vec<_> = self.tabs[i]
                    .scene
                    .entity_wires()
                    .iter()
                    .filter_map(|w| {
                        let h = Scene::handle_from_wire_name(&w.source_name())?;
                        self.tabs[i]
                            .scene
                            .document
                            .get_entity(h)
                            .cloned()
                            .map(|e| (h, e))
                    })
                    .collect();
                let initial_edges: Vec<codec::Handle> = self.tabs[i]
                    .scene
                    .selected_entities()
                    .into_iter()
                    .filter_map(|(handle, entity)| {
                        crate::modules::draw::modify::trim::is_trim_boundary_entity(&entity)
                            .then_some(handle)
                    })
                    .collect();
                let all_entities: Vec<_> = entities.into_iter().map(|(_, e)| e).collect();
                let mut new_cmd =
                    TrimCommand::with_cutting_edges(all_entities, initial_edges);
                {
                    let camera = self.tabs[i].scene.camera.borrow();
                    new_cmd.set_view_plan(Some(
                        crate::modules::draw::modify::trim::view_is_plan(camera.eye(), camera.target),
                    ));
                }
                self.command_line.push_info(&new_cmd.settings_line());
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "EXTRIM" => {
                use crate::modules::draw::modify::trim::ExtrimCommand;
                let all: Vec<_> = self.tabs[i]
                    .scene
                    .entity_wires()
                    .iter()
                    .filter_map(|w| {
                        let h = Scene::handle_from_wire_name(&w.source_name())?;
                        self.tabs[i].scene.document.get_entity(h).cloned().map(|e| (h, e))
                    })
                    .collect();
                let new_cmd = ExtrimCommand::new(all);
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            "EXTEND" => {
                use crate::modules::draw::modify::trim::ExtendCommand;
                let entities: Vec<_> = self.tabs[i]
                    .scene
                    .entity_wires()
                    .iter()
                    .filter_map(|w| {
                        let h = Scene::handle_from_wire_name(&w.source_name())?;
                        self.tabs[i]
                            .scene
                            .document
                            .get_entity(h)
                            .cloned()
                            .map(|e| (h, e))
                    })
                    .collect();
                let all_entities: Vec<_> = entities.into_iter().map(|(_, e)| e).collect();
                let mut new_cmd = ExtendCommand::new(all_entities);
                {
                    let camera = self.tabs[i].scene.camera.borrow();
                    new_cmd.set_view_plan(Some(
                        crate::modules::draw::modify::trim::view_is_plan(camera.eye(), camera.target),
                    ));
                }
                self.command_line.push_info(&new_cmd.settings_line());
                self.command_line.push_info(&new_cmd.prompt());
                self.tabs[i].active_cmd = Some(Box::new(new_cmd));
            }

            // ARCTEXT <text> — lay the text out as one Text entity per character
            // along the selected arc, each rotated to follow the tangent.
            "ARCTEXT" => {
                use crate::command::SelectThenValueCommand;
                let has_sel = !self.tabs[i].scene.selected_entities().is_empty();
                let c = SelectThenValueCommand::new(
                    "ARCTEXT",
                    "ARCTEXT  text to place along the arc:",
                    has_sel,
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("ARCTEXT ") => {
                use codec::entities::Text;
                use codec::types::Vector3;
                let text = cmd.strip_prefix("ARCTEXT").unwrap_or("").trim().to_string();
                if text.is_empty() {
                    self.command_line.push_info(
                        crate::t!("Usage: ARCTEXT <text>   (select an arc first; the text follows it)").as_ref(),
                    );
                    return None;
                }
                let arc =
                    self.tabs[i]
                        .scene
                        .selected_entities()
                        .iter()
                        .find_map(|(_, e)| match e {
                            codec::EntityType::Arc(a) => Some(a.clone()),
                            _ => None,
                        });
                let Some(arc) = arc else {
                    self.command_line
                        .push_error(crate::t!("ARCTEXT: select an arc first.").as_ref());
                    return None;
                };
                let chars: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
                if chars.is_empty() {
                    self.command_line.push_error(crate::t!("ARCTEXT: no printable text.").as_ref());
                    return None;
                }
                let n = chars.len();
                let mut span = arc.end_angle - arc.start_angle;
                if span <= 0.0 {
                    span += std::f64::consts::TAU;
                }
                let height = (arc.radius * 0.12).max(0.1);
                self.push_undo_snapshot(i, "ARCTEXT");
                for (k, ch) in chars.iter().enumerate() {
                    let ang = arc.start_angle + span * (k as f64 + 0.5) / n as f64;
                    let pos = Vector3::new(
                        arc.center.x + arc.radius * ang.cos(),
                        arc.center.y + arc.radius * ang.sin(),
                        arc.center.z,
                    );
                    let t = Text::with_value(ch.to_string(), pos)
                        .with_height(height)
                        .with_rotation(ang + std::f64::consts::FRAC_PI_2);
                    self.tabs[i].scene.add_entity(codec::EntityType::Text(t));
                }
                self.tabs[i].dirty = true;
                self.command_line.push_output(
                    crate::tf!("ARCTEXT: placed {n} character(s) along the arc.", n = n).as_ref(),
                );
            }

            _ => return None,
        }
        Some(self.finish_dispatch(cmd))
    }
}

impl OpenCADStudio {
    /// `DIMOVERRIDE APPLY <name> <value> ...` and `DIMOVERRIDE CLEAR`: the inline
    /// forms the DIMOVERRIDE prompts finish with. They act on the selected
    /// dimensions. Every value is checked before anything changes, and other
    /// objects in the selection are left alone.
    fn dim_override_line(&mut self, i: usize, args: &str) {
        use crate::entities::dim_override::{self as dov, DimVarNames};
        let usage = crate::t!("Usage: DIMOVERRIDE APPLY <name> <value> ... | DIMOVERRIDE CLEAR");
        let Some(words) = crate::command::split_quoted_words(args) else {
            self.command_line
                .push_error(crate::t!("DIMOVERRIDE: a quoted value needs a closing quote.").as_ref());
            return;
        };
        let Some((verb, pairs)) = words.split_first() else {
            self.command_line.push_error(usage.as_ref());
            return;
        };
        let scene = &self.tabs[i].scene;
        let dimensions: Vec<codec::Handle> = scene
            .selected_handles_in_order()
            .into_iter()
            .filter(|handle| {
                matches!(
                    scene.document.get_entity(*handle),
                    Some(codec::EntityType::Dimension(_))
                )
            })
            .collect();
        match verb.to_ascii_uppercase().as_str() {
            "CLEAR" if pairs.is_empty() => {
                if dimensions.is_empty() {
                    return;
                }
                self.apply_property_op(i, "DIMOVERRIDE", &dimensions, |app, handle| {
                    dov::clear_overrides(&mut app.tabs[i].scene.document, handle);
                });
            }
            "APPLY" if !pairs.is_empty() && pairs.len() % 2 == 0 => {
                let names = DimVarNames::of(&self.tabs[i].scene.document);
                // Each override: its code, its value, and for a built-in arrow the name
                // whose block record the value is looked up in when it is applied.
                let mut overrides = Vec::with_capacity(pairs.len() / 2);
                for pair in pairs.chunks(2) {
                    let Some(var) = dov::dim_var(&pair[0]) else {
                        self.command_line.push_error(
                            crate::tf!("Variable \"{}\" not found.", pair[0]).as_ref(),
                        );
                        return;
                    };
                    match dov::value_from_text(var, &pair[1], &names) {
                        Ok(value) => {
                            let arrow = (var.kind == dov::DimVarKind::Block)
                                .then(|| dov::builtin_arrow_block_name(&pair[1]))
                                .flatten();
                            overrides.push((var.code, value, arrow));
                        }
                        Err(message) => {
                            self.command_line.push_error(&message);
                            return;
                        }
                    }
                }
                if dimensions.is_empty() {
                    return;
                }
                self.apply_property_op(i, "DIMOVERRIDE", &dimensions, |app, handle| {
                    let document = &mut app.tabs[i].scene.document;
                    for (code, value, arrow) in &overrides {
                        // A built-in arrow's block record is created here, inside the
                        // one undo step that holds the override (KN1-044).
                        let value = match arrow {
                            Some(name) => match dov::ensure_builtin_arrow_block(document, name) {
                                Some(record) => codec::xdata::XDataValue::Handle(record),
                                None => continue,
                            },
                            None => value.clone(),
                        };
                        dov::override_variable(document, handle, *code, value);
                    }
                });
            }
            _ => self.command_line.push_error(usage.as_ref()),
        }
    }
}

// ── TCASE helpers ──────────────────────────────────────────────────────────
fn sentence_case(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(first) => first.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
        None => String::new(),
    }
}

fn title_case(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod explode_refusal_tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::OpenCADStudio;
    use codec::entities::Solid;
    use codec::types::Vector3;
    use codec::EntityType;

    /// EXPLODE says which object it did not break up, its type and the reason, on
    /// the command line, so no selected object is dropped without a word (M2-020).
    #[test]
    fn explode_names_the_type_and_reason_of_each_object_it_refuses() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let solid = Solid::new(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, 1.0, 0.0),
            Vector3::new(1.0, 1.0, 0.0),
        );
        let handle = app.tabs[i].scene.add_entity(EntityType::Solid(solid));
        app.tabs[i].scene.replace_selection([handle].into_iter().collect());

        succeeds(&mut app, |a| a.run_command_line("EXPLODE"));

        let history = app.command_line.history_plain_text();
        assert!(
            history.contains(
                "Cannot explode Solid: EXPLODE does not break this object into primitives."
            ),
            "{history}"
        );
    }

    /// A TOLERANCE is refused by name, as AutoCAD refuses it, and kept.
    #[test]
    fn explode_refuses_a_tolerance_by_its_type_name() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::Tolerance(codec::entities::Tolerance::new()));
        app.tabs[i]
            .scene
            .replace_selection([handle].into_iter().collect());

        succeeds(&mut app, |a| a.run_command_line("EXPLODE"));

        let history = app.command_line.history_plain_text();
        assert!(history.contains("Cannot explode TOLERANCE"), "{history}");
        assert!(
            app.tabs[i].scene.document.get_entity(handle).is_some(),
            "the tolerance stays"
        );
    }

    /// A TABLE is erased when EXPLODE breaks it up, and its grid comes back as
    /// model-space LINEs (M2-020): the measured AutoCAD 2027 grid of a 2 x 2
    /// Standard table at (50,50), with a merged title row, is eight LINEs. The
    /// zero-length LINE AutoCAD also writes is not reproduced; the codec test
    /// explode.rs `test_explode_table_matches_the_measured_autocad_grid` has why.
    #[test]
    fn explode_breaks_a_table_into_grid_lines_and_erases_it() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let mut table = codec::entities::Table::new(Vector3::new(50.0, 50.0, 0.0), 4, 2);
        for (row, height) in [0.4533, 0.36, 0.36, 0.36].into_iter().enumerate() {
            table.rows[row].height = height;
        }
        for column in &mut table.columns {
            column.width = 2.5;
        }
        table.rows[0].cells[0].merge_width = 2;
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::Table(Box::new(table)));
        app.tabs[i]
            .scene
            .replace_selection([handle].into_iter().collect());

        succeeds(&mut app, |a| a.run_command_line("EXPLODE"));

        let doc = &app.tabs[i].scene.document;
        assert!(doc.get_entity(handle).is_none(), "the table is erased");
        let model = doc
            .block_records
            .get("*Model_Space")
            .map(|record| record.handle);
        let lines = doc
            .entities()
            .filter(|e| Some(e.common().owner_handle) == model)
            .filter(|e| matches!(e, EntityType::Line(_)))
            .count();
        assert_eq!(lines, 8, "the measured AutoCAD 2027 grid is eight LINEs");
    }
}

#[cfg(test)]
mod fillet_chamfer_drawing_tests {
    use crate::app::test_outcome::{refused, succeeds};
    use crate::app::OpenCADStudio;
    use crate::command::StepInput;

    fn prompt(app: &OpenCADStudio) -> String {
        app.tabs[app.active_tab]
            .active_cmd
            .as_ref()
            .map(|command| command.prompt())
            .unwrap_or_default()
    }

    fn last_output(app: &OpenCADStudio) -> String {
        app.command_line
            .history
            .last()
            .map(|entry| entry.text.clone())
            .unwrap_or_default()
    }

    /// FILLETRAD belongs to the drawing: a new drawing starts FILLET at AutoCAD's
    /// 0, the radius typed in FILLET is written to the drawing, SETVAR shows it,
    /// and the next FILLET starts from it.
    #[test]
    fn fillet_radius_is_read_from_and_written_to_the_drawing() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        assert_eq!(app.tabs[i].scene.document.header.fillet_radius, 0.0);

        succeeds(&mut app, |a| a.dispatch_command("FILLET"));
        assert!(prompt(&app).contains("[R=0.0000]"), "{}", prompt(&app));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("R".to_string())));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("3".to_string())));
        assert_eq!(app.tabs[i].scene.document.header.fillet_radius, 3.0);

        succeeds(&mut app, |a| a.dispatch_command("SETVAR FILLETRAD"));
        assert!(
            last_output(&app).contains("FILLETRAD <3>"),
            "{}",
            last_output(&app)
        );

        succeeds(&mut app, |a| a.dispatch_command("FILLET"));
        assert!(prompt(&app).contains("[R=3.0000]"), "{}", prompt(&app));

        refused(&mut app, "SETVAR: FILLETRAD needs a number from 0 up.", |a| a.dispatch_command("SETVAR FILLETRAD -1"));
        assert_eq!(
            app.tabs[i].scene.document.header.fillet_radius, 3.0,
            "a negative radius is refused"
        );
        succeeds(&mut app, |a| a.dispatch_command("SETVAR FILLETRAD 4"));
        assert_eq!(app.tabs[i].scene.document.header.fillet_radius, 4.0);
    }

    /// CHAMFERA and CHAMFERB are the drawing's distances: a CHAMFER distance
    /// entry is written to the drawing and is the next CHAMFER's default.
    #[test]
    fn chamfer_distances_are_read_from_and_written_to_the_drawing() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;

        succeeds(&mut app, |a| a.dispatch_command("CHAMFER"));
        assert!(
            prompt(&app).contains("[D1=0.0000 D2=0.0000]"),
            "{}",
            prompt(&app)
        );
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("D".to_string())));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("2".to_string())));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("5".to_string())));
        let header = &app.tabs[i].scene.document.header;
        assert_eq!(
            (header.chamfer_distance_a, header.chamfer_distance_b),
            (2.0, 5.0)
        );

        succeeds(&mut app, |a| a.dispatch_command("SETVAR CHAMFERA"));
        assert!(
            last_output(&app).contains("CHAMFERA <2>"),
            "{}",
            last_output(&app)
        );
        succeeds(&mut app, |a| a.dispatch_command("SETVAR CHAMFERB"));
        assert!(
            last_output(&app).contains("CHAMFERB <5>"),
            "{}",
            last_output(&app)
        );

        succeeds(&mut app, |a| a.dispatch_command("CHAMFER"));
        assert!(
            prompt(&app).contains("[D1=2.0000 D2=5.0000]"),
            "{}",
            prompt(&app)
        );
    }

    /// The Angle method's length is CHAMFERC and its angle CHAMFERD, both kept
    /// in the drawing and shown by SETVAR; the angle is read as an angle.
    #[test]
    fn chamfer_length_and_angle_are_the_drawings_and_shown_by_setvar() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;

        succeeds(&mut app, |a| a.dispatch_command("CHAMFER"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("A 4 30".to_string())));
        let header = &app.tabs[i].scene.document.header;
        assert_eq!(header.chamfer_length, 4.0);
        assert!(
            (header.chamfer_angle - 30f64.to_radians()).abs() < 1e-12,
            "{}",
            header.chamfer_angle
        );
        assert_eq!(
            header.chamfer_distance_a, 0.0,
            "the distance is not touched by the angle method"
        );

        succeeds(&mut app, |a| a.dispatch_command("SETVAR CHAMFERC"));
        assert!(
            last_output(&app).contains("CHAMFERC <4>"),
            "{}",
            last_output(&app)
        );
        succeeds(&mut app, |a| a.dispatch_command("SETVAR CHAMFERD"));
        assert!(
            last_output(&app).contains("CHAMFERD <30"),
            "{}",
            last_output(&app)
        );
    }
}

#[cfg(test)]
mod dimoverride_block_tests {
    //! DIMOVERRIDE DIMBLK with a block the drawing holds (KN1-044): the override is
    //! stored as the block's handle in the dimension's ACAD DSTYLE record, the
    //! style keeps its arrow, and Clear removes the override.
    use crate::app::test_outcome::succeeds;

    use crate::app::OpenCADStudio;
    use crate::command::StepInput;
    use crate::entities::dim_override as dov;
    use codec::tables::BlockRecord;
    use codec::xdata::XDataValue;
    use codec::{CadDocument, EntityType, Handle};
    use glam::DVec3;

    /// DIMBLK is code 342 in the DSTYLE record.
    const DIMBLK: i16 = 342;

    fn fresh() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    fn dimension_in(document: &CadDocument) -> Handle {
        document
            .entities()
            .find_map(|entity| match entity {
                EntityType::Dimension(_) => Some(entity.common().handle),
                _ => None,
            })
            .expect("the drawing has a dimension")
    }

    /// A horizontal linear dimension from (0,0) to (100,0), drawn through DIMLINEAR.
    fn linear_dimension(app: &mut OpenCADStudio) -> Handle {
        succeeds(app, |a| a.dispatch_command("DIMLINEAR"));
        succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 0.0, 0.0))));
        succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(100.0, 0.0, 0.0))));
        succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(50.0, 20.0, 0.0))));
        dimension_in(&app.tabs[app.active_tab].scene.document)
    }

    /// A block definition named `name` in the drawing's block table, with its handle.
    fn define_block(app: &mut OpenCADStudio, name: &str) -> Handle {
        let i = app.active_tab;
        let handle = app.tabs[i].scene.document.allocate_handle();
        let mut record = BlockRecord::new(name);
        record.handle = handle;
        app.tabs[i]
            .scene
            .document
            .block_records
            .add(record)
            .unwrap();
        handle
    }

    /// Runs DIMOVERRIDE over `dimension` with `answers` typed at its prompts, then
    /// the selection and Enter.
    fn override_dimension(app: &mut OpenCADStudio, dimension: Handle, answers: &[&str]) {
        succeeds(app, |a| a.dispatch_command("DIMOVERRIDE"));
        for answer in answers {
            succeeds(app, |a| a.feed_command(StepInput::Text(answer.to_string())));
        }
        succeeds(app, |a| a.feed_command(StepInput::Enter));
        succeeds(app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
        succeeds(app, |a| a.feed_command(StepInput::Enter));
    }

    fn overrides_of(document: &CadDocument, dimension: Handle) -> Vec<(i16, XDataValue)> {
        let data = document
            .get_entity(dimension)
            .expect("the dimension is in the drawing")
            .common()
            .extended_data
            .clone();
        dov::pairs(&data)
    }

    fn style_dimblk(document: &CadDocument) -> Handle {
        document
            .dim_styles
            .get(&document.header.current_dimstyle_name)
            .expect("the current style")
            .dimblk
    }

    #[test]
    fn dimblk_with_a_block_in_the_drawing_stores_its_handle_on_the_dimension() {
        let mut app = fresh();
        let i = app.active_tab;
        let arrow = define_block(&mut app, "MYARROW");
        let dimension = linear_dimension(&mut app);
        let style_before = style_dimblk(&app.tabs[i].scene.document);

        override_dimension(&mut app, dimension, &["DIMBLK", "MYARROW"]);

        let document = &app.tabs[i].scene.document;
        assert_eq!(
            overrides_of(document, dimension),
            vec![(DIMBLK, XDataValue::Handle(arrow))]
        );
        assert_eq!(
            style_dimblk(document),
            style_before,
            "the style keeps its own arrow"
        );

        // The override is in the saved drawing: a DXF write and read keep it.
        let bytes = codec::DxfWriter::new(document)
            .write_to_vec()
            .expect("write DXF");
        let reread = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
            .expect("open DXF")
            .read()
            .expect("read DXF");
        let saved = dimension_in(&reread);
        assert_eq!(
            overrides_of(&reread, saved),
            vec![(DIMBLK, XDataValue::Handle(arrow))]
        );
    }

    #[test]
    fn clear_removes_a_dimblk_override_from_the_dimension() {
        let mut app = fresh();
        let i = app.active_tab;
        define_block(&mut app, "MYARROW");
        let dimension = linear_dimension(&mut app);
        override_dimension(&mut app, dimension, &["DIMBLK", "MYARROW"]);
        assert_eq!(
            overrides_of(&app.tabs[i].scene.document, dimension).len(),
            1
        );

        // Clear goes straight to the selection, with no Enter at the name prompt.
        succeeds(&mut app, |a| a.dispatch_command("DIMOVERRIDE"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("C".to_string())));
        succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

        assert!(overrides_of(&app.tabs[i].scene.document, dimension).is_empty());
    }

    /// The block records named `_DOT` in the drawing, by handle.
    fn dot_records(document: &CadDocument) -> Vec<Handle> {
        document
            .block_records
            .iter()
            .filter(|record| record.name == "_DOT")
            .map(|record| record.handle)
            .collect()
    }

    /// DIMBLK DOT creates the `_DOT` block record AutoCAD names it by, stores its
    /// handle on the dimension, and reuses that one record for the next dimension
    /// (KN1-044). The style keeps its own arrow, and the saved drawing keeps both.
    #[test]
    fn dimblk_with_a_built_in_arrow_creates_one_dot_record_and_stores_its_handle() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let style_before = style_dimblk(&app.tabs[i].scene.document);
        let first = linear_dimension(&mut app);

        override_dimension(&mut app, first, &["DIMBLK", "DOT"]);

        let document = &app.tabs[i].scene.document;
        let dot = dot_records(document);
        assert_eq!(dot.len(), 1, "one _DOT block record");
        assert_eq!(
            overrides_of(document, first),
            vec![(DIMBLK, XDataValue::Handle(dot[0]))]
        );
        assert_eq!(style_dimblk(document), style_before, "the style keeps its arrow");

        let second = linear_dimension(&mut app);
        override_dimension(&mut app, second, &["DIMBLK", "_dot"]);
        let document = &app.tabs[i].scene.document;
        assert_eq!(dot_records(document), dot, "no second _DOT record");
        assert_eq!(
            overrides_of(document, second),
            vec![(DIMBLK, XDataValue::Handle(dot[0]))]
        );

        let bytes = codec::DxfWriter::new(document)
            .write_to_vec()
            .expect("write DXF");
        let reread = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
            .expect("open DXF")
            .read()
            .expect("read DXF");
        assert_eq!(dot_records(&reread), dot, "the saved drawing keeps the record");
        assert_eq!(
            overrides_of(&reread, second),
            vec![(DIMBLK, XDataValue::Handle(dot[0]))]
        );
    }

    /// An APPLY with no dimension selected changes nothing: no arrow record is made.
    #[test]
    fn dimblk_built_in_arrow_with_no_dimension_selected_creates_no_record() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let _ = linear_dimension(&mut app);
        app.tabs[i].scene.deselect_all();

        succeeds(&mut app, |a| a.dispatch_command("DIMOVERRIDE APPLY DIMBLK DOT"));

        assert!(dot_records(&app.tabs[i].scene.document).is_empty());
    }
}

#[cfg(test)]
mod explode_scale_tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::OpenCADStudio;
    use codec::entities::{Dimension, DimensionLinear, Viewport};
    use codec::tables::DimStyle;
    use codec::types::{Handle, Vector3};
    use codec::{CadDocument, EntityType};
    use glam::DVec3;

    /// Adds the "ANNO" style, annotative with DIMSCALE 0 and DIMASZ 2.5, and makes it
    /// the current dimension style, as a drawing does for new dimensions.
    pub(super) fn add_annotative_style(app: &mut OpenCADStudio) {
        let i = app.active_tab;
        let scene = &mut app.tabs[i].scene;
        let mut style = DimStyle::new("ANNO");
        style.dimscale = 0.0;
        style.dimasz = 2.5;
        style.annotative = true;
        scene.document.dim_styles.add(style).expect("style added");
        scene.document.header.current_dimstyle_name = "ANNO".to_string();
    }

    /// Adds a linear dimension, 10 units long, with DIMSCALE 0 and DIMASZ 2.5, to the
    /// drawing so its arrows take the scale of the view. Its style is annotative;
    /// with `object_marked` the dimension carries AutoCAD's AcadAnnotative marker too.
    pub(super) fn add_annotative_dimscale_zero(app: &mut OpenCADStudio, object_marked: bool) -> Handle {
        add_annotative_style(app);
        let i = app.active_tab;
        let scene = &mut app.tabs[i].scene;
        let mut linear =
            DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        linear.definition_point = Vector3::new(0.0, 5.0, 0.0);
        linear.base.text_middle_point = Vector3::new(5.0, 5.0, 0.0);
        linear.base.style_name = "ANNO".to_string();
        let handle = scene.add_entity(EntityType::Dimension(Dimension::Linear(linear)));
        if object_marked {
            crate::scene::view::dispatch::set_entity_xdata(
                &mut scene.document,
                handle,
                "AcadAnnotative",
                Some(vec![codec::xdata::XDataValue::Integer16(1)]),
            );
        }
        handle
    }

    /// Adds a 1:2 viewport to a new paper layout of the drawing and makes it active,
    /// with the model at 1:1. Returns the viewport's handle.
    fn paper_viewport_at_1_2(app: &mut OpenCADStudio) -> Handle {
        let i = app.active_tab;
        let scene = &mut app.tabs[i].scene;
        scene.document.add_layout("Dimensions").unwrap();
        scene.set_current_layout("Dimensions".into());
        let mut viewport = Viewport::new();
        viewport.id = 2;
        viewport.center = Vector3::new(50.0, 50.0, 0.0);
        viewport.width = 100.0;
        viewport.height = 100.0;
        viewport.view_height = 1000.0;
        viewport.custom_scale = 0.1;
        viewport.view_direction = Vector3::UNIT_Z;
        viewport.status.is_on = true;
        let viewport = scene.add_entity(EntityType::Viewport(viewport));
        scene
            .set_viewport_scale_named_for(viewport, "1:2")
            .expect("viewport takes 1:2");
        scene.active_viewport = Some(viewport);
        viewport
    }

    /// Longest edge of the arrow fills the renderer draws for `handle`. Its wires
    /// carry the entity handle as their name.
    pub(super) fn drawn_arrow_extent(
        wires: &crate::scene::resident::ResidentWires,
        handle: Handle,
    ) -> f64 {
        let name = handle.value().to_string();
        let mut longest = 0.0f64;
        wires.for_each_wire(|wire| {
            if wire.name != name {
                return;
            }
            for triangle in wire.fill_tris.chunks_exact(3) {
                for a in triangle {
                    for b in triangle {
                        let d = (0..3)
                            .map(|k| (f64::from(a[k]) - f64::from(b[k])).powi(2))
                            .sum::<f64>()
                            .sqrt();
                        longest = longest.max(d);
                    }
                }
            }
        });
        longest
    }

    /// Longest edge of the arrowhead SOLIDs EXPLODE wrote into the drawing.
    fn exploded_arrow_extent(document: &CadDocument) -> f64 {
        solid_arrow_extent(document, |_| true)
    }

    /// Longest edge of the arrowhead SOLIDs in the drawing that `keep` accepts. Two
    /// are required: a dimension has two arrows.
    fn solid_arrow_extent(
        document: &CadDocument,
        keep: impl Fn(&codec::entities::Solid) -> bool,
    ) -> f64 {
        let mut longest = 0.0f64;
        let mut arrows = 0;
        for entity in document.entities() {
            let EntityType::Solid(solid) = entity else {
                continue;
            };
            if !keep(solid) {
                continue;
            }
            arrows += 1;
            let corners = [
                &solid.first_corner,
                &solid.second_corner,
                &solid.third_corner,
                &solid.fourth_corner,
            ];
            for a in corners {
                for b in corners {
                    let d =
                        ((a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)).sqrt();
                    longest = longest.max(d);
                }
            }
        }
        assert_eq!(arrows, 2, "both arrows explode to a SOLID each");
        longest
    }

    /// Longest edge of the arrowheads baked into the `*D` block of `dimension`.
    fn baked_arrow_extent(document: &CadDocument, dimension: Handle) -> f64 {
        let block_name = match document.get_entity(dimension) {
            Some(EntityType::Dimension(d)) => d.base().block_name.clone(),
            _ => panic!("the dimension is still there"),
        };
        let owner = document
            .block_records
            .get(&block_name)
            .expect("the dimension has its *D block")
            .handle;
        solid_arrow_extent(document, |solid| solid.common.owner_handle == owner)
    }

    /// A linear dimension of 100 units drawn through DIMLINEAR, so the command commits
    /// it as the drawing does. Returns the new dimension.
    fn draw_linear_dimension(app: &mut OpenCADStudio) -> Handle {
        use crate::app::dim_association_tests::{dimension_handles, new_dimension};
        use crate::command::StepInput;
        let before = dimension_handles(app);
        succeeds(app, |a| a.dispatch_command("DIMLINEAR"));
        succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 0.0, 0.0))));
        succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(100.0, 0.0, 0.0))));
        succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(50.0, 20.0, 0.0))));
        new_dimension(app, &before)
    }

    /// Whether `dimension` is annotative by its own object state: its annotation
    /// context or its AcadAnnotative marker, not its style.
    pub(super) fn is_object_annotative(app: &OpenCADStudio, dimension: Handle) -> bool {
        let document = &app.tabs[app.active_tab].scene.document;
        let entity = document
            .get_entity(dimension)
            .expect("the dimension is there");
        crate::scene::annotative::is_annotative(document, entity)
    }

    /// DIMSCALE 0 takes the 1:2 model annotation scale: EXPLODE breaks the arrows up
    /// at the size the model draws them (KN1-013).
    #[test]
    fn explode_of_dimscale_zero_in_model_space_matches_the_drawn_arrows() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let dimension = add_annotative_dimscale_zero(&mut app, true);
        app.tabs[i]
            .scene
            .set_annotation_scale_named("1:2")
            .expect("1:2 scale");
        app.tabs[i]
            .scene
            .replace_selection([dimension].into_iter().collect());

        let drawn = drawn_arrow_extent(&app.tabs[i].scene.entity_wires(), dimension);
        succeeds(&mut app, |a| a.run_command_line("EXPLODE"));
        let exploded = exploded_arrow_extent(&app.tabs[i].scene.document);

        // The drawing's unit factor is part of the annotation scale (INSUNITS to paper units).
        let unit = app.tabs[i].scene.annotation_scale_unit_factor();
        assert!(
            (drawn * unit / 5.0 - 1.0).abs() < 0.02,
            "DIMASZ 2.5 at 1:2 draws arrows about 5 units long, drew {drawn} at unit factor {unit}"
        );
        assert!(
            (exploded - drawn).abs() < 1e-3 * drawn,
            "exploded arrows {exploded} do not match the drawn {drawn}"
        );
    }

    /// Runs EXPLODE on the dimension inside the 1:2 paper viewport. Returns the arrow
    /// size the viewport draws, the arrow size EXPLODE writes and the drawing's unit
    /// factor.
    fn explode_in_paper_viewport(object_marked: bool) -> (f64, f64, f64) {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let dimension = add_annotative_dimscale_zero(&mut app, object_marked);
        let viewport = paper_viewport_at_1_2(&mut app);
        app.tabs[i]
            .scene
            .replace_selection([dimension].into_iter().collect());

        let drawn = drawn_arrow_extent(
            &app.tabs[i]
                .scene
                .model_wires_for_viewport_arc(viewport, 600.0),
            dimension,
        );
        let unit = app.tabs[i].scene.annotation_scale_unit_factor();
        succeeds(&mut app, |a| a.run_command_line("EXPLODE"));
        let exploded = exploded_arrow_extent(&app.tabs[i].scene.document);
        (drawn, exploded, unit)
    }

    /// Inside a paper viewport at 1:2, with the model at 1:1, EXPLODE breaks the arrows
    /// up at the viewport's scale, the size the viewport draws them (KN1-013).
    #[test]
    fn explode_of_dimscale_zero_in_a_paper_viewport_matches_the_drawn_arrows() {
        let (drawn, exploded, unit) = explode_in_paper_viewport(true);
        assert!(
            (drawn * unit / 5.0 - 1.0).abs() < 0.02,
            "DIMASZ 2.5 at the viewport's 1:2 draws arrows about 5 units long, drew {drawn} at unit factor {unit}"
        );
        assert!(
            (exploded - drawn).abs() < 1e-3 * drawn,
            "exploded arrows {exploded} do not match the drawn {drawn}"
        );
    }

    /// A dimension whose only annotative mark is its style, in a drawing with no
    /// annotative object, is drawn in a paper viewport at the size the renderer
    /// resolves there. EXPLODE breaks it up at that same size.
    #[test]
    fn explode_of_a_style_only_annotative_dimension_follows_the_viewport_draw() {
        let (drawn, exploded, _) = explode_in_paper_viewport(false);
        assert!(drawn > 0.0, "the dimension draws its arrows");
        assert!(
            (exploded - drawn).abs() < 1e-3 * drawn,
            "exploded arrows {exploded} do not match the drawn {drawn}"
        );
    }

    /// Saving bakes a DIMSCALE 0 annotative dimension at the model's annotation scale:
    /// the arrowheads baked into its `*D` block are the size the model draws at 1:2.
    #[test]
    fn bake_of_dimscale_zero_matches_the_arrows_drawn_at_1_2() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let dimension = add_annotative_dimscale_zero(&mut app, true);
        app.tabs[i]
            .scene
            .set_annotation_scale_named("1:2")
            .expect("1:2 scale");

        let drawn = drawn_arrow_extent(&app.tabs[i].scene.entity_wires(), dimension);
        let mut saved = app.tabs[i].scene.document.clone();
        crate::modules::draw::modify::explode::bake_dimension_blocks(&mut saved);
        let baked = baked_arrow_extent(&saved, dimension);

        assert!(
            (baked - drawn).abs() < 1e-3 * drawn,
            "baked arrows {baked} do not match the drawn {drawn}"
        );
    }

    /// A DIMLINEAR drawn with an annotative style is annotative itself: the command
    /// gives it its own context at the current scale. At 1:2 it draws and explodes at
    /// that scale in model space.
    #[test]
    fn a_new_annotative_linear_dimension_is_annotative_and_draws_and_explodes_at_1_2() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        add_annotative_style(&mut app);
        app.tabs[i]
            .scene
            .set_annotation_scale_named("1:2")
            .expect("1:2 scale");
        let dimension = draw_linear_dimension(&mut app);
        assert!(
            is_object_annotative(&app, dimension),
            "a dimension drawn with an annotative style is annotative itself"
        );

        app.tabs[i]
            .scene
            .replace_selection([dimension].into_iter().collect());
        let drawn = drawn_arrow_extent(&app.tabs[i].scene.entity_wires(), dimension);
        let unit = app.tabs[i].scene.annotation_scale_unit_factor();
        succeeds(&mut app, |a| a.run_command_line("EXPLODE"));
        let exploded = exploded_arrow_extent(&app.tabs[i].scene.document);

        assert!(
            (drawn * unit / 5.0 - 1.0).abs() < 0.02,
            "DIMASZ 2.5 at 1:2 draws arrows about 5 units long, drew {drawn}"
        );
        assert!(
            (exploded - drawn).abs() < 1e-3 * drawn,
            "exploded arrows {exploded} do not match the drawn {drawn}"
        );
    }

    /// A DIMLINEAR drawn at 1:1 with an annotative style keeps its own annotative state,
    /// so a 1:2 paper viewport draws and explodes it at 1:2.
    #[test]
    fn a_new_annotative_linear_dimension_draws_and_explodes_at_a_viewport_of_1_2() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        add_annotative_style(&mut app);
        app.tabs[i]
            .scene
            .set_annotation_scale_named("1:1")
            .expect("1:1 scale");
        let dimension = draw_linear_dimension(&mut app);
        assert!(is_object_annotative(&app, dimension));
        let viewport = paper_viewport_at_1_2(&mut app);

        app.tabs[i]
            .scene
            .replace_selection([dimension].into_iter().collect());
        let drawn = drawn_arrow_extent(
            &app.tabs[i]
                .scene
                .model_wires_for_viewport_arc(viewport, 600.0),
            dimension,
        );
        let unit = app.tabs[i].scene.annotation_scale_unit_factor();
        succeeds(&mut app, |a| a.run_command_line("EXPLODE"));
        let exploded = exploded_arrow_extent(&app.tabs[i].scene.document);

        assert!(
            (drawn * unit / 5.0 - 1.0).abs() < 0.02,
            "DIMASZ 2.5 at the viewport's 1:2 draws arrows about 5 units long, drew {drawn}"
        );
        assert!(
            (exploded - drawn).abs() < 1e-3 * drawn,
            "exploded arrows {exploded} do not match the drawn {drawn}"
        );
    }

    /// The arrows of a dimension with no annotative object state, only an annotative
    /// style, are the plain DIMASZ 2.5 at 1:1 in model space, whatever the scale.
    #[test]
    fn a_style_only_annotative_dimension_is_drawn_and_exploded_at_1_1_in_model_space() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let dimension = add_annotative_dimscale_zero(&mut app, false);
        assert!(!is_object_annotative(&app, dimension));
        app.tabs[i]
            .scene
            .set_annotation_scale_named("1:2")
            .expect("1:2 scale");
        app.tabs[i]
            .scene
            .replace_selection([dimension].into_iter().collect());

        let drawn = drawn_arrow_extent(&app.tabs[i].scene.entity_wires(), dimension);
        succeeds(&mut app, |a| a.run_command_line("EXPLODE"));
        let exploded = exploded_arrow_extent(&app.tabs[i].scene.document);

        let plain = 2.5 * (1.0 + 1.0 / 36.0_f64).sqrt();
        assert!(
            (drawn - plain).abs() < 1e-3 * plain,
            "a style-only dimension draws at 1:1: expected {plain}, drew {drawn}"
        );
        assert!(
            (exploded - drawn).abs() < 1e-3 * drawn,
            "exploded arrows {exploded} do not match the drawn {drawn}"
        );
    }

    /// The same style-only dimension in a 1:2 paper viewport is drawn and exploded at
    /// 1:1 as well.
    #[test]
    fn a_style_only_annotative_dimension_is_drawn_and_exploded_at_1_1_in_a_paper_viewport() {
        let (drawn, exploded, _) = explode_in_paper_viewport(false);
        let plain = 2.5 * (1.0 + 1.0 / 36.0_f64).sqrt();
        assert!(
            (drawn - plain).abs() < 1e-3 * plain,
            "a style-only dimension draws at 1:1 in a viewport: expected {plain}, drew {drawn}"
        );
        assert!(
            (exploded - drawn).abs() < 1e-3 * drawn,
            "exploded arrows {exploded} do not match the drawn {drawn}"
        );
    }

    /// Changing the annotation scale drops the `*D` blocks of annotative dimensions, so
    /// the next bake draws their arrows at the new scale.
    #[test]
    fn changing_the_annotation_scale_rebakes_an_annotative_dimension_block() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let dimension = add_annotative_dimscale_zero(&mut app, true);
        app.tabs[i]
            .scene
            .set_annotation_scale_named("1:1")
            .expect("1:1 scale");
        let drawn_1_1 = drawn_arrow_extent(&app.tabs[i].scene.entity_wires(), dimension);
        // The first save bakes the block into the drawing at 1:1.
        crate::modules::draw::modify::explode::bake_dimension_blocks(
            &mut app.tabs[i].scene.document,
        );
        let first = baked_arrow_extent(&app.tabs[i].scene.document, dimension);
        assert!(
            (first - drawn_1_1).abs() < 1e-3 * drawn_1_1,
            "the first bake {first} does not match the drawn {drawn_1_1}"
        );

        app.tabs[i]
            .scene
            .set_annotation_scale_named("1:2")
            .expect("1:2 scale");
        let drawn_1_2 = drawn_arrow_extent(&app.tabs[i].scene.entity_wires(), dimension);
        let mut saved = app.tabs[i].scene.document.clone();
        crate::modules::draw::modify::explode::bake_dimension_blocks(&mut saved);
        let second = baked_arrow_extent(&saved, dimension);

        assert!(
            (drawn_1_2 - 2.0 * drawn_1_1).abs() < 1e-3 * drawn_1_2,
            "1:2 draws twice 1:1: {drawn_1_2} against {drawn_1_1}"
        );
        assert!(
            (second - drawn_1_2).abs() < 1e-3 * drawn_1_2,
            "the bake after the scale change {second} does not match the drawn {drawn_1_2}"
        );
    }
}

/// The Annotative choice and a plugin add follow the per-object rule: an object is
/// annotative by its own state, a style alone does not make it so, and an object created
/// with an annotative style gets its context at the current scale.
#[cfg(test)]
mod annotative_object_state_tests {
    use super::explode_scale_tests::{
        add_annotative_dimscale_zero, drawn_arrow_extent, is_object_annotative,
    };
    use crate::app::plugin_host::HostSession;
    use crate::app::{Message, OpenCADStudio};
    use codec::entities::{Dimension, DimensionLinear};
    use codec::types::{Handle, Vector3};
    use codec::EntityType;

    /// Arrow size the model draws for `dimension` in the active tab.
    fn drawn_size(app: &mut OpenCADStudio, dimension: Handle) -> f64 {
        let i = app.active_tab;
        let wires = app.tabs[i].scene.entity_wires();
        drawn_arrow_extent(&wires, dimension)
    }

    /// Selects `dimension` and sends the Annotative list's Yes or No, as the properties
    /// panel does.
    fn choose_annotative(app: &mut OpenCADStudio, dimension: Handle, value: &str) {
        let i = app.active_tab;
        app.tabs[i].scene.replace_selection_exact(&[dimension]);
        app.refresh_properties();
        let _ = app.update(Message::PropGeomChoiceChanged {
            field: "annotative",
            value: value.to_string(),
        });
    }

    /// A drawing at 1:2 holding one style-only annotative dimension (no object state).
    fn drawing_at_1_2() -> (OpenCADStudio, Handle) {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let dimension = add_annotative_dimscale_zero(&mut app, false);
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .set_annotation_scale_named("1:2")
            .expect("1:2 scale");
        (app, dimension)
    }

    /// A 10-unit linear dimension in `style`, built the way a plugin builds one.
    fn plugin_dimension(style: &str) -> EntityType {
        let mut linear =
            DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        linear.definition_point = Vector3::new(0.0, 5.0, 0.0);
        linear.base.text_middle_point = Vector3::new(5.0, 5.0, 0.0);
        linear.base.style_name = style.to_string();
        EntityType::Dimension(Dimension::Linear(linear))
    }

    /// A 10-unit linear dimension in ANNO (the style `drawing_at_1_2` made), with the
    /// AcadAnnotative marker when `object_marked`.
    fn add_anno_dimension(app: &mut OpenCADStudio, object_marked: bool) -> Handle {
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(plugin_dimension("ANNO"));
        if object_marked {
            crate::scene::view::dispatch::set_entity_xdata(
                &mut app.tabs[i].scene.document,
                handle,
                "AcadAnnotative",
                Some(vec![codec::xdata::XDataValue::Integer16(1)]),
            );
        }
        handle
    }

    /// The arrow size ratio of 1:2 to 1:1 in this drawing: the annotation scale multiplier
    /// is 2 over the drawing's unit factor.
    fn ratio_at_1_2(app: &OpenCADStudio) -> f64 {
        2.0 / app.tabs[app.active_tab].scene.annotation_scale_unit_factor()
    }

    /// Yes on a style-only dimension gives it its context at 1:2, so the model draws it at
    /// the 1:2 multiplier instead of leaving it at 1:1.
    #[test]
    fn yes_gives_a_style_only_dimension_its_context_at_the_current_scale() {
        let (mut app, dimension) = drawing_at_1_2();
        let style_only = drawn_size(&mut app, dimension);
        assert!(
            !is_object_annotative(&app, dimension),
            "a style alone does not make the object annotative"
        );

        choose_annotative(&mut app, dimension, "Yes");

        assert!(
            is_object_annotative(&app, dimension),
            "Yes makes the object annotative"
        );
        // The wires are f32 at model coordinates near 10, so a 0.005 arrow carries about
        // 2e-4 relative quantization; 1e-3 still rejects any wrong scale factor.
        let drawn = drawn_size(&mut app, dimension);
        let ratio = ratio_at_1_2(&app);
        assert!(
            (drawn / style_only - ratio).abs() < 1e-3 * ratio,
            "at 1:2 the arrows are {ratio} times the 1:1 size, drew {drawn} against {style_only}"
        );
    }

    /// No removes the object's context and AcadAnnotative marker, and the object draws at
    /// 1:1 again. No on a style-only dimension changes nothing; it stays at 1:1.
    #[test]
    fn no_removes_the_object_state_and_leaves_a_style_only_dimension_alone() {
        let (mut app, plain) = drawing_at_1_2();
        let i = app.active_tab;
        let plain_size = drawn_size(&mut app, plain);
        let marked = add_anno_dimension(&mut app, true);
        assert!(is_object_annotative(&app, marked));

        choose_annotative(&mut app, marked, "No");

        assert!(
            !is_object_annotative(&app, marked),
            "No clears the object's state"
        );
        let marked_entity = app.tabs[i]
            .scene
            .document
            .get_entity(marked)
            .expect("the dimension is there");
        assert!(
            marked_entity
                .common()
                .extended_data
                .get_record("AcadAnnotative")
                .is_none(),
            "No removes the AcadAnnotative marker"
        );
        assert!(
            (drawn_size(&mut app, marked) - plain_size).abs() < 1e-9,
            "the dimension draws at 1:1 once its state is removed"
        );

        choose_annotative(&mut app, plain, "No");

        assert!(
            !is_object_annotative(&app, plain),
            "No on a style-only dimension does not make it annotative"
        );
        assert!(
            (drawn_size(&mut app, plain) - plain_size).abs() < 1e-9,
            "a style-only dimension stays at 1:1"
        );
    }

    /// Each Yes or No is one undo step: one undo restores the state before it, and one
    /// redo applies it again.
    #[test]
    fn each_annotative_choice_is_one_undo_step() {
        let (mut app, dimension) = drawing_at_1_2();
        let style_only = drawn_size(&mut app, dimension);

        choose_annotative(&mut app, dimension, "Yes");
        let on = drawn_size(&mut app, dimension);
        app.undo_steps(1);
        assert!(
            !is_object_annotative(&app, dimension),
            "one undo removes the object's context"
        );
        assert!((drawn_size(&mut app, dimension) - style_only).abs() < 1e-9);
        app.redo_steps(1);
        assert!(
            is_object_annotative(&app, dimension),
            "one redo restores the object's context"
        );
        assert!((drawn_size(&mut app, dimension) - on).abs() < 1e-9);

        choose_annotative(&mut app, dimension, "No");
        assert!(!is_object_annotative(&app, dimension));
        app.undo_steps(1);
        assert!(
            is_object_annotative(&app, dimension),
            "one undo restores the state No removed"
        );
        assert!((drawn_size(&mut app, dimension) - on).abs() < 1e-9);
    }

    /// A dimension added through the plugin host gets the context a command commit gives an
    /// annotative style, and draws at 1:2. A plain style gets none. The batch add follows the
    /// same rule.
    #[test]
    fn a_plugin_added_annotative_dimension_draws_at_1_2() {
        let (mut app, style_only) = drawing_at_1_2();
        let i = app.active_tab;
        let reference = drawn_size(&mut app, style_only);

        let added = HostSession::new(&mut app, i).add_entity(plugin_dimension("ANNO"));
        assert!(
            is_object_annotative(&app, added),
            "the plugin-added dimension has its context"
        );
        let drawn = drawn_size(&mut app, added);
        let ratio = ratio_at_1_2(&app);
        assert!(
            (drawn / reference - ratio).abs() < 1e-3 * ratio,
            "the plugin-added dimension draws at 1:2, drew {drawn} against 1:1 {reference}"
        );

        let plain = HostSession::new(&mut app, i).add_entity(plugin_dimension("Standard"));
        assert!(
            !is_object_annotative(&app, plain),
            "a dimension with a plain style gets no context"
        );

        let batch = HostSession::new(&mut app, i).add_entities(vec![plugin_dimension("ANNO")]);
        assert!(
            is_object_annotative(&app, batch[0]),
            "the batch-added dimension has its context"
        );
    }
}
