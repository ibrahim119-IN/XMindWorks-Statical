//! T6-G: groups at AutoCAD parity. GROUP, -GROUP, GROUPEDIT, UNGROUP, the
//! PICKSTYLE group selection, the group selection toggle, and the persistent
//! reactors a group keeps on its members. Every test drives the app through its
//! command line (`run_command_line`, `feed_command`) and the real selection
//! keywords (ALL, LAST), never through re-implemented group logic.
//!
//! The prompts and messages are AutoCAD 2027's, captured headless
//! (plan/autocad/logs/t6g-group-probe*.log), except where a test names a
//! message TYREX chose itself (the duplicate-name refusal).

use codec::entities::Line;
use crate::app::test_outcome::{refused, succeeds};
use codec::types::Vector3;
use codec::{EntityType, Handle};

use crate::app::{Message, OpenCADStudio};
use crate::command::StepInput;

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app
}

fn add_line(app: &mut OpenCADStudio, from: (f64, f64), to: (f64, f64)) -> Handle {
    let i = app.active_tab;
    let line = Line::from_points(
        Vector3::new(from.0, from.1, 0.0),
        Vector3::new(to.0, to.1, 0.0),
    );
    app.tabs[i].scene.add_entity(EntityType::Line(line))
}

/// Four horizontal lines at y = 0, 10, 20, 30, handles `a`, `b`, `c`, `d`.
fn four_lines(app: &mut OpenCADStudio) -> [Handle; 4] {
    [
        add_line(app, (0.0, 0.0), (100.0, 0.0)),
        add_line(app, (0.0, 10.0), (100.0, 10.0)),
        add_line(app, (0.0, 20.0), (100.0, 20.0)),
        add_line(app, (0.0, 30.0), (100.0, 30.0)),
    ]
}

fn messages(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

fn prompt(app: &OpenCADStudio) -> String {
    let i = app.active_tab;
    app.tabs[i]
        .active_cmd
        .as_ref()
        .map(|cmd| cmd.prompt())
        .unwrap_or_default()
}

fn active(app: &OpenCADStudio) -> bool {
    let i = app.active_tab;
    app.tabs[i].active_cmd.is_some()
}

fn type_text(app: &mut OpenCADStudio, tokens: &[&str]) {
    for token in tokens {
        succeeds(app, |a| a.feed_command(StepInput::Text((*token).to_string())));
    }
}

/// A typed token the prompt refuses with `message`.
fn refuse_text(app: &mut OpenCADStudio, token: &str, message: &str) {
    refused(app, message, |a| a.feed_command(StepInput::Text(token.to_string())));
}

/// Types one line into the command line and submits it, as the window does.
fn submit(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_string()));
    let _ = app.update(Message::CommandSubmit);
}

fn enter(app: &mut OpenCADStudio) {
    succeeds(app, |a| a.feed_command(StepInput::Enter));
}

/// A completed selection action (window, crossing or pick) at a Select objects prompt.
fn select_objects(app: &mut OpenCADStudio, handles: &[Handle]) {
    succeeds(app, |a| a.feed_command(StepInput::SelectionComplete(handles.to_vec())));
}

/// One named group's state as the drawing holds it.
#[derive(Debug, PartialEq)]
struct GroupState {
    name: String,
    unnamed: bool,
    description: String,
    selectable: bool,
    members: Vec<Handle>,
}

