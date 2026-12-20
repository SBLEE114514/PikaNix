mod common;
use common::{CREATE, State, success};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    process::Stdio,
};

const READ: &str = "nixos.current-system@1";
const BUILD: &str = "nix.build-probe@1";
const FIRST: &[&str] = &["workflow", "register", "check@1", READ];
const BOTH: &[&str] = &["workflow", "register", "check@2", BUILD, READ];

fn catalog(s: &State) -> std::path::PathBuf {
    s.0.join("pikanix/workflows.json")
}

#[test]
fn immutable_revisions_are_discoverable_but_do_not_register_system_capabilities() {
    let s = State::new();
    let registry = s.ok(&["capability", "list"]);
    let public = s.ok(&["proposal", "catalog"]);
    s.ok(FIRST);
    let original = fs::read(catalog(&s)).unwrap();
    assert_eq!(
        fs::metadata(catalog(&s)).unwrap().permissions().mode() & 0o077,
        0
    );
    s.ok(FIRST);
    s.fails(&["workflow", "register", "check@1", BUILD]);
    assert_eq!(fs::read(catalog(&s)).unwrap(), original);
    s.ok(BOTH);
    let listed = s.ok(&["workflow", "list"]);
    for id in ["check@1", "check@2"] {
        assert!(listed.contains(&format!("{id}\tAvailable")));
    }
    let one = s.ok(&["workflow", "show", "check@1"]);
    assert!(one.contains(READ) && !one.contains(BUILD));
    assert!(one.contains("Available (dependencies only)") && !one.contains("Planner: pika"));
    let two = s.ok(&["workflow", "show", "check@2", "--compare", "check@1"]);
    assert!(two.contains("Added: nix.build-probe@1") && two.contains("fixed offline probe"));
    assert!(two.contains("nixos:current-system"));
    assert_eq!(s.ok(&["capability", "list"]), registry);
    assert_eq!(s.ok(&["proposal", "catalog"]), public);
    s.fails(&["capability", "show", "check"]);
    assert!(!s.file().exists());
}

#[test]
fn every_start_allocates_a_fresh_plan_and_keeps_previous_tasks_and_grants_separate() {
    let s = State::new();
    s.ok(BOTH);
    s.ok(&["session", "create"]);
    let args = [
        "workflow",
        "start",
        "check@2",
        "--session",
        "1",
        "--agent",
        "pika",
    ];
    let first = s.ok(&args);
    assert_eq!(first, s.ok(&["plan", "export", "1", "2"]));
    s.fails(&["agent", "plan", "1", "2"]);
    assert!(s.ok(&["task", "show", "1"]).contains("Agent: pika"));
    s.ok(&["agent", "plan", "2"]);
    let draft: Value = serde_json::from_str(&first).unwrap();
    assert_eq!(draft["steps"][0]["resource"], "nix:probe");
    assert_eq!(draft["steps"][1]["resource"], "nixos:current-system");
    let file = s.0.join("plan");
    fs::write(&file, &first).unwrap();
    s.ok(&["task", "revoke", "1", "--after", "0"]);
    s.ok(&["session", "close", "1"]);
    let before = fs::read(s.file()).unwrap();
    s.fails(&args);
    assert_eq!(fs::read(s.file()).unwrap(), before);
    s.ok(&["workflow", "register", "check@3", READ]);
    let second = s.ok(&["workflow", "start", "check@2"]);
    assert_eq!(second, s.ok(&["plan", "export", "3", "4"]));
    s.fails(&["agent", "plan", "3", "4"]);
    assert!(
        s.ok(&["plan", "show", file.to_str().unwrap()])
            .contains("Task 1  Paused")
    );
    let task = s.ok(&["task", "show", "3"]);
    for field in [
        "check@2",
        BUILD,
        "Agent: none",
        "Status: Created",
        "Session: none",
        "Permissions: none",
    ] {
        assert!(task.contains(field), "{task}");
    }
    assert!(s.ok(&["session", "show", "1"]).contains("Tasks: 1, 2"));
    fs::write(&file, second).unwrap();
    let view = s.ok(&["plan", "show", file.to_str().unwrap()]);
    assert_eq!(view.matches("User decision: ask").count(), 2);
}

