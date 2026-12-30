//! AUDIT at the command line. AutoCAD asks whether to fix what it finds, then
//! prints its sections and its summary. The checks themselves are in `checks`:
//! header values, table records and their names and handles, owner handles,
//! dictionary entries, duplicate handles, block markers, undefined layers,
//! block references to undefined blocks and non-finite coordinates (Q1-010).
//! Each finding is printed on its section's line. With Fix Yes every finding that
//! has a safe repair is repaired, all of them as one undo step for the run, and
//! the summary counts them as fixed. Findings without a safe repair are reported
//! and left as they are, with "not repaired" on the line.

mod checks;

use super::*;
use crate::command::{CadCommand, CmdResult, InputKind};
use checks::{Finding, Repair, Section};
use codec::Handle;
use glam::DVec3;

const AUDIT_PROMPT: &str = "Fix any errors detected? [Yes/No] <N>:";

/// The AUDIT answer prompt: Yes repairs what is found, No (the default) only reports.
pub(super) struct AuditCommand;

impl CadCommand for AuditCommand {
    fn name(&self) -> &'static str {
        "AUDIT"
    }

    fn prompt(&self) -> String {
        AUDIT_PROMPT.to_string()
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn input_kind(&self) -> InputKind {
        InputKind::SingleToken
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let word = text.trim().to_ascii_uppercase();
        let dispatch = match word.as_str() {
            "" | "N" | "NO" => "AUDIT NO",
            "Y" | "YES" => "AUDIT YES",
            // AutoCAD answers any other word with this, and asks again.
            _ => return Some(CmdResult::ReportError("Yes or No, please.".to_string())),
        };
        Some(CmdResult::Dispatch(dispatch.to_string()))
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    /// Enter takes the default: report only.
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Dispatch("AUDIT NO".to_string())
    }
}

impl OpenCADStudio {
    /// Typed AUDIT: ask whether to fix what it finds.
    pub(super) fn start_audit_prompt(&mut self, i: usize) -> Task<Message> {
        let command = AuditCommand;
        self.command_line.push_info(&command.prompt());
        self.tabs[i].active_cmd = Some(Box::new(command));
        Task::none()
    }

    /// `AUDIT <answer>`: the inline form the prompt dispatches to.
    pub(super) fn audit_inline(&mut self, i: usize, answer: &str) -> Task<Message> {
        let fix =
            answer.trim().eq_ignore_ascii_case("YES") || answer.trim().eq_ignore_ascii_case("Y");
        self.run_audit(i, fix);
        Task::none()
    }

