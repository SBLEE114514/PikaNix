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
const YQ_OUTPUT: &str = "/nix/store/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-yq-go-4.45.1";
const YQ_NAME: &str = "pikanix.project.yq-go.json";

#[test]
fn status_preserves_unfinished_trial_identity_without_offering_a_duplicate_or_running_it() {
    let s = State::new();
    let _socket = local_socket(&s);
    terminal(&s, &["env", "try", "jq"], "\n");
    let before = fs::read(s.file()).unwrap();
    let text = s.ok(&["status"]);
    assert!(
        text.contains("jq same-scope task 1 (Created); unverified, no managed trial evidence."),
        "{text}"
    );
    assert!(
        text.contains("pikanix env resume 1") && !text.contains("pikanix env try jq"),
        "{text}"
    );
    assert!(
        !text.contains("env show 1") && !text.contains("Verified trial"),
        "{text}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), before);
    s.ok(&["task", "revoke", "1", "--after", "0"]);
    let paused = s.ok(&["status"]);
    assert!(paused.contains("pikanix task show 1"), "{paused}");
    assert!(
        paused.contains("jq same-scope task 1 (Paused); unverified, no managed trial evidence."),
        "{paused}"
    );
    assert!(
        !paused.contains("env resume 1") && !paused.contains("env try jq"),
        "{paused}"
    );
}

#[test]
fn a_blocked_same_scope_task_offers_inspection_instead_of_dispatch() {
    let s = State::new();
    let mut create = CREATE.to_vec();
    create[5] = "nix:try-jq";
    s.ok(&create);
    let offline = s.ok(&["status"]);
    assert!(
        offline.contains("jq same-scope task 1 (Created); unverified, no managed trial evidence."),
        "{offline}"
    );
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
        denied.contains("jq same-scope task 1 (Created); unverified, no managed trial evidence."),
        "{denied}"
    );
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

// Reuse the verified jq fixture, then rewrite only the tool-specific facts.
fn yq_declaration(s: &State) {
    use std::os::unix::fs::PermissionsExt;
    declaration(s);
    let mut snapshot = data(s);
    snapshot["version"] = 10.into();
    let trial = &mut snapshot["tasks"][0];
    trial["scope"] = "nix:try-yq-go".into();
    let action = &mut trial["progress"]["actions"][0];
    let baseline = action["baseline"]
        .as_str()
        .unwrap()
        .replace(OUTPUT, YQ_OUTPUT);
    let reference = format!("pikanix:report:v1:1/inspect | {baseline}");
    action["capability"] = "nix.try-yq-go".into();
    action["baseline"] = baseline.into();
    action["execution"]["resource"] = "nix:try-yq-go".into();
    action["execution"]["facts"] = json!({"v1":{"trial":{"output":YQ_OUTPUT,"sample":"8080"}}});
    action["attempts"][0]["verification"]["evidence"] = reference.clone().into();
    trial["progress"]["artifacts"][0]["reference"] = reference.into();
    let declaration = &mut snapshot["tasks"][1];
    declaration["scope"] = "declaration:project:yq-go".into();
    let action = &mut declaration["progress"]["actions"][0];
    let baseline = action["baseline"]
        .as_str()
        .unwrap()
        .replace(NAME, YQ_NAME)
        .replace(OUTPUT, YQ_OUTPUT);
    action["baseline"] = baseline.into();
    let record = &mut snapshot["declarations"][0];
    record["tool"] = "yq-go".into();
    record["output"] = YQ_OUTPUT.into();
    fs::write(s.file(), serde_json::to_vec(&snapshot).unwrap()).unwrap();
    fs::remove_file(s.0.join(NAME)).unwrap();
    let file = json!({"output":YQ_OUTPUT,"schema":1,"scope":"project","tool":"yq-go"});
    fs::write(s.0.join(YQ_NAME), format!("{file}\n")).unwrap();
    fs::set_permissions(s.0.join(YQ_NAME), fs::Permissions::from_mode(0o600)).unwrap();
}

// Keep only the verified jq trial task, without its declaration task or file.
fn trial_only_state(s: &State) -> Value {
    declaration(s);
    let mut snapshot = data(s);
    snapshot["tasks"].as_array_mut().unwrap().truncate(1);
    snapshot["declarations"] = json!([]);
    fs::remove_file(s.0.join(NAME)).unwrap();
    snapshot
}

// Managed execution exists, but the receipt is still pending (not verified).
fn pending_trial(s: &State) {
    let mut snapshot = trial_only_state(s);
    let trial = &mut snapshot["tasks"][0];
    let instance = trial["progress"]["actions"][0]["execution"]["started"]["instance"]
        .as_str()
        .unwrap()
        .to_string();
    {
        let action = &mut trial["progress"]["actions"][0];
        action["execution"]["checked"] = Value::Null;
        action["execution"].as_object_mut().unwrap().remove("facts");
        action["attempts"][0]["receipt"] = Value::Null;
        action["attempts"][0]["verification"] = Value::Null;
    }
    trial["progress"]["artifacts"] = json!([]);
    trial["executor"] = instance.into();
    trial["status"] = "NeedsReview".into();
    fs::write(s.file(), serde_json::to_vec(&snapshot).unwrap()).unwrap();
}

// A managed trial approval exists, but no trial action was executed.
fn approved_trial(s: &State) {
    let mut snapshot = trial_only_state(s);
    let trial = &mut snapshot["tasks"][0];
    trial["progress"]["actions"] = json!([]);
    trial["progress"]["artifacts"] = json!([]);
    trial["status"] = "Created".into();
    trial["authority"]["approval"] = json!({
        "task":1,"handoff":0,"agent":null,"capability":"nix.try-jq",
        "version":"1","resource":"nix:try-jq","baseline":"manual approval"
    });
    fs::write(s.file(), serde_json::to_vec(&snapshot).unwrap()).unwrap();
}

#[test]
fn managed_trial_history_distinguishes_approved_and_pending_from_verified() {
    for (fixture, status) in [
        (approved_trial as fn(&State), "Created"),
        (pending_trial, "NeedsReview"),
    ] {
        let s = State::new();
        fixture(&s);
        let before = fs::read(s.file()).unwrap();
        let history = s.ok(&["env", "history", "jq"]);
        assert!(
            history.contains(&format!("Trial task 1   jq   {status}   result unverified")),
            "{history}"
        );
        assert!(history.contains("pikanix task show 1"), "{history}");
        let summary = s.ok(&["status"]);
        assert!(
            summary.contains(&format!("jq trial task 1 ({status}); result unverified.")),
            "{summary}"
        );
        assert!(!summary.contains("pikanix env show 1"), "{summary}");
        s.fails(&["env", "show", "1"]);
        assert_eq!(fs::read(s.file()).unwrap(), before);
    }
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

#[test]
fn which_reports_the_first_hit_without_running_it_or_opening_state() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process::Command;

    let s = State::new();
    let first = s.0.join("first");
    let second = s.0.join("second");
    let target = s.0.join("target-rg");
    let link = first.join("rg");
    let marker = s.0.join("marker");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    // An absolute interpreter and builtin printf let the control run write its
    // marker even when PATH contains no external command.
    fs::write(
        &target,
        format!("#!/bin/sh\nprintf ran > '{}'\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(&target, &link).unwrap();
    let shadow = second.join("rg");
    fs::write(&shadow, "#!/bin/sh\nprintf shadowed > /dev/null\n").unwrap();
    fs::set_permissions(&shadow, fs::Permissions::from_mode(0o755)).unwrap();

    // First prove the fixture really writes its marker when actually run.
    let control = Command::new("/bin/sh")
        .arg(&target)
        .env_clear()
        .output()
        .unwrap();
    assert!(control.status.success(), "{control:?}");
    assert!(marker.exists());
    fs::remove_file(&marker).unwrap();

    let result = s
        .cli(&["env", "which", "rg"])
        .env_clear()
        .env("PATH", std::env::join_paths([&first, &second]).unwrap())
        .output()
        .unwrap();
    let text = common::success(result);
    assert!(text.contains("this process's PATH"), "{text}");
    assert!(text.contains(link.to_str().unwrap()) && text.contains(target.to_str().unwrap()));
    assert!(!text.contains(second.to_str().unwrap()));
    assert!(!marker.exists());
    assert!(!s.file().parent().unwrap().exists());

    // With a reachable state directory, a query still opens no state.
    let again = s
        .cli(&["env", "which", "rg"])
        .env("PATH", std::env::join_paths([&first, &second]).unwrap())
        .output()
        .unwrap();
    let text = common::success(again);
    assert!(text.contains(target.to_str().unwrap()), "{text}");
    assert!(!marker.exists());
    assert!(!s.0.join("pikanix").exists());
}

#[test]
fn which_distinguishes_missing_and_uncertain_search() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::Path;

    let s = State::new();
    let output = |args: &[&str], path: Option<&std::path::Path>, cwd: Option<&std::path::Path>| {
        let mut command = s.cli(args);
        if let Some(path) = path {
            command.env("PATH", path);
        }
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        command.output().unwrap()
    };
    let all = |out: &std::process::Output| {
        format!(
            "{}{}",
            String::from_utf8(out.stdout.clone()).unwrap(),
            String::from_utf8(out.stderr.clone()).unwrap()
        )
    };

    // A missing PATH is reported separately from a search with no hit.
    let out = s.cli(&["env", "which", "rg"]).env_clear().output().unwrap();
    assert!(!out.status.success());
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("missing PATH"), "{text}");
    assert!(!text.contains("Store entry: \""), "{text}");
    assert!(!s.file().parent().unwrap().exists());

    // A miss names no hit and does not dump the whole PATH.
    let empty_one = s.0.join("empty-one");
    let empty_two = s.0.join("empty-two");
    fs::create_dir(&empty_one).unwrap();
    fs::create_dir(&empty_two).unwrap();
    let miss = std::env::join_paths([&empty_one, &empty_two]).unwrap();
    let out = output(&["env", "which", "rg"], Some(Path::new(&miss)), None);
    assert!(!out.status.success());
    let text = all(&out);
    assert!(text.contains("no executable"), "{text}");
    assert!(
        !text.contains(empty_one.to_str().unwrap()) && !text.contains(empty_two.to_str().unwrap()),
        "{text}"
    );

    // Empty components and relative entries resolve from the child's cwd.
    let cwd = s.0.join("cwd");
    let relative = cwd.join("bin");
    fs::create_dir_all(&relative).unwrap();
    let cwd_hit = cwd.join("rg");
    let relative_hit = relative.join("rg");
    for hit in [&cwd_hit, &relative_hit] {
        fs::write(hit, "#!/bin/sh\n").unwrap();
        fs::set_permissions(hit, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let out = output(&["env", "which", "rg"], Some(Path::new(":bin")), Some(&cwd));
    let text = common::success(out);
    assert!(text.contains("First executable: \"rg\""), "{text}");
    assert!(text.contains(cwd_hit.to_str().unwrap()), "{text}");
    assert!(!text.contains(relative_hit.to_str().unwrap()), "{text}");
    let out = output(&["env", "which", "rg"], Some(Path::new("bin")), Some(&cwd));
    let text = common::success(out);
    assert!(text.contains("First executable: \"bin/rg\""), "{text}");
    assert!(text.contains(relative_hit.to_str().unwrap()), "{text}");

    // A non-executable file does not shadow a later executable.
    let noexec_dir = s.0.join("noexec");
    let executable_dir = s.0.join("executable");
    fs::create_dir(&noexec_dir).unwrap();
    fs::create_dir(&executable_dir).unwrap();
    let noexec = noexec_dir.join("rg");
    fs::write(&noexec, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&noexec, fs::Permissions::from_mode(0o644)).unwrap();
    let chosen = executable_dir.join("rg");
    fs::write(&chosen, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&chosen, fs::Permissions::from_mode(0o755)).unwrap();
    let first_two = std::env::join_paths([&noexec_dir, &executable_dir]).unwrap();
    let out = output(&["env", "which", "rg"], Some(Path::new(&first_two)), None);
    let text = common::success(out);
    assert!(text.contains(chosen.to_str().unwrap()), "{text}");
    assert!(!text.contains(noexec.to_str().unwrap()), "{text}");

    // A broken link is an ordinary miss and is skipped.
    let broken = s.0.join("broken");
    fs::create_dir(&broken).unwrap();
    symlink("missing", broken.join("rg")).unwrap();
    let broken_then = std::env::join_paths([&broken, &executable_dir]).unwrap();
    let out = output(&["env", "which", "rg"], Some(Path::new(&broken_then)), None);
    let text = common::success(out);
    assert!(text.contains(chosen.to_str().unwrap()), "{text}");
    let out = output(&["env", "which", "rg"], Some(&broken), None);
    assert!(!out.status.success());
    assert!(all(&out).contains("no executable"), "{}", all(&out));

    // A link loop leaves precedence unknown and does not fall through.
    let looping = s.0.join("looping");
    fs::create_dir(&looping).unwrap();
    symlink("rg", looping.join("rg")).unwrap();
    let loop_then = std::env::join_paths([&looping, &executable_dir]).unwrap();
    let out = output(&["env", "which", "rg"], Some(Path::new(&loop_then)), None);
    assert!(!out.status.success());
    let text = all(&out);
    assert!(
        text.contains("unverified") && text.contains("looping"),
        "{text}"
    );
    assert!(!text.contains(chosen.to_str().unwrap()), "{text}");
    assert!(!text.contains("Store entry: \""), "{text}");

    // Newline, ESC and non-UTF-8 bytes appear only as explicit escapes, and
    // the unrelated PATH entry is not printed.
    let odd = s.0.join(OsStr::from_bytes(b"odd\n\x1b[31m\xff"));
    fs::create_dir(&odd).unwrap();
    symlink("rg", odd.join("rg")).unwrap();
    let sentinel = s.0.join("sentinel");
    fs::create_dir(&sentinel).unwrap();
    let escape_path = std::env::join_paths([&odd, &sentinel]).unwrap();
    let out = s
        .cli(&["env", "which", "rg"])
        .env("PATH", &escape_path)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let text = all(&out);
    assert!(text.contains("/rg"), "{text}");
    assert!(
        text.contains("\\n") && text.contains("\\u{1b}") && text.contains("\\xFF"),
        "{text}"
    );
    assert!(!text.contains('\x1b'), "{text}");
    assert!(!text.contains("odd\n"), "{text}");
    assert!(!text.contains(sentinel.to_str().unwrap()), "{text}");
    assert!(!text.contains("Store entry: \""), "{text}");

    // Paths, empty names, wildcards and smuggled arguments are rejected.
    for program in [
        "",
        "/usr/bin/rg",
        "../rg",
        "rg*",
        "rg;true",
        "rg -n",
        "rg\n\x1b",
        "a/b",
        ".rg",
    ] {
        let out = s
            .cli(&["env", "which", program])
            .env_clear()
            .output()
            .unwrap();
        assert!(!out.status.success(), "{program:?}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(stderr.contains("program name"), "{program:?}: {stderr}");
        assert!(
            !stderr.contains('\x1b') && !stderr.contains("rg\n"),
            "{program:?}: {stderr}"
        );
    }
    let out = s
        .cli(&["env", "which", "--", "-rg"])
        .env_clear()
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("program name")
    );
    for args in [
        &["env", "which"][..],
        &["env", "which", "rg", "extra"][..],
        &["env", "which", "rg", "--program", "jq"][..],
        &["env", "which", "-rg"][..],
    ] {
        s.fails(args);
    }
    assert!(!s.0.join("pikanix").exists());
}

#[test]
fn yq_trial_names_are_exact_and_which_stays_local_and_read_only() {
    let s = State::new();
    assert!(
        s.ok(&["env", "history", "yq-go"])
            .contains("No saved tool trials")
    );
    s.fails(&["env", "history", "yq"]);
    s.fails(&["env", "try", "yq"]);
    s.fails(&["env", "try", "yq-go", "--", "extra"]);
    assert!(!s.file().exists());
    let _socket = local_socket(&s);
    let text = terminal(&s, &["env", "try", "yq-go"], "");
    assert!(
        text.contains("Trial task 1") && text.contains("nix.try-yq-go@1"),
        "{text}"
    );
    let first = data(&s);
    assert_eq!(first["tasks"][0]["scope"], "nix:try-yq-go");
    assert_eq!(first["tasks"][0]["status"], "Created");
    assert_eq!(first["tasks"][0]["context"]["agent"], Value::Null);
    assert_eq!(first["tasks"].as_array().unwrap().len(), 1);
    assert!(first["version"].as_u64().unwrap() < 10);
    let before = fs::read(s.file()).unwrap();
    let history = s.ok(&["env", "history", "yq-go"]);
    for detail in [
        "Same-scope task 1   yq-go   Created   unverified, no managed trial evidence",
        "pikanix task show 1",
    ] {
        assert!(history.contains(detail), "{detail}: {history}");
    }
    assert!(
        !history.contains("Trial task")
            && !history.contains("result verified")
            && !history.contains("env show 1"),
        "{history}"
    );
    assert!(
        s.ok(&["env", "history", "jq"])
            .contains("No saved tool trials")
    );
    assert!(
        s.ok(&["env", "history", "ripgrep"])
            .contains("No saved tool trials")
    );
    let status = s.ok(&["status", "--all"]);
    assert!(
        status.contains("nix.try-yq-go@1") && status.contains("tryYqGoUsers"),
        "{status}"
    );
    let status = s.ok(&["status"]);
    assert!(
        status
            .contains("yq-go same-scope task 1 (Created); unverified, no managed trial evidence."),
        "{status}"
    );
    assert!(status.contains("pikanix env resume 1"), "{status}");
    assert!(!status.contains("env show 1"), "{status}");
    // `env which yq` is a PATH-only query, not a lookup of the yq-go trial.
    let empty = s.0.join("empty-path");
    fs::create_dir(&empty).unwrap();
    let out = s
        .cli(&["env", "which", "yq"])
        .current_dir(&s.0)
        .env("PATH", &empty)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let text = format!(
        "{}{}",
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap()
    );
    assert!(text.contains("no executable"), "{text}");
    assert!(!text.contains("Store entry: \""), "{text}");
    assert_eq!(fs::read(s.file()).unwrap(), before);
    // Explicit resume keeps the original number without claiming verification.
    let resumed = terminal(&s, &["env", "resume", "1"], "");
    assert!(resumed.contains("Task 1"), "{resumed}");
    assert!(!resumed.contains("Verified trial"), "{resumed}");
    assert_eq!(fs::read(s.file()).unwrap(), before);
    // The trial stays unverified until the executor runs it.
    s.fails(&["env", "show", "1"]);
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn yq_history_show_and_inspection_use_their_own_names_and_scope() {
    use std::os::unix::fs::PermissionsExt;

    let s = State::new();
    yq_declaration(&s);
    let before = fs::read(s.file()).unwrap();
    let history = s.ok(&["env", "history", "yq-go"]);
    for detail in [
        "Trial task 1   yq-go   ReadyForAcceptance   result verified",
        "Declaration task 2   project   InProgress   receipt unknown",
    ] {
        assert!(history.contains(detail), "{detail}: {history}");
    }
    assert!(
        s.ok(&["env", "history", "jq"])
            .contains("No saved tool trials")
    );
    let show = s.ok(&["env", "show", "1"]);
    for detail in [
        "Verified trial: yq-go",
        "Declaration task 2 (project)",
        "Original write receipt: unknown",
        YQ_NAME,
    ] {
        assert!(show.contains(detail), "{detail}: {show}");
    }
    let resumed = terminal(&s, &["env", "resume", "1"], "");
    assert!(resumed.contains("Verified trial: yq-go"), "{resumed}");
    let reconcile = s
        .cli(&["env", "reconcile", "2"])
        .current_dir(&s.0)
        .output()
        .unwrap();
    assert!(!reconcile.status.success());
    let text = String::from_utf8(reconcile.stdout).unwrap();
    for detail in [
        "Declaration task: 2".to_string(),
        "Trial task: 1".to_string(),
        "Scope: project".to_string(),
        format!("File matches: {YQ_NAME}"),
        format!("Output: {YQ_OUTPUT}"),
    ] {
        assert!(text.contains(&detail), "{detail}: {text}");
    }
    let bin = s.0.join("yq-bin");
    fs::create_dir(&bin).unwrap();
    fs::write(bin.join("yq"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(bin.join("yq"), fs::Permissions::from_mode(0o755)).unwrap();
    let verify = s
        .cli(&["env", "verify", "2"])
        .current_dir(&s.0)
        .env("PATH", &bin)
        .output()
        .unwrap();
    assert!(!verify.status.success());
    let text = String::from_utf8(verify.stdout).unwrap();
    for detail in [
        format!("Expected executable: {YQ_OUTPUT}/bin/yq"),
        "Search: this process's PATH".to_string(),
        "First executable:".to_string(),
        "Configuration source and installation history: unverified".to_string(),
    ] {
        assert!(text.contains(&detail), "{detail}: {text}");
    }
    assert_eq!(fs::read(s.file()).unwrap(), before);
    let status = s.ok(&["status"]);
    assert!(status.contains("env show 1"), "{status}");
}