fn groups(app: &OpenCADStudio) -> Vec<GroupState> {
    let i = app.active_tab;
    let mut found: Vec<GroupState> = app.tabs[i]
        .scene
        .groups()
        .map(|g| GroupState {
            name: g.name.clone(),
            unnamed: g.unnamed,
            description: g.description.clone(),
            selectable: g.selectable,
            members: g.entities.clone(),
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

fn group_handle(app: &OpenCADStudio, name: &str) -> Option<Handle> {
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .groups()
        .find(|g| g.name == name)
        .map(|g| g.handle)
}

/// The group handles an entity lists as persistent reactors.
fn reactors(app: &OpenCADStudio, handle: Handle) -> Vec<Handle> {
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .get_entity(handle)
        .map(|e| e.common().reactors.clone())
        .unwrap_or_default()
}

fn undo_len(app: &OpenCADStudio) -> usize {
    let i = app.active_tab;
    app.tabs[i].history.undo_stack.len()
}

fn pick_style(app: &OpenCADStudio) -> i16 {
    let i = app.active_tab;
    app.tabs[i].scene.document.header.pick_style
}

/// Group names in the group dictionary, as the file keys them.
fn dictionary_keys(app: &OpenCADStudio) -> Vec<String> {
    let i = app.active_tab;
    let doc = &app.tabs[i].scene.document;
    match doc.objects.get(&doc.header.acad_group_dict_handle) {
        Some(codec::objects::ObjectType::Dictionary(dict)) => {
            let mut keys: Vec<String> = dict.entries.iter().map(|(k, _)| k.clone()).collect();
            keys.sort();
            keys
        }
        _ => Vec::new(),
    }
}

/// `-GROUP Create MYG`, its description left blank, every line selected with ALL.
fn create_named_group_of_all(app: &mut OpenCADStudio, name: &str) {
    succeeds(app, |a| a.run_command_line("-GROUP"));
    type_text(app, &["C", name, ""]);
    type_text(app, &["ALL"]);
    enter(app);
}

// ---- GROUP (AutoCAD 2027 GUI form) ----------------------------------------

#[test]
fn group_with_objects_selected_asks_select_or_name_and_enter_makes_an_unnamed_group() {
    let mut app = fresh_app();
    let [a, b, c, _] = four_lines(&mut app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a, b, c]);
    let undo_before = undo_len(&app);

    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    assert_eq!(prompt(&app), "GROUP  Select objects or [Name/Description]:");
    enter(&mut app);

    assert_eq!(
        groups(&app),
        vec![GroupState {
            name: "*A1".to_string(),
            unnamed: true,
            description: String::new(),
            selectable: true,
            members: vec![a, b, c],
        }],
        "an unnamed group gets the first free *A name"
    );
    let gh = group_handle(&app, "*A1").expect("group");
    for member in [a, b, c] {
        assert!(
            reactors(&app, member).contains(&gh),
            "member keeps the group as a reactor"
        );
    }
    assert_eq!(
        undo_len(&app),
        undo_before + 1,
        "one undo step for the group"
    );
}

#[test]
fn group_name_and_description_options_name_the_next_group() {
    let mut app = fresh_app();
    let [a, b, c, _] = four_lines(&mut app);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    type_text(&mut app, &["N"]);
    assert_eq!(prompt(&app), "GROUP  Enter a group name or [?]:");
    type_text(&mut app, &["MYG"]);
    assert_eq!(prompt(&app), "GROUP  Select objects or [Name/Description]:");
    type_text(&mut app, &["D"]);
    assert_eq!(prompt(&app), "GROUP  Enter a group description:");
    type_text(&mut app, &["two lines"]);
    type_text(&mut app, &["ALL"]);
    let _ = (a, b, c);
    enter(&mut app);

    let found = groups(&app);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "MYG");
    assert!(!found[0].unnamed);
    assert_eq!(found[0].description, "two lines");
    assert_eq!(found[0].members.len(), 4, "ALL takes every line");
}

#[test]
fn group_name_already_in_use_is_refused_and_asks_again() {
    let mut app = fresh_app();
    let [a, b, _, _] = four_lines(&mut app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    type_text(&mut app, &["N", "MYG"]);
    enter(&mut app);
    assert_eq!(groups(&app).len(), 1, "the first group exists");

    let undo_before = undo_len(&app);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    submit(&mut app, "N");
    submit(&mut app, "MYG");
    assert!(
        messages(&app).contains("Group MYG already exists."),
        "{}",
        messages(&app)
    );
    assert!(
        !messages(&app).contains("already in use"),
        "AutoCAD's wording only: {}",
        messages(&app)
    );
    assert_eq!(
        prompt(&app),
        "GROUP  Enter a group name or [?]:",
        "stays in the command at the name prompt"
    );
    assert!(
        app.command_line.input.is_empty(),
        "the rejected text is not kept in the line: {:?}",
        app.command_line.input
    );
    assert_eq!(groups(&app).len(), 1, "no second group with the same name");
    assert_eq!(
        undo_len(&app),
        undo_before,
        "a refused name changes nothing"
    );
    submit(&mut app, "ZZ");
    assert_eq!(prompt(&app), "GROUP  Select objects or [Name/Description]:");
    select_objects(&mut app, &[b]);
    enter(&mut app);
    assert_eq!(
        groups(&app)
            .iter()
            .map(|g| g.name.clone())
            .collect::<Vec<_>>(),
        vec!["MYG".to_string(), "ZZ".to_string()],
        "a fresh name is accepted after the refusal"
    );
}

#[test]
fn group_name_question_mark_lists_then_asks_for_the_name_again() {
    let mut app = fresh_app();
    let [a, _, _, _] = four_lines(&mut app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    submit(&mut app, "N");
    submit(&mut app, "?");
    assert_eq!(prompt(&app), "GROUP  Enter group name(s) to list <*>:");
    enter(&mut app);
    assert!(
        messages(&app).contains("Defined groups."),
        "{}",
        messages(&app)
    );
    assert!(
        !messages(&app).contains("Command cancelled."),
        "{}",
        messages(&app)
    );
    assert_eq!(prompt(&app), "GROUP  Enter a group name or [?]:");
}

#[test]
fn groupedit_name_question_mark_lists_then_asks_for_the_name_again() {
    let mut app = fresh_app();
    let [a, _, _, _] = four_lines(&mut app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    submit(&mut app, "N");
    submit(&mut app, "MYG");
    enter(&mut app);
    succeeds(&mut app, |a| a.run_command_line("GROUPEDIT"));
    submit(&mut app, "N");
    submit(&mut app, "?");
    enter(&mut app);
    assert!(messages(&app).contains("  MYG"), "{}", messages(&app));
    assert_eq!(prompt(&app), "GROUPEDIT  Enter a group name or [?]:");
}

#[test]
fn unnamed_group_ends_with_autocad_message_and_named_creation_is_silent() {
    let mut app = fresh_app();
    let [a, b, _, _] = four_lines(&mut app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    enter(&mut app);
    assert!(
        messages(&app).contains("Unnamed group has been created."),
        "{}",
        messages(&app)
    );

    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(&[b]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    submit(&mut app, "N");
    submit(&mut app, "ZZ");
    enter(&mut app);
    assert_eq!(groups(&app).len(), 2);
    assert_eq!(
        messages(&app)
            .matches("Unnamed group has been created.")
            .count(),
        1,
        "a named group prints nothing: {}",
        messages(&app)
    );
}

// ---- -GROUP ---------------------------------------------------------------

const OPTION_PROMPT: &str =
    "GROUP  Enter a group option [?/Order/Add/Remove/Explode/REName/Selectable/Create] <Create>:";

#[test]
fn dash_group_shows_the_option_prompt_and_refuses_an_unknown_option_as_autocad() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    assert_eq!(prompt(&app), OPTION_PROMPT);
    refuse_text(&mut app, "XYZ", "Invalid option keyword.");
    assert!(
        messages(&app).contains("Invalid option keyword."),
        "{}",
        messages(&app)
    );
    assert_eq!(prompt(&app), OPTION_PROMPT, "asks again");
}

#[test]
fn dash_group_question_mark_lists_named_groups_in_autocad_columns() {
    let mut app = fresh_app();
    four_lines(&mut app);
    create_named_group_of_all(&mut app, "MYG");
    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["?"]);
    assert_eq!(prompt(&app), "GROUP  Enter group name(s) to list <*>:");
    type_text(&mut app, &["*"]);
    let text = messages(&app);
    assert!(
        text.contains("Defined groups.                 Selectable"),
        "{text}"
    );
    assert!(
        text.contains("  MYG                             Yes"),
        "{text}"
    );
    assert!(!active(&app), "the list ends the command");
}

#[test]
fn dash_group_question_mark_then_enter_takes_the_default_and_lists_every_group() {
    let mut app = fresh_app();
    let [a, b, _, _] = four_lines(&mut app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    type_text(&mut app, &["N", "G1"]);
    enter(&mut app);
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(&[b]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    type_text(&mut app, &["N", "G2"]);
    enter(&mut app);

    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    submit(&mut app, "?");
    assert_eq!(prompt(&app), "GROUP  Enter group name(s) to list <*>:");
    submit(&mut app, "");
    let text = messages(&app);
    assert!(!text.contains("Command cancelled."), "{text}");
    assert!(
        text.contains("Defined groups.                 Selectable"),
        "{text}"
    );
    assert!(text.contains("  G1 "), "{text}");
    assert!(text.contains("  G2 "), "{text}");
    assert!(!active(&app), "the list ends the command");
}

#[test]
fn dash_group_create_with_a_blank_name_cancels_as_autocad_does() {
    let mut app = fresh_app();
    four_lines(&mut app);
    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["C"]);
    enter(&mut app);
    assert!(!active(&app), "a blank name cancels the command");
    assert!(groups(&app).is_empty(), "no group made");
}

#[test]
fn dash_group_create_takes_name_then_description_then_objects() {
    let mut app = fresh_app();
    four_lines(&mut app);
    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["C", "MYG"]);
    assert_eq!(prompt(&app), "GROUP  Enter a group description:");
    enter(&mut app);
    assert_eq!(prompt(&app), "GROUP  Select objects:");
    type_text(&mut app, &["ALL"]);
    enter(&mut app);
    let found = groups(&app);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "MYG");
    assert_eq!(found[0].members.len(), 4);
    assert!(!active(&app));
}

#[test]
fn dash_group_create_with_an_existing_name_asks_to_redefine_and_changes_nothing_on_no() {
    let mut app = fresh_app();
    let [a, b, c, d] = four_lines(&mut app);
    create_named_group_of_all(&mut app, "MYG");
    let first = groups(&app)[0].members.clone();
    assert_eq!(first, vec![a, b, c, d]);

    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["C", "MYG"]);
    assert!(
        messages(&app).contains("Group MYG already exists."),
        "{}",
        messages(&app)
    );
    assert_eq!(
        prompt(&app),
        "GROUP  Redefine it? <N>",
        "asks before redefining"
    );
    enter(&mut app);
    assert!(!active(&app), "Enter answers N and ends the command");
    assert_eq!(groups(&app).len(), 1, "nothing changed");
    assert_eq!(groups(&app)[0].members, vec![a, b, c, d]);
    assert!(!messages(&app).contains("Unnamed group"));

    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["C", "MYG"]);
    type_text(&mut app, &["N"]);
    assert!(!active(&app), "N ends the command");
    assert_eq!(groups(&app)[0].members, vec![a, b, c, d]);
    let _ = (a, b, c, d);
}

#[test]
fn dash_group_redefine_yes_replaces_the_group_and_moves_the_reactors_in_one_undo_step() {
    let mut app = fresh_app();
    let [a, b, c, d] = four_lines(&mut app);
    create_named_group_of_all(&mut app, "MYG");
    let old = group_handle(&app, "MYG").expect("group");
    let undo_before = undo_len(&app);

    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["C", "MYG"]);
    type_text(&mut app, &["Y"]);
    assert_eq!(prompt(&app), "GROUP  Enter a group description:");
    type_text(&mut app, &["second"]);
    assert_eq!(prompt(&app), "GROUP  Select objects:");
    type_text(&mut app, &["LAST"]);
    enter(&mut app);

    let found = groups(&app);
    assert_eq!(found.len(), 1, "one group named MYG");
    assert_eq!(found[0].name, "MYG");
    assert_eq!(found[0].description, "second");
    assert_eq!(found[0].members, vec![d], "the new members");
    let new = group_handle(&app, "MYG").expect("group");
    assert_ne!(new, old, "the group is a new object");
    assert!(
        reactors(&app, d).contains(&new),
        "new member gets the reactor"
    );
    for old_member in [a, b, c] {
        assert!(
            reactors(&app, old_member).is_empty(),
            "old member loses the reactor"
        );
    }
    assert_eq!(undo_len(&app), undo_before + 1, "one undo step");
}