#[test]
fn starting_a_v1_workflow_preserves_unfinished_tasks_and_their_original_planners() {
    let owner = rustix::process::geteuid().as_raw();
    let legacy = json!({
        "schema": 1, "owner": owner,
        "workflows": [{"id": "old@1", "steps": [{
            "capability": "nixos.current-system", "version": "1", "resource": "nixos:current-system"
        }]}]
    })
    .to_string();
    for (fixture, agent) in [
        (include_str!("fixtures/tasks-v3.json"), "none"),
        (include_str!("fixtures/tasks-v4.json"), "pika"),
    ] {
        let s = State::new();
        s.ok(FIRST);
        s.ok(CREATE);
        fs::write(catalog(&s), &legacy).unwrap();
        let original = fixture.replace("1000", &owner.to_string());
        fs::write(s.file(), &original).unwrap();
        let draft = s.ok(&["plan", "export", "1"]);
        let old = s.ok(&["task", "show", "1"]);
        assert!(old.contains(&format!("Agent: {agent}")) && old.contains("NeedsReview"));
        assert_eq!(fs::read_to_string(s.file()).unwrap(), original);

        s.ok(&["workflow", "start", "old@1"]);
        assert!(s.ok(&["task", "show", "2"]).contains("Agent: none"));
        assert_eq!(s.ok(&["task", "show", "1"]), old);
        assert_eq!(s.ok(&["plan", "export", "1"]), draft);
        assert_eq!(fs::read_to_string(catalog(&s)).unwrap(), legacy);
        let path = s.0.join("plan");
        fs::write(&path, &draft).unwrap();
        let preview = s.ok(&["plan", "show", path.to_str().unwrap()]);
        assert!(preview.contains("action show 1 before") && !preview.contains("capability run"));
    }
}

#[test]
fn missing_or_changed_dependencies_disable_only_the_affected_revision() {
    let s = State::new();
    s.ok(FIRST);
    s.ok(BOTH);
    let mut records: Value = serde_json::from_slice(&fs::read(catalog(&s)).unwrap()).unwrap();
    let original = records.clone();
    s.ok(CREATE);
    let before = fs::read(s.file()).unwrap();
    for (field, value) in [
        ("capability", "other.op"),
        ("version", "42"),
        ("resource", "other:scope"),
    ] {
        records.clone_from(&original);
        records["workflows"][1]["steps"][1][field] = json!(value);
        let bytes = serde_json::to_vec(&records).unwrap();
        fs::write(catalog(&s), &bytes).unwrap();
        let list = s.ok(&["workflow", "list"]);
        assert!(list.contains("check@1\tAvailable") && list.contains("check@2\tDisabled"));
        let show = s.ok(&["workflow", "show", "check@2"]);
        assert!(show.contains("Disabled") && show.contains(value), "{show}");
        let denied = s.cli(&["workflow", "start", "check@2"]).output().unwrap();
        assert!(
            !denied.status.success()
                && denied.stdout.is_empty()
                && String::from_utf8_lossy(&denied.stderr).contains("disabled")
        );
        assert_eq!(fs::read(s.file()).unwrap(), before);
        assert_eq!(fs::read(catalog(&s)).unwrap(), bytes);
    }
    s.ok(&["workflow", "start", "check@1"]);
    fs::write(catalog(&s), serde_json::to_vec(&original).unwrap()).unwrap();
    s.ok(&["workflow", "start", "check@2"]);
}

#[test]
fn bad_names_floating_dependencies_and_untrusted_catalogs_fail_closed() {
    let s = State::new();
    for id in [
        "check",
        "check@latest",
        "check@0",
        "check@01",
        "../path@1",
        "nix.build-probe@1",
        "check@1\n",
    ] {
        s.fails(&["workflow", "register", id, READ]);
    }
    for pin in [
        "nix.build-probe",
        "nix.build-probe@*",
        "nix.build-probe@2",
        "shell@1",
        "check@1",
        READ,
    ] {
        s.fails(&["workflow", "register", "check@1", READ, pin]);
    }
    assert!(!catalog(&s).exists());
    s.ok(FIRST);
    let original: Value = serde_json::from_slice(&fs::read(catalog(&s)).unwrap()).unwrap();
    let mut duplicate = original.clone();
    duplicate["workflows"]
        .as_array_mut()
        .unwrap()
        .push(original["workflows"][0].clone());
    for (field, value) in [
        ("schema", json!(2)),
        ("approved", json!(true)),
        ("owner", json!(u64::MAX)),
        ("workflows", duplicate["workflows"].clone()),
    ] {
        let mut changed = original.clone();
        changed[field] = value;
        let bytes = serde_json::to_vec(&changed).unwrap();
        fs::write(catalog(&s), &bytes).unwrap();
        s.fails(BOTH);
        s.fails(&["workflow", "start", "check@1"]);
        assert_eq!(fs::read(catalog(&s)).unwrap(), bytes);
    }
    fs::write(catalog(&s), serde_json::to_vec(&original).unwrap()).unwrap();
    fs::set_permissions(catalog(&s), fs::Permissions::from_mode(0o644)).unwrap();
    s.fails(&["workflow", "list"]);
    fs::set_permissions(catalog(&s), fs::Permissions::from_mode(0o600)).unwrap();
    let other = s.0.join("other");
    fs::rename(catalog(&s), &other).unwrap();
    symlink(other, catalog(&s)).unwrap();
    s.fails(&["workflow", "start", "check@1"]);
    assert!(!s.file().exists());
    s.ok(CREATE);
}

