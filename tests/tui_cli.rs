mod common;
use common::State;
use serde_json::{Value, json};
use std::fs;

const FRAME: &[&str] = &["tui", "--once", "--plain"];

#[test]
fn first_frame_explains_how_to_start_without_creating_state() {
    let state = State::new();
    let frame = state.ok(FRAME);
    assert!(frame.contains("No saved tasks or checks"), "{frame}");
    assert!(frame.contains("pikanix plan check --preview"), "{frame}");
    assert_eq!(state.ok(&["tui", "--once"]), frame);
    assert_eq!(state.ok(&["tui", "--plain"]), frame);
    state.fails(&["tui"]);
    assert!(!state.file().parent().unwrap().exists());
    state.ok(&["session", "create"]);
    assert_eq!(state.ok(FRAME), frame);
}

fn with_fixture(input: &str) -> State {
    let state = State::new();
    state.ok(common::CREATE);
    let uid = rustix::process::geteuid().as_raw().to_string();
    fs::write(state.file(), input.replace("1000", &uid)).unwrap();
    state
}

#[test]
fn offline_frame_shows_check_progress_and_task_states_in_saved_order() {
    let state = with_fixture(include_str!("fixtures/tasks-v5-diagnostic.json"));
    state.ok(&[
        "plan",
        "create",
        "--read-only",
        "nixos.current-system@1",
        "systemd.failed-services@1",
        "nix.store-space@1",
    ]);
    state.ok(&["task", "revoke", "3", "--after", "0"]);
    state.ok(&["task", "cancel", "4"]);
    // Attach the saved tasks to two ordinary checks without a terminal or executor.
    let mut data: Value = serde_json::from_slice(&fs::read(state.file()).unwrap()).unwrap();
    data["version"] = json!(6);
    data["checks"] = json!([
        {"id": 1, "steps": [
            {"task": 1, "capability": "nixos.system-generations", "version": "1"}
        ]},
        {"id": 2, "steps": [
            {"task": 2, "capability": "nixos.current-system", "version": "1"},
            {"task": 3, "capability": "systemd.failed-services", "version": "1"},
            {"task": 4, "capability": "nix.store-space", "version": "1"}
        ]}
    ]);
    let saved = serde_json::to_vec(&data).unwrap();
    fs::write(state.file(), &saved).unwrap();

    let frame = state.ok(FRAME);
    assert!(frame.find("Check #2").unwrap() < frame.find("Check #1").unwrap());
    for line in frame.lines() {
        assert!(line.chars().count() <= 80, "{line}");
    }
    for id in ["2", "1"] {
        let report = state.ok(&["plan", "report", "--check", id]);
        assert!(frame.contains(report.lines().next().unwrap()), "{frame}");
        let summary: Value =
            serde_json::from_str(&state.ok(&["plan", "report", "--check", id, "--json"])).unwrap();
        for step in summary["steps"].as_array().unwrap() {
            let task = step["task"].as_u64().unwrap();
            let capability = step["capability"].as_str().unwrap();
            let progress = step["progress"].as_str().unwrap();
            let row = format!("Task #{task}   {capability}@1   {progress}");
            assert!(frame.contains(&row), "{frame}");
        }
    }
    for line in state.ok(&["task", "list"]).lines() {
        let mut fields = line.split('\t');
        let id = fields.next().unwrap();
        let status = fields.next().unwrap();
        assert!(
            frame.contains(&format!("Task #{id}   {status}   ")),
            "{frame}"
        );
    }
    assert!(
        frame.contains("Boot targets: unknown (legacy text only)"),
        "{frame}"
    );
    let blocked = "Unknown (no verified executor result). Inspect pikanix task show 3.";
    assert!(state.ok(&["plan", "report", "--last"]).contains(blocked));
    assert!(frame.contains(blocked), "{frame}");
    for (group, task, command) in [
        ("1", 1, "pikanix action show 1 inspect"),
        ("2", 2, "pikanix plan resume 2"),
        ("2", 3, "pikanix task resume 3 --after 1"),
        ("2", 4, "pikanix task show 4"),
    ] {
        let next = format!("Next for task #{task}   {command}");
        let report = state.ok(&["plan", "report", "--check", group]);
        let selected = state.ok(&["tui", "--review", &task.to_string()]);
        assert!(selected.contains(&next), "{selected}");
        assert!(
            report.contains(&next) && frame.contains(&next),
            "{report}\n{frame}"
        );
    }
    assert!(!frame.contains("Choose a number") && !frame.contains('\x1b'));
    assert_eq!(fs::read(state.file()).unwrap(), saved);
}