#[test]
fn dash_group_add_puts_the_chosen_objects_in_the_group_as_one_undo_step() {
    let mut app = fresh_app();
    let [a, b, c, d] = four_lines(&mut app);
    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["C", "MYG"]);
    enter(&mut app);
    select_objects(&mut app, &[a, b, c]);
    enter(&mut app);
    let undo_before = undo_len(&app);

    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["Add", "MYG"]);
    assert!(
        messages(&app).contains("Select objects to add to group..."),
        "{}",
        messages(&app)
    );
    assert_eq!(prompt(&app), "GROUP  Select objects:");
    type_text(&mut app, &["LAST"]);
    enter(&mut app);

    let found = groups(&app);
    assert_eq!(found[0].members.len(), 4, "the last line joined MYG");
    assert!(found[0].members.contains(&d));
    assert!(reactors(&app, d).contains(&group_handle(&app, "MYG").expect("group")));
    assert_eq!(undo_len(&app), undo_before + 1, "one undo step for the add");
    let _ = (a, b, c);
}

#[test]
fn dash_group_remove_takes_the_chosen_objects_out_and_reports_the_count() {
    let mut app = fresh_app();
    let [_, _, _, d] = four_lines(&mut app);
    create_named_group_of_all(&mut app, "MYG");
    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["Remove", "MYG"]);
    assert!(
        messages(&app).contains("Select objects to remove from group..."),
        "{}",
        messages(&app)
    );
    assert_eq!(prompt(&app), "GROUP  Remove objects:");
    type_text(&mut app, &["LAST"]);
    assert!(
        messages(&app).contains("1 found, 1 removed"),
        "{}",
        messages(&app)
    );
    enter(&mut app);

    let found = groups(&app);
    assert_eq!(found[0].members.len(), 3);
    assert!(!found[0].members.contains(&d));
    assert!(
        reactors(&app, d).is_empty(),
        "the removed line drops the group reactor"
    );
}

