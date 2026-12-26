//! Migration and cross-phase invariants for optional critical-service reads.
use super::{STATE, Store, V8_BACKUP, tests::temporary_store};
use crate::{
    application::{
        plan::{
            self,
            tracking::{Phase, Tracking, steps},
        },
        task::Repository,
    },
    domain::{
        capability::{
            Capability::{self, CriticalServices},
            Tool,
        },
        policy::{Approval, Decision},
    },
};
use anyhow::Result;
use serde_json::{Value, json};
use std::fs;

const SYSTEM: &str = "/nix/store/55555555555555555555555555555555-nixos-system-original";

fn v8() -> Store {
    let store = temporary_store();
    store
        .set_rule(Capability::Trial(Tool::Jq), None, Some(Decision::Deny))
        .unwrap();
    assert_eq!(data(&store)["version"], 8);
    store
}

fn data(store: &Store) -> Value {
    serde_json::from_slice(&fs::read(store.dir.join(STATE)).unwrap()).unwrap()
}

fn save(store: &Store, state: &Value) {
    fs::write(store.dir.join(STATE), serde_json::to_vec(state).unwrap()).unwrap();
}

fn tracked(store: &Store, phase: Phase, critical: bool) -> Result<()> {
    let tracking = Tracking {
        boot: crate::nixos::boot_id()?,
        phase,
    };
    store.insert_tracked(&store.planning_snapshot()?, tracking, critical)?;
    Ok(())
}

