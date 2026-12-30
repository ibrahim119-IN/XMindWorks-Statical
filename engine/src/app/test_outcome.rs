//! Outcome checks for test dispatches (T1-007).
//!
//! `feed_command`, `run_command_line` and `dispatch_command` return a task and
//! report their outcome on the command line; `automation_op` returns a reply with
//! an `ok` flag. A test that drops either one passes on the end state alone, so a
//! refused command goes unseen. These helpers make each dispatch an assertion: a
//! dispatch that must succeed fails the test when the command line reports an
//! error, and an intended refusal must report the expected message.

use super::{Message, OpenCADStudio};
use iced::Task;
use serde_json::Value;

/// The command line's error record before a dispatch.
#[derive(Clone, Copy)]
struct Mark(u64);

/// The error the dispatch since `mark` reported, when it reported one.
fn error_since(app: &OpenCADStudio, mark: Mark) -> Option<String> {
    (app.command_line.error_revision != mark.0)
        .then(|| app.command_line.last_error.clone().unwrap_or_default())
}

/// Runs `dispatch` and asserts that it reported no command error.
#[track_caller]
pub(crate) fn succeeds(
    app: &mut OpenCADStudio,
    dispatch: impl FnOnce(&mut OpenCADStudio) -> Task<Message>,
) {
    let mark = Mark(app.command_line.error_revision);
    let _task = dispatch(app);
    if let Some(error) = error_since(app, mark) {
        panic!("the command was refused, but it was expected to succeed: {error}");
    }
}

/// Runs `dispatch` and asserts that it was refused with a message containing
/// `expected`.
#[track_caller]
pub(crate) fn refused(
    app: &mut OpenCADStudio,
    expected: &str,
    dispatch: impl FnOnce(&mut OpenCADStudio) -> Task<Message>,
) {
    let mark = Mark(app.command_line.error_revision);
    let _task = dispatch(app);
    match error_since(app, mark) {
        None => panic!("the command was accepted, but a refusal was expected: {expected}"),
        Some(error) => assert!(
            error.contains(expected),
            "the refusal names another problem: {error:?} (expected {expected:?})"
        ),
    }
}

/// Asserts that an automation reply succeeded (`ok` is true).
#[track_caller]
pub(crate) fn reply_ok(reply: &Value) {
    assert!(reply["ok"] == true, "the automation op failed: {reply}");
}

/// Asserts that an automation reply was refused, with an error containing `expected`.
#[track_caller]
pub(crate) fn reply_refused(reply: &Value, expected: &str) {
    assert!(reply["ok"] == false, "the automation op was accepted: {reply}");
    let error = reply["error"].as_str().unwrap_or_default();
    assert!(
        error.contains(expected),
        "the refusal names another problem: {error:?} (expected {expected:?})"
    );
}