#[test]
fn review_hints_match_task_show_before_and_after_handoff() {
    let state = with_fixture(include_str!("fixtures/tasks-v4.json"));
    let assert_review = |next: &str| {
        let saved = fs::read(state.file()).unwrap();
        let detail = state.ok(&["task", "show", "1"]);
        let frame = state.ok(FRAME);
        assert!(frame.contains("Task #1   NeedsReview"), "{frame}");
        assert!(frame.contains(next), "{frame}");
        assert!(
            frame.contains(&detail[detail.find("Next:").unwrap()..]),
            "{frame}"
        );
        assert!(!frame.contains("capability run"), "{frame}");
        assert_eq!(fs::read(state.file()).unwrap(), saved);
    };
    assert_review("task handoff 1 --after 0 --to pika");
    state.ok(&["task", "handoff", "1", "--after", "0"]);
    assert_review("pikanix capability reconcile 1 before");
}

#[test]
fn unreadable_history_is_not_an_empty_dashboard() {
    let state = State::new();
    state.ok(common::CREATE);
    fs::write(state.file(), b"broken").unwrap();
    let output = state.cli(FRAME).output().unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid tasks.json"));
    assert_eq!(fs::read(state.file()).unwrap(), b"broken");
}

#[test]
fn operation_frames_cover_the_registry_and_never_create_or_authorize_work() {
    let state = State::new();
    let menu = state.ok(&["tui", "--once", "--plain", "--operations"]);
    for entry in state.ok(&["capability", "list"]).lines() {
        let fields: Vec<_> = entry.split('\t').collect();
        let pin = format!("{}@{}", fields[0], fields[1]);
        assert!(menu.contains(&pin), "{menu}");
        let frame = state.ok(&["tui", "--once", "--plain", "--preview", &pin]);
        for expected in ["Preview only", &pin, fields[2], "NixOS:", "Manual: ask"] {
            assert!(frame.contains(expected), "missing {expected} in {frame}");
        }
        assert!(frame.replace("\n  | ", " ").contains(fields[3]), "{frame}");
        assert!(!frame.contains("Type yes") && !frame.contains('\x1b'));
    }
    for bad in ["nix.store-space", "nix.store-space@9", "other@1"] {
        state.fails(&["tui", "--once", "--preview", bad]);
    }
    assert!(!state.file().parent().unwrap().exists());
}

#[test]
fn selected_check_uses_the_same_preview_and_manual_decision_as_the_cli() {
    let state = State::new();
    state.ok(&[
        "policy",
        "set",
        "nix.store-space",
        "--version",
        "1",
        "--decision",
        "deny",
    ]);
    let saved = fs::read(state.file()).unwrap();
    let pin = "nix.store-space@1";
    let expected = state.ok(&["plan", "check", "--reuse", "--preview", pin]);
    let frame = state.ok(&["tui", "--preview", pin]);
    assert_eq!(frame, expected);
    assert!(frame.contains("Manual: deny"), "{frame}");
    assert_eq!(fs::read(state.file()).unwrap(), saved);
}

#[test]
fn noninteractive_review_shows_each_permission_but_cannot_approve() {
    let state = State::new();
    let frame = state.ok(&["tui", "--once", "--plain", "--review"]);
    assert_eq!(frame, state.ok(&["plan", "check", "--reuse", "--preview"]));
    assert_eq!(frame.matches("Manual: ask").count(), 3);
    assert!(!state.file().parent().unwrap().exists());

    state.ok(&["plan", "create", "nix.build-probe@1"]);
    let saved = fs::read(state.file()).unwrap();
    let task = state.ok(&["tui", "--review", "1", "--plain"]);
    let policy = state.ok(&[
        "policy",
        "explain",
        "1",
        "nix.build-probe",
        "--version",
        "1",
    ]);
    assert!(task.contains(&policy), "{task}");
    assert!(!task.contains("Type yes"), "{task}");
    assert_eq!(fs::read(state.file()).unwrap(), saved);
}

#[test]
fn unresolved_review_keeps_the_original_action_and_never_offers_dispatch() {
    let state = with_fixture(include_str!("fixtures/tasks-v4.json"));
    for after_handoff in [false, true] {
        if after_handoff {
            state.ok(&["task", "handoff", "1", "--after", "0"]);
        }
        let saved = fs::read(state.file()).unwrap();
        let frame = state.ok(&["tui", "--once", "--review", "1"]);
        let task = state.ok(&["task", "show", "1"]);
        let next = &task[task.find("Next:").unwrap()..];
        assert!(frame.contains(next), "{frame}");
        assert!(
            !frame.contains("capability run") && !frame.contains("Approve:"),
            "{frame}"
        );
        assert_eq!(fs::read(state.file()).unwrap(), saved);
    }
}

