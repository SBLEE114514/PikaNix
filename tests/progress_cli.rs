mod common;
use common::{CREATE, State, success};
use std::{fs, process::Stdio};

const BEGIN: &[&str] = &[
    "action",
    "begin",
    "1",
    "build",
    "--capability",
    "project.build",
    "--capability-version",
    "v7",
    "--baseline",
    "rev-42",
];
const ACTION: &[&str] = &["action", "show", "1", "build"];
const TASK: &[&str] = &["task", "show", "1"];
const COMPLETE: &[&str] = &["task", "complete", "1", "--evidence", "acceptance-1"];
const CANCEL: &[&str] = &["task", "cancel", "1"];
const RETRY: &[&str] = &["action", "retry", "1", "build", "--after", "1"];
const ARTIFACT: &[&str] = &[
    "artifact",
    "add",
    "1",
    "report",
    "--action",
    "build",
    "--attempt",
    "1",
    "--version",
    "v3",
    "--reference",
    "report-42",
    "--retain-until",
    "2000000000",
];

fn observation<'a>(
    kind: &'a str,
    attempt: &'a str,
    outcome: &'a str,
    evidence: &'a str,
) -> [&'a str; 10] {
    [
        "action",
        kind,
        "1",
        "build",
        "--attempt",
        attempt,
        "--outcome",
        outcome,
        "--evidence",
        evidence,
    ]
}
fn start() -> State {
    let s = State::new();
    s.ok(CREATE);
    s.ok(BEGIN);
    s
}
fn check(s: &State, wanted: &str) {
    let detail = s.ok(TASK);
    assert!(
        detail.contains(&format!("Status: {wanted}\n")) && detail.contains("Permissions: none"),
        "{detail}"
    );
    assert_eq!(s.ok(&["task", "list"]), format!("1\t{wanted}\t编译项目\n"));
}

#[test]
fn task_needs_both_verification_and_explicit_acceptance() {
    let s = State::new();
    s.ok(CREATE);
    s.fails(COMPLETE);
    s.ok(BEGIN);
    check(&s, "InProgress");
    let receipt = observation("receipt", "1", "succeeded", "job-1");
    let verify = observation("verify", "1", "succeeded", "check-1");
    s.fails(&verify);
    s.fails(COMPLETE);
    s.ok(&receipt);
    check(&s, "NeedsReview");
    s.fails(COMPLETE);
    s.ok(&verify);
    check(&s, "ReadyForAcceptance");
    s.ok(COMPLETE);
    check(&s, "Completed");
    let show = s.ok(ACTION);
    for field in [
        "project.build",
        "v7",
        "rev-42",
        "Attempt 1",
        "job-1",
        "check-1",
        "Verified",
    ] {
        assert!(show.contains(field), "{show}");
    }
    assert!(s.ok(TASK).contains("acceptance-1"));
    s.fails(CANCEL);
    s.fails(RETRY);
    s.fails(ARTIFACT);
}

#[test]
fn lost_or_conflicting_receipts_cannot_replay_work() {
    let s = start();
    let before = fs::read(s.file()).unwrap();
    s.ok(BEGIN);
    let mut changed = BEGIN.to_vec();
    changed[9] = "rev-43";
    s.fails(&changed);
    changed[3] = "other";
    s.fails(&changed);
    s.fails(RETRY);
    s.fails(COMPLETE);
    assert_eq!(before, fs::read(s.file()).unwrap());
    s.ok(&observation("receipt", "1", "unknown", "timeout"));
    check(&s, "NeedsReview");
    s.fails(RETRY);
    s.fails(&observation("receipt", "1", "succeeded", "new-job"));
    s.fails(&observation("verify", "1", "unknown", "guess"));
    s.ok(&observation("verify", "1", "succeeded", "original-job"));
    s.fails(RETRY);
    check(&s, "ReadyForAcceptance");
}

