mod common;
use common::{CREATE, State};
use std::fs;

#[test]
fn registry_lists_pinned_local_scopes_without_creating_or_authorizing_tasks() {
    let s = State::new();
    let list = s.ok(&["capability", "list"]);
    for line in [
        "nixos.current-system\t1\tnixos:current-system",
        "nix.build-probe\t1\tnix:probe",
        "nix.try-jq\t1\tnix:try-jq",
        "nix.try-ripgrep\t1\tnix:try-ripgrep",
    ] {
        assert!(list.contains(line), "{list}");
    }
    assert!(!s.file().exists());
    let info = s.ok(&["capability", "show", "nix.build-probe"]);
    assert!(info.contains("nix:probe") && info.contains("local-only"));
    s.fails(&["capability", "show", "shell"]);
    s.ok(CREATE);
    let before = fs::read(s.file()).unwrap();
    let run = [
        "capability",
        "run",
        "1",
        "probe",
        "nix.build-probe",
        "--version",
        "1",
        "--handoff",
        "0",
    ];
    s.fails(&run);
    let mut spoof = run.to_vec();
    spoof.push("--approved");
    s.fails(&spoof);
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn revoke_resume_and_handoff_require_the_current_generation() {
    let s = State::new();
    s.ok(CREATE);
    let show = || s.ok(&["task", "show", "1"]);
    let control = |op, seq| s.ok(&["task", op, "1", "--after", seq]);
    let deny = |op, seq| s.fails(&["task", op, "1", "--after", seq]);
    deny("resume", "0");
    deny("revoke", "1");
    control("revoke", "0");
    assert!(show().contains("Status: Paused") && show().contains("Handoff: 1"));
    deny("handoff", "1");
    deny("resume", "0");
    s.fails(&[
        "action",
        "begin",
        "1",
        "x",
        "--capability",
        "foo",
        "--capability-version",
        "1",
        "--baseline",
        "a",
    ]);
    control("resume", "1");
    assert!(show().contains("Status: Created") && show().contains("Handoff: 2"));
    control("handoff", "2");
    deny("handoff", "2");
    assert!(show().contains("Handoff: 3") && show().contains("Permissions: none"));
    s.ok(&["task", "cancel", "1"]);
    deny("handoff", "3");
    deny("revoke", "3");
    deny("resume", "3");
}

#[test]
fn yq_trial_is_an_independent_fixed_operation() {
    let s = State::new();
    let list = s.ok(&["capability", "list"]);
    assert!(
        list.lines()
            .any(|line| line.starts_with("nix.try-yq-go\t1\tnix:try-yq-go\t")),
        "{list}"
    );
    assert_eq!(list.lines().count(), 10);
    s.fails(&["plan", "create", "--read-only", "nix.try-yq-go@1"]);
    assert!(!s.file().exists());
    let info = s.ok(&["capability", "show", "nix.try-yq-go"]);
    assert!(info.contains("nix:try-yq-go") && info.contains("Authorization: required"));
    s.fails(&["capability", "show", "nix.try-yq"]);
    assert!(!s.file().exists());
}

#[test]
fn first_authority_edit_preserves_exact_v2_and_never_resurrects_a_missing_store() {
    let s = State::new();
    s.ok(CREATE);
    let old = fs::read(s.file()).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&old).unwrap()["version"],
        2
    );
    let backup = s.file().with_file_name("tasks.v2.json.bak");
    s.ok(&["task", "handoff", "1", "--after", "0"]);
    assert_eq!(fs::read(&backup).unwrap(), old);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(s.file()).unwrap()).unwrap()["version"],
        3
    );
    s.ok(CREATE);
    assert_eq!(fs::read(&backup).unwrap(), old);
    fs::rename(s.file(), s.0.join("recovery")).unwrap();
    s.fails(CREATE);
    assert!(!s.file().exists());
}

#[test]
fn interrupted_v2_upgrade_rejects_conflicts_and_accepts_matching_backup() {
    let s = State::new();
    s.ok(CREATE);
    let backup = s.file().with_file_name("tasks.v2.json.bak");
    let old = fs::read(s.file()).unwrap();
    fs::copy(s.file(), &backup).unwrap();
    fs::write(&backup, b"conflict").unwrap();
    let rotate = ["task", "handoff", "1", "--after", "0"];
    s.fails(&rotate);
    assert_eq!(fs::read(s.file()).unwrap(), old);
    assert_eq!(fs::read(&backup).unwrap(), b"conflict");
    fs::write(&backup, &old).unwrap();
    s.ok(&rotate);
    assert_eq!(fs::read(&backup).unwrap(), old);
    s.fails(&rotate);
    assert!(s.ok(&["task", "show", "1"]).contains("Handoff: 1"));
}

#[test]
fn p1_pending_attempt_survives_v3_upgrade_without_dispatch() {
    let s = State::new();
    s.ok(CREATE);
    let v2 = include_str!("fixtures/tasks-v2.json").replace(
        "\"owner\": 1000",
        &format!("\"owner\": {}", rustix::process::geteuid().as_raw()),
    );
    fs::write(s.file(), &v2).unwrap();
    let detail = || s.ok(&["action", "show", "1", "before"]);
    let before = detail();
    assert!(before.contains("Attempt 1: AwaitingReceipt"));
    s.ok(&["task", "handoff", "1", "--after", "0"]);
    assert_eq!(
        fs::read_to_string(s.file().with_file_name("tasks.v2.json.bak")).unwrap(),
        v2
    );
    assert_eq!(detail(), before);
    s.ok(&[
        "action",
        "receipt",
        "1",
        "before",
        "--attempt",
        "1",
        "--outcome",
        "unknown",
        "--evidence",
        "lost",
    ]);
    assert!(detail().contains("Receipt: Unknown"));
}