    /// Checks the drawing and prints AutoCAD's sections and summary. With `fix`,
    /// repairs each finding that has a safe repair; nothing changes otherwise.
    pub(in crate::app) fn run_audit(&mut self, i: usize, fix: bool) {
        let (total, blocks, findings) = {
            let doc = &self.tabs[i].scene.document;
            // The paper space block is not counted: AutoCAD's summary for a plain
            // drawing names one block (model space).
            let blocks = doc
                .block_records
                .iter()
                .filter(|block| !block.name.starts_with("*Paper_Space"))
                .count();
            (doc.entities().count(), blocks, checks::run(doc))
        };

        let mut tally = Tally::default();
        let mut touched: Vec<Handle> = Vec::new();
        // A whole AUDIT run is one undo step, as in AutoCAD: it is opened before the
        // first repair and dropped again if nothing was repaired.
        let repairing = fix && findings.iter().any(|finding| finding.repair.is_some());
        if repairing {
            self.push_undo_snapshot(i, "AUDIT");
        }

        self.command_line.push_output("Auditing Header");
        self.audit_section(i, &findings, Section::Header, fix, &mut tally, &mut touched);
        self.command_line.push_output("Auditing Tables");
        self.audit_section(i, &findings, Section::Tables, fix, &mut tally, &mut touched);
        self.command_line.push_output("Auditing Entities Pass 1");
        self.audit_section(
            i,
            &findings,
            Section::EntitiesPass1,
            fix,
            &mut tally,
            &mut touched,
        );
        self.command_line
            .push_output(&format!("Pass 1 {total:>3}     objects audited"));
        self.command_line.push_output("Auditing Entities Pass 2");
        self.audit_section(
            i,
            &findings,
            Section::EntitiesPass2,
            fix,
            &mut tally,
            &mut touched,
        );
        self.command_line
            .push_output(&format!("Pass 2 {total:>3}     objects audited"));
        self.command_line.push_output("Auditing Blocks");
        self.audit_section(i, &findings, Section::Blocks, fix, &mut tally, &mut touched);
        self.command_line
            .push_output(&format!(" {blocks:<8}Blocks audited"));
        self.command_line.push_output("Auditing AcDsRecords");
        // Each line names exactly what was checked, so a clean total says only that.
        self.command_line.push_output(
            "Checks run: undefined layers, block references to undefined blocks, non-finite coordinates, header values, table records and names, handles, owners, dictionary entries, block markers.",
        );
        self.command_line.push_output("Not checked: AcDsRecords.");

        if repairing && tally.fixed == 0 {
            self.cancel_pending_undo(i);
        }
        if tally.fixed > 0 {
            self.tabs[i].dirty = true;
            self.invalidate_property_targets(i, &touched);
            self.refresh_properties();
        }
        self.command_line.push_output(&format!(
            "Total errors found {} fixed {}",
            tally.errors, tally.fixed
        ));
        self.command_line
            .push_output(&format!("Erased {} objects", tally.erased));
    }

    /// Prints the findings of one section in the order they were found. With `fix`,
    /// each finding's repair is applied inside the run's undo step, and the line
    /// says whether it was repaired.
    fn audit_section(
        &mut self,
        i: usize,
        findings: &[Finding],
        section: Section,
        fix: bool,
        tally: &mut Tally,
        touched: &mut Vec<Handle>,
    ) {
        for finding in findings.iter().filter(|finding| finding.section == section) {
            tally.errors += 1;
            if !fix {
                self.command_line.push_output(&finding.problem);
                continue;
            }
            let applied = match &finding.repair {
                Some(repair) => self.apply_audit_repair(i, repair, tally, touched),
                None => false,
            };
            if applied {
                tally.fixed += 1;
                self.command_line
                    .push_output(&format!("{} (repaired)", finding.problem));
            } else {
                self.command_line
                    .push_output(&format!("{} (not repaired)", finding.problem));
            }
        }
    }

    /// Applies one repair to the drawing. Layer and INSERT repairs go through the
    /// scene, which owns the entities; the others change the document directly.
    fn apply_audit_repair(
        &mut self,
        i: usize,
        repair: &Repair,
        tally: &mut Tally,
        touched: &mut Vec<Handle>,
    ) -> bool {
        match repair {
            Repair::EntityToLayerZero(handle) => {
                let Some(entity) = self.tabs[i].scene.document.get_entity_mut(*handle) else {
                    return false;
                };
                entity.common_mut().layer = "0".to_string();
                touched.push(*handle);
                true
            }
            Repair::EraseInsert(handle) => {
                if self.tabs[i].scene.document.get_entity(*handle).is_none() {
                    return false;
                }
                self.tabs[i].scene.erase_entities(&[*handle]);
                tally.erased += 1;
                true
            }
            other => checks::apply(&mut self.tabs[i].scene.document, other),
        }
    }
}

/// The summary's counts: errors found, repairs made, and objects erased.
#[derive(Default)]
struct Tally {
    errors: usize,
    fixed: usize,
    erased: usize,
}