#[test]
fn interrupted_v8_upgrade_preserves_old_rules_and_requires_the_exact_backup() {
    let store = v8();
    let path = store.dir.join(STATE);
    let backup = store.dir.join(V8_BACKUP);
    let original = fs::read(&path).unwrap();
    fs::copy(&path, &backup).unwrap();
    fs::write(&backup, b"other").unwrap();
    assert!(store.create_session().is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::write(&backup, &original).unwrap();
    store.create_session().unwrap();
    let after = data(&store);
    assert_eq!(after["version"], 9);
    assert_eq!(
        after["policy"],
        serde_json::from_slice::<Value>(&original).unwrap()["policy"]
    );
    assert_eq!(after["checks"], json!([]));
    assert_eq!(fs::read(&backup).unwrap(), original);
    fs::remove_file(path).unwrap();
    assert!(store.create_session().is_err());
    fs::remove_dir_all(store.dir).unwrap();
}

#[test]
fn only_a_real_check_rule_or_approval_upgrades_a_plain_task() {
    for cause in ["group", "rule", "approval"] {
        let store = v8();
        store
            .insert(plan::request(CriticalServices), Default::default())
            .unwrap();
        let original = fs::read(store.dir.join(STATE)).unwrap();
        assert_eq!(data(&store)["version"], 8);
        match cause {
            "group" => {
                store.insert_check(&[CriticalServices], None).unwrap();
            }
            "rule" => store
                .set_rule(CriticalServices, None, Some(Decision::Deny))
                .unwrap(),
            _ => store
                .guarded_at(
                    store.planning_snapshot().unwrap().identity,
                    1,
                    None,
                    |task, _| {
                        task.authority.approval = Some(Approval {
                            capability: CriticalServices,
                            baseline: SYSTEM.into(),
                        });
                        Ok(())
                    },
                )
                .unwrap(),
        }
        assert_eq!(fs::read(store.dir.join(V8_BACKUP)).unwrap(), original);
        let mut snapshot = data(&store);
        assert_eq!(snapshot["version"], 9);
        store.planning_snapshot().unwrap();
        snapshot["version"] = 8.into();
        save(&store, &snapshot);
        assert!(store.list().is_err(), "{cause}");
        fs::remove_dir_all(store.dir).unwrap();
    }
}

#[test]
fn post_boot_groups_cannot_add_or_drop_checks_from_their_baseline() {
    for critical in [false, true] {
        let store = v8();
        tracked(&store, Phase::Before(SYSTEM.into()), critical).unwrap();
        let mut original = data(&store);
        assert_eq!(original["version"], if critical { 9 } else { 8 });
        original["checks"][0]["tracking"]["boot"] = "aaaaaaaa-bbbb-4444-9999-123456789abc".into();
        save(&store, &original);
        assert!(tracked(&store, Phase::After(1), !critical).is_err());
        assert_eq!(data(&store), original);
        tracked(&store, Phase::After(1), critical).unwrap();
        let snapshot = store.planning_snapshot().unwrap();
        assert_eq!(snapshot.tasks.len(), steps(critical).len() * 2);
        assert!(
            snapshot
                .checks
                .iter()
                .all(|group| group.critical() == critical)
        );
        if critical {
            let valid = data(&store);
            for index in [0, 1] {
                let mut altered = valid.clone();
                altered["checks"][index]["steps"]
                    .as_array_mut()
                    .unwrap()
                    .pop();
                save(&store, &altered);
                assert!(store.list().is_err());
            }
            let mut extra = valid;
            extra["checks"][0]["tracking"]["critical"] = true.into();
            save(&store, &extra);
            assert!(store.list().is_err());
        }
        fs::remove_dir_all(store.dir).unwrap();
    }
}

// Reuse a historical executor receipt with the observation and task-specific
// reference replaced. No live query or successful service status is needed.
fn observe(store: &Store, start: usize, end: usize) {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/tasks-v5-diagnostic.json"
    ))
    .unwrap();
    let facts = [
        json!({"generations":{"booted": null, "profile": null, "generation": null, "candidate": null}}),
        json!({"failed-services":{"total":0, "units":[]}}),
        json!({"critical-services":{"units":[["demo.service","failed"]]}}),
    ];
    let mut saved = data(store);
    for index in start..end {
        let i = index % 3;
        let task = &mut saved["tasks"][index];
        let mut reference = format!("pikanix:report:v1:{}/inspect | {SYSTEM}", index + 1);
        if i == 2 {
            reference.push_str(" | units=demo.service");
        }
        let mut progress = fixture["tasks"][0]["progress"].clone();
        let action = &mut progress["actions"][0];
        action["capability"] = steps(true)[i].name().into();
        action["baseline"] = SYSTEM.into();
        action["execution"]["resource"] = task["scope"].clone();
        action["execution"]["facts"] = json!({"v1": facts[i]});
        action["attempts"][0]["verification"]["evidence"] = reference.clone().into();
        progress["artifacts"][0]["reference"] = reference.into();
        task["progress"] = progress;
        task["status"] = "ReadyForAcceptance".into();
    }
    save(store, &saved);
}

#[test]
fn live_and_recovery_require_all_three_observations_even_if_a_service_failed() {
    let store = v8();
    tracked(&store, Phase::Before(SYSTEM.into()), true).unwrap();
    for (index, phase) in [Phase::Live(1), Phase::Recovery(1)].into_iter().enumerate() {
        let offset = index * 3;
        observe(&store, offset, offset + 2);
        let snapshot = store.planning_snapshot().unwrap();
        assert!(!snapshot.checks[index].complete(&snapshot.tasks));
        assert!(tracked(&store, phase.clone(), true).is_err());
        observe(&store, offset + 2, offset + 3);
        assert!(tracked(&store, phase.clone(), false).is_err());
        tracked(&store, phase, true).unwrap();
    }
    let valid = data(&store);
    for index in [1, 2] {
        let mut altered = valid.clone();
        altered["checks"][index]["steps"]
            .as_array_mut()
            .unwrap()
            .pop();
        save(&store, &altered);
        assert!(store.list().is_err());
    }
    let mut ungrouped = valid;
    ungrouped["checks"] = json!([]);
    save(&store, &ungrouped);
    store.list().unwrap();
    ungrouped["version"] = 8.into();
    save(&store, &ungrouped);
    assert!(store.list().is_err());
    fs::remove_dir_all(store.dir).unwrap();
}
