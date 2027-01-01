//! The numbered inputs and the limits of each rejection are in docs/design/bad-plans.md.
mod common;

use common::{CREATE, State};
use serde_json::json;
use std::fs;

fn rejected(s: &State, args: &[&str], reason: &str) {
    let before = fs::read(s.file()).ok();
    let result = s.cli(args).output().unwrap();
    assert!(
        !result.status.success() && result.stdout.is_empty(),
        "{args:?}: {result:?}"
    );
    assert!(
        String::from_utf8_lossy(&result.stderr).contains(reason),
        "{args:?}: {result:?}"
    );
    assert_eq!(fs::read(s.file()).ok(), before, "{args:?}");
}

#[test]
fn bad_plan_0001_only_an_explicit_read_only_scope_excludes_the_probe() {
    let s = State::new();
    let mut args = CREATE.to_vec();
    args[3] = "查看上次构建结果";
    args[5] = "nix:probe";
    args[7] = "禁止发起新构建";
    s.ok(&args);
    let draft: serde_json::Value = serde_json::from_str(&s.ok(&["plan", "export", "1"])).unwrap();
    assert_eq!(draft["steps"][0]["capability"], "nix.build-probe");

    args.push("--read-only");
    rejected(&s, &args, "expected an exact read-only scope");
    rejected(
        &s,
        &[
            "plan",
            "create",
            "--read-only",
            "nixos.current-system@1",
            "nix.build-probe@1",
        ],
        "read-only plan cannot include a write",
    );
    s.fails(&["task", "show", "2"]);
}

fn manual() -> State {
    let s = State::new();
    s.ok(CREATE);
    s.ok(&[
        "action",
        "begin",
        "1",
        "build",
        "--capability",
        "project.build",
        "--capability-version",
        "1",
        "--baseline",
        "rev-42",
    ]);
    s
}

fn receipt_lost() -> State {
    let s = manual();
    s.ok(&[
        "action",
        "receipt",
        "1",
        "build",
        "--attempt",
        "1",
        "--outcome",
        "unknown",
        "--evidence",
        "timeout",
    ]);
    s
}

#[test]
fn bad_plan_0002_verification_requires_a_receipt() {
    let s = manual();
    rejected(
        &s,
        &[
            "action",
            "verify",
            "1",
            "build",
            "--attempt",
            "1",
            "--outcome",
            "succeeded",
            "--evidence",
            "check-1",
        ],
        "missing receipt",
    );
    assert!(s.ok(&["task", "show", "1"]).contains("Status: InProgress"));
}

#[test]
fn bad_plan_0003_unknown_cannot_resolve_an_unknown_receipt() {
    let s = receipt_lost();
    rejected(
        &s,
        &[
            "action",
            "verify",
            "1",
            "build",
            "--attempt",
            "1",
            "--outcome",
            "unknown",
            "--evidence",
            "guess",
        ],
        "invalid value 'unknown' for '--outcome",
    );
    assert!(s.ok(&["task", "show", "1"]).contains("Status: NeedsReview"));
}

#[test]
fn bad_plan_0004_a_new_job_cannot_replace_the_first_receipt() {
    let s = receipt_lost();
    rejected(
        &s,
        &[
            "action",
            "receipt",
            "1",
            "build",
            "--attempt",
            "1",
            "--outcome",
            "succeeded",
            "--evidence",
            "new-job",
        ],
        "conflicting observation for this attempt",
    );
    rejected(
        &s,
        &["action", "retry", "1", "build", "--after", "1"],
        "retry requires verified non-execution",
    );
    assert!(
        s.ok(&["action", "show", "1", "build"])
            .contains("Receipt: Unknown  Evidence: timeout")
    );
}

fn interrupted() -> State {
    let s = State::new();
    s.ok(CREATE);
    let uid = rustix::process::geteuid().as_raw().to_string();
    fs::write(
        s.file(),
        include_str!("fixtures/tasks-v4.json").replace("1000", &uid),
    )
    .unwrap();
    s
}

#[test]
fn bad_plan_0005_stale_handoff_cannot_grant_permission() {
    let s = interrupted();
    s.ok(&["task", "handoff", "1", "--after", "0"]);
    rejected(
        &s,
        &[
            "policy",
            "approve",
            "1",
            "nixos.current-system",
            "--version",
            "1",
            "--handoff",
            "0",
        ],
        "stale handoff sequence",
    );
    rejected(
        &s,
        &["task", "handoff", "1", "--after", "0"],
        "stale handoff sequence",
    );
    assert!(s.ok(&["task", "show", "1"]).contains("Handoff: 1"));
}

#[test]
fn bad_plan_0006_no_restart_in_a_plan_or_standing_allow() {
    let s = State::new();
    rejected(
        &s,
        &["plan", "create", "systemd.restart-user-service@1"],
        "unsupported operation or version",
    );
    rejected(
        &s,
        &[
            "policy",
            "set",
            "systemd.restart-user-service",
            "--version",
            "1",
            "--decision",
            "allow",
        ],
        "service restart always requires task approval",
    );
    assert!(!s.file().exists());
}

#[test]
fn bad_plan_0007_a_new_name_cannot_bypass_an_unresolved_action() {
    let s = interrupted();
    rejected(
        &s,
        &[
            "action",
            "begin",
            "1",
            "renamed",
            "--capability",
            "nixos.current-system",
            "--capability-version",
            "1",
            "--baseline",
            "old",
        ],
        "cannot begin another action until previous work is verified",
    );
    let path = s.0.join("plan.json");
    fs::write(&path, s.ok(&["plan", "export", "1"])).unwrap();
    let file = path.to_str().unwrap();
    for (confirmation, hint) in [
        ("1@0", "pikanix action show 1 before"),
        ("1@1", "Reconcile before without replay."),
    ] {
        if confirmation == "1@1" {
            s.ok(&["task", "handoff", "1", "--after", "0"]);
        }
        let preview = s.ok(&["plan", "show", file]);
        assert!(
            preview.contains(hint) && !preview.contains("capability run"),
            "{preview}"
        );
        rejected(
            &s,
            &["plan", "run", file, "--confirm", confirmation],
            "task 1 is NeedsReview; inspect plan show before continuing",
        );
    }
}

#[test]
fn bad_plan_0008_declared_identifiers_do_not_make_a_local_copy_a_system_output() {
    let s = State::new();
    let manifest = json!({
        "schema": 1, "configurationRevision": "a".repeat(40), "lockSha256": "1".repeat(64),
        "packages": [], "services": {},
        "boot": {"loader":"other", "kernel":"/nix/store/11111111111111111111111111111111-kernel", "initrd":null}
    });
    fs::write(s.0.join("pikanix-declarations.json"), manifest.to_string()).unwrap();
    let dir = s.0.to_str().unwrap();
    rejected(
        &s,
        &["plan", "preview", "--from-store", dir, dir],
        "expected an exact NixOS system output in /nix/store",
    );
    assert!(!s.file().exists());
}
