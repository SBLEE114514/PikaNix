use super::super::trial_tests::{OUTPUT, TestHost as TrialHost};
use super::*;
use crate::{
    application::environment::{Scope, VerifiedTrial},
    domain::{capability::Tool, evidence::Facts},
    storage::json::environment::{FileState, Review, contents},
};
use std::{
    fs::File,
    os::unix::fs::{PermissionsExt, symlink},
    thread,
};

const TRIAL: Capability = Capability::Trial(Tool::Jq);

fn tested() -> Fixture {
    let f = Fixture::for_cap(false, TRIAL);
    f.approve(1, 0, TRIAL, &TrialHost).unwrap();
    f.store
        .guarded(f.store.identity().unwrap(), 1, |task, rules| {
            let grant = reserve(task, rules, f.actor, &f.call, &TrialHost)?.unwrap();
            grant.record(
                task,
                Report::Facts(Facts::Trial {
                    sample: Some("pika".into()),
                    output: OUTPUT.into(),
                }),
            )
        })
        .unwrap();
    let project = f.root.join("config");
    fs::create_dir(&project).unwrap();
    fs::set_permissions(project, fs::Permissions::from_mode(0o700)).unwrap();
    f
}

fn dir(f: &Fixture) -> File {
    File::open(f.root.join("config")).unwrap()
}

fn review(f: &Fixture, scope: Scope) -> Result<Review> {
    f.store.review_declaration(dir(f), 1, scope, &TrialHost)
}

#[test]
fn three_explicit_scopes_write_independent_canonical_data_and_preserve_the_trial() {
    let f = tested();
    let source = f.task();
    for (i, scope) in [Scope::Project, Scope::User, Scope::System]
        .into_iter()
        .enumerate()
    {
        let review = review(&f, scope).unwrap();
        let path = f.root.join("config").join(review.declaration.name());
        assert!(!path.exists());
        let expected = format!(
            "{{\"output\":\"{OUTPUT}\",\"schema\":1,\"scope\":\"{}\",\"tool\":\"jq\"}}\n",
            scope.name()
        );
        assert_eq!(contents(&review.declaration), expected);
        let id = f.store.keep(&review, &TrialHost).unwrap();
        assert_eq!(id, i as u64 + 2);
        assert_eq!(f.task(), source);
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        assert!(f.store.keep(&review, &TrialHost).is_err());
        let inspection = f.store.reconcile_declaration(&dir(&f), id).unwrap();
        assert_eq!(inspection.declaration, review.declaration);
        assert!(inspection.recorded);
        assert_eq!(inspection.file, FileState::Matches);
    }
    f.store.update(1, Change::Cancel).unwrap();
    assert!(f.store.reconcile_declaration(&dir(&f), 2).unwrap().recorded);
    assert_eq!(f.store.list().unwrap().len(), 4);
}

#[test]
fn a_racing_file_link_or_renamed_directory_can_never_be_replaced() {
    let f = tested();
    let r = review(&f, Scope::Project).unwrap();
    let config = f.root.join("config");
    let file = config.join(r.declaration.name());
    let before = fs::read(f.root.join("tasks.json")).unwrap();
    symlink("missing", &file).unwrap();
    assert!(f.store.keep(&r, &TrialHost).is_err());
    assert!(file.is_symlink());
    fs::remove_file(&file).unwrap();
    fs::write(&file, "manual").unwrap();
    assert!(f.store.keep(&r, &TrialHost).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "manual");
    fs::remove_file(&file).unwrap();
    fs::rename(&config, f.root.join("elsewhere")).unwrap();
    fs::create_dir(&config).unwrap();
    assert!(f.store.keep(&r, &TrialHost).is_err());
    assert!(!file.exists());
    assert!(!f.root.join("elsewhere").join(r.declaration.name()).exists());
    assert_eq!(fs::read(f.root.join("tasks.json")).unwrap(), before);
}

#[test]
fn a_changed_trial_invalidates_the_scope_prompt_even_if_a_fresh_review_would_pass() {
    let f = tested();
    let before = f.store.planning_snapshot().unwrap();
    let source = &before.tasks[0];
    let initial = review(&f, Scope::User).unwrap();
    initial.check_source(before.identity, source).unwrap();
    assert!(initial.check_source((0, 0), source).is_err());
    f.store.set_rule(TRIAL, None, Some(Decision::Deny)).unwrap();
    f.store.set_rule(TRIAL, None, None).unwrap();
    let fresh = review(&f, Scope::User).unwrap();
    assert!(fresh.check_source(before.identity, source).is_err());
    assert_eq!(f.store.list().unwrap().len(), 1);
    assert!(
        !f.root
            .join("config")
            .join(fresh.declaration.name())
            .exists()
    );
}