#[cfg(test)]
mod tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::OpenCADStudio;
    use crate::command::StepInput;
    use codec::entities::Line;
    use codec::tables::TableEntry;
    use codec::types::Vector3;
    use codec::{EntityType, Handle};

    /// A line with a NaN coordinate is counted as an error, reported and left in
    /// place: AUDIT Fix does not invent a coordinate for it (Q1-010).
    #[test]
    fn a_non_finite_coordinate_is_counted_reported_and_left_unchanged() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let line = Line::from_points(
            Vector3::new(f64::NAN, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
        );
        let handle = app.tabs[i].scene.add_entity(EntityType::Line(line));

        succeeds(&mut app, |a| a.run_command_line("AUDIT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("YES".to_string())));
        let text = app.command_line.history_plain_text();
        assert!(text.contains("Total errors found 1 fixed 0"), "{text}");
        assert!(
            text.contains("not repaired"),
            "the non-finite object is named: {text}"
        );
        assert!(
            app.tabs[i].scene.document.get_entity(handle).is_some(),
            "the object stays in the drawing"
        );
    }

    /// Starts AUDIT on a new drawing and answers it; returns only the output of
    /// that run, from its first section line on.
    fn audit(app: &mut OpenCADStudio, answer: &str) -> String {
        let before = app.command_line.history_plain_text().len();
        succeeds(app, |a| a.run_command_line("AUDIT"));
        succeeds(app, |a| a.feed_command(StepInput::Text(answer.to_string())));
        let text = app.command_line.history_plain_text();
        text[before..].to_string()
    }

    fn fresh_drawing() -> (OpenCADStudio, usize) {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        (app, i)
    }

    /// The summary says what is checked and what is not, so a clean total says only
    /// that the named checks passed (Q1-010).
    #[test]
    fn the_summary_names_the_checks_it_ran_and_what_is_not_checked() {
        let (mut app, _) = fresh_drawing();
        let text = audit(&mut app, "NO");
        assert!(text.contains("Checks run: undefined layers"), "{text}");
        assert!(text.contains("Not checked: AcDsRecords."), "{text}");
        assert!(text.contains("Auditing Header"), "{text}");
    }

    /// A clean drawing prints AUDIT's sections in AutoCAD's order, with TYREX's counts.
    #[test]
    fn a_clean_drawing_prints_the_measured_sections_in_order() {
        let (mut app, i) = fresh_drawing();
        for x in [0.0, 5.0] {
            app.tabs[i]
                .scene
                .add_entity(EntityType::Line(Line::from_points(
                    Vector3::new(x, 0.0, 0.0),
                    Vector3::new(x + 1.0, 0.0, 0.0),
                )));
        }
        let text = audit(&mut app, "NO");
        let expected = [
            "Auditing Header",
            "Auditing Tables",
            "Auditing Entities Pass 1",
            "Pass 1   2     objects audited",
            "Auditing Entities Pass 2",
            "Pass 2   2     objects audited",
            "Auditing Blocks",
            " 1       Blocks audited",
            "Auditing AcDsRecords",
            "Total errors found 0 fixed 0",
            "Erased 0 objects",
        ];
        let mut at = 0;
        for line in expected {
            let found = text[at..]
                .find(line)
                .unwrap_or_else(|| panic!("{line} missing, in order: {text}"));
            at += found + line.len();
        }
    }

    /// A non-finite header value is found, and Fix Yes resets it to its default as one undo step.
    #[test]
    fn a_damaged_header_value_is_reset_to_its_default_with_yes() {
        let (mut app, i) = fresh_drawing();
        app.tabs[i].scene.document.header.linetype_scale = f64::NAN;
        let text = audit(&mut app, "NO");
        assert!(
            text.contains("Header variable linetype_scale is NaN, which is not a finite number."),
            "{text}"
        );
        assert!(text.contains("Total errors found 1 fixed 0"), "{text}");
        assert!(
            app.tabs[i].scene.document.header.linetype_scale.is_nan(),
            "No changed the header"
        );

        let text = audit(&mut app, "YES");
        assert!(text.contains("(repaired)"), "{text}");
        assert!(text.contains("Total errors found 1 fixed 1"), "{text}");
        assert_eq!(app.tabs[i].scene.document.header.linetype_scale, 1.0);
        app.undo_steps(1);
        assert!(
            app.tabs[i].scene.document.header.linetype_scale.is_nan(),
            "the repair is one undo step"
        );
    }

    /// A layer record with no handle is found, and Fix Yes gives it one.
    #[test]
    fn a_table_record_without_a_handle_gets_one_with_yes() {
        let (mut app, i) = fresh_drawing();
        app.tabs[i]
            .scene
            .document
            .layers
            .get_mut("0")
            .expect("layer 0")
            .set_handle(Handle::NULL);
        let text = audit(&mut app, "NO");
        assert!(text.contains("Layer 0 has no handle."), "{text}");
        let text = audit(&mut app, "YES");
        assert!(text.contains("Total errors found 1 fixed 1"), "{text}");
        assert!(!app.tabs[i]
            .scene
            .document
            .layers
            .get("0")
            .expect("layer 0")
            .handle()
            .is_null());
    }

    /// A table record stored under another key than its own name cannot be found by
    /// name; Fix Yes re-keys it.
    #[test]
    fn a_table_record_that_cannot_be_found_by_name_is_rekeyed_with_yes() {
        let (mut app, i) = fresh_drawing();
        let doc = &mut app.tabs[i].scene.document;
        let mut walls = codec::tables::Layer::new("WALLS");
        walls.set_handle(doc.allocate_handle());
        doc.layers.add(walls).expect("layer");
        doc.layers.get_mut("WALLS").expect("layer").name = "DOORS".to_string();
        let text = audit(&mut app, "NO");
        assert!(
            text.contains("Layer table: 1 record(s) cannot be found by their own name."),
            "{text}"
        );
        let text = audit(&mut app, "YES");
        assert!(text.contains("Total errors found 1 fixed 1"), "{text}");
        assert!(app.tabs[i].scene.document.layers.get("DOORS").is_some());
    }

    /// An owner that is not in the drawing is reported; it has no safe repair, so Fix Yes leaves it.
    #[test]
    fn an_owner_outside_the_drawing_is_reported_and_left_unchanged() {
        let (mut app, i) = fresh_drawing();
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::new(0.0, 0.0, 0.0),
                Vector3::new(1.0, 0.0, 0.0),
            )));
        app.tabs[i]
            .scene
            .document
            .get_entity_mut(handle)
            .expect("line")
            .common_mut()
            .owner_handle = Handle::from(0xDEADu64);
        let text = audit(&mut app, "YES");
        assert!(
            text.contains(
                "has owner DEAD, which is not a block record, object or entity in the drawing."
            ),
            "{text}"
        );
        assert!(text.contains("Total errors found 1 fixed 0"), "{text}");
        let owner = app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .expect("line")
            .common()
            .owner_handle;
        assert_eq!(
            owner,
            Handle::from(0xDEADu64),
            "No repair for an owner: it is left as it is"
        );
    }

    /// A dictionary entry that names nothing in the drawing is removed by Fix Yes.
    #[test]
    fn a_dictionary_entry_that_names_nothing_is_removed_with_yes() {
        let (mut app, i) = fresh_drawing();
        let doc = &mut app.tabs[i].scene.document;
        let mut dictionary = codec::objects::Dictionary::new();
        let dict_handle = doc.allocate_handle();
        dictionary.handle = dict_handle;
        dictionary
            .entries
            .push(("STALE".to_string(), Handle::from(0xBEEFu64)));
        doc.objects.insert(
            dict_handle,
            codec::objects::ObjectType::Dictionary(dictionary),
        );
        let text = audit(&mut app, "NO");
        assert!(
            text.contains("entry 'STALE' points to BEEF, which is not in the drawing."),
            "{text}"
        );
        let text = audit(&mut app, "YES");
        assert!(text.contains("Total errors found 1 fixed 1"), "{text}");
        match app.tabs[i].scene.document.objects.get(&dict_handle) {
            Some(codec::objects::ObjectType::Dictionary(d)) => {
                assert!(d.entries.is_empty(), "the dangling entry is removed")
            }
            other => panic!("the dictionary is still in the drawing: {other:?}"),
        }
    }

    /// Two things holding one handle is reported; which one is right is not known, so nothing changes.
    #[test]
    fn a_handle_held_by_two_objects_is_reported_and_left_unchanged() {
        let (mut app, i) = fresh_drawing();
        let line = || {
            EntityType::Line(Line::from_points(
                Vector3::new(0.0, 0.0, 0.0),
                Vector3::new(1.0, 0.0, 0.0),
            ))
        };
        let first = app.tabs[i].scene.add_entity(line());
        let second = app.tabs[i].scene.add_entity(line());
        app.tabs[i]
            .scene
            .document
            .get_entity_mut(second)
            .expect("line")
            .common_mut()
            .handle = first;
        let text = audit(&mut app, "YES");
        assert!(
            text.contains(&format!(
                "Handle {:X} is used by more than one object (entity, entity).",
                first.value()
            )),
            "{text}"
        );
        assert!(text.contains("Total errors found 1 fixed 0"), "{text}");
    }

    /// A block record with no ENDBLK marker is found, and Fix Yes gives it one.
    #[test]
    fn a_block_record_without_its_end_marker_gets_one_with_yes() {
        let (mut app, i) = fresh_drawing();
        app.tabs[i]
            .scene
            .document
            .block_records
            .get_mut("*Model_Space")
            .expect("model space")
            .block_end_handle = Handle::NULL;
        let text = audit(&mut app, "NO");
        assert!(
            text.contains("Block *Model_Space has no ENDBLK marker handle."),
            "{text}"
        );
        let text = audit(&mut app, "YES");
        assert!(text.contains("Total errors found 1 fixed 1"), "{text}");
        let end = app.tabs[i]
            .scene
            .document
            .block_records
            .get("*Model_Space")
            .expect("model space")
            .block_end_handle;
        assert!(!end.is_null());
    }

    /// AUDIT Yes is one command, so its repairs are one undo step: one UNDO restores
    /// every one of them (round 2).
    #[test]
    fn one_undo_restores_every_repair_of_one_audit_run() {
        let (mut app, i) = fresh_drawing();
        let line = app.tabs[i]
            .scene
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::new(0.0, 0.0, 0.0),
                Vector3::new(10.0, 0.0, 0.0),
            )));
        app.tabs[i]
            .scene
            .document
            .get_entity_mut(line)
            .expect("line")
            .common_mut()
            .layer = "GHOST".to_string();
        let insert =
            app.tabs[i]
                .scene
                .add_entity(EntityType::Insert(codec::entities::Insert::new(
                    "NO_SUCH_BLOCK",
                    Vector3::new(0.0, 0.0, 0.0),
                )));
        app.tabs[i].scene.document.header.linetype_scale = f64::NAN;
        app.tabs[i]
            .scene
            .document
            .layers
            .get_mut("0")
            .expect("layer 0")
            .set_handle(Handle::NULL);
        let steps_before = app.tabs[i].history.undo_stack.len();

        let text = audit(&mut app, "YES");
        assert!(text.contains("Total errors found 4 fixed 4"), "{text}");
        app.finish_pending_history(i);
        assert_eq!(
            app.tabs[i].history.undo_stack.len(),
            steps_before + 1,
            "one step for the run"
        );

        app.undo_steps(1);
        assert_eq!(
            app.tabs[i]
                .scene
                .document
                .get_entity(line)
                .expect("line")
                .common()
                .layer,
            "GHOST",
            "the layer repair is undone"
        );
        assert!(
            app.tabs[i].scene.document.get_entity(insert).is_some(),
            "the erase is undone"
        );
        assert!(
            app.tabs[i].scene.document.header.linetype_scale.is_nan(),
            "the header repair is undone"
        );
        assert!(
            app.tabs[i]
                .scene
                .document
                .layers
                .get("0")
                .expect("layer 0")
                .handle()
                .is_null(),
            "the table repair is undone"
        );
    }
}
