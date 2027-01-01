mod common;

use common::{CREATE, State};
use serde_json::{Value, json};
use std::fs;

const OLD: [&str; 5] = [
    include_str!("fixtures/tasks-v1.json"),
    include_str!("fixtures/tasks-v2.json"),
    include_str!("fixtures/tasks-v3.json"),
    include_str!("fixtures/tasks-v4.json"),
    include_str!("fixtures/tasks-v5-diagnostic.json"),
];

fn local(raw: &str) -> String {
    let uid = rustix::process::geteuid().as_raw();
    raw.replace("1000", &uid.to_string())
}

fn sample(raw: &str) -> Value {
    serde_json::from_str(&local(raw)).unwrap()
}

fn install(bytes: &[u8]) -> State {
    let s = State::new();
    s.ok(CREATE);
    fs::write(s.file(), bytes).unwrap();
    s
}

fn views(s: &State, old: &Value) -> Vec<String> {
    let mut views = vec![
        s.ok(&["task", "show", "1"]),
        s.ok(&["session", "list"]),
        s.ok(&["policy", "list"]),
    ];
    if let Some(id) = old["tasks"][0]["progress"]["actions"][0]["id"].as_str() {
        views.push(s.ok(&["action", "show", "1", id]));
    }
    if old["sessions"]["records"][0].is_object() {
        views.push(s.ok(&["session", "show", "1"]));
    }
    views
}

// The only additions allowed in a direct upgrade of these single-task
// fixtures are the empty fields introduced after the source version.
fn expected(mut data: Value) -> Value {
    let version = data["version"].as_u64().unwrap();
    if version == 1 {
        data["tasks"][0]["progress"] = json!({
            "actions": [], "artifacts": [], "completion_evidence": null
        });
    }
    if version < 3 {
        data["tasks"][0]["paused"] = false.into();
    }
    if version < 4 {
        data["tasks"][0]["context"] = json!({"agent":null, "session":null});
        data["sessions"] = json!({"version":1, "records":[]});
    }
    if version < 5 {
        data["tasks"][0]["authority"] = json!({"revision":0, "approval":null});
        data["policy"] = json!({"version":1, "owner":data["tasks"][0]["owner"], "rules":[]});
    }
    data["checks"] = json!([]);
    data["declarations"] = json!([]);
    data["version"] = 10.into();
    data
}

fn round_trip(bytes: &[u8]) {
    let old: Value = serde_json::from_slice(bytes).unwrap();
    let source = old["version"].as_u64().unwrap();
    let s = install(bytes);
    let backup = s.file().with_file_name(format!("tasks.v{source}.json.bak"));
    let before = views(&s, &old);
    assert_eq!(fs::read(s.file()).unwrap(), bytes);
    assert!(!backup.exists());

    // An unrelated deny rule forces v10 without touching the task's scope.
    s.ok(&[
        "policy",
        "set",
        "nix.try-yq-go",
        "--version",
        "1",
        "--decision",
        "deny",
    ]);
    assert_eq!(fs::read(&backup).unwrap(), bytes);
    let migrated: Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    let mut wanted = expected(old.clone());
    wanted["policy"]["rules"] = json!([{
        "capability":"nix.try-yq-go", "resource":"nix:try-yq-go", "version":"1",
        "agent":null, "decision":"deny"
    }]);
    assert_eq!(migrated, wanted, "upgrade from v{source}");

    // A second process reads the new format and writes it again.
    s.ok(&["policy", "remove", "nix.try-yq-go", "--version", "1"]);
    wanted["policy"]["rules"] = json!([]);
    let saved = fs::read(s.file()).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&saved).unwrap(), wanted);
    assert_eq!(views(&s, &old), before, "round trip from v{source}");
    assert_eq!(fs::read(s.file()).unwrap(), saved);
    assert_eq!(fs::read(backup).unwrap(), bytes);
    assert_eq!(fs::read_dir(s.file().parent().unwrap()).unwrap().count(), 2);
}

#[test]
fn every_legacy_fixture_round_trips_without_reassigning_or_replaying_work() {
    for raw in OLD {
        round_trip(local(raw).as_bytes());
    }
}

