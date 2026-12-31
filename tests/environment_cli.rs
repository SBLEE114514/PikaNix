mod common;
#[path = "environment_cli/directory.rs"]
mod directory;
#[path = "common/terminal.rs"]
mod terminal;

use common::{CREATE, State};
use serde_json::{Value, json};
use std::fs;
use terminal::{local_socket, terminal};

const OUTPUT: &str = "/nix/store/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-jq-1.0-bin";
const NAME: &str = "pikanix.project.jq.json";

#[test]
fn status_preserves_unfinished_trial_identity_without_offering_a_duplicate_or_running_it() {
    let s = State::new();
    let _socket = local_socket(&s);
    terminal(&s, &["env", "try", "jq"], "\n");
    let before = fs::read(s.file()).unwrap();
    let text = s.ok(&["status"]);
    assert!(
        text.contains("pikanix env resume 1") && !text.contains("pikanix env try jq"),
        "{text}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), before);
    s.ok(&["task", "revoke", "1", "--after", "0"]);
    let paused = s.ok(&["status"]);
    assert!(paused.contains("pikanix task show 1"), "{paused}");
    assert!(
        !paused.contains("env resume 1") && !paused.contains("env try jq"),
        "{paused}"
    );
}

#[test]
fn a_blocked_trial_offers_inspection_instead_of_dispatch() {
    let s = State::new();
    let mut create = CREATE.to_vec();
    create[5] = "nix:try-jq";
    s.ok(&create);
    let offline = s.ok(&["status"]);
    assert!(
        offline.contains("pikanix task show 1") && !offline.contains("env resume 1"),
        "{offline}"
    );
    let _socket = local_socket(&s);
    s.ok(&[
        "policy",
        "set",
        "nix.try-jq",
        "--version",
        "1",
        "--decision",
        "deny",
    ]);
    let before = fs::read(s.file()).unwrap();
    let denied = s.ok(&["status"]);
    assert!(
        denied.contains("task show 1") && denied.contains("tryJqUsers"),
        "{denied}"
    );
    assert!(!denied.contains("env resume 1") && !denied.contains("env try jq"));
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn missing_environment_history_never_initializes_a_store() {
    let s = State::new();
    for command in ["show", "verify", "reconcile"] {
        s.fails(&["env", command, "1"]);
        assert!(!s.file().parent().unwrap().exists(), "{command}");
    }
}

// Keep the fixture independent of the host's system, package set and executor.
fn declaration(s: &State) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    fs::set_permissions(&s.0, fs::Permissions::from_mode(0o700)).unwrap();
    let m = fs::metadata(&s.0).unwrap();
    s.ok(CREATE);
    let mut snapshot: Value =
        serde_json::from_str(include_str!("fixtures/tasks-v5-diagnostic.json")).unwrap();
    snapshot["version"] = 8.into();
    snapshot["checks"] = json!([]);
    snapshot["policy"]["owner"] = m.uid().into();
    let trial = &mut snapshot["tasks"][0];
    trial["owner"] = m.uid().into();
    trial["scope"] = "nix:try-jq".into();
    trial["authority"]["approval"] = Value::Null;
    let action = &mut trial["progress"]["actions"][0];
    let baseline = format!("{} | trial={OUTPUT}", action["baseline"].as_str().unwrap());
    let reference = format!("pikanix:report:v1:1/inspect | {baseline}");
    action["capability"] = "nix.try-jq".into();
    action["baseline"] = baseline.into();
    action["execution"]["resource"] = "nix:try-jq".into();
    action["execution"]["facts"] = json!({"v1":{"trial":{"output":OUTPUT,"sample":"pika"}}});
    action["attempts"][0]["verification"]["evidence"] = reference.clone().into();
    trial["progress"]["artifacts"][0]["reference"] = reference.into();
    let mut task = trial.clone();
    let path = fs::canonicalize(&s.0).unwrap();
    let baseline = format!(
        "absent: {NAME} in {} ({}:{}) | trial=1/inspect@0 | {OUTPUT}",
        path.display(),
        m.dev(),
        m.ino()
    );
    task["id"] = 2.into();
    task["declaration_trial"] = 1.into();
    task["scope"] = "declaration:project:jq".into();
    task["status"] = "InProgress".into();
    task["progress"]["artifacts"] = json!([]);
    task["progress"]["actions"] = json!([{
        "id":"declare","capability":"owner.declare","capability_version":"1","baseline":baseline,
        "attempts":[{"number":1,"receipt":null,"verification":null}]
    }]);
    snapshot["tasks"].as_array_mut().unwrap().push(task);
    snapshot["declarations"] = json!([{
        "task":2,"trial":1,"action":"inspect","handoff":0,"scope":"project","tool":"jq",
        "output":OUTPUT,"directory":path,"device":m.dev(),"inode":m.ino()
    }]);
    fs::write(s.file(), serde_json::to_vec(&snapshot).unwrap()).unwrap();
    let file = json!({"output":OUTPUT,"schema":1,"scope":"project","tool":"jq"});
    fs::write(s.0.join(NAME), format!("{file}\n")).unwrap();
    fs::set_permissions(s.0.join(NAME), fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn a_verified_trial_offers_one_copyable_shell_command_until_denied() {
    let s = State::new();
    declaration(&s);
    let mut snapshot = data(&s);
    snapshot["tasks"].as_array_mut().unwrap().truncate(1);
    snapshot["declarations"] = json!([]);
    fs::write(s.file(), serde_json::to_vec(&snapshot).unwrap()).unwrap();
    let before = fs::read(s.file()).unwrap();
    let report = s.ok(&["env", "show", "1"]);
    let commands: Vec<_> = report
        .lines()
        .filter(|line| line.starts_with("nix "))
        .collect();
    assert_eq!(
        commands,
        [format!(
            "nix --extra-experimental-features 'nix-command flakes' shell --offline '{OUTPUT}'"
        )]
    );
    assert!(report.contains("ordinary local access to files and network"));
    assert_eq!(fs::read(s.file()).unwrap(), before);
    s.ok(&[
        "policy",
        "set",
        "nix.try-jq",
        "--version",
        "1",
        "--decision",
        "deny",
    ]);
    let blocked = s.ok(&["env", "show", "1"]);
    assert!(blocked.contains("Verified trial: jq"));
    assert!(!blocked.lines().any(|line| line.starts_with("nix ")));
}

#[test]
fn verification_reports_the_file_the_missing_receipt_and_the_executable_separately() {
    let s = State::new();
    declaration(&s);
    let before = fs::read(s.file()).unwrap();
    let output = s
        .cli(&["env", "verify", "2"])
        .current_dir(&s.0)
        .env("PATH", &s.0)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let report = String::from_utf8(output.stdout).unwrap();
    for detail in [
        "Scope: project",
        "Trial task: 1",
        "Original write receipt: unknown",
        "File matches:",
        "First executable: unavailable",
        "Configuration source and installation history: unverified",
        OUTPUT,
    ] {
        assert!(
            report.contains(detail),
            "{detail}: {report} {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let history = s.ok(&["env", "show", "1"]);
    for detail in [
        "Recorded trial",
        "Declaration task 2 (project)",
        "Original write receipt: unknown",
        "Do not replay",
        "pikanix env reconcile 2",
        NAME,
    ] {
        assert!(history.contains(detail), "{history}");
    }
    assert!(!history.contains("env try jq") && !history.contains("env keep 1"));
    assert!(!history.lines().any(|line| line.starts_with("nix ")));
    assert!(!history.contains("env verify 2") && !history.contains("File matches:"));
    let status = s.ok(&["status"]);
    assert!(
        status.contains("env show 1") && status.contains("env reconcile 2"),
        "{status}"
    );
    assert!(!status.contains(&s.0.display().to_string()) && !status.contains("env try jq"));
    let no_path = s
        .cli(&["env", "verify", "2"])
        .current_dir(&s.0)
        .env_remove("PATH")
        .output()
        .unwrap();
    assert!(!no_path.status.success());
    let report = String::from_utf8(no_path.stdout).unwrap();
    assert!(
        report.contains("First executable: unverified (missing PATH)"),
        "{report}"
    );
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn every_linked_scope_remains_visible_after_the_trial_closes_and_permissions_change() {
    let s = State::new();
    declaration(&s);
    let mut snapshot = data(&s);
    // A later successful declaration must not hide the earlier interrupted write.
    let mut task = snapshot["tasks"][1].clone();
    let mut record = snapshot["declarations"][0].clone();
    record["task"] = 3.into();
    record["scope"] = "user".into();
    task["id"] = 3.into();
    task["scope"] = "declaration:user:jq".into();
    task["status"] = "ReadyForAcceptance".into();
    let action = &mut task["progress"]["actions"][0];
    action["baseline"] = action["baseline"]
        .as_str()
        .unwrap()
        .replace(".project.", ".user.")
        .into();
    let receipt = json!({"source":"local-owner","outcome":"succeeded","evidence":"fixture"});
    action["attempts"][0]["receipt"] = receipt.clone();
    action["attempts"][0]["verification"] = receipt;
    snapshot["tasks"].as_array_mut().unwrap().push(task);
    snapshot["declarations"]
        .as_array_mut()
        .unwrap()
        .push(record);
    fs::write(s.file(), serde_json::to_vec(&snapshot).unwrap()).unwrap();

    s.ok(&[
        "task",
        "complete",
        "1",
        "--through",
        "inspect",
        "--evidence",
        "sample accepted",
    ]);
    s.ok(&[
        "policy",
        "set",
        "nix.try-jq",
        "--version",
        "1",
        "--decision",
        "deny",
    ]);
    let mut unrelated = CREATE.to_vec();
    unrelated[5] = "declaration:project:jq";
    s.ok(&unrelated);
    fs::remove_file(s.0.join(NAME)).unwrap();
    let before = fs::read(s.file()).unwrap();
    let history = s.ok(&["env", "show", "1"]);
    for detail in [
        "Declaration task 2 (project)",
        "env reconcile 2",
        "Declaration task 3 (user)",
        "Original write receipt: recorded",
        "env verify 3",
        "pikanix.user.jq.json",
    ] {
        assert!(history.contains(detail), "{history}");
    }
    assert!(!history.contains("Declaration task 4") && !history.contains("File matches:"));
    assert!(!history.contains("env try jq") && !history.contains("env keep 1"));
    let status = s.ok(&["status"]);
    assert!(
        status.contains("env show 1") && status.contains("env reconcile 2"),
        "{status}"
    );
    assert!(!status.contains("env try jq"));
    assert_eq!(fs::read(s.file()).unwrap(), before);

    // Cancelling a declaration stops reminders without rewriting the receipt.
    s.ok(&["task", "cancel", "2"]);
    assert!(!s.ok(&["status"]).contains("env reconcile 2"));
    let history = s.ok(&["env", "show", "1"]);
    assert!(
        history.contains("Cancelled") && history.contains("Original write receipt: unknown"),
        "{history}"
    );
}

#[test]
fn an_unresolvable_search_entry_prevents_claiming_a_later_executable() {
    let s = State::new();
    declaration(&s);
    let dir = s.0.join("broken\npath");
    fs::create_dir(&dir).unwrap();
    std::os::unix::fs::symlink("jq", dir.join("jq")).unwrap();
    let bytes = fs::read(s.file()).unwrap();
    let output = s
        .cli(&["env", "verify", "2"])
        .current_dir(&s.0)
        .env(
            "PATH",
            std::env::join_paths([dir.as_path(), std::path::Path::new("/bin")]).unwrap(),
        )
        .output()
        .unwrap();
    assert!(!output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains("First executable: unverified") && text.contains("broken\\npath/jq"),
        "{text}"
    );
    assert!(
        text.contains("Original write receipt: unknown") && !text.contains("Matches jq"),
        "{text}"
    );
    assert_eq!(bytes, fs::read(s.file()).unwrap());
}

#[test]
fn drift_does_not_hide_the_path_or_print_untrusted_text() {
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
    let s = State::new();
    declaration(&s);
    let bin =
        s.0.join(std::ffi::OsStr::from_bytes(b"shadow\n\x1b[31m\xff"));
    fs::create_dir(&bin).unwrap();
    fs::write(bin.join("jq"), "#!/bin/sh\necho ran > marker\n").unwrap();
    fs::set_permissions(bin.join("jq"), fs::Permissions::from_mode(0o700)).unwrap();
    let before = fs::read(s.file()).unwrap();
    let file = s.0.join(NAME);
    for status in ["changed", "missing", "unverified"] {
        match status {
            "changed" => fs::write(&file, "private edit").unwrap(),
            "missing" => fs::remove_file(&file).unwrap(),
            _ => std::os::unix::fs::symlink(bin.join("jq"), &file).unwrap(),
        }
        let output = s
            .cli(&["env", "verify", "2"])
            .current_dir(&s.0)
            .env("PATH", &bin)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            text.contains(&format!("Declaration file: {status}")),
            "{text}"
        );
        assert!(text.contains("Original write receipt: unknown"), "{text}");
        assert!(
            text.lines()
                .any(|line| line.starts_with("First executable: ")
                    && line.contains("shadow")
                    && line.contains("/jq")),
            "{text}"
        );
        assert!(
            !text.contains("private edit") && !text.contains('\x1b') && !text.contains("shadow\n")
        );
        assert!(!s.0.join("marker").exists());
        assert_eq!(before, fs::read(s.file()).unwrap());
    }
}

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
fn scope_prompt_requires_a_terminal_and_a_current_managed_trial() {
    let s = State::new();
    let mut create = CREATE.to_vec();
    create[5] = "nix:try-jq";
    s.ok(&create);
    let before = fs::read(s.file()).unwrap();
    for args in [&["env", "keep", "1"][..], &["env", "keep", "1", "--apply"]] {
        let out = s.cli(args).output().unwrap();
        assert!(!out.status.success() && out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("--scope"));
        let text = terminal(&s, args, "project\nyes\n");
        assert!(
            text.contains("expected exactly one managed trial"),
            "{text}"
        );
        assert!(!text.contains("temporary") && !text.contains("Create this exact declaration?"));
    }
    assert_eq!(fs::read(s.file()).unwrap(), before);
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