#[test]
fn dash_group_order_reverse_reports_autocad_message_and_reverses_members() {
    let mut app = fresh_app();
    let [a, b, c, _] = four_lines(&mut app);
    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["C", "MYG"]);
    enter(&mut app);
    select_objects(&mut app, &[a, b, c]);
    enter(&mut app);
    let before = groups(&app)[0].members.clone();

    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["Order", "MYG"]);
    assert_eq!(
        prompt(&app),
        "GROUP  Enter position number of the object to reorder (0 - 2) or\n[Reverse order]:"
    );
    type_text(&mut app, &["R"]);
    assert!(
        messages(&app).contains("Object order has been reversed."),
        "{}",
        messages(&app)
    );
    let mut reversed = before.clone();
    reversed.reverse();
    assert_eq!(groups(&app)[0].members, reversed);
    assert!(!active(&app));
}

#[test]
fn dash_group_explode_dissolves_the_group_and_its_reactors_silently() {
    let mut app = fresh_app();
    let [a, b, c, d] = four_lines(&mut app);
    create_named_group_of_all(&mut app, "MYG");
    assert_eq!(groups(&app).len(), 1);

    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["Explode", "MYG"]);
    assert!(!active(&app));
    assert!(groups(&app).is_empty());
    assert!(
        dictionary_keys(&app).is_empty(),
        "the dictionary entry is gone"
    );
    for member in [a, b, c, d] {
        assert!(
            reactors(&app, member).is_empty(),
            "no reactor left on a member"
        );
    }
}

#[test]
fn dash_group_selectable_asks_and_yes_makes_the_group_not_selectable() {
    let mut app = fresh_app();
    four_lines(&mut app);
    create_named_group_of_all(&mut app, "MYG");

    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["Selectable", "MYG"]);
    assert_eq!(
        prompt(&app),
        "GROUP  This group is selectable, do you want to change it [Yes/No]? <Y>"
    );
    type_text(&mut app, &["Yes"]);
    assert!(!groups(&app)[0].selectable);

    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["Selectable", "MYG"]);
    assert_eq!(
        prompt(&app),
        "GROUP  This group is not selectable. do you want to change it [Yes/No]? <Y>"
    );
    type_text(&mut app, &["No"]);
    assert!(!groups(&app)[0].selectable, "No keeps the flag");
}

#[test]
fn ungroup_removes_the_group_reactors_from_its_members() {
    let mut app = fresh_app();
    let [a, b, c, d] = four_lines(&mut app);
    create_named_group_of_all(&mut app, "MYG");
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a, b, c, d]);

    succeeds(&mut app, |a| a.run_command_line("UNGROUP"));
    assert!(groups(&app).is_empty());
    for member in [a, b, c, d] {
        assert!(reactors(&app, member).is_empty());
    }
}

#[test]
fn group_members_each_keep_the_group_as_a_reactor() {
    let mut app = fresh_app();
    let [a, b, _, _] = four_lines(&mut app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a, b]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    enter(&mut app);
    let gh = group_handle(&app, "*A1").expect("group");
    assert_eq!(reactors(&app, a), vec![gh]);
    assert_eq!(reactors(&app, b), vec![gh]);
}

// ---- GROUPEDIT -------------------------------------------------------------

#[test]
fn groupedit_names_a_group_then_adds_objects_in_one_undo_step() {
    let mut app = fresh_app();
    let [a, b, _, d] = four_lines(&mut app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a, b]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    type_text(&mut app, &["N", "MYG"]);
    enter(&mut app);
    let undo_before = undo_len(&app);

    succeeds(&mut app, |a| a.run_command_line("GROUPEDIT"));
    assert_eq!(prompt(&app), "GROUPEDIT  Select group or [Name]:");
    type_text(&mut app, &["N", "MYG"]);
    assert_eq!(
        prompt(&app),
        "GROUPEDIT  Enter an option [Add objects/Remove objects/REName]:"
    );
    type_text(&mut app, &["Add"]);
    assert!(
        messages(&app).contains("Select objects to add to group..."),
        "{}",
        messages(&app)
    );
    type_text(&mut app, &["LAST"]);
    enter(&mut app);

    assert_eq!(
        groups(&app)[0].members,
        vec![a, b, d],
        "LAST is the newest line"
    );
    assert_eq!(undo_len(&app), undo_before + 1, "one undo step per change");
}

#[test]
fn groupedit_unknown_name_says_not_defined_and_asks_again() {
    let mut app = fresh_app();
    four_lines(&mut app);
    succeeds(&mut app, |a| a.run_command_line("GROUPEDIT"));
    type_text(&mut app, &["N"]);
    refuse_text(&mut app, "NOPE", "Group NOPE is not defined.");
    assert!(
        messages(&app).contains("Group NOPE is not defined."),
        "{}",
        messages(&app)
    );
    assert_eq!(prompt(&app), "GROUPEDIT  Enter a group name or [?]:");
}

