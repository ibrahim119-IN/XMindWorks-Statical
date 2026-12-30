//! R-E item 5: OOPS puts an erased group member back into its group, in its
//! original place, as one undo step. Driven through the ERASE and OOPS commands.

#[cfg(test)]
use crate::app::test_outcome::succeeds;
use crate::app::{Message, OpenCADStudio};
use codec::{EntityType, Handle};

fn submit(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_string()));
    let _ = app.update(Message::CommandSubmit);
}

fn group_members(app: &OpenCADStudio, name: &str) -> Option<Vec<Handle>> {
    app.tabs[app.active_tab]
        .scene
        .groups()
        .find(|group| group.name == name)
        .map(|group| group.entities.clone())
}

fn line_handles(app: &OpenCADStudio) -> Vec<Handle> {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter(|entity| matches!(entity, EntityType::Line(_)))
        .map(|entity| entity.common().handle)
        .collect()
}

#[test]
fn oops_puts_an_erased_group_member_back_in_its_group() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.automation_op(r#"{"op":"run","cmd":"LINE 0,0 10,0"}"#);
    app.automation_op(r#"{"op":"run","cmd":"LINE 0,5 10,5"}"#);
    let lines = line_handles(&app);
    assert_eq!(lines.len(), 2);

    succeeds(&mut app, |a| a.run_command_line("-GROUP"));
    submit(&mut app, "C");
    submit(&mut app, "G1");
    submit(&mut app, "");
    submit(&mut app, "ALL");
    submit(&mut app, "");
    assert_eq!(
        group_members(&app, "G1"),
        Some(lines.clone()),
        "the group holds both lines"
    );

    app.tabs[i].scene.select_entities(&[lines[0]]);
    app.automation_op(r#"{"op":"run","cmd":"ERASE"}"#);
    assert_eq!(
        group_members(&app, "G1"),
        Some(vec![lines[1]]),
        "the erase takes the line out of its group"
    );

    app.automation_op(r#"{"op":"run","cmd":"OOPS"}"#);
    assert_eq!(
        group_members(&app, "G1"),
        Some(lines.clone()),
        "OOPS puts the line back in its group, in its place"
    );

    app.automation_op(r#"{"op":"undo"}"#);
    assert_eq!(
        group_members(&app, "G1"),
        Some(vec![lines[1]]),
        "one undo takes the restored line out of the group again"
    );
}