#[test]
fn concurrent_registration_and_start_never_overwrite_or_interleave_steps() {
    let s = State::new();
    let children: Vec<_> = (1..=6)
        .map(|i| {
            s.cli(&["workflow", "register", &format!("check@{i}"), READ, BUILD])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for c in children {
        success(c.wait_with_output().unwrap());
    }
    assert_eq!(s.ok(&["workflow", "list"]).lines().count(), 6);
    let children: Vec<_> = (1..=6)
        .map(|i| {
            s.cli(&["workflow", "start", &format!("check@{i}")])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut pairs = vec![];
    for c in children {
        let plan: Value = serde_json::from_str(&success(c.wait_with_output().unwrap())).unwrap();
        let a = plan["steps"][0]["task"].as_u64().unwrap();
        assert_eq!(plan["steps"][1]["task"], a + 1);
        pairs.push(a);
    }
    pairs.sort();
    assert_eq!(pairs, [1, 3, 5, 7, 9, 11]);
}

#[test]
fn comparison_tracks_removed_effects_and_order_of_retained_steps() {
    let s = State::new();
    s.ok(FIRST);
    s.ok(BOTH);
    s.ok(&["workflow", "register", "系统检查@3", READ, BUILD]);
    let order = s.ok(&["workflow", "show", "系统检查@3", "--compare", "check@2"]);
    assert!(
        order.contains("Order changed") && !order.contains("Added:") && !order.contains("Removed:")
    );
    let removed = s.ok(&["workflow", "show", "check@1", "--compare", "check@2"]);
    assert!(removed.contains("Removed: nix.build-probe@1") && !removed.contains("Order changed"));
    assert!(!s.file().exists());
}

#[test]
fn output_loss_after_start_recovers_the_original_tasks_without_a_workflow_lookup() {
    let s = State::new();
    s.ok(BOTH);
    let out = s
        .cli(&["workflow", "start", "check@2"])
        .stdout(
            fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap(),
        )
        .output()
        .unwrap();
    assert!(
        !out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("pikanix plan export 1 2")
    );
    fs::rename(catalog(&s), s.0.join("archived")).unwrap();
    let before = fs::read(s.file()).unwrap();
    let recovered = s.ok(&["plan", "export", "1", "2"]);
    let file = s.0.join("plan");
    fs::write(&file, recovered).unwrap();
    let view = s.ok(&["plan", "show", file.to_str().unwrap()]);
    assert!(view.contains("--confirm 1@0,2@0"));
    assert_eq!(view.matches("Agent: none").count(), 2);
    assert_eq!(fs::read(s.file()).unwrap(), before);
    s.fails(&["task", "show", "3"]);
}

#[test]
fn registration_race_has_one_winner_for_conflicting_revisions() {
    let s = State::new();
    let children: Vec<_> = [READ, BUILD]
        .iter()
        .map(|&pin| {
            s.cli(&["workflow", "register", "check@1", pin])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let results: Vec<_> = children
        .into_iter()
        .map(|c| c.wait_with_output().unwrap().status.success())
        .collect();
    assert_ne!(results[0], results[1]);
    let view = s.ok(&["workflow", "show", "check@1"]);
    assert_eq!(view.contains(READ), results[0]);
    assert_eq!(view.contains(BUILD), results[1]);
}