fn pending_managed(s: &State) -> serde_json::Value {
    s.ok(CREATE);
    let mut state: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/tasks-v3.json")).unwrap();
    state["tasks"][0]["owner"] = rustix::process::geteuid().as_raw().into();
    state
}

#[test]
fn managed_instructions_distinguish_fencing_from_readonly_recovery() {
    let s = State::new();
    let state = pending_managed(&s);
    fs::write(s.file(), state.to_string()).unwrap();
    let show = || s.ok(&["task", "show", "1"]);
    let old = show();
    assert!(
        old.contains("local executor") && !old.contains("action verify"),
        "{old}"
    );
    assert!(old.contains("task handoff 1 --after 0"));
    assert!(!old.contains("capability reconcile"));
    let detail = s.ok(&["action", "show", "1", "before"]);
    assert!(
        detail.contains("Source: local executor")
            && detail.contains("Resource: nixos:current-system")
    );
    assert!(detail.contains("Started") && detail.contains("42"));
    s.ok(&["task", "handoff", "1", "--after", "0"]);
    let before = fs::read(s.file()).unwrap();
    let later = show();
    let (review, _) = later.split_once("capability reconcile").unwrap();
    assert!(
        review.contains("pikanix policy explain 1 nixos.current-system --version 1"),
        "{later}"
    );
    assert_eq!(before, fs::read(s.file()).unwrap());
    assert!(
        !later.contains("task handoff")
            && later.contains(
                "capability reconcile 1 before nixos.current-system --version 1 --handoff 1"
            ),
        "{later}"
    );
}

#[test]
fn inconsistent_v3_metadata_never_grants_or_rewrites_state() {
    let s = State::new();
    let valid = pending_managed(&s);
    for (field, value) in [
        ("/executor", serde_json::Value::Null),
        ("/executor", "b".repeat(32).into()),
        ("/paused", true.into()),
        ("/progress/actions/0/id", "../bad".into()),
        ("/progress/actions/0/execution/resource", "nix:probe".into()),
        ("/progress/actions/0/execution/started/handoff", 1.into()),
        ("/progress/actions/0/execution/started/expires", 0.into()),
        (
            "/progress/actions/0/execution/started/instance",
            "bad".into(),
        ),
        ("/progress/actions/0/capability_version", "2".into()),
        (
            "/progress/actions/0/attempts/0/receipt",
            serde_json::json!({"source":"local-owner","outcome":"succeeded","evidence":"fake"}),
        ),
    ] {
        let mut state = valid.clone();
        *state["tasks"][0].pointer_mut(field).unwrap() = value;
        let bytes = state.to_string();
        fs::write(s.file(), &bytes).unwrap();
        assert!(
            !s.cli(&["task", "list"]).output().unwrap().status.success(),
            "{field}"
        );
        s.fails(CREATE);
        assert_eq!(fs::read_to_string(s.file()).unwrap(), bytes);
    }
}

#[test]
fn ordinary_write_finishes_interrupted_upgrade_only_with_matching_v2_backup() {
    for matches in [true, false] {
        let s = State::new();
        s.ok(CREATE);
        let original = fs::read(s.file()).unwrap();
        let backup = s.file().with_file_name("tasks.v2.json.bak");
        fs::copy(s.file(), &backup).unwrap();
        if matches {
            s.ok(CREATE);
            let data: serde_json::Value =
                serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
            assert_eq!(data["version"], 3, "must finish the interrupted upgrade");
            s.ok(&["task", "handoff", "1", "--after", "0"]);
            assert_eq!(fs::read(&backup).unwrap(), original);
        } else {
            fs::write(&backup, b"other backup").unwrap();
            s.fails(CREATE);
            assert_eq!(fs::read(&backup).unwrap(), b"other backup");
            assert_eq!(fs::read(s.file()).unwrap(), original);
        }
    }
}

#[test]
fn manual_artifact_cannot_take_a_pending_executor_result_id() {
    let s = State::new();
    let mut state = pending_managed(&s);
    let owner =
        serde_json::json!({"source":"local-owner", "outcome":"succeeded","evidence":"manual"});
    let prior = serde_json::json!({
        "id":"manual","capability":"owner.check","capability_version":"1","baseline":"old",
        "attempts":[{"number":1,"receipt":owner,"verification":owner}]
    });
    state["tasks"][0]["progress"]["actions"]
        .as_array_mut()
        .unwrap()
        .insert(0, prior);
    fs::write(s.file(), state.to_string()).unwrap();
    let add = |id: &str| {
        s.cli(&[
            "artifact",
            "add",
            "1",
            id,
            "--action",
            "manual",
            "--attempt",
            "1",
            "--version",
            "1",
            "--reference",
            "sample",
            "--retain-until",
            "2000000000",
        ])
        .output()
        .unwrap()
    };
    assert!(add("result.unrelated").status.success());
    let before = fs::read(s.file()).unwrap();
    assert!(!add("result.before").status.success());
    assert_eq!(before, fs::read(s.file()).unwrap());
    s.ok(&["task", "handoff", "1", "--after", "0"]);
    assert!(
        s.ok(&["task", "show", "1"])
            .contains("capability reconcile")
    );
}