#[test]
fn only_verified_non_execution_allows_a_new_attempt() {
    let s = start();
    let receipt = observation("receipt", "1", "not-run", "rejected");
    s.ok(&receipt);
    s.fails(RETRY);
    s.ok(&observation("verify", "1", "not-run", "checked-queue"));
    check(&s, "Retryable");
    s.ok(RETRY);
    s.ok(RETRY);
    s.ok(&receipt);
    s.fails(&observation("verify", "1", "succeeded", "late"));
    s.fails(&observation("receipt", "3", "succeeded", "future"));
    check(&s, "InProgress");
    let show = s.ok(ACTION);
    assert!(
        show.contains("Attempt 1") && show.contains("Attempt 2") && !show.contains("Attempt 3"),
        "{show}"
    );
    s.ok(&observation("receipt", "2", "failed", "exit-1"));
    s.fails(&observation("verify", "2", "not-run", "contradiction"));
    s.ok(&observation("verify", "2", "failed", "check-2"));
    check(&s, "Failed");
    s.fails(&["action", "retry", "1", "build", "--after", "2"]);
    s.fails(COMPLETE);
}

#[test]
fn artifacts_keep_provenance_without_conferring_success_or_access() {
    let s = start();
    s.ok(ARTIFACT);
    s.ok(ARTIFACT);
    let show = s.ok(&["artifact", "show", "1", "report"]);
    for field in [
        "build",
        "Attempt: 1",
        "v3",
        "report-42",
        "OwnerOnly",
        "2000000000",
    ] {
        assert!(show.contains(field), "{show}");
    }
    assert!(s.ok(ACTION).contains("report"));
    s.ok(CREATE);
    s.fails(&["artifact", "show", "2", "report"]);
    let mut copy = ARTIFACT.to_vec();
    copy[11] = "conflict";
    s.fails(&copy);
    copy[3] = "missing";
    copy[7] = "2";
    s.fails(&copy);
    s.fails(COMPLETE);
    s.fails(RETRY);
    s.ok(CANCEL);
    assert!(s.ok(TASK).contains("Status: Cancelled"));
    assert!(s.ok(ACTION).contains("AwaitingReceipt"));
    s.fails(&observation("receipt", "1", "succeeded", "late"));
    s.fails(COMPLETE);
}

#[test]
fn duplicate_submissions_across_processes_are_idempotent() {
    let s = State::new();
    s.ok(CREATE);
    for cmd in [
        BEGIN,
        &observation("receipt", "1", "succeeded", "job-1"),
        &observation("verify", "1", "succeeded", "verified"),
        COMPLETE,
    ] {
        let children: Vec<_> = (0..6)
            .map(|_| s.cli(cmd).stdout(Stdio::piped()).spawn().unwrap())
            .collect();
        for child in children {
            success(child.wait_with_output().unwrap());
        }
    }
    check(&s, "Completed");
    assert_eq!(s.ok(ACTION).matches("Attempt 1").count(), 1);
}

#[test]
fn multiple_actions_must_all_finish_and_cancel_stops_new_work() {
    let s = start();
    s.ok(&observation("receipt", "1", "succeeded", "job"));
    s.ok(&observation("verify", "1", "succeeded", "checked"));
    let mut next = BEGIN.to_vec();
    next[3] = "test";
    s.ok(&next);
    s.fails(COMPLETE);
    s.ok(CANCEL);
    check(&s, "Cancelled");
    next[3] = "publish";
    s.fails(&next);
    assert!(s.ok(TASK).contains("test"));
    assert!(s.ok(ACTION).contains("checked"));
}

fn legacy() -> State {
    let s = State::new();
    s.ok(CREATE);
    let old = include_str!("fixtures/tasks-v1.json")
        .replace("1000", &rustix::process::geteuid().as_raw().to_string());
    fs::write(s.file(), old).unwrap();
    s
}

#[test]
fn reads_v1_without_writing_and_migrates_with_an_exact_backup() {
    let s = legacy();
    let backup = s.0.join("pikanix/tasks.v1.json.bak");
    let old = fs::read(s.file()).unwrap();
    assert!(s.ok(TASK).contains("Build P0"));
    s.fails(COMPLETE);
    assert_eq!(fs::read(s.file()).unwrap(), old);
    assert!(!backup.exists());
    s.ok(BEGIN);
    assert_eq!(fs::read(&backup).unwrap(), old);
    let migrated: serde_json::Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    assert_eq!(migrated["version"], 2);
    assert!(s.ok(TASK).contains("Build P0"));
    assert!(s.ok(TASK).contains("Permissions: none"));
    assert_eq!(s.ok(CREATE), "2\n");
    assert_eq!(fs::read(&backup).unwrap(), old);
}