#[test]
fn every_legal_manual_receipt_and_verification_pair_survives_migration() {
    let observation = |result: Option<&str>, evidence: &str| {
        result
            .map(|outcome| json!({"source":"local-owner", "outcome":outcome, "evidence":evidence}))
    };
    for receipt in [
        None,
        Some("unknown"),
        Some("succeeded"),
        Some("failed"),
        Some("not-run"),
    ] {
        let mut conclusions = vec![(
            None,
            if receipt.is_some() {
                "NeedsReview"
            } else {
                "InProgress"
            },
        )];
        for (outcome, status) in [
            ("succeeded", "ReadyForAcceptance"),
            ("failed", "Failed"),
            ("not-run", "Retryable"),
        ] {
            if receipt == Some("unknown")
                || receipt == Some(outcome)
                || (receipt == Some("succeeded") && outcome == "failed")
            {
                conclusions.push((Some(outcome), status));
            }
        }
        for (check, status) in conclusions {
            let mut old = sample(OLD[1]);
            let task = &mut old["tasks"][0];
            task["status"] = status.into();
            task["progress"]["actions"][0]["attempts"][0] = json!({
                "number":1, "receipt":observation(receipt, "原回执"),
                "verification":observation(check, "独立核验")
            });
            round_trip(&serde_json::to_vec(&old).unwrap());
        }
    }
}

fn reject(data: Value, reason: &str) {
    let bytes = serde_json::to_vec(&data).unwrap();
    let s = install(&bytes);
    let result = s.cli(&["task", "list"]).output().unwrap();
    assert!(
        !result.status.success() && result.stdout.is_empty(),
        "{data}"
    );
    assert!(
        String::from_utf8_lossy(&result.stderr).contains(reason),
        "{data}: {result:?}"
    );
    s.fails(CREATE);
    assert_eq!(fs::read(s.file()).unwrap(), bytes);
    assert_eq!(fs::read_dir(s.file().parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn unknown_fields_and_wrong_types_never_get_normalized_by_a_write() {
    for raw in OLD {
        let old = sample(raw);
        let mut extra = old.clone();
        extra["tasks"][0]["future"] = Value::Null;
        reject(extra, "unknown field");
        let mut wrong = old;
        wrong["tasks"][0]["handoff"] = "0".into();
        reject(wrong, "invalid type");
    }
    let mut nested = sample(OLD[3]);
    nested["tasks"][0]["progress"]["actions"][0]["attempts"][0]["trusted"] = true.into();
    reject(nested, "unknown field");
    let mut future = sample(OLD[4]);
    future["tasks"][0]["progress"]["actions"][0]["attempts"][0]["receipt"]["outcome"] =
        "maybe".into();
    reject(future, "unknown observation outcome");
    let mut session = sample(OLD[3]);
    session["sessions"]["version"] = 2.into();
    reject(session, "unsupported session version");
    let mut planner = sample(OLD[3]);
    planner["tasks"][0]["context"]["agent"] = "future".into();
    reject(planner, "unknown agent");
}

#[test]
fn newer_fields_and_managed_values_cannot_be_backdated() {
    let mut v1 = sample(OLD[0]);
    v1["tasks"][0]["progress"] = json!({"actions":[], "artifacts":[], "completion_evidence":null});
    reject(v1, "progress does not match storage version");
    let mut v2 = sample(OLD[1]);
    v2["tasks"][0]["paused"] = false.into();
    reject(v2, "unsupported task state");
    let mut v3 = sample(OLD[2]);
    v3["tasks"][0]["context"] = json!({"agent":null,"session":null});
    reject(v3, "task context does not match storage version");
    let mut v4 = sample(OLD[3]);
    v4["tasks"][0]["authority"] = json!({"revision":0,"approval":null});
    reject(v4, "task authority does not match storage version");

    let mut managed = sample(OLD[2]);
    let task = &mut managed["tasks"][0];
    task["scope"] = "systemd:critical-services".into();
    let action = &mut task["progress"]["actions"][0];
    action["capability"] = "systemd.critical-services".into();
    action["execution"]["resource"] = "systemd:critical-services".into();
    reject(managed, "critical service checks and authority require v9");
}