#[test]
fn groupedit_rename_changes_the_name_and_refuses_one_in_use() {
    let mut app = fresh_app();
    let [a, b, _, _] = four_lines(&mut app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    type_text(&mut app, &["N", "MYG"]);
    enter(&mut app);
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(&[b]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    type_text(&mut app, &["N", "ZZ"]);
    enter(&mut app);

    succeeds(&mut app, |a| a.run_command_line("GROUPEDIT"));
    type_text(&mut app, &["N", "MYG", "REName"]);
    assert_eq!(
        prompt(&app),
        "GROUPEDIT  Enter a new name for group or [?] <MYG>:"
    );
    let before = messages(&app);
    type_text(&mut app, &["ZZ"]);
    assert!(!active(&app), "a name in use ends the command, silently");
    assert_eq!(messages(&app), before, "and prints nothing");
    let names: Vec<String> = groups(&app).into_iter().map(|g| g.name).collect();
    assert_eq!(
        names,
        vec!["MYG".to_string(), "ZZ".to_string()],
        "nothing changed"
    );
}

#[test]
fn dash_group_rename_to_a_name_in_use_ends_silently_and_changes_nothing() {
    let mut app = fresh_app();
    let [a, b, _, _] = four_lines(&mut app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    type_text(&mut app, &["N", "G1"]);
    enter(&mut app);
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(&[b]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    type_text(&mut app, &["N", "G2"]);
    enter(&mut app);

    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    type_text(&mut app, &["REName", "G1"]);
    let before = messages(&app);
    type_text(&mut app, &["G2"]);
    assert!(!active(&app), "the command ends");
    assert_eq!(messages(&app), before, "silently");
    let names: Vec<String> = groups(&app).into_iter().map(|g| g.name).collect();
    assert_eq!(names, vec!["G1".to_string(), "G2".to_string()]);
    assert_eq!(groups(&app)[0].members, vec![a]);
    assert_eq!(groups(&app)[1].members, vec![b]);
}

// ---- PICKSTYLE and the group selection toggle -------------------------------

#[test]
fn pickstyle_zero_selects_the_object_alone_and_one_selects_its_group() {
    let mut app = fresh_app();
    let [a, b, _, _] = four_lines(&mut app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    enter(&mut app);
    app.tabs[i].scene.deselect_all();

    succeeds(&mut app, |a| a.run_command_line("SETVAR PICKSTYLE 0"));
    app.tabs[i].scene.expand_selection_for_groups(&[a]);
    assert_eq!(
        app.tabs[i]
            .scene
            .selected
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        vec![a]
    );

    app.tabs[i].scene.deselect_all();
    succeeds(&mut app, |a| a.run_command_line("SETVAR PICKSTYLE 1"));
    app.tabs[i].scene.expand_selection_for_groups(&[a]);
    let mut selected: Vec<Handle> = app.tabs[i].scene.selected.iter().copied().collect();
    selected.sort_by_key(|h| h.value());
    assert_eq!(selected, vec![a], "one member, group of one");
    let _ = b;
}

#[test]
fn pickstyle_rejects_a_value_outside_zero_to_three_with_the_autocad_text() {
    let mut app = fresh_app();
    refused(&mut app, "Requires an integer between 0 and 3.", |a| {
        a.run_command_line("SETVAR PICKSTYLE 7")
    });
    assert!(
        messages(&app).contains("Requires an integer between 0 and 3."),
        "{}",
        messages(&app)
    );
    assert_eq!(pick_style(&app), 1, "the value is unchanged");
}

#[test]
fn group_selection_toggle_switches_pickstyle_bit_one_and_reports_as_autocad() {
    let mut app = fresh_app();
    assert_eq!(pick_style(&app), 1, "AutoCAD's default: group selection on");

    succeeds(&mut app, |a| a.run_command_line("GROUPSELECTION"));
    assert_eq!(pick_style(&app), 0);
    assert!(
        messages(&app).contains("<Groups off>"),
        "{}",
        messages(&app)
    );

    succeeds(&mut app, |a| a.run_command_line("GROUPSELECTION"));
    assert_eq!(pick_style(&app), 1);
    assert!(messages(&app).contains("<Groups on>"), "{}", messages(&app));
}

#[test]
fn group_selection_toggle_keeps_the_associative_hatch_bit() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("SETVAR PICKSTYLE 3"));
    succeeds(&mut app, |a| a.run_command_line("GROUPSELECTION"));
    assert_eq!(pick_style(&app), 2, "only group selection changes");
    succeeds(&mut app, |a| a.run_command_line("GROUPSELECTION"));
    assert_eq!(pick_style(&app), 3);
}

#[test]
fn ctrl_shift_a_is_bound_to_the_group_selection_toggle() {
    let bindings = super::super::shortcuts::default_bindings();
    assert_eq!(
        bindings.get("CTRL+SHIFT+A").map(String::as_str),
        Some("GROUPSELECTION")
    );
}

// ---- erase and the empty group ---------------------------------------------

#[test]
fn erasing_every_member_keeps_the_empty_group_as_autocad_does() {
    let mut app = fresh_app();
    let [a, b, _, _] = four_lines(&mut app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a, b]);
    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    enter(&mut app);
    app.tabs[i].scene.deselect_all();

    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    type_text(&mut app, &["ALL"]);
    enter(&mut app);

    assert_eq!(
        groups(&app)
            .iter()
            .map(|g| (g.name.clone(), g.members.len()))
            .collect::<Vec<_>>(),
        vec![("*A1".to_string(), 0)],
        "AutoCAD keeps the group object with no members"
    );
}

// ---- PICKSTYLE 2: associative hatch selection ----------------------------

/// An associative hatch whose one boundary path lists `boundary` as its objects.
fn associative_hatch_bound_to(app: &mut OpenCADStudio, boundary: &[Handle]) -> Handle {
    let i = app.active_tab;
    let hatch = app.tabs[i]
        .scene
        .add_entity(EntityType::Hatch(Default::default()));
    if let Some(EntityType::Hatch(h)) = app.tabs[i].scene.document.get_entity_mut(hatch) {
        h.is_associative = true;
        let mut path = codec::entities::hatch::BoundaryPath::new();
        path.boundary_handles = boundary.to_vec();
        h.paths = vec![path];
    }
    hatch
}

fn selected_after_pick(app: &mut OpenCADStudio, handle: Handle) -> Vec<Handle> {
    let i = app.active_tab;
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.expand_selection_for_groups(&[handle]);
    sorted(app.tabs[i].scene.selected.iter().copied().collect())
}

fn sorted(mut handles: Vec<Handle>) -> Vec<Handle> {
    handles.sort_by_key(|h| h.value());
    handles
}

#[test]
fn pickstyle_two_selects_the_boundary_objects_of_an_associative_hatch() {
    let mut app = fresh_app();
    let [a, b, _, _] = four_lines(&mut app);
    let hatch = associative_hatch_bound_to(&mut app, &[a, b]);
    assert_eq!(pick_style(&app), 1, "AutoCAD's default: no hatch selection");
    assert_eq!(
        selected_after_pick(&mut app, hatch),
        vec![hatch],
        "bit 2 off: the hatch alone"
    );

    succeeds(&mut app, |a| a.run_command_line("SETVAR PICKSTYLE 2"));
    assert_eq!(
        selected_after_pick(&mut app, hatch),
        sorted(vec![hatch, a, b]),
        "PICKSTYLE 2 also selects the boundary objects"
    );
    succeeds(&mut app, |a| a.run_command_line("SETVAR PICKSTYLE 3"));
    assert_eq!(
        selected_after_pick(&mut app, hatch),
        sorted(vec![hatch, a, b])
    );
}

#[test]
fn a_hatch_that_is_not_associative_selects_nothing_extra() {
    let mut app = fresh_app();
    let [a, b, _, _] = four_lines(&mut app);
    let hatch = associative_hatch_bound_to(&mut app, &[a, b]);
    let i = app.active_tab;
    if let Some(EntityType::Hatch(h)) = app.tabs[i].scene.document.get_entity_mut(hatch) {
        h.is_associative = false;
    }
    succeeds(&mut app, |a| a.run_command_line("SETVAR PICKSTYLE 2"));
    assert_eq!(selected_after_pick(&mut app, hatch), vec![hatch]);
}

// ---- GROUPDISPLAYMODE: the grips and box of a selected group ---------------

/// Group MYG of lines a, b, c (y 0, 10, 20), an ungrouped line d (y 30); a
/// member is picked, so group selection selects the whole group.
fn grouped_drawing(app: &mut OpenCADStudio) -> [Handle; 4] {
    let [a, b, c, d] = four_lines(app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[a, b, c]);
    succeeds(app, |a| a.run_command_line("GROUP"));
    enter(app);
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(&[a, d]);
    app.tabs[i].scene.expand_selection_for_groups(&[a]);
    app.refresh_selected_grips();
    [a, b, c, d]
}

/// Every grip the selection shows, as (owner, grip id).
fn shown_grips(app: &OpenCADStudio) -> Vec<(Handle, usize)> {
    let i = app.active_tab;
    app.tabs[i]
        .selected_grip_handles
        .iter()
        .copied()
        .zip(app.tabs[i].selected_grips.iter().map(|grip| grip.id))
        .collect()
}

fn centre_grips(app: &OpenCADStudio) -> Vec<(Handle, usize, glam::DVec3)> {
    let i = app.active_tab;
    app.tabs[i]
        .selected_grip_handles
        .iter()
        .copied()
        .zip(app.tabs[i].selected_grips.iter())
        .filter(|(_, grip)| crate::app::group_grips::is_group_centre_grip(grip.id))
        .map(|(owner, grip)| (owner, grip.id, grip.world))
        .collect()
}

fn set_group_display_mode(app: &mut OpenCADStudio, mode: u8) {
    succeeds(app, |a| a.run_command_line(&format!("SETVAR GROUPDISPLAYMODE {mode}")));
    assert_eq!(app.group_display_mode, i32::from(mode));
}

#[test]
fn groupdisplaymode_is_an_integer_from_0_to_2_defaulting_to_2() {
    let mut app = fresh_app();
    assert_eq!(app.group_display_mode, 2, "AutoCAD's default");
    refused(&mut app, "Requires an integer between 0 and 2.", |a| {
        a.run_command_line("SETVAR GROUPDISPLAYMODE 3")
    });
    assert!(
        messages(&app).contains("Requires an integer between 0 and 2."),
        "{}",
        messages(&app)
    );
    assert_eq!(app.group_display_mode, 2, "a refused value changes nothing");
    set_group_display_mode(&mut app, 1);
    assert_eq!(app.group_display_mode, 1);
}

#[test]
fn mode_two_shows_one_centre_grip_a_padded_box_and_no_member_grips() {
    let mut app = fresh_app();
    set_group_display_mode(&mut app, 2);
    let [a, b, c, d] = grouped_drawing(&mut app);

    let centres = centre_grips(&app);
    assert_eq!(centres.len(), 1, "one centre grip for the group");
    let (_, _, centre) = centres[0];
    assert!(
        (centre.x - 50.0).abs() < 1e-9 && (centre.y - 10.0).abs() < 1e-9,
        "{centre:?}"
    );
    for member in [a, b, c] {
        assert!(
            !shown_grips(&app).iter().any(|(owner, id)| *owner == member
                && !crate::app::group_grips::is_group_centre_grip(*id)),
            "members show no grips of their own"
        );
    }
    let own_d = shown_grips(&app)
        .iter()
        .filter(|(owner, _)| *owner == d)
        .count();
    let i = app.active_tab;
    let line_grips = crate::scene::view::dispatch::grips(
        app.tabs[i].scene.document.get_entity(d).expect("line"),
    )
    .len();
    assert_eq!(own_d, line_grips, "the ungrouped line keeps its own grips");

    let boxes = &app.tabs[i].scene.group_box_wires;
    assert_eq!(boxes.len(), 1, "one bounding box");
    let xs: Vec<f64> = boxes[0].points.iter().map(|p| p[0] as f64).collect();
    let ys: Vec<f64> = boxes[0].points.iter().map(|p| p[1] as f64).collect();
    let min_x = xs.iter().copied().fold(f64::INFINITY, f64::min);
    let max_x = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let min_y = ys.iter().copied().fold(f64::INFINITY, f64::min);
    let max_y = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    // The members span x 0..100 and y 0..20; the box is padded outward.
    assert!(min_x < 0.0 && min_x > -5.0, "padded left edge {min_x}");
    assert!(max_x > 100.0 && max_x < 105.0, "padded right edge {max_x}");
    assert!(min_y < 0.0 && min_y > -5.0, "padded bottom edge {min_y}");
    assert!(max_y > 20.0 && max_y < 25.0, "padded top edge {max_y}");
}

#[test]
fn mode_one_shows_only_the_centre_grip_and_no_box() {
    let mut app = fresh_app();
    set_group_display_mode(&mut app, 1);
    let [a, _, _, _] = grouped_drawing(&mut app);
    assert_eq!(centre_grips(&app).len(), 1);
    assert!(
        !shown_grips(&app)
            .iter()
            .any(|(owner, id)| *owner == a && !crate::app::group_grips::is_group_centre_grip(*id)),
        "no member grips"
    );
    let i = app.active_tab;
    assert!(
        app.tabs[i].scene.group_box_wires.is_empty(),
        "no rectangle in mode 1"
    );
}

#[test]
fn mode_zero_gives_every_member_its_own_grips_as_before() {
    let mut app = fresh_app();
    set_group_display_mode(&mut app, 0);
    let [a, b, c, _] = grouped_drawing(&mut app);
    assert!(centre_grips(&app).is_empty(), "no centre grip in mode 0");
    for member in [a, b, c] {
        assert!(
            shown_grips(&app).iter().any(|(owner, _)| *owner == member),
            "every member keeps its own grips"
        );
    }
    let i = app.active_tab;
    assert!(app.tabs[i].scene.group_box_wires.is_empty());
}

#[test]
fn dragging_the_centre_grip_moves_every_member_and_leaves_the_ungrouped_line() {
    let mut app = fresh_app();
    set_group_display_mode(&mut app, 2);
    let [a, b, c, d] = grouped_drawing(&mut app);
    let (owner, grip_id, centre) = centre_grips(&app)[0];
    let i = app.active_tab;

    let edit = app.grip_edit_for_hit(i, owner, grip_id, true, centre);
    let mut targets: Vec<Handle> = edit.targets.iter().map(|t| t.handle).collect();
    targets.sort_by_key(|h| h.value());
    assert_eq!(
        targets,
        sorted(vec![a, b, c]),
        "the drag takes every member"
    );
    assert!(edit.targets.iter().all(|t| t.is_translate));

    let delta = glam::DVec3::new(5.0, 0.0, 0.0);
    for target in &edit.targets {
        app.tabs[i].scene.apply_grip(
            target.handle,
            target.grip_id,
            crate::scene::model::object::GripApply::Translate(delta),
        );
    }
    let start_x = |handle: Handle| match app.tabs[i].scene.document.get_entity(handle) {
        Some(EntityType::Line(line)) => line.start.x,
        other => panic!("not a line: {other:?}"),
    };
    assert_eq!(start_x(a), 5.0);
    assert_eq!(start_x(b), 5.0);
    assert_eq!(start_x(c), 5.0);
    assert_eq!(start_x(d), 0.0, "the ungrouped line stays");
}

#[test]
fn a_command_in_progress_shows_each_objects_own_grips() {
    let mut app = fresh_app();
    set_group_display_mode(&mut app, 2);
    let [a, _, _, _] = grouped_drawing(&mut app);
    succeeds(&mut app, |a| a.run_command_line("MOVE"));
    app.refresh_selected_grips();
    let i = app.active_tab;
    assert!(app.tabs[i].active_cmd.is_some(), "MOVE is running");
    assert!(
        centre_grips(&app).is_empty(),
        "no group grip while a command runs"
    );
    assert!(shown_grips(&app).iter().any(|(owner, _)| *owner == a));
}

#[test]
fn pickstyle_zero_turns_the_group_display_off() {
    let mut app = fresh_app();
    set_group_display_mode(&mut app, 2);
    succeeds(&mut app, |a| a.run_command_line("SETVAR PICKSTYLE 0"));
    let [a, _, _, _] = grouped_drawing(&mut app);
    assert!(
        centre_grips(&app).is_empty(),
        "no group selection, so no group grip"
    );
    assert!(shown_grips(&app).iter().any(|(owner, _)| *owner == a));
}

// ---- Round 3 item 1: the centre grip moves the whole group ------------------

/// One member of each kind a group can hold: an arc, a polyline with a bulge, a
/// circle, a TEXT, a block INSERT and a hatch. Returns their handles in that order.
fn mixed_group(app: &mut OpenCADStudio) -> Vec<Handle> {
    use codec::entities::hatch::{BoundaryEdge, BoundaryPath, LineEdge};
    use codec::entities::{Arc, Circle, Insert, LwPolyline, LwVertex, Text};
    use codec::types::Vector2;

    let i = app.active_tab;
    let scene = &mut app.tabs[i].scene;
    let arc = scene.add_entity(EntityType::Arc(Arc::from_coords(
        10.0, 10.0, 0.0, 4.0, 0.0, 1.5,
    )));
    let mut polyline = LwPolyline::default();
    polyline.vertices = vec![
        LwVertex::from_coords(20.0, 10.0),
        LwVertex::with_bulge(Vector2::new(30.0, 10.0), 0.5),
        LwVertex::from_coords(30.0, 14.0),
    ];
    let polyline = scene.add_entity(EntityType::LwPolyline(polyline));
    let circle = scene.add_entity(EntityType::Circle(Circle::from_coords(
        40.0, 10.0, 0.0, 2.0,
    )));
    let mut text = Text::new();
    text.value = "T6G".to_string();
    text.insertion_point = Vector3::new(50.0, 10.0, 0.0);
    text.height = 2.0;
    let text = scene.add_entity(EntityType::Text(text));
    let insert = scene.add_entity(EntityType::Insert(Insert::new(
        "T6G_BLOCK",
        Vector3::new(60.0, 10.0, 0.0),
    )));
    let hatch = scene.add_entity(EntityType::Hatch(Default::default()));
    let corners = [(70.0, 10.0), (74.0, 10.0), (74.0, 14.0), (70.0, 14.0)];
    let mut path = BoundaryPath::new();
    path.edges = (0..4)
        .map(|k| {
            let (sx, sy) = corners[k];
            let (ex, ey) = corners[(k + 1) % 4];
            BoundaryEdge::Line(LineEdge {
                start: Vector2::new(sx, sy),
                end: Vector2::new(ex, ey),
            })
        })
        .collect();
    if let Some(EntityType::Hatch(h)) = scene.document.get_entity_mut(hatch) {
        h.paths = vec![path];
    }
    vec![arc, polyline, circle, text, insert, hatch]
}

/// Asserts `after` is `before` moved by `delta` in every field a move changes,
/// and that every field a move keeps (radius, bulge, height, scale) is unchanged.
fn assert_translated_exactly(before: &EntityType, after: &EntityType, delta: glam::DVec3) {
    use codec::entities::hatch::BoundaryEdge;
    let moved = |p: Vector3| Vector3::new(p.x + delta.x, p.y + delta.y, p.z + delta.z);
    match (before, after) {
        (EntityType::Arc(a), EntityType::Arc(b)) => {
            assert_eq!(b.center, moved(a.center), "arc centre");
            assert_eq!(b.radius, a.radius, "arc radius is not stretched");
            assert_eq!((b.start_angle, b.end_angle), (a.start_angle, a.end_angle));
        }
        (EntityType::Circle(a), EntityType::Circle(b)) => {
            assert_eq!(b.center, moved(a.center), "circle centre");
            assert_eq!(b.radius, a.radius, "circle radius is not stretched");
        }
        (EntityType::LwPolyline(a), EntityType::LwPolyline(b)) => {
            assert_eq!(a.vertices.len(), b.vertices.len());
            for (va, vb) in a.vertices.iter().zip(&b.vertices) {
                assert_eq!(vb.location.x, va.location.x + delta.x, "vertex x");
                assert_eq!(vb.location.y, va.location.y + delta.y, "vertex y");
                assert_eq!(vb.bulge, va.bulge, "bulge is kept");
            }
        }
        (EntityType::Text(a), EntityType::Text(b)) => {
            assert_eq!(
                b.insertion_point,
                moved(a.insertion_point),
                "text insertion point"
            );
            assert_eq!(b.height, a.height, "text height is not stretched");
        }
        (EntityType::Insert(a), EntityType::Insert(b)) => {
            assert_eq!(b.insert_point, moved(a.insert_point), "insert point");
            assert_eq!(b.x_scale(), a.x_scale(), "insert scale is not stretched");
        }
        (EntityType::Hatch(a), EntityType::Hatch(b)) => {
            let (pa, pb) = (&a.paths[0].edges, &b.paths[0].edges);
            assert_eq!(pa.len(), pb.len());
            for (ea, eb) in pa.iter().zip(pb) {
                match (ea, eb) {
                    (BoundaryEdge::Line(la), BoundaryEdge::Line(lb)) => {
                        assert_eq!(lb.start.x, la.start.x + delta.x, "hatch start x");
                        assert_eq!(lb.start.y, la.start.y + delta.y, "hatch start y");
                        assert_eq!(lb.end.x, la.end.x + delta.x, "hatch end x");
                        assert_eq!(lb.end.y, la.end.y + delta.y, "hatch end y");
                    }
                    other => panic!("hatch edge changed kind: {other:?}"),
                }
            }
        }
        other => panic!("member changed kind: {other:?}"),
    }
}

/// Groups the mixed members, picks one of them so the group is selected, and
/// returns the members with their entities as they are before any move.
fn group_of_mixed_members(app: &mut OpenCADStudio) -> (Vec<Handle>, Vec<EntityType>) {
    let members = mixed_group(app);
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&members);
    succeeds(app, |a| a.run_command_line("GROUP"));
    enter(app);
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(&[members[0]]);
    app.tabs[i].scene.expand_selection_for_groups(&[members[0]]);
    app.refresh_selected_grips();
    let before = entities_of(app, &members);
    (members, before)
}

fn entities_of(app: &OpenCADStudio, handles: &[Handle]) -> Vec<EntityType> {
    let i = app.active_tab;
    handles
        .iter()
        .map(|h| {
            app.tabs[i]
                .scene
                .document
                .get_entity(*h)
                .cloned()
                .expect("member")
        })
        .collect()
}

#[test]
fn centre_grip_drag_moves_every_member_exactly_and_one_undo_restores_them() {
    let mut app = fresh_app();
    let (members, before) = group_of_mixed_members(&mut app);
    let (owner, grip_id, centre) = centre_grips(&app)[0];
    let i = app.active_tab;
    let undo_before = undo_len(&app);

    app.tabs[i].active_grip = Some(app.grip_edit_for_hit(i, owner, grip_id, true, centre));
    let delta = glam::DVec3::new(10.0, 5.0, 0.0);
    let _ = app.place_active_grip_at_typed_point(centre + delta);

    let after = entities_of(&app, &members);
    for (old, new) in before.iter().zip(&after) {
        assert_translated_exactly(old, new, delta);
    }
    assert_eq!(
        undo_len(&app),
        undo_before + 1,
        "one undo step for the whole group"
    );

    app.undo_steps(1);
    assert_eq!(
        entities_of(&app, &members),
        before,
        "one Ctrl+Z restores every member"
    );
}

#[test]
fn centre_grip_then_space_moves_the_group_through_the_grip_move_mode() {
    let mut app = fresh_app();
    let (members, before) = group_of_mixed_members(&mut app);
    let (owner, grip_id, centre) = centre_grips(&app)[0];
    let i = app.active_tab;
    app.tabs[i].active_grip = Some(app.grip_edit_for_hit(i, owner, grip_id, true, centre));
    let undo_before = undo_len(&app);

    let _ = app.cycle_grip_mode();
    assert!(
        app.grip_command_mode().is_some(),
        "Space starts the grip MOVE mode"
    );
    let delta = glam::DVec3::new(10.0, 5.0, 0.0);
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(centre + delta)));

    let after = entities_of(&app, &members);
    for (old, new) in before.iter().zip(&after) {
        assert_translated_exactly(old, new, delta);
    }
    assert_eq!(undo_len(&app), undo_before + 1, "the MOVE is one undo step");
    app.undo_steps(1);
    assert_eq!(entities_of(&app, &members), before);
}