#[test]
fn interrupted_upgrade_reuses_only_an_identical_backup() {
    use std::os::unix::fs::PermissionsExt;
    let s = legacy();
    let backup = s.0.join("pikanix/tasks.v1.json.bak");
    let old = fs::read(s.file()).unwrap();
    fs::write(&backup, "unrelated").unwrap();
    fs::set_permissions(&backup, fs::Permissions::from_mode(0o600)).unwrap();
    s.fails(BEGIN);
    assert_eq!(fs::read(&backup).unwrap(), b"unrelated");
    assert_eq!(fs::read(s.file()).unwrap(), old);
    fs::write(&backup, &old).unwrap();
    s.ok(BEGIN);
    s.ok(BEGIN);
    assert_eq!(s.ok(ACTION).matches("Attempt 1").count(), 1);
    assert_eq!(fs::read(&backup).unwrap(), old);
}

#[test]
fn deleting_an_attempt_must_not_reassign_an_artifact_to_the_next_attempt() {
    let s = start();
    s.ok(ARTIFACT);
    s.ok(&observation("receipt", "1", "not-run", "not-scheduled"));
    s.ok(&observation("verify", "1", "not-run", "checked"));
    s.ok(RETRY);
    let mut snapshot: serde_json::Value =
        serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    snapshot["tasks"][0]["progress"]["actions"][0]["attempts"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    let bytes = serde_json::to_vec(&snapshot).unwrap();
    fs::write(s.file(), &bytes).unwrap();
    s.fails(&["artifact", "show", "1", "report"]);
    s.fails(CREATE);
    assert_eq!(fs::read(s.file()).unwrap(), bytes);
}

#[test]
fn bad_provenance_outcomes_or_permissions_fail_closed() {
    let s = start();
    s.ok(ARTIFACT);
    s.ok(&observation("receipt", "1", "succeeded", "job"));
    s.ok(&observation("verify", "1", "succeeded", "check"));
    s.ok(COMPLETE);
    let original: serde_json::Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    for (pointer, replacement) in [
        (
            "/progress/artifacts/0/visibility",
            serde_json::json!("public"),
        ),
        ("/progress/artifacts/0/action", serde_json::json!("other")),
        ("/progress/artifacts/0/attempt", serde_json::json!(0)),
        (
            "/progress/actions/0/attempts/0/receipt/source",
            serde_json::json!("executor"),
        ),
        (
            "/progress/actions/0/attempts/0/receipt/outcome",
            serde_json::json!("maybe"),
        ),
        (
            "/progress/actions/0/attempts/0/verification",
            serde_json::Value::Null,
        ),
        ("/progress/actions/0/attempts", serde_json::json!([])),
        ("/progress/actions/0/baseline", serde_json::json!(" ")),
        ("/progress/completion_evidence", serde_json::Value::Null),
        ("/handoff", serde_json::json!(1)),
    ] {
        let mut snapshot = original.clone();
        *snapshot["tasks"][0].pointer_mut(pointer).unwrap() = replacement;
        let bytes = serde_json::to_vec(&snapshot).unwrap();
        fs::write(s.file(), &bytes).unwrap();
        s.fails(TASK);
        s.fails(CREATE);
        assert_eq!(fs::read(s.file()).unwrap(), bytes, "{pointer}");
    }
}

#[test]
fn conflicting_receipts_have_a_single_winner() {
    let s = start();
    let children: Vec<_> = ["first-receipt", "second-receipt"]
        .into_iter()
        .map(|note| {
            s.cli(&observation("receipt", "1", "succeeded", note))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    let results: Vec<_> = children
        .into_iter()
        .map(|mut c| c.wait().unwrap().success())
        .collect();
    assert_ne!(results[0], results[1]);
    let action = s.ok(ACTION);
    assert_eq!(action.contains("first-receipt"), results[0]);
    assert_eq!(action.contains("second-receipt"), results[1]);
}

#[test]
fn separate_verification_can_reject_a_reported_success() {
    let s = start();
    s.ok(&observation("receipt", "1", "succeeded", "zero-exit"));
    s.ok(&observation("verify", "1", "failed", "wrong-build"));
    check(&s, "Failed");
    s.fails(COMPLETE);
    s.fails(RETRY);
    s.ok(CANCEL);
    let show = s.ok(ACTION);
    assert!(show.contains("zero-exit") && show.contains("wrong-build"));
}

#[test]
fn invalid_progress_arguments_never_change_the_snapshot() {
    let s = start();
    let bytes = fs::read(s.file()).unwrap();
    for (index, bad) in [
        (3, " "),
        (5, ""),
        (7, "0"),
        (9, "v\n2"),
        (11, " "),
        (13, "0"),
    ] {
        let mut item = ARTIFACT.to_vec();
        item[index] = bad;
        s.fails(&item);
    }
    for (attempt, outcome, note) in [
        ("0", "succeeded", "receipt"),
        ("1", "succeeded", " "),
        ("1", "failed", "invalid\rnote"),
    ] {
        s.fails(&observation("receipt", attempt, outcome, note));
    }
    assert_eq!(fs::read(s.file()).unwrap(), bytes);
}

#[test]
fn repeated_observations_identify_their_own_attempt() {
    let s = start();
    let old = observation("receipt", "1", "not-run", "refused");
    s.ok(&old);
    s.ok(&observation("verify", "1", "not-run", "no-job"));
    s.ok(RETRY);
    s.ok(&observation("receipt", "2", "unknown", "lost"));
    s.ok(&observation("verify", "2", "not-run", "never-started"));
    s.ok(&["action", "retry", "1", "build", "--after", "2"]);
    let unchanged = fs::read(s.file()).unwrap();
    assert_eq!(s.ok(&old), "build\t1\tNotRun\n");
    assert_eq!(s.ok(RETRY), "build\t2\tNotRun\n");
    assert_eq!(s.ok(BEGIN), "build\t1\tNotRun\n");
    assert_eq!(fs::read(s.file()).unwrap(), unchanged);
    check(&s, "InProgress");
}

#[test]
fn a_pending_task_explains_how_to_recover_without_repeating_it() {
    let s = start();
    let show = s.ok(TASK);
    assert!(
        show.contains("original job") && show.contains("action receipt"),
        "{show}"
    );
    s.ok(&observation("receipt", "1", "unknown", "timeout"));
    assert!(s.ok(TASK).contains("action verify"));
    s.ok(&observation("verify", "1", "not-run", "never-started"));
    assert!(s.ok(TASK).contains("action retry"));
    s.ok(CANCEL);
    assert!(!s.ok(TASK).contains("action retry"));
}

#[test]
fn upgrade_rejects_a_symlink_even_if_the_backup_bytes_match() {
    let s = legacy();
    let backup = s.0.join("pikanix/tasks.v1.json.bak");
    std::os::unix::fs::symlink(s.file(), &backup).unwrap();
    let old = fs::read(s.file()).unwrap();
    s.fails(BEGIN);
    assert_eq!(fs::read(s.file()).unwrap(), old);
    assert!(backup.is_symlink());
}

#[test]
fn actions_and_artifacts_with_the_same_names_are_scoped_by_task() {
    let s = start();
    s.ok(ARTIFACT);
    s.ok(CREATE);
    let mut other = BEGIN.to_vec();
    other[2] = "2";
    other[9] = "different-baseline";
    s.ok(&other);
    let mut artifact = ARTIFACT.to_vec();
    artifact[2] = "2";
    artifact[11] = "private-to-2";
    s.ok(&artifact);
    assert!(
        s.ok(&["artifact", "show", "2", "report"])
            .contains("private-to-2")
    );
    assert!(
        s.ok(&["artifact", "show", "1", "report"])
            .contains("report-42")
    );
    assert!(!s.ok(ACTION).contains("different-baseline"));
    assert!(
        s.ok(&["action", "show", "2", "build"])
            .contains("different-baseline")
    );
}
