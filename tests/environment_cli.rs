mod common;
#[path = "common/terminal.rs"]
mod terminal;

use common::{CREATE, State};
use serde_json::{Value, json};
use std::fs;
use terminal::{local_socket, terminal};

fn data(s: &State) -> Value {
    serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap()
}

#[test]
fn exact_trial_names_require_a_terminal_and_never_turn_into_a_free_form_command() {
    let s = State::new();
    let _socket = local_socket(&s);
    for args in [
        &["env", "try", "jq", "--", "-f", "/tmp/query"][..],
        &["env", "try", "rg"],
        &["env", "try", "jq;true"],
        &["env", "try", "/usr/bin/jq"],
        &["env", "try", "jq", "--scope", "system"],
        &["env", "keep", "1"],
        &["env", "keep", "1", "--scope", "auto"],
        &["env", "try", "ripgrep"],
        &["env", "keep", "1", "--scope", "project", "--apply"],
    ] {
        s.fails(args);
    }
    assert!(!s.file().exists());
    let text = terminal(&s, &["env", "try", "jq"], "");
    assert!(
        text.contains("Trial task 1") && text.contains("nix.try-jq@1"),
        "{text}"
    );
    let first = data(&s);
    assert_eq!(first["tasks"][0]["scope"], "nix:try-jq");
    assert_eq!(first["tasks"][0]["status"], "Created");
    assert_eq!(first["tasks"][0]["context"]["agent"], Value::Null);
    assert_eq!(first["tasks"].as_array().unwrap().len(), 1);
    let after = terminal(&s, &["env", "resume", "1"], "");
    assert!(after.contains("Task 1"), "{after}");
    assert_eq!(data(&s), first);
    s.fails(&["env", "show", "1"]);
    s.fails(&["env", "keep", "1", "--scope", "user"]);
    assert_eq!(data(&s), first);
}

#[test]
fn keep_needs_managed_evidence_and_never_trusts_manual_text_or_a_task_number() {
    let s = State::new();
    let mut create = CREATE.to_vec();
    create[5] = "nix:try-jq";
    s.ok(&create);
    let before = fs::read(s.file()).unwrap();
    for scope in ["project", "user", "system"] {
        s.fails(&["env", "keep", "1", "--scope", scope]);
    }
    s.fails(&["env", "show", "1"]);
    s.fails(&["env", "reconcile", "1"]);
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn trial_rule_upgrades_v7_once_and_rejects_old_or_inconsistent_authority() {
    let s = State::new();
    s.ok(CREATE);
    s.ok(&[
        "policy",
        "set",
        "nixos.current-system",
        "--version",
        "1",
        "--decision",
        "ask",
    ]);
    let mut old = data(&s);
    old["version"] = 7.into();
    old["checks"] = json!([]);
    let original = serde_json::to_vec(&old).unwrap();
    fs::write(s.file(), &original).unwrap();
    let backup = s.file().with_file_name("tasks.v7.json.bak");
    let add = [
        "policy",
        "set",
        "nix.try-jq",
        "--version",
        "1",
        "--decision",
        "allow",
    ];
    s.ok(&["task", "list"]);
    assert!(!backup.exists());
    fs::write(&backup, b"wrong").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&backup, fs::Permissions::from_mode(0o600)).unwrap();
    s.fails(&add);
    assert_eq!(fs::read(s.file()).unwrap(), original);
    fs::write(&backup, &original).unwrap();
    s.ok(&add);
    let upgraded = data(&s);
    assert_eq!(upgraded["version"], 8);
    assert_eq!(upgraded["declarations"], json!([]));
    assert_eq!(upgraded["tasks"], old["tasks"]);
    assert_eq!(fs::read(&backup).unwrap(), original);
    let mut invalid = upgraded.clone();
    invalid["version"] = 7.into();
    invalid.as_object_mut().unwrap().remove("declarations");
    for edit in [invalid, {
        let mut value = upgraded.clone();
        value["declarations"] = json!([{"task":1}]);
        value
    }] {
        fs::write(s.file(), serde_json::to_vec(&edit).unwrap()).unwrap();
        s.fails(CREATE);
        assert_eq!(data(&s), edit);
    }
    fs::write(s.file(), serde_json::to_vec(&upgraded).unwrap()).unwrap();
    s.ok(&["policy", "remove", "nix.try-jq", "--version", "1"]);
    assert_eq!(data(&s)["version"], 8);
    assert_eq!(fs::read(backup).unwrap(), original);
}

#[test]
fn an_interrupted_v7_backup_cannot_be_silently_orphaned() {
    let s = State::new();
    s.ok(CREATE);
    fs::rename(s.file(), s.file().with_file_name("tasks.v7.json.bak")).unwrap();
    s.fails(CREATE);
    assert!(!s.file().exists());
}