// ---- Round 3 item 2: the group display comes back however a command ends ----

/// AutoCAD (GUI-verified): a line selected, MOVE started ("1 found"), then Esc
/// prints "*Cancel*" and leaves nothing selected, so no group box or centre grip
/// shows afterwards.
#[test]
fn escape_out_of_a_command_started_with_a_group_selected_clears_the_selection_and_the_group_display(
) {
    let mut app = fresh_app();
    let _ = group_of_mixed_members(&mut app);
    let i = app.active_tab;
    assert_eq!(
        centre_grips(&app).len(),
        1,
        "the group shows its centre grip"
    );
    assert!(!app.tabs[i].scene.group_box_wires.is_empty(), "and its box");

    let _ = app.update(Message::CommandInput("MOVE".to_string()));
    let _ = app.update(Message::CommandSubmit);
    assert!(app.tabs[i].active_cmd.is_some(), "MOVE is running");
    assert!(
        centre_grips(&app).is_empty(),
        "no group grip while MOVE runs"
    );

    let _ = app.update(Message::CommandEscape);
    assert!(app.tabs[i].active_cmd.is_none(), "Escape ends MOVE");
    assert!(
        app.tabs[i].scene.selected.is_empty(),
        "nothing is selected after Escape"
    );
    assert!(shown_grips(&app).is_empty(), "no grips after Escape");
    assert!(
        centre_grips(&app).is_empty(),
        "no group centre grip after Escape"
    );
    assert!(
        app.tabs[i].scene.group_box_wires.is_empty(),
        "no group box after Escape"
    );
}