#[test]
fn blocked_check_points_to_the_original_action_and_never_to_a_new_run() {
    let state = with_fixture(include_str!("fixtures/tasks-v5-diagnostic.json"));
    let mut data: Value = serde_json::from_slice(&fs::read(state.file()).unwrap()).unwrap();
    let original: Value = serde_json::from_str(include_str!("fixtures/tasks-v3.json")).unwrap();
    data["version"] = json!(6);
    for key in ["scope", "progress", "status", "executor"] {
        data["tasks"][0][key] = original["tasks"][0][key].clone();
    }
    data["tasks"][0]["authority"] = json!({"revision":0,"approval":null});
    data["checks"] = json!([{"id":1,"steps":[
        {"task":1,"capability":"nixos.current-system","version":"1"}
    ]}]);
    fs::write(state.file(), data.to_string()).unwrap();

    for (after, command) in [
        (false, "pikanix action show 1 before"),
        (
            true,
            "pikanix policy explain 1 nixos.current-system --version 1",
        ),
    ] {
        if after {
            state.ok(&["task", "handoff", "1", "--after", "0"]);
        }
        let saved = fs::read(state.file()).unwrap();
        let next = format!("Next for task #1   {command}");
        let report = state.ok(&["plan", "report", "--last"]);
        let frame = state.ok(FRAME);
        let preview = state.ok(&["tui", "--preview", "nixos.current-system@1"]);
        let selected = state.ok(&["tui", "--review", "1"]);
        assert!(selected.contains(&next), "{selected}");
        for view in [&report, &frame, &preview] {
            assert!(view.contains("1 blocked") && view.contains(&next), "{view}");
            assert!(
                !view.contains("capability run") && !view.contains("plan resume"),
                "{view}"
            );
            if after {
                assert!(view.contains("capability reconcile 1 before"), "{view}");
            }
        }
        assert_eq!(fs::read(state.file()).unwrap(), saved);
    }
}

#[test]
fn minimal_terminal_keeps_the_whole_plain_frame_and_copyable_recovery_commands() {
    let state = with_fixture(include_str!("fixtures/tasks-v4.json"));
    let long_goal = "核对系统".repeat(32);
    let mut args = common::CREATE.to_vec();
    args[3] = &long_goal;
    state.ok(&args);
    state.ok(&["plan", "create", "systemd.critical-services@1"]);
    let before = fs::read(state.file()).unwrap();
    let read = |args: &[&str]| {
        let view = common::success(
            state
                .cli(args)
                .env("TERM", "dumb")
                .env("NO_COLOR", "1")
                .env("COLUMNS", "80")
                .output()
                .unwrap(),
        );
        assert!(!view.contains(['\x1b', '│', '─', '┌', '\r']), "{view}");
        for line in view.lines() {
            let width: usize = line.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
            assert!(width <= 80, "{width}: {line}");
        }
        view
    };
    let frame = read(FRAME);
    assert_eq!(read(&["tui", "--once"]), frame);
    assert_eq!(read(&["tui", "--plain"]), frame);
    assert_eq!(frame.matches("PikaAgent workbench").count(), 1);
    assert!(frame.replace("\n  | ", "").contains(&long_goal));
    assert!(
        frame.contains("task handoff 1 --after 0 --to pika"),
        "{frame}"
    );
    assert!(read(&["tui", "--review", "2"]).contains("Task #2"));
    assert!(read(&["tui", "--review", "3"]).contains("User decision: ask"));
    assert!(read(&["tui", "--operations"]).contains("nix.try-yq-go@1"));
    assert!(read(&["tui", "--review"]).contains("nix.store-space@1"));
    let critical = read(&["tui", "--preview", "systemd.critical-services@1"]);
    assert!(critical.contains("without reading logs"), "{critical}");
    assert_eq!(fs::read(state.file()).unwrap(), before);
}

#[test]
fn wrapped_user_text_cannot_print_an_unmarked_command_or_directional_override() {
    let state = State::new();
    let mut task = common::CREATE.to_vec();
    let goal = format!(
        "{} pikanix task cancel 999999999 {}",
        "a".repeat(54),
        "z".repeat(64)
    );
    task[3] = &goal;
    task[5] = "nixos:current-system";
    task[7] = "review\u{202e}only";
    task[9] = "local\u{2028}result";
    state.ok(&task);
    for frame in [state.ok(FRAME), state.ok(&["tui", "--review", "1"])] {
        assert!(
            !frame
                .lines()
                .any(|l| l.trim_start().starts_with("pikanix task cancel")),
            "{frame}"
        );
        assert!(!frame.contains(['\u{202e}', '\u{2028}']), "{frame}");
        assert!(
            frame
                .replace("\n  | ", " ")
                .contains("pikanix task cancel 999999999"),
            "{frame}"
        );
    }
}