#[test]
fn edits_during_confirmation_invalidate_the_review_and_no_fresh_grant_is_inferred() {
    for edit in [
        Change::Cancel,
        Change::Control {
            operation: Control::Handoff(None),
            after: 0,
        },
        Change::Control {
            operation: Control::Revoke,
            after: 0,
        },
    ] {
        let f = tested();
        let r = review(&f, Scope::System).unwrap();
        f.store.update(1, edit).unwrap();
        assert!(f.store.keep(&r, &TrialHost).is_err());
        assert!(review(&f, Scope::System).is_err());
        assert_eq!(f.store.list().unwrap().len(), 1);
        assert!(VerifiedTrial::history(&f.task()).is_ok());
    }
    let f = tested();
    let r = review(&f, Scope::System).unwrap();
    f.store.set_rule(TRIAL, None, Some(Decision::Deny)).unwrap();
    assert!(review(&f, Scope::System).is_err());
    f.store.set_rule(TRIAL, None, None).unwrap();
    assert!(f.store.keep(&r, &TrialHost).is_err());
    assert_eq!(f.store.list().unwrap().len(), 1);
}

#[test]
fn two_confirmations_have_one_effect_and_cannot_recreate_deleted_files() {
    let f = tested();
    let a = review(&f, Scope::Project).unwrap();
    let b = review(&f, Scope::Project).unwrap();
    let results = thread::scope(|scope| {
        let concurrent = scope.spawn(|| f.store.keep(&a, &TrialHost));
        [f.store.keep(&b, &TrialHost), concurrent.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|x| x.is_ok()).count(), 1);
    assert_eq!(f.store.list().unwrap().len(), 2);
    fs::remove_file(f.root.join("config").join(a.declaration.name())).unwrap();
    let check = f.store.reconcile_declaration(&dir(&f), 2).unwrap();
    assert!(check.recorded);
    assert_eq!(check.file, FileState::Missing);
    assert!(review(&f, Scope::Project).is_err());
    assert!(f.store.keep(&a, &TrialHost).is_err());
    assert_eq!(f.store.list().unwrap().len(), 2);
}

#[test]
fn interrupted_declaration_with_an_exact_file_is_still_missing_its_receipt() {
    let f = tested();
    let r = review(&f, Scope::Project).unwrap();
    let id = f.store.keep(&r, &TrialHost).unwrap();
    let state = f.root.join("tasks.json");
    let mut snapshot: serde_json::Value =
        serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let task = &mut snapshot["tasks"][1];
    task["status"] = "InProgress".into();
    let attempt = &mut task["progress"]["actions"][0]["attempts"][0];
    attempt["receipt"] = serde_json::Value::Null;
    attempt["verification"] = serde_json::Value::Null;
    let bytes = serde_json::to_vec(&snapshot).unwrap();
    fs::write(&state, &bytes).unwrap();
    assert!(
        !f.store
            .reconcile_declaration(&dir(&f), id)
            .unwrap()
            .recorded
    );
    assert!(
        f.store
            .update(
                id,
                Change::Receipt {
                    action: "declare".into(),
                    attempt: 1,
                    value: Observation {
                        outcome: Outcome::Succeeded,
                        evidence: "exists".into()
                    }
                }
            )
            .is_err()
    );
    assert_eq!(fs::read(&state).unwrap(), bytes);
    let path = f.root.join("config").join(r.declaration.name());
    fs::remove_file(&path).unwrap();
    assert!(f.store.keep(&r, &TrialHost).is_err());
    assert!(review(&f, Scope::Project).is_err());
    assert!(!path.exists());
    assert_eq!(fs::read(&state).unwrap(), bytes);
}

#[test]
fn wrong_version_or_forged_observations_block_all_writes_without_changing_history() {
    let f = tested();
    let state = f.root.join("tasks.json");
    let original: serde_json::Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let mut old = original.clone();
    old["version"] = 7.into();
    old.as_object_mut().unwrap().remove("declarations");
    for with_approval in [true, false] {
        if !with_approval {
            old["tasks"][0]["authority"]["approval"] = serde_json::Value::Null;
        }
        let bytes = serde_json::to_vec(&old).unwrap();
        fs::write(&state, &bytes).unwrap();
        assert!(f.store.update(1, Change::Cancel).is_err());
        assert_eq!(fs::read(&state).unwrap(), bytes);
    }
    fs::write(&state, serde_json::to_vec(&original).unwrap()).unwrap();
    f.store
        .keep(&review(&f, Scope::User).unwrap(), &TrialHost)
        .unwrap();
    let original: serde_json::Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    for (pointer, value) in [
        ("/declarations", serde_json::json!([])),
        ("/tasks/1/declaration_trial", serde_json::json!(2)),
        ("/declarations/0/trial", serde_json::json!(2)),
        ("/declarations/0/device", serde_json::json!(0)),
        ("/declarations/0/directory", serde_json::json!(".")),
        ("/declarations/0/scope", serde_json::json!("system")),
        ("/declarations/0/tool", serde_json::json!("ripgrep")),
        ("/declarations/0/handoff", serde_json::json!(1)),
        ("/declarations/0/output", serde_json::json!("/tmp/tool")),
        (
            "/tasks/0/progress/actions/0/execution/facts/v1/trial/sample",
            serde_json::json!("fake"),
        ),
        (
            "/tasks/0/progress/actions/0/execution/facts/v1/trial/sample",
            serde_json::Value::Null,
        ),
    ] {
        let mut changed = original.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        let bytes = serde_json::to_vec(&changed).unwrap();
        fs::write(&state, &bytes).unwrap();
        assert!(f.store.update(1, Change::Cancel).is_err(), "{pointer}");
        assert_eq!(fs::read(&state).unwrap(), bytes);
    }
}

#[test]
fn display_phrasing_is_never_a_declaration_authority_or_a_status_check() {
    let f = tested();
    let id = f
        .store
        .keep(&review(&f, Scope::User).unwrap(), &TrialHost)
        .unwrap();
    let state = f.root.join("tasks.json");
    let mut changed: serde_json::Value =
        serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let task = &mut changed["tasks"][1];
    task["goal"] = "different wording".into();
    task["progress"]["actions"][0]["attempts"][0]["receipt"]["evidence"] = "other language".into();
    fs::write(&state, serde_json::to_vec(&changed).unwrap()).unwrap();
    assert!(
        f.store
            .reconcile_declaration(&dir(&f), id)
            .unwrap()
            .recorded
    );
}

#[test]
fn completed_trials_cannot_publish_after_a_rule_was_revoked_and_restored() {
    let f = tested();
    f.store
        .update(
            1,
            Change::Complete {
                through: f.call.action.clone(),
                evidence: "sample accepted".into(),
            },
        )
        .unwrap();
    let r = review(&f, Scope::Project).unwrap();
    f.store.set_rule(TRIAL, None, Some(Decision::Deny)).unwrap();
    f.store.set_rule(TRIAL, None, None).unwrap();
    assert!(f.store.keep(&r, &TrialHost).is_err());
    assert!(!f.root.join("config").join(r.declaration.name()).exists());
    let fresh = review(&f, Scope::Project).unwrap();
    assert_eq!(f.store.keep(&fresh, &TrialHost).unwrap(), 2);
}

#[test]
fn a_moved_directory_retains_read_only_evidence_but_a_copy_does_not() {
    let f = tested();
    let r = review(&f, Scope::Project).unwrap();
    let id = f.store.keep(&r, &TrialHost).unwrap();
    let source = f.root.join("config");
    let moved = f.root.join("new-name");
    let before = fs::read(f.root.join("tasks.json")).unwrap();
    fs::rename(&source, &moved).unwrap();
    let new_dir = File::open(&moved).unwrap();
    let result = f.store.reconcile_declaration(&new_dir, id).unwrap();
    assert_eq!(result.declaration.directory, source.to_str().unwrap());
    assert_eq!(result.directory, moved.to_str().unwrap());
    assert!(result.recorded);
    fs::create_dir(&source).unwrap();
    let name = r.declaration.name();
    fs::copy(moved.join(&name), source.join(&name)).unwrap();
    assert!(f.store.reconcile_declaration(&dir(&f), id).is_err());
    assert_eq!(before, fs::read(f.root.join("tasks.json")).unwrap());
}
