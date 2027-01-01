use super::*;
use std::{os::unix::fs::PermissionsExt, path::Path};

fn here(s: &State, command: &str, directory: &Path, success: bool) -> String {
    let out = s
        .cli(&["env", command, "--here"])
        .current_dir(directory)
        .env("PATH", directory)
        .output()
        .unwrap();
    assert_eq!(out.status.success(), success, "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn tool_history_is_offline_and_never_echoes_paths_or_unverified_samples() {
    let s = State::new();
    assert!(s.ok(&["env", "history"]).contains("No saved tool trials"));
    s.fails(&["env", "history", "unknown"]);
    for command in ["verify", "reconcile"] {
        s.fails(&["env", command]);
        s.fails(&["env", command, "--here"]);
        s.fails(&["env", command, "1", "--here"]);
    }
    assert!(!s.file().parent().unwrap().exists());
    declaration(&s);
    s.ok(&[
        "task",
        "complete",
        "1",
        "--through",
        "inspect",
        "--evidence",
        "accepted",
    ]);
    s.ok(&["task", "cancel", "2"]);
    let mut request = CREATE.to_vec();
    request[5] = "nix:try-ripgrep";
    s.ok(&request);
    fs::remove_file(s.0.join(NAME)).unwrap();
    let before = fs::read(s.file()).unwrap();
    let all = s.ok(&["env", "history"]);
    for detail in [
        "Trial task 1   jq   Completed",
        "result verified",
        "pikanix env show 1",
        "Declaration task 2   project   Cancelled   receipt unknown",
        "Same-scope task 3   ripgrep   Created   unverified, no managed trial evidence",
        "pikanix task show 3",
    ] {
        assert!(all.contains(detail), "{detail}: {all}");
    }
    assert!(!all.contains("Trial task 3"), "{all}");
    assert!(
        all.find("Same-scope task 3") < all.find("Trial task 1"),
        "{all}"
    );
    for forbidden in [
        "/nix/store",
        s.0.to_str().unwrap(),
        NAME,
        "env show 3",
        "env try ",
        "env keep ",
        "File matches",
    ] {
        assert!(!all.contains(forbidden), "{all}");
    }
    let jq = s.ok(&["env", "history", "jq"]);
    assert!(
        jq.contains("Declaration task 2") && !jq.contains("ripgrep"),
        "{jq}"
    );
    let rg = s.ok(&["env", "history", "ripgrep"]);
    assert!(
        !rg.contains("Declaration task") && !rg.contains("jq"),
        "{rg}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn an_untrusted_directory_is_refused_even_when_the_file_matches() {
    let s = State::new();
    declaration(&s);
    let before = fs::read(s.file()).unwrap();
    fs::set_permissions(&s.0, fs::Permissions::from_mode(0o770)).unwrap();
    for command in ["verify", "reconcile"] {
        let out = s
            .cli(&["env", command, "--here"])
            .current_dir(&s.0)
            .output()
            .unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("directory you own"),
            "{out:?}"
        );
    }
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn a_later_manual_action_preserves_the_trial_but_disables_saving_from_that_task() {
    let s = State::new();
    declaration(&s);
    s.ok(&["task", "cancel", "2"]);
    assert!(s.ok(&["env", "show", "1"]).contains("pikanix env keep 1"));
    s.ok(&[
        "action",
        "begin",
        "1",
        "note",
        "--capability",
        "manual",
        "--capability-version",
        "1",
        "--baseline",
        "local",
    ]);
    for step in ["receipt", "verify"] {
        s.ok(&[
            "action",
            step,
            "1",
            "note",
            "--attempt",
            "1",
            "--outcome",
            "succeeded",
            "--evidence",
            "local",
        ]);
    }
    let before = fs::read(s.file()).unwrap();
    let history = s.ok(&["env", "history"]);
    assert!(history.contains("pikanix env show 1"), "{history}");
    let trial = s.ok(&["env", "show", "1"]);
    assert!(
        trial.contains("Verified trial: jq") && trial.contains("pikanix env try jq"),
        "{trial}"
    );
    assert!(!trial.contains("pikanix env keep"), "{trial}");
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn here_uses_the_original_directory_and_keeps_receipt_file_and_executable_separate() {
    let s = State::new();
    declaration(&s);
    let before = fs::read(s.file()).unwrap();
    let copy = s.0.join("copy");
    fs::create_dir(&copy).unwrap();
    fs::copy(s.0.join(NAME), copy.join(NAME)).unwrap();
    let report = here(&s, "verify", &copy, false);
    assert!(
        !report.contains("task 2") && !report.contains(NAME),
        "{report}"
    );
    fs::write(s.0.join("jq"), "#!/bin/sh\nprintf unsafe > marker\n").unwrap();
    fs::set_permissions(s.0.join("jq"), fs::Permissions::from_mode(0o700)).unwrap();
    let junk = "pikanix.user.ripgrep.json";
    fs::write(s.0.join(junk), "unrelated file").unwrap();
    let report = here(&s, "reconcile", &s.0, false);
    assert!(
        report.contains("receipt unknown") && report.contains("file matches"),
        "{report}"
    );
    assert!(
        !report.contains("executable") && !report.contains(junk),
        "{report}"
    );
    let report = here(&s, "verify", &s.0, false);
    for detail in [
        "task 2",
        NAME,
        "receipt unknown",
        "file matches",
        "executable",
        "pikanix env verify 2",
    ] {
        assert!(report.contains(detail), "{detail}: {report}");
    }
    assert!(!s.0.join("marker").exists());
    fs::write(s.0.join(NAME), "private edit\n").unwrap();
    let changed = here(&s, "reconcile", &s.0, false);
    assert!(
        changed.contains("file changed") && !changed.contains("private edit"),
        "{changed}"
    );
    fs::remove_file(s.0.join(NAME)).unwrap();
    std::os::unix::fs::symlink(copy.join(NAME), s.0.join(NAME)).unwrap();
    let linked = here(&s, "reconcile", &s.0, false);
    assert!(linked.contains("file unverified"), "{linked}");
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn a_reused_filename_never_selects_the_newest_task_and_other_files_are_still_checked() {
    let s = State::new();
    declaration(&s);
    let mut state = data(&s);
    let mut trial = state["tasks"][0].clone();
    trial["id"] = 3.into();
    let proof = trial["progress"]["artifacts"][0]["reference"]
        .as_str()
        .unwrap()
        .replace("1/inspect", "3/inspect");
    trial["progress"]["artifacts"][0]["reference"] = proof.clone().into();
    trial["progress"]["actions"][0]["attempts"][0]["verification"]["evidence"] = proof.into();
    state["tasks"].as_array_mut().unwrap().push(trial);
    for (task, scope) in [(4, "project"), (5, "user")] {
        let mut keep = state["tasks"][1].clone();
        keep["id"] = task.into();
        keep["declaration_trial"] = 3.into();
        keep["scope"] = format!("declaration:{scope}:jq").into();
        let text = &mut keep["progress"]["actions"][0]["baseline"];
        *text = text
            .as_str()
            .unwrap()
            .replace("trial=1/", "trial=3/")
            .replace(".project.", &format!(".{scope}."))
            .into();
        let mut record = state["declarations"][0].clone();
        record["task"] = task.into();
        record["trial"] = 3.into();
        record["scope"] = scope.into();
        state["tasks"].as_array_mut().unwrap().push(keep);
        state["declarations"].as_array_mut().unwrap().push(record);
    }
    fs::write(s.file(), serde_json::to_vec(&state).unwrap()).unwrap();
    s.ok(&["task", "cancel", "2"]);
    let before = fs::read(s.file()).unwrap();
    for command in ["reconcile", "verify"] {
        let report = here(&s, command, &s.0, false);
        assert!(
            report.contains("multiple tasks: 2, 4") && !report.contains("file matches"),
            "{report}"
        );
        assert!(
            report.contains("task 5") && report.contains("file missing"),
            "{report}"
        );
    }
    assert_eq!(fs::read(s.file()).unwrap(), before);
}
