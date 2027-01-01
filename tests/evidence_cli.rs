mod common;
use common::State;
use serde_json::{Value, json};
use std::fs;

#[test]
fn simultaneous_state_directories_are_independent() {
    let instant = std::time::SystemTime::now();
    let first = State::at(instant);
    let second = State::at(instant);
    assert_ne!(first.0, second.0);
    first.ok(common::CREATE);
    assert!(!second.file().exists());
    drop(first);
    assert!(second.0.is_dir());
}

fn legacy(s: &State) -> Value {
    let mut value: Value =
        serde_json::from_str(include_str!("fixtures/tasks-v5-diagnostic.json")).unwrap();
    let owner = rustix::process::geteuid().as_raw();
    value["tasks"][0]["owner"] = owner.into();
    value["policy"]["owner"] = owner.into();
    s.ok(common::CREATE);
    value
}
fn save(s: &State, v: &Value) {
    fs::write(s.file(), serde_json::to_vec(v).unwrap()).unwrap();
}
#[test]
fn historical_reports_are_visible_without_guessing_conclusions_or_running_again() {
    let s = State::new();
    let value = legacy(&s);
    save(&s, &value);
    let before = fs::read(s.file()).unwrap();
    let report = s.ok(&["plan", "report", "1"]);
    assert!(
        report.contains("Legacy") && report.contains("generation 42"),
        "{report}"
    );
    assert!(!report.contains("System versions differ"));
    let draft = s.ok(&["plan", "export", "1"]);
    let path = s.0.join("plan");
    fs::write(&path, draft).unwrap();
    assert!(
        s.ok(&[
            "plan",
            "run",
            path.to_str().unwrap(),
            "--confirm",
            "1@0=nixos.system-generations@1"
        ])
        .contains("Already verified")
    );
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn check_history_distinguishes_verified_pending_and_paused_steps_offline() {
    let s = State::new();
    let mut value = legacy(&s);
    save(&s, &value);
    s.ok(&["plan", "create", "--read-only", "nix.store-space@1"]);
    value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    value["version"] = 6.into();
    value["checks"] = json!([{"id":1,"steps":[
        {"task":1,"capability":"nixos.system-generations","version":"1"},
        {"task":2,"capability":"nix.store-space","version":"1"}
    ]}]);
    save(&s, &value);
    let before = fs::read(s.file()).unwrap();
    let history = s.ok(&["plan", "history"]);
    assert!(
        history.contains("1/2 verified") && history.contains("1 pending"),
        "{history}"
    );
    let report = s.ok(&["plan", "report", "--last"]);
    assert!(
        report.contains("generation 42") && report.contains("Unknown"),
        "{report}"
    );
    assert_eq!(before, fs::read(s.file()).unwrap());
    s.ok(&["task", "revoke", "2", "--after", "0"]);
    let history = s.ok(&["plan", "history"]);
    assert!(
        history.contains("0 pending") && history.contains("1 blocked"),
        "{history}"
    );
    s.ok(&["task", "resume", "2", "--after", "1"]);
    s.ok(&["task", "handoff", "2", "--after", "2", "--to", "pika"]);
    let history = s.ok(&["plan", "history"]);
    assert!(
        history.contains("1 blocked") && history.contains("agent pika"),
        "{history}"
    );
    assert!(s.ok(&["plan", "report", "--last"]).contains("agent pika"));
}

#[test]
fn saved_facts_drive_the_report_and_reject_wrong_types_and_invalid_ranges() {
    let s = State::new();
    let mut value = legacy(&s);
    let progress = &mut value["tasks"][0]["progress"];
    let action = &mut progress["actions"][0];
    let baseline = action["baseline"].as_str().unwrap();
    let reference = format!("pikanix:report:v1:1/inspect | {baseline}");
    action["execution"]["facts"] = json!({"v1":{"generations":{"booted":null,"profile":null,"generation":null,"candidate":null}}});
    action["attempts"][0]["verification"]["evidence"] = reference.clone().into();
    action["attempts"][0]["receipt"]["evidence"] = "This wording is arbitrary".into();
    progress["artifacts"][0]["reference"] = reference.into();
    save(&s, &value);
    let before = fs::read(s.file()).unwrap();
    let report = s.ok(&["plan", "report", "1"]);
    assert!(
        report.contains("unknown") && !report.contains("arbitrary"),
        "{report}"
    );
    s.fails(&["plan", "report", "1", "1"]);
    assert_eq!(before, fs::read(s.file()).unwrap());
    let mut detached = value.clone();
    detached["tasks"][0]["progress"]["actions"][0]["execution"]
        .as_object_mut()
        .unwrap()
        .remove("facts");
    save(&s, &detached);
    s.fails(&["plan", "report", "1"]);
    for bad in [
        Value::Null,
        json!({"v2":{}}),
        json!({"v1":{"space":{"root":null,"store":null,"allocated":null}}}),
        json!({"v1":{"generations":{"booted":null,"profile":null,"generation":1,"candidate":null}}}),
    ] {
        value["tasks"][0]["progress"]["actions"][0]["execution"]["facts"] = bad;
        save(&s, &value);
        let before = fs::read(s.file()).unwrap();
        s.fails(&["task", "cancel", "1"]);
        assert_eq!(before, fs::read(s.file()).unwrap());
    }
}

#[test]
fn offline_report_groups_unfinished_checks_and_rejects_writes() {
    let s = State::new();
    s.ok(&[
        "plan",
        "create",
        "--read-only",
        "nix.store-space@1",
        "systemd.failed-services@1",
    ]);
    s.ok(&["plan", "create", "nix.build-probe@1"]);
    let before = fs::read(s.file()).unwrap();
    let report = s.ok(&["plan", "report", "2", "1"]);
    assert_eq!(
        report
            .matches("Unknown (no verified executor result)")
            .count(),
        2
    );
    assert!(
        report.find("systemd.failed-services").unwrap() < report.find("nix.store-space").unwrap()
    );
    for invalid in ["1", "3", "99"] {
        let output = s.cli(&["plan", "report", "1", invalid]).output().unwrap();
        assert!(!output.status.success() && output.stdout.is_empty());
    }
    assert_eq!(before, fs::read(s.file()).unwrap());
}
