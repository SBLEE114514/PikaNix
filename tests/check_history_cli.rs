mod common;
#[path = "common/terminal.rs"]
mod terminal;
use common::State;
use std::{
    fs,
    io::{self, Write},
};
use terminal::{local_socket, terminal};

#[test]
fn status_does_not_create_state_or_contact_the_executor() {
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};
    let s = State::new();
    let text = s.ok(&["status"]);
    assert!(
        text.contains("No saved checks") && text.contains("Executor socket unavailable"),
        "{text}"
    );
    assert!(!text.contains("plan check --reuse"));
    assert!(fs::read_dir(&s.0).unwrap().next().is_none());
    fs::set_permissions(&s.0, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = UnixListener::bind(s.0.join("pikanix-executor.sock")).unwrap();
    socket.set_nonblocking(true).unwrap();
    let all = s.ok(&["status", "--all"]);
    assert!(
        all.contains("Executor socket present (response untested)")
            && all.contains("criticalServiceReaders"),
        "{all}"
    );
    assert_eq!(
        socket.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(!s.file().parent().unwrap().exists());
}

#[test]
fn status_reports_the_latest_group_and_an_older_unfinished_group_without_replaying() {
    let s = State::new();
    let _socket = local_socket(&s);
    terminal(&s, &["plan", "check", "nix.store-space@1"], "");
    let pending = s.ok(&["status"]);
    assert!(
        pending.contains("Check #1   0/1 verified") && pending.contains("pikanix plan resume 1"),
        "{pending}"
    );
    s.ok(&["task", "revoke", "1", "--after", "0"]);
    terminal(&s, &["plan", "check", "systemd.failed-services@1"], "");
    s.ok(&["task", "cancel", "2"]);
    let before = fs::read(s.file()).unwrap();
    let text = s.ok(&["status"]);
    assert!(
        text.contains("Check #2   0/1 verified") && text.contains("1 closed without verification"),
        "{text}"
    );
    assert!(
        text.contains("pikanix plan report --check 2")
            && text.contains("pikanix plan report --check 1"),
        "{text}"
    );
    assert!(
        !text.contains("plan resume") && !text.contains("plan check --reuse"),
        "{text}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn status_explains_denied_pending_steps_without_hiding_a_remaining_choice() {
    let s = State::new();
    let _socket = local_socket(&s);
    terminal(
        &s,
        &[
            "plan",
            "check",
            "nix.store-space@1",
            "systemd.failed-services@1",
        ],
        "",
    );
    let deny = |cap: &str| {
        s.ok(&["policy", "set", cap, "--version", "1", "--decision", "deny"]);
    };
    deny("nix.store-space");
    let partial = s.ok(&["status"]);
    let explain = "pikanix policy explain 1 nix.store-space --version 1";
    assert!(partial.contains(explain), "{partial}");
    assert!(partial.contains("pikanix plan resume 1"), "{partial}");
    deny("systemd.failed-services");
    let before = fs::read(s.file()).unwrap();
    let blocked = s.ok(&["status"]);
    assert!(
        blocked.contains("pikanix plan report --check 1"),
        "{blocked}"
    );
    assert!(
        blocked.contains("2 pending") && blocked.contains(explain),
        "{blocked}"
    );
    assert!(!blocked.contains("plan resume 1"), "{blocked}");
    assert!(
        !blocked.contains("plan check --reuse nix.store-space@1"),
        "{blocked}"
    );
    assert_eq!(s.ok(&["status"]), blocked);
    assert_eq!(fs::read(s.file()).unwrap(), before);
    s.ok(&["policy", "remove", "nix.store-space", "--version", "1"]);
    let restored = s.ok(&["status"]);
    assert!(
        restored.contains("plan resume 1") && !restored.contains(explain),
        "{restored}"
    );
}

#[test]
fn a_denied_check_does_not_hide_an_earlier_interruption() {
    let s = State::new();
    let _socket = local_socket(&s);
    terminal(&s, &["plan", "check", "nix.store-space@1"], "");
    terminal(&s, &["plan", "check", "systemd.failed-services@1"], "");
    s.ok(&[
        "policy",
        "set",
        "systemd.failed-services",
        "--version",
        "1",
        "--decision",
        "deny",
    ]);
    let resumable = s.ok(&["status"]);
    assert!(
        resumable.contains("pikanix plan resume 1") && !resumable.contains("plan resume 2"),
        "{resumable}"
    );
    s.ok(&["task", "revoke", "1", "--after", "0"]);
    let before = fs::read(s.file()).unwrap();
    let blocked = s.ok(&["status"]);
    for fragment in [
        "plan report --check 1",
        "plan report --check 2",
        "1 blocked",
        "pending steps currently denied",
    ] {
        assert!(blocked.contains(fragment), "{fragment}: {blocked}");
    }
    assert!(
        !blocked.contains("plan resume") && !blocked.contains("plan check --reuse"),
        "{blocked}"
    );
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn status_rejects_corrupt_or_orphaned_state() {
    let s = State::new();
    s.ok(common::CREATE);
    fs::write(s.file(), b"broken").unwrap();
    s.fails(&["status", "--all"]);
    assert_eq!(fs::read(s.file()).unwrap(), b"broken");
    fs::rename(s.file(), s.0.join("pikanix/tasks.v8.json.bak")).unwrap();
    s.fails(&["status"]);
    assert!(!s.file().exists());
}

#[test]
fn status_reports_a_busy_directory_instead_of_treating_it_as_empty() {
    let s = State::new();
    s.ok(common::CREATE);
    let owner = fs::File::open(s.file().parent().unwrap()).unwrap();
    owner.lock().unwrap();
    let out = s.cli(&["status"]).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("busy"));
    assert!(out.stdout.is_empty());
}

#[test]
fn empty_history_and_unavailable_records_never_initialize_private_storage() {
    for args in [
        &["task", "list"][..],
        &["session", "list"],
        &["policy", "list"],
        &["policy", "remove", "nixos.current-system", "--version", "1"],
        &["plan", "history"],
        &["workflow", "list"],
    ] {
        let s = State::new();
        s.ok(args);
        assert!(!s.file().parent().unwrap().exists(), "{args:?}");
    }
    for args in [
        &["task", "show", "1"][..],
        &["session", "show", "1"],
        &["session", "close", "1"],
        &["task", "cancel", "1"],
        &[
            "policy",
            "explain",
            "1",
            "nixos.current-system",
            "--version",
            "1",
        ],
        &["action", "show", "1", "before"],
        &["plan", "report", "1"],
        &["plan", "report", "--last"],
        &["plan", "report", "--check", "1"],
        &["plan", "diff", "--last"],
        &["plan", "export", "1"],
    ] {
        let s = State::new();
        let result = s.cli(args).output().unwrap();
        assert_eq!(result.status.code(), Some(1), "{args:?} {result:?}");
        assert!(!s.file().parent().unwrap().exists(), "{args:?}");
    }
}

#[test]
fn referring_to_a_missing_session_never_creates_a_new_store() {
    let s = State::new();
    let mut create = common::CREATE.to_vec();
    create.extend(["--session", "1"]);
    for args in [
        create.as_slice(),
        &["plan", "create", "nixos.current-system@1", "--session", "1"],
    ] {
        let result = s.cli(args).output().unwrap();
        assert_eq!(result.status.code(), Some(1), "{args:?} {result:?}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("session not found"));
        assert!(!s.file().parent().unwrap().exists(), "{args:?}");
    }
}

#[test]
fn listing_saved_state_cannot_ignore_a_backup_or_an_untrusted_directory() {
    use std::os::unix::fs::PermissionsExt;
    let s = State::new();
    let dir = s.0.join("pikanix");
    fs::create_dir(&dir).unwrap();
    let backup = dir.join("tasks.v1.json.bak");
    fs::write(&backup, b"preserve this backup").unwrap();
    fs::set_permissions(&backup, fs::Permissions::from_mode(0o600)).unwrap();
    for mode in [0o700, 0o755] {
        fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
        for args in [
            ["task", "list"],
            ["session", "list"],
            ["policy", "list"],
            ["plan", "history"],
        ] {
            let result = s.cli(&args).output().unwrap();
            assert_eq!(result.status.code(), Some(1), "{args:?}");
            let message = String::from_utf8_lossy(&result.stderr);
            let reason = if mode == 0o700 {
                "backup exists"
            } else {
                "private state directory"
            };
            assert!(message.contains(reason), "{args:?} {message}");
        }
    }
    assert!(!s.file().exists());
    assert_eq!(fs::read(backup).unwrap(), b"preserve this backup");
}

#[test]
fn empty_history_does_not_infer_checks_from_unrelated_tasks() {
    let s = State::new();
    assert!(s.ok(&["plan", "history"]).contains("No saved checks"));
    assert!(!s.file().exists());
    s.ok(common::CREATE);
    s.ok(&["plan", "create", "--read-only", "nix.store-space@1"]);
    let before = fs::read(s.file()).unwrap();
    assert!(s.ok(&["plan", "history"]).contains("No saved checks"));
    s.fails(&["plan", "report", "--last"]);
    s.fails(&["plan", "report", "--check", "1"]);
    assert!(s.ok(&["plan", "report", "2"]).contains("nix.store-space"));
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn preview_works_without_a_terminal_executor_or_state_and_rejects_write_operations() {
    let s = State::new();
    let read = s.ok(&["plan", "check", "--preview"]);
    for expected in [
        "Preview only",
        "3 new owner tasks",
        "nixos.system-generations@1",
        "systemd.failed-services@1",
        "nix.store-space@1",
        "NixOS: ",
        "Manual: ask",
        "saved locally",
    ] {
        assert!(read.contains(expected), "{expected}: {read}");
    }
    assert!(!read.contains("critical-services") && !read.contains("restart-user-service"));
    for pin in [
        "nix.build-probe@1",
        "systemd.restart-user-service@1",
        "nix.try-jq@1",
        "nixos.current-system@9",
    ] {
        s.fails(&["plan", "check", "--preview", pin]);
    }
    assert!(fs::read_dir(&s.0).unwrap().next().is_none());
}

#[test]
fn preview_uses_the_same_ordered_resume_selection_and_never_contacts_the_executor() {
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};
    let s = State::new();
    fs::set_permissions(&s.0, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = UnixListener::bind(s.0.join("pikanix-executor.sock")).unwrap();
    let space = "nix.store-space@1";
    let failed = "systemd.failed-services@1";
    terminal(&s, &["plan", "check", space, failed], "");
    terminal(&s, &["plan", "check", failed, space], "");
    s.ok(&["task", "revoke", "1", "--after", "0"]);
    s.ok(&[
        "policy",
        "set",
        "systemd.failed-services",
        "--version",
        "1",
        "--decision",
        "deny",
    ]);
    let before = fs::read(s.file()).unwrap();
    let resume = s.ok(&["plan", "check", "--preview", "--reuse", space, failed]);
    assert!(
        resume.contains("Check #1   0/2 verified   1 pending   1 blocked"),
        "{resume}"
    );
    assert!(
        resume.contains("pikanix plan report --check 1") && resume.contains("Manual: deny"),
        "{resume}"
    );
    assert!(
        !resume.contains("new owner tasks") && !resume.contains("Check #2"),
        "{resume}"
    );
    let fresh = s.ok(&["plan", "check", "--preview", space, failed]);
    assert!(
        fresh.contains("2 new owner tasks") && !fresh.contains("Check #1"),
        "{fresh}"
    );
    let other = s.ok(&["plan", "check", "--preview", "--reuse", failed]);
    assert!(
        other.contains("1 new owner task") && other.contains("Manual: deny"),
        "{other}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), before);
    socket.set_nonblocking(true).unwrap();
    assert_eq!(
        socket.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn first_review_stops_before_saving_when_the_executor_or_state_changes() {
    let args = ["plan", "check", "--reuse", "nix.store-space@1"];
    let prompt = "Create a new check as owner?";
    let s = State::new();
    let socket = local_socket(&s);
    let (status, text) = terminal::respond(&s, &args, prompt, "yes\n", || {
        drop(socket);
        fs::remove_file(s.0.join("pikanix-executor.sock")).unwrap();
    });
    assert_eq!(status.code(), Some(1), "{text}");
    assert!(text.contains("executor socket unavailable"), "{text}");
    assert!(!s.file().parent().unwrap().exists());

    let _socket = local_socket(&s);
    let (status, text) = terminal::respond(&s, &args, prompt, "yes\n", || {
        s.ok(common::CREATE);
    });
    assert_eq!(status.code(), Some(1), "{text}");
    assert!(text.contains("inspect pikanix plan history"), "{text}");
    assert_eq!(s.ok(&["task", "list"]).lines().count(), 1);
    assert!(s.ok(&["plan", "history"]).contains("No saved checks"));
}

#[test]
fn reuse_previews_new_scope_and_only_continues_the_exact_unfinished_check() {
    let s = State::new();
    let _socket = local_socket(&s);
    let space = "nix.store-space@1";
    let failed = "systemd.failed-services@1";
    let args = ["plan", "check", "--reuse", space, failed];
    s.fails(&args);
    let preview = terminal(&s, &args, "\n");
    assert!(
        preview.contains("Create a new check")
            && preview.contains(space)
            && preview.contains(failed)
            && preview.contains("No tasks created"),
        "{preview}"
    );
    assert!(!s.file().parent().unwrap().exists());
    let created = terminal(&s, &args, "yes\n");
    assert!(created.contains("Check #1 saved"), "{created}");
    terminal(&s, &["plan", "check", failed, space], "");
    terminal(&s, &["plan", "check", space], "");
    let before = fs::read(s.file()).unwrap();
    let preview = terminal(&s, &args, "\n");
    assert!(
        preview.contains("Resume check #1") && !preview.contains("Resuming"),
        "{preview}"
    );
    let confirmed = terminal(&s, &args, "yes\n");
    assert!(
        confirmed.contains("Resuming check #1") && !confirmed.contains("saved."),
        "{confirmed}"
    );
    assert_eq!(before, fs::read(s.file()).unwrap());
    s.ok(&["task", "revoke", "1", "--after", "0"]);
    s.ok(&["task", "revoke", "2", "--after", "0"]);
    let before = fs::read(s.file()).unwrap();
    let paused = terminal(&s, &args, "yes\n");
    assert!(
        paused.contains("Paused") && !paused.contains("Create a new check"),
        "{paused}"
    );
    assert_eq!(before, fs::read(s.file()).unwrap());
    for id in ["1", "2"] {
        s.ok(&["task", "cancel", id]);
    }
    let closed = terminal(&s, &args, "\n");
    assert!(closed.contains("Create a new check"), "{closed}");
    let write = terminal(
        &s,
        &["plan", "check", "--reuse", "nix.build-probe@1"],
        "yes\n",
    );
    assert!(write.contains("read-only"), "{write}");
    assert!(!s.ok(&["plan", "history"]).contains("Check #4"));
}

#[test]
fn fresh_checks_keep_distinct_groups_and_reopen_offline_in_saved_order() {
    let s = State::new();
    let socket = local_socket(&s);
    s.ok(common::CREATE);
    let first = terminal(
        &s,
        &[
            "plan",
            "check",
            "nix.store-space@1",
            "systemd.failed-services@1",
        ],
        "",
    );
    assert!(first.contains("Check #1"), "{first}");
    s.ok(&["plan", "create", "--read-only", "nixos.current-system@1"]);
    let second = terminal(&s, &["plan", "check"], "");
    assert!(second.contains("Check #2"), "{second}");
    drop(socket);
    fs::remove_file(s.0.join("pikanix-executor.sock")).unwrap();

    let before = fs::read(s.file()).unwrap();
    let history = s.ok(&["plan", "history"]);
    assert!(history.find("Check #2").unwrap() < history.find("Check #1").unwrap());
    assert!(history.contains("nix.store-space") && history.contains("systemd.failed-services"));
    assert!(!history.contains("nixos.current-system"));
    let report = s.ok(&["plan", "report", "--check", "1"]);
    assert!(
        report.contains("Check #1") && report.contains("Unknown"),
        "{report}"
    );
    assert!(report.find("Task 2").unwrap() < report.find("Task 3").unwrap());
    assert!(
        report.find("nix.store-space").unwrap() < report.find("systemd.failed-services").unwrap()
    );
    let last = s.ok(&["plan", "report", "--last"]);
    assert_eq!(last, s.ok(&["plan", "report", "--check", "2"]));
    assert!(last.contains("Check #2") && !last.contains("Task 3"));
    for id in 5..=7 {
        assert!(last.contains(&format!("Task {id}")), "{last}");
    }
    for args in [
        &["--last", "--check", "1"][..],
        &["--last", "2"],
        &["--check", "1", "2"],
        &["--check", "0"],
        &["--check", "3"],
    ] {
        s.fails(&[&["plan", "report"][..], args].concat());
    }
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn resume_requires_explicit_terminal_confirmation_and_keeps_the_original_tasks() {
    let s = State::new();
    let _socket = local_socket(&s);
    terminal(&s, &["plan", "check", "nix.store-space@1"], "");
    terminal(&s, &["plan", "check", "systemd.failed-services@1"], "");
    let before = fs::read(s.file()).unwrap();

    let (read, mut write) = io::pipe().unwrap();
    write.write_all(b"yes\nyes\n").unwrap();
    drop(write);
    let piped = s.cli(&["plan", "resume"]).stdin(read).output().unwrap();
    assert!(
        !piped.status.success()
            && String::from_utf8_lossy(&piped.stderr).contains("interactive terminal"),
        "{piped:?}"
    );
    for input in ["", "\n", "y\n"] {
        let skipped = terminal(&s, &["plan", "resume"], input);
        assert!(
            skipped.contains("Resume check #2")
                && skipped.contains("Check unchanged")
                && !skipped.contains("Resuming"),
            "{skipped}"
        );
    }

    let confirmed = terminal(&s, &["plan", "resume", "1"], "yes\n");
    assert!(
        confirmed.contains("Resuming check #1")
            && confirmed.contains("nix.store-space")
            && !confirmed.contains("systemd.failed-services"),
        "{confirmed}"
    );
    assert_eq!(before, fs::read(s.file()).unwrap());

    s.ok(&["task", "revoke", "2", "--after", "0"]);
    let summary = || -> serde_json::Value {
        serde_json::from_str(&s.ok(&["plan", "report", "--json", "--check", "2"])).unwrap()
    };
    assert_eq!(summary()["steps"][0]["progress"], "blocked");
    assert_eq!(summary()["progress"]["blocked"], 1);
    let paused = terminal(&s, &["plan", "resume"], "yes\n");
    assert!(
        paused.contains("Paused") && !paused.contains("Resuming"),
        "{paused}"
    );
    s.ok(&["task", "cancel", "2"]);
    assert_eq!(
        summary()["steps"][0]["progress"],
        "closed_without_verification"
    );
    assert_eq!(summary()["progress"]["closed_without_verification"], 1);
    assert_eq!(summary()["steps"][0]["finding"]["kind"], "unverified");
    let skipped = terminal(&s, &["plan", "resume"], "");
    assert!(skipped.contains("Resume check #1"), "{skipped}");
    assert!(s.ok(&["plan", "report", "--last"]).contains("Check #2"));
}

#[test]
fn check_and_status_keep_skipped_steps_visible_without_diagnosing_other_resources() {
    let s = State::new();
    let _socket = local_socket(&s);
    let transcript = terminal(&s, &["plan", "check", "nix.store-space@1"], "");
    let bytes = fs::read(s.file()).unwrap();
    for text in [
        transcript,
        s.ok(&["status"]),
        s.ok(&["plan", "report", "--last"]),
    ] {
        assert!(
            text.contains("Saved findings for check #1")
                && text.contains("Space available: unknown"),
            "{text}"
        );
        assert!(
            !text.contains("Failed system services:") && !text.contains("Booted "),
            "{text}"
        );
    }
    assert_eq!(bytes, fs::read(s.file()).unwrap());
}

#[test]
fn verified_evidence_is_reused_when_resuming_a_partially_finished_check() {
    let s = State::new();
    let _socket = local_socket(&s);
    terminal(
        &s,
        &[
            "plan",
            "check",
            "nixos.system-generations@1",
            "nix.store-space@1",
        ],
        "",
    );
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    let legacy: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/tasks-v5-diagnostic.json")).unwrap();
    // Simulate the first task's verified receipt surviving a CLI interruption.
    for key in ["progress", "status", "authority"] {
        data["tasks"][0][key] = legacy["tasks"][0][key].clone();
    }
    let bytes = serde_json::to_vec(&data).unwrap();
    fs::write(s.file(), &bytes).unwrap();
    assert!(s.ok(&["plan", "report", "1"]).contains("generation 42"));
    let local = s.ok(&["plan", "report", "--last", "--json"]);
    let json: serde_json::Value = serde_json::from_str(&local).unwrap();
    assert_eq!(json["mixed_running_systems"], serde_json::Value::Null);
    assert_eq!(json["steps"][0]["progress"], "verified");
    assert_eq!(json["steps"][0]["finding"]["kind"], "legacy_text");
    assert_eq!(json["steps"][1]["progress"], "pending");
    assert_eq!(json["steps"][1]["finding"]["kind"], "unverified");
    assert!(!local.contains("generation 42") && !local.contains("/nix/store/"));
    let report = s.ok(&["plan", "report", "--last"]);
    assert!(
        report.contains("generation 42") && report.contains("Unknown"),
        "{report}"
    );
    let resumed = terminal(&s, &["plan", "resume"], "yes\n");
    let (_, work) = resumed
        .split_once("Resuming check #1")
        .unwrap_or_else(|| panic!("{resumed}"));
    assert!(
        work.contains("Task 2") && !work.contains("Task 1"),
        "{work}"
    );
    for text in [work, &s.ok(&["status"])] {
        assert!(
            text.contains("Boot targets: unknown (legacy text only)")
                && text.contains("Space available: unknown"),
            "{text}"
        );
        assert!(
            !text.contains("generation 42") && !text.contains("differs from running"),
            "{text}"
        );
    }
    assert_eq!(bytes, fs::read(s.file()).unwrap());
}

#[test]
fn pick_saves_only_the_selected_check() {
    for (choice, capability) in [
        ("1", "nixos.system-generations"),
        ("2", "systemd.failed-services"),
        ("3", "nix.store-space"),
    ] {
        let s = State::new();
        let _socket = local_socket(&s);
        let (status, text) = terminal::run(
            &s,
            &["plan", "check", "--pick"],
            &format!("{choice}\nyes\n"),
        );
        assert_eq!(status.code(), Some(1), "{choice}: {text}");
        assert!(text.contains("Create a new check as owner?"), "{text}");
        let report: serde_json::Value =
            serde_json::from_str(&s.ok(&["plan", "report", "--last", "--json"])).unwrap();
        assert_eq!(report["steps"].as_array().unwrap().len(), 1, "{report}");
        assert_eq!(report["steps"][0]["capability"], capability, "{report}");
        assert_eq!(report["steps"][0]["version"], "1", "{report}");
        assert_eq!(report["progress"]["pending"], 1, "{report}");
        assert_eq!(s.ok(&["task", "list"]).lines().count(), 1);
    }
}

#[test]
fn pick_rejects_ambiguous_input() {
    let s = State::new();
    let (read, mut write) = io::pipe().unwrap();
    write.write_all(b"2\nyes\n").unwrap();
    drop(write);
    let piped = s
        .cli(&["plan", "check", "--pick"])
        .stdin(read)
        .output()
        .unwrap();
    assert!(!piped.status.success(), "{piped:?}");
    assert!(
        String::from_utf8_lossy(&piped.stderr).contains("interactive terminal required"),
        "{piped:?}"
    );
    assert!(!s.file().exists());

    for args in [
        &["plan", "check", "--pick", "--preview"][..],
        &["plan", "check", "--pick", "nix.store-space@1"],
    ] {
        let (status, text) = terminal::run(&s, args, "2\nyes\nyes\n");
        assert_eq!(status.code(), Some(2), "{args:?}: {text}");
        assert!(!text.contains("Choose one"), "{args:?}: {text}");
        assert!(!s.file().exists(), "{args:?}");
    }

    for input in ["0\n", "4\n", "yes\n", "2 3\n"] {
        let s = State::new();
        let _socket = local_socket(&s);
        let (status, text) = terminal::run(&s, &["plan", "check", "--pick"], input);
        assert_eq!(status.code(), Some(1), "{input:?}: {text}");
        assert!(text.contains("enter one number from the list"), "{text}");
        assert!(!text.contains("Create a new check"), "{input:?}: {text}");
        assert!(!s.file().exists(), "{input:?}");
    }

    for input in ["\n", ""] {
        let s = State::new();
        let (status, text) = terminal::run(&s, &["plan", "check", "--pick"], input);
        assert_eq!(status.code(), Some(0), "{input:?}: {text}");
        assert!(text.contains("Choose one"), "{text}");
        assert!(!s.file().exists(), "{input:?}");
    }

    let s = State::new();
    let _socket = local_socket(&s);
    let (status, text) = terminal::run(&s, &["plan", "check", "--pick"], "2\nno\n");
    assert_eq!(status.code(), Some(0), "{text}");
    assert!(text.contains("No tasks created."), "{text}");
    assert!(!s.file().exists());
}

#[test]
fn pick_reuses_only_exact_unfinished_groups() {
    let s = State::new();
    let _socket = local_socket(&s);
    terminal(
        &s,
        &[
            "plan",
            "check",
            "nix.store-space@1",
            "systemd.failed-services@1",
        ],
        "",
    );
    let before = fs::read(s.file()).unwrap();
    let (status, text) = terminal::run(&s, &["plan", "check", "--pick"], "2\nno\n");
    assert_eq!(status.code(), Some(0), "{text}");
    assert!(
        text.contains("Create a new check")
            && !text.contains("Resume check #")
            && text.contains("No tasks created."),
        "{text}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), before);

    terminal(&s, &["plan", "check", "systemd.failed-services@1"], "");
    let before = fs::read(s.file()).unwrap();
    let (status, text) = terminal::run(&s, &["plan", "check", "--pick", "--reuse"], "2\n\n");
    assert_eq!(status.code(), Some(0), "{text}");
    assert!(
        text.contains("Resume check #2")
            && text.contains("Check unchanged")
            && !text.contains("Create a new check"),
        "{text}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn pick_reports_blocked_single_checks_without_starting_another() {
    for operation in ["revoke", "handoff"] {
        let s = State::new();
        let _socket = local_socket(&s);
        terminal(&s, &["plan", "check", "systemd.failed-services@1"], "");
        let report: serde_json::Value =
            serde_json::from_str(&s.ok(&["plan", "report", "--last", "--json"])).unwrap();
        let task = report["steps"][0]["task"].as_u64().unwrap().to_string();
        if operation == "revoke" {
            s.ok(&["task", "revoke", &task, "--after", "0"]);
        } else {
            s.ok(&["task", "handoff", &task, "--after", "0", "--to", "pika"]);
        }
        let before = fs::read(s.file()).unwrap();
        let (status, text) = terminal::run(&s, &["plan", "check", "--pick"], "2\n");
        assert_eq!(status.code(), Some(1), "{operation}: {text}");
        assert!(
            text.contains("Check #1")
                && text.contains("1 blocked")
                && !text.contains("Create a new check"),
            "{operation}: {text}"
        );
        assert_eq!(fs::read(s.file()).unwrap(), before, "{operation}");
    }
}

#[test]
fn pick_hint_is_local_and_scope_preserving() {
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};
    let s = State::new();
    let plain = s.ok(&["plan", "check", "--preview"]);
    assert!(
        plain.contains("pikanix status --all")
            && plain.contains("interactive terminal")
            && plain.contains("local executor"),
        "{plain}"
    );
    assert!(!s.file().exists());

    for args in [
        &["plan", "check", "--preview", "nix.store-space@1"][..],
        &["plan", "check", "--preview", "--reuse"],
    ] {
        let text = s.ok(args);
        assert!(
            !text.contains("pikanix plan check --pick") && !text.contains("pikanix status --all"),
            "{args:?}: {text}"
        );
        assert!(!s.file().exists(), "{args:?}");
    }

    fs::set_permissions(&s.0, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = UnixListener::bind(s.0.join("pikanix-executor.sock")).unwrap();
    socket.set_nonblocking(true).unwrap();
    let ready = s.ok(&["plan", "check", "--preview"]);
    assert!(
        ready.contains("pikanix plan check --pick")
            && ready.contains("interactive terminal")
            && ready.contains("local executor"),
        "{ready}"
    );
    assert!(!ready.contains("pikanix status --all"), "{ready}");
    assert!(!s.file().exists());
    assert_eq!(
        socket.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn previous_hint_is_pinned_to_the_reported_check() {
    let s = State::new();
    let _socket = local_socket(&s);
    let (first_status, first) =
        terminal::run(&s, &["plan", "check", "systemd.failed-services@1"], "");
    assert_eq!(first_status.code(), Some(1), "{first}");
    assert!(
        first.contains("Check #1 saved") && !first.contains("plan diff --previous"),
        "a single check has no earlier comparison: {first}"
    );

    let (second_status, second) =
        terminal::run(&s, &["plan", "check", "systemd.failed-services@1"], "");
    assert_eq!(second_status.code(), Some(1), "{second}");
    assert!(
        second.contains("Check #2 saved") && second.contains("pikanix plan diff --previous 2"),
        "{second}"
    );
    let data: serde_json::Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    let tasks = data["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    for task in tasks {
        assert_eq!(task["progress"]["actions"], serde_json::json!([]));
        assert!(task["authority"]["approval"].is_null());
        assert!(task["context"]["agent"].is_null());
    }

    // Following the hint only reads saved evidence: no new task, query or approval.
    let saved = fs::read(s.file()).unwrap();
    let copied = s.ok(&["plan", "diff", "--previous", "2"]);
    assert_eq!(copied, s.ok(&["plan", "diff", "1", "2"]));
    assert!(copied.contains("Check #1 -> Check #2"), "{copied}");
    assert_eq!(fs::read(s.file()).unwrap(), saved);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(s.file()).unwrap()).unwrap(),
        data
    );

    // A later group changes the default anchor but not the copied hint.
    let (third_status, third) =
        terminal::run(&s, &["plan", "check", "systemd.failed-services@1"], "");
    assert_eq!(third_status.code(), Some(1), "{third}");
    assert!(
        third.contains("Check #3 saved") && third.contains("pikanix plan diff --previous 3"),
        "{third}"
    );
    let saved = fs::read(s.file()).unwrap();
    assert_eq!(
        s.ok(&["plan", "diff", "--previous", "2"]),
        s.ok(&["plan", "diff", "1", "2"])
    );
    assert_eq!(
        s.ok(&["plan", "diff", "--previous"]),
        s.ok(&["plan", "diff", "2", "3"])
    );
    assert_eq!(
        s.ok(&["plan", "diff", "--last"]),
        s.ok(&["plan", "diff", "2", "3"])
    );
    assert_eq!(s.ok(&["task", "list"]).lines().count(), 3);
    let local = s.ok(&["plan", "report", "--last", "--json"]);
    assert!(!local.contains("plan diff --previous"), "{local}");
    assert_eq!(fs::read(s.file()).unwrap(), saved);
}

#[test]
fn opening_and_leaving_the_workbench_never_creates_state() {
    let state = State::new();
    state.fails(&["tui"]);
    let (status, transcript) = terminal::run(&state, &["tui"], "\n");
    assert!(status.success(), "{transcript}");
    assert!(
        transcript.contains("No saved tasks or checks"),
        "{transcript}"
    );
    assert!(!state.file().parent().unwrap().exists());
}

#[test]
fn pausing_a_task_requires_a_separate_confirmation() {
    let state = State::new();
    state.ok(common::CREATE);
    let before = std::fs::read(state.file()).unwrap();
    let (status, transcript) = terminal::run(&state, &["tui"], "1\np\nno\n\n");
    assert!(status.success(), "{transcript}");
    assert_eq!(std::fs::read(state.file()).unwrap(), before);

    let (status, transcript) = terminal::run(&state, &["tui"], "1\np\nyes\n\n");
    assert!(status.success(), "{transcript}");
    assert!(state.ok(&["task", "show", "1"]).contains("Status: Paused"));
}

#[test]
fn workbench_reopens_the_selected_group_without_creating_a_replacement() {
    let state = State::new();
    let _socket = local_socket(&state);
    terminal(&state, &["plan", "check", "nix.store-space@1"], "");
    terminal(&state, &["plan", "check", "systemd.failed-services@1"], "");
    let before = fs::read(state.file()).unwrap();

    let (status, transcript) = terminal::run(&state, &["tui"], "2\nc\nno\n\n");
    assert!(status.success(), "{transcript}");
    assert!(transcript.contains("Resume check #1"), "{transcript}");
    assert!(!transcript.contains("Resume check #2"), "{transcript}");
    assert_eq!(fs::read(state.file()).unwrap(), before);
}

#[test]
fn workbench_cannot_pause_a_task_in_a_replacement_state_directory() {
    let state = State::new();
    state.ok(common::CREATE);
    let (status, transcript) = terminal::exchange(
        &state,
        &["tui"],
        "1\np\n",
        "Enter yes to confirm.",
        "yes\n\n",
        || {
            fs::rename(state.file().parent().unwrap(), state.0.join("original")).unwrap();
            state.ok(common::CREATE);
        },
    );
    assert!(status.success(), "{transcript}");
    assert!(transcript.contains("different task store"), "{transcript}");
    assert!(state.ok(&["task", "show", "1"]).contains("Status: Created"));
}

#[test]
fn workbench_reviews_new_work_before_writing_and_reuses_pending_steps() {
    let s = State::new();
    let _socket = local_socket(&s);
    let (status, text) = terminal::run(&s, &["tui"], "r\nno\n\n");
    assert!(
        status.success() && text.contains("Create a new check"),
        "{text}"
    );
    assert!(!s.file().parent().unwrap().exists());

    let (status, text) = terminal::run(&s, &["tui"], "o\n5\nr\nyes\nno\n\n");
    assert!(
        status.success() && text.contains("Check #1 saved"),
        "{text}"
    );
    assert!(text.contains("Task 1   nix.store-space@1"), "{text}");
    assert!(text.contains("Unknown"), "{text}");
    let saved = fs::read(s.file()).unwrap();
    let (status, text) = terminal::run(&s, &["tui"], "o\n5\nr\nno\n\n");
    assert!(
        status.success() && text.contains("Resume check #1?"),
        "{text}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), saved);
    assert_eq!(s.ok(&["task", "list"]).lines().count(), 1);
}

#[test]
fn standalone_review_never_dispatches_on_enter_or_with_a_replaced_task() {
    let s = State::new();
    let _socket = local_socket(&s);
    s.ok(&["plan", "create", "nixos.current-system@1"]);
    let saved = fs::read(s.file()).unwrap();
    let (status, text) = terminal::run(&s, &["tui"], "1\nr\n\n\n");
    assert!(status.success() && text.contains("Run task #1"), "{text}");
    assert_eq!(fs::read(s.file()).unwrap(), saved);
    let (status, text) =
        terminal::exchange(&s, &["tui"], "1\nr\n", "Run task #1", "yes\n\n", || {
            s.ok(&["task", "revoke", "1", "--after", "0"]);
        });
    assert!(status.success() && text.contains("Unknown"), "{text}");
    let task = s.ok(&["task", "show", "1"]);
    assert!(
        task.contains("Status: Paused") && !task.contains("Action:"),
        "{task}"
    );
}
