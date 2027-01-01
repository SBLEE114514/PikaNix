//! Version gate for the third fixed tool. Pre-yq snapshots must never gain
//! authority from a later registry entry.
use super::{STATE, Store, V8_BACKUP, V9_BACKUP, tests::temporary_store};
use crate::{
    application::{plan, task::Repository},
    domain::{
        action::{Action, Attempt, Execution, Intent, Observation, Outcome, Stamp},
        capability::{
            Capability::{self, CriticalServices},
            Tool,
        },
        policy::{Approval, Decision},
    },
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

const SYSTEM: &str = "/nix/store/55555555555555555555555555555555-nixos-system-original";
const YQ_OUTPUT: &str = "/nix/store/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-yq-go-4.45.1";
const YQ_TRIAL: Capability = Capability::Trial(Tool::YqGo);

fn data(store: &Store) -> Value {
    serde_json::from_slice(&fs::read(store.dir.join(STATE)).unwrap()).unwrap()
}

fn save(store: &Store, state: &Value) {
    let path = store.dir.join(STATE);
    fs::write(&path, serde_json::to_vec(state).unwrap()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn rejection<T>(result: Result<T>) -> String {
    match result {
        Err(error) => error.to_string(),
        Ok(_) => panic!("expected rejection"),
    }
}

fn v8() -> Store {
    let store = temporary_store();
    store
        .set_rule(Capability::Trial(Tool::Jq), None, Some(Decision::Allow))
        .unwrap();
    assert_eq!(data(&store)["version"], 8);
    store
}

fn v9() -> Store {
    let store = v8();
    store
        .set_rule(CriticalServices, None, Some(Decision::Deny))
        .unwrap();
    assert_eq!(data(&store)["version"], 9);
    store
}

fn forged_rule(version: u32) -> (Store, Vec<u8>) {
    let store = if version == 9 { v9() } else { v8() };
    let mut state = data(&store);
    let rule = state["policy"]["rules"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["capability"] == "nix.try-jq")
        .unwrap();
    rule["capability"] = "nix.try-yq-go".into();
    rule["resource"] = "nix:try-yq-go".into();
    let bytes = serde_json::to_vec(&state).unwrap();
    fs::write(store.dir.join(STATE), &bytes).unwrap();
    (store, bytes)
}

fn approval_v10() -> Store {
    let store = v8();
    store
        .insert(plan::request(YQ_TRIAL), Default::default())
        .unwrap();
    let identity = store.planning_snapshot().unwrap().identity;
    let baseline = format!("{SYSTEM} | trial={YQ_OUTPUT}");
    store
        .guarded_at(identity, 1, None, |task, _| {
            task.authority.approval = Some(Approval {
                capability: YQ_TRIAL,
                baseline,
            });
            Ok(())
        })
        .unwrap();
    assert_eq!(data(&store)["version"], 10);
    store
}

fn pending_yq_v10() -> Store {
    let store = v8();
    store
        .insert(plan::request(YQ_TRIAL), Default::default())
        .unwrap();
    let identity = store.planning_snapshot().unwrap().identity;
    let instance = "a".repeat(32);
    let baseline = format!("{SYSTEM} | trial={YQ_OUTPUT}");
    store
        .guarded_at(identity, 1, None, |task, _| {
            task.executor = Some(instance.clone());
            task.actions.push(Action {
                intent: Intent {
                    id: "try".into(),
                    capability: "nix.try-yq-go".into(),
                    capability_version: "1".into(),
                    baseline,
                },
                attempts: vec![Attempt::default()],
                execution: Some(Execution {
                    resource: "nix:try-yq-go".into(),
                    started: Stamp {
                        instance: instance.clone(),
                        handoff: 0,
                        expires: 200,
                    },
                    checked: None,
                    facts: None,
                }),
            });
            Ok(())
        })
        .unwrap();
    assert_eq!(data(&store)["version"], 10);
    store
}

fn yq_declaration_state(store: &Store) -> Value {
    let mut snapshot: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/tasks-v5-diagnostic.json"
    ))
    .unwrap();
    let m = fs::metadata(&store.dir).unwrap();
    snapshot["version"] = 10.into();
    snapshot["checks"] = json!([]);
    snapshot["policy"]["owner"] = m.uid().into();
    let trial = &mut snapshot["tasks"][0];
    trial["owner"] = m.uid().into();
    trial["scope"] = "nix:try-yq-go".into();
    trial["authority"]["approval"] = Value::Null;
    let action = &mut trial["progress"]["actions"][0];
    let baseline = format!(
        "{} | trial={YQ_OUTPUT}",
        action["baseline"].as_str().unwrap()
    );
    let reference = format!("pikanix:report:v1:1/inspect | {baseline}");
    action["capability"] = "nix.try-yq-go".into();
    action["baseline"] = baseline.into();
    action["execution"]["resource"] = "nix:try-yq-go".into();
    action["execution"]["facts"] = json!({"v1":{"trial":{"output":YQ_OUTPUT,"sample":"8080"}}});
    action["attempts"][0]["verification"]["evidence"] = reference.clone().into();
    trial["progress"]["artifacts"][0]["reference"] = reference.into();
    let mut task = trial.clone();
    let path = fs::canonicalize(&store.dir).unwrap();
    let baseline = format!(
        "absent: pikanix.project.yq-go.json in {} ({}:{}) | trial=1/inspect@0 | {YQ_OUTPUT}",
        path.display(),
        m.dev(),
        m.ino()
    );
    task["id"] = 2.into();
    task["declaration_trial"] = 1.into();
    task["scope"] = "declaration:project:yq-go".into();
    task["status"] = "InProgress".into();
    task["progress"]["artifacts"] = json!([]);
    task["progress"]["actions"] = json!([{
        "id":"declare","capability":"owner.declare","capability_version":"1","baseline":baseline,
        "attempts":[{"number":1,"receipt":null,"verification":null}]
    }]);
    snapshot["tasks"].as_array_mut().unwrap().push(task);
    snapshot["declarations"] = json!([{
        "task":2,"trial":1,"action":"inspect","handoff":0,"scope":"project","tool":"yq-go",
        "output":YQ_OUTPUT,"directory":path,"device":m.dev(),"inode":m.ino()
    }]);
    snapshot
}

#[test]
fn yq_authority_never_loads_from_pre_yq_snapshots() {
    for version in [8, 9] {
        let (store, original) = forged_rule(version);
        let error = rejection(store.list());
        assert!(error.contains("yq-go") && error.contains("v10"), "{error}");
        assert_eq!(fs::read(store.dir.join(STATE)).unwrap(), original);
        let error = rejection(store.create_session());
        assert!(error.contains("yq-go") && error.contains("v10"), "{error}");
        assert_eq!(fs::read(store.dir.join(STATE)).unwrap(), original);
        fs::remove_dir_all(store.dir).unwrap();
    }
    let stores = [approval_v10(), pending_yq_v10(), {
        let store = temporary_store();
        let state = yq_declaration_state(&store);
        save(&store, &state);
        store
    }];
    for (index, store) in stores.into_iter().enumerate() {
        let loaded = store.planning_snapshot();
        assert!(
            loaded.is_ok(),
            "store {index}: {:?}",
            loaded.err().map(|error| format!("{error:#}"))
        );
        let state = data(&store);
        for version in [8, 9] {
            let mut old = state.clone();
            old["version"] = version.into();
            let bytes = serde_json::to_vec(&old).unwrap();
            save(&store, &old);
            let error = rejection(store.list());
            assert!(error.contains("yq-go") && error.contains("v10"), "{error}");
            assert_eq!(fs::read(store.dir.join(STATE)).unwrap(), bytes);
        }
        fs::remove_dir_all(store.dir).unwrap();
    }
    // Existing jq, ripgrep, critical and ordinary records remain readable.
    let old = v8();
    old.set_rule(Capability::Trial(Tool::Ripgrep), None, Some(Decision::Deny))
        .unwrap();
    old.insert(plan::request(Capability::CurrentSystem), Default::default())
        .unwrap();
    assert!(old.planning_snapshot().is_ok());
    let critical = v9();
    assert!(critical.planning_snapshot().is_ok());
    assert_eq!(data(&critical)["version"], 9);
    fs::remove_dir_all(old.dir).unwrap();
    fs::remove_dir_all(critical.dir).unwrap();
}

#[test]
fn yq_rules_upgrade_directly_from_v8_and_v9_with_source_backup_only() {
    // Direct v8 -> v10, including an interrupted backup conflict.
    let store = v8();
    let original = fs::read(store.dir.join(STATE)).unwrap();
    let backup = store.dir.join(V8_BACKUP);
    fs::write(&backup, b"other").unwrap();
    fs::set_permissions(&backup, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        store
            .set_rule(YQ_TRIAL, None, Some(Decision::Allow))
            .is_err()
    );
    assert_eq!(fs::read(store.dir.join(STATE)).unwrap(), original);
    assert_eq!(fs::read(&backup).unwrap(), b"other");
    fs::write(&backup, &original).unwrap();
    store
        .set_rule(YQ_TRIAL, None, Some(Decision::Allow))
        .unwrap();
    assert_eq!(data(&store)["version"], 10);
    assert_eq!(fs::read(&backup).unwrap(), original);
    assert!(!store.dir.join(V9_BACKUP).exists());
    let snapshot = store.planning_snapshot().unwrap();
    assert!(snapshot.rules.iter().any(|r| r.capability == YQ_TRIAL));
    assert!(
        snapshot
            .rules
            .iter()
            .any(|r| r.capability == Capability::Trial(Tool::Jq))
    );
    fs::remove_dir_all(store.dir).unwrap();

    // Direct v9 -> v10 backs up only the v9 source.
    let store = v9();
    fs::remove_file(store.dir.join(V8_BACKUP)).unwrap();
    let original = fs::read(store.dir.join(STATE)).unwrap();
    store
        .set_rule(YQ_TRIAL, None, Some(Decision::Allow))
        .unwrap();
    assert_eq!(data(&store)["version"], 10);
    assert_eq!(fs::read(store.dir.join(V9_BACKUP)).unwrap(), original);
    assert!(!store.dir.join(V8_BACKUP).exists());
    assert!(
        store
            .planning_snapshot()
            .unwrap()
            .rules
            .iter()
            .any(|r| r.capability == YQ_TRIAL)
    );
    fs::remove_dir_all(store.dir).unwrap();
}

#[test]
fn interrupted_yq_upgrade_requires_the_exact_v9_backup_and_protects_a_missing_main_file() {
    let store = v9();
    fs::remove_file(store.dir.join(V8_BACKUP)).unwrap();
    let path = store.dir.join(STATE);
    let original = fs::read(&path).unwrap();
    let backup = store.dir.join(V9_BACKUP);
    fs::copy(&path, &backup).unwrap();
    fs::write(&backup, b"other").unwrap();
    assert!(store.create_session().is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(fs::read(&backup).unwrap(), b"other");
    fs::write(&backup, &original).unwrap();
    store.create_session().unwrap();
    let after = data(&store);
    assert_eq!(after["version"], 10);
    assert_eq!(
        after["policy"],
        serde_json::from_slice::<Value>(&original).unwrap()["policy"]
    );
    assert_eq!(fs::read(&backup).unwrap(), original);
    assert!(!store.dir.join(V8_BACKUP).exists());
    fs::remove_file(&path).unwrap();
    let error = rejection(store.list());
    assert!(error.contains("missing but a backup exists"), "{error}");
    fs::remove_dir_all(store.dir).unwrap();
}

#[test]
fn only_real_yq_authority_upgrades_and_manual_names_stay_on_v8() {
    let store = v8();
    store
        .insert(plan::request(YQ_TRIAL), Default::default())
        .unwrap();
    assert_eq!(data(&store)["version"], 8);
    let identity = store.planning_snapshot().unwrap().identity;
    // A manual action naming nix.try-yq-go and a hand-filled receipt are not
    // managed authority and must not upgrade or match a new rule.
    store
        .guarded_at(identity, 1, None, |task, _| {
            task.actions.push(Action {
                intent: Intent {
                    id: "manual".into(),
                    capability: "nix.try-yq-go".into(),
                    capability_version: "1".into(),
                    baseline: "local".into(),
                },
                execution: None,
                attempts: vec![Attempt {
                    receipt: Some(Observation {
                        outcome: Outcome::Unknown,
                        evidence: "hand filled".into(),
                    }),
                    verification: None,
                }],
            });
            Ok(())
        })
        .unwrap();
    assert_eq!(data(&store)["version"], 8);
    let snapshot = store.planning_snapshot().unwrap();
    assert_eq!(snapshot.rules.len(), 1);
    assert!(!snapshot.rules.iter().any(|r| r.capability == YQ_TRIAL));
    assert_eq!(data(&store)["version"], 8);
    // Recording a real approval for the same scope does upgrade the owner file.
    store
        .guarded_at(identity, 1, None, |task, _| {
            task.authority.approval = Some(Approval {
                capability: YQ_TRIAL,
                baseline: format!("{SYSTEM} | trial={YQ_OUTPUT}"),
            });
            Ok(())
        })
        .unwrap();
    assert_eq!(data(&store)["version"], 10);
    assert!(store.planning_snapshot().is_ok());
    fs::remove_dir_all(store.dir).unwrap();
}

#[test]
fn corrupt_v10_and_newer_versions_are_rejected_without_rewriting() {
    let store = v8();
    store
        .set_rule(YQ_TRIAL, None, Some(Decision::Allow))
        .unwrap();
    let valid = data(&store);
    assert_eq!(valid["version"], 10);
    let mut bad_pin = valid.clone();
    bad_pin["policy"]["rules"][1]["version"] = json!("2");
    let mut wrong_resource = valid.clone();
    wrong_resource["policy"]["rules"][1]["resource"] = json!("nix:try-jq");
    let mut missing_declarations = valid.clone();
    missing_declarations
        .as_object_mut()
        .unwrap()
        .remove("declarations");
    let mut newer = valid.clone();
    newer["version"] = 12.into();
    for (bad, expected) in [
        (bad_pin, "unsupported capability pin"),
        (wrong_resource, "unsupported capability pin"),
        (
            missing_declarations,
            "declarations do not match storage version",
        ),
        (newer, "unsupported task storage version 12"),
    ] {
        let bytes = serde_json::to_vec(&bad).unwrap();
        fs::write(store.dir.join(STATE), &bytes).unwrap();
        let error = rejection(store.list());
        assert!(error.contains(expected), "{error}");
        assert_eq!(fs::read(store.dir.join(STATE)).unwrap(), bytes);
    }
    fs::remove_dir_all(store.dir).unwrap();
}
