mod common;

use common::{CREATE, State};
use serde_json::{Value, json};
use std::fs;

const NEXT: &[&str] = &["status", "--next"];

fn fixture(input: &str) -> State {
    let state = State::new();
    state.ok(CREATE);
    let uid = rustix::process::geteuid().as_raw().to_string();
    fs::write(state.file(), input.replace("1000", &uid)).unwrap();
    state
}

fn assert_next(state: &State, id: &str, expected: &str) {
    let before = fs::read(state.file()).unwrap();
    let show = state.ok(&["task", "show", id]);
    let next = state.ok(NEXT);
    assert_eq!(next, format!("{expected}\n"));
    assert_eq!(show.matches(expected).count(), 1, "{show}");
    assert!(
        show.lines()
            .any(|line| line.strip_prefix("Next command: ") == Some(expected)),
        "{show}"
    );
    assert_eq!(fs::read(state.file()).unwrap(), before);
}

#[test]
fn next_on_first_use_is_a_single_preview_command_and_does_not_mask_bad_state() {
    let s = State::new();
    assert_eq!(s.ok(NEXT), "pikanix plan check --preview\n");
    for option in ["--ping", "--all"] {
        s.fails(&["status", "--next", option]);
    }
    assert!(!s.file().parent().unwrap().exists());
    s.ok(CREATE);
    fs::write(s.file(), "{").unwrap();
    let error = s.cli(NEXT).output().unwrap();
    assert!(!error.status.success() && error.stdout.is_empty());
}

#[test]
fn next_run_checks_current_permission() {
    let s = State::new();
    s.ok(&["plan", "create", "nixos.current-system@1"]);
    assert_next(
        &s,
        "1",
        "pikanix policy explain 1 nixos.current-system --version 1",
    );
}

#[test]
fn next_inspect_keeps_the_original_managed_job_ahead_of_new_work() {
    let s = fixture(include_str!("fixtures/tasks-v4.json"));
    s.ok(CREATE);
    assert_next(&s, "1", "pikanix action show 1 before");
}

#[test]
fn next_reconcile_checks_permission_before_inspection() {
    let s = fixture(include_str!("fixtures/tasks-v4.json"));
    s.ok(&["task", "handoff", "1", "--after", "0"]);
    assert_next(
        &s,
        "1",
        "pikanix policy explain 1 nixos.current-system --version 1",
    );
}

#[test]
fn next_review_shows_the_verified_action_without_accepting_it() {
    let s = fixture(include_str!("fixtures/tasks-v5-diagnostic.json"));
    assert_next(&s, "1", "pikanix action show 1 inspect");
}

#[test]
fn next_manual_never_interpolates_free_text_into_a_shell_command() {
    let s = State::new();
    s.ok(CREATE);
    s.ok(&[
        "action",
        "begin",
        "1",
        "a;echo unsafe",
        "--capability",
        "local",
        "--capability-version",
        "1",
        "--baseline",
        "manual",
    ]);
    assert_next(&s, "1", "pikanix task show 1");
}

#[test]
fn next_stopped_distinguishes_pause_from_closure() {
    let s = State::new();
    s.ok(CREATE);
    s.ok(&["task", "revoke", "1", "--after", "0"]);
    s.ok(CREATE);
    s.ok(&["task", "cancel", "2"]);
    assert_next(&s, "1", "pikanix task resume 1 --after 1");
    s.ok(&["task", "cancel", "1"]);
    assert_next(&s, "2", "pikanix task show 2");
}

#[test]
fn next_does_not_reconcile_a_restart_with_an_already_checked_unknown_outcome() {
    let s = fixture(include_str!("fixtures/tasks-v5-diagnostic.json"));
    let mut saved: Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    let task = &mut saved["tasks"][0];
    task["scope"] = "systemd:restart-user-service".into();
    task["status"] = "NeedsReview".into();
    task["handoff"] = 1.into();
    task["authority"]["approval"] = Value::Null;
    task["progress"]["artifacts"] = json!([]);
    let action = &mut task["progress"]["actions"][0];
    action["capability"] = "systemd.restart-user-service".into();
    action["baseline"] = "old | unit=demo.service".into();
    action["execution"]["resource"] = "systemd:restart-user-service".into();
    action["execution"]["checked"]["instance"] = "a".repeat(32).into();
    action["execution"]["checked"]["handoff"] = 1.into();
    let attempt = &mut action["attempts"][0];
    attempt["verification"] = Value::Null;
    attempt["receipt"]["outcome"] = "unknown".into();
    attempt["receipt"]["evidence"] =
        "running=old | unit=demo.service | demo.service: active/running (current state only, restart outcome unknown)".into();
    fs::write(s.file(), serde_json::to_vec(&saved).unwrap()).unwrap();
    assert_next(&s, "1", "pikanix action show 1 inspect");
}
