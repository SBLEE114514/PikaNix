mod common;
use common::State;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::FromRawFd,
        unix::{fs::PermissionsExt, net::UnixDatagram},
    },
    time::{Duration, Instant},
};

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

fn local_socket(s: &State) -> UnixDatagram {
    fs::set_permissions(&s.0, fs::Permissions::from_mode(0o700)).unwrap();
    // The CLI can see the socket, but a stream connection can never succeed.
    UnixDatagram::bind(s.0.join("pikanix-executor.sock")).unwrap()
}

fn terminal(s: &State, args: &[&str], input: &str) -> String {
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: openpty writes two new descriptors on success. Each is owned
    // once by a File. Null optional arguments select normal terminal defaults.
    let (mut master, slave) = unsafe {
        let result = libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(result, 0, "{}", io::Error::last_os_error());
        (File::from_raw_fd(master), File::from_raw_fd(slave))
    };
    master.write_all(input.as_bytes()).unwrap();
    // Only the group confirmation gets input. Even with a real host policy,
    // every per-task approval prompt receives EOF.
    master.write_all(b"\x04\x04\x04\x04").unwrap();
    let mut child = s
        .cli(args)
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    rustix::io::ioctl_fionbio(&master, true).unwrap();
    let mut bytes = Vec::new();
    let status = loop {
        let status = child.try_wait().unwrap();
        let end = master.read_to_end(&mut bytes).unwrap_err();
        assert_eq!(end.kind(), io::ErrorKind::WouldBlock);
        if let Some(status) = status {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait().unwrap();
            panic!("timeout: {args:?} {}", String::from_utf8_lossy(&bytes));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let transcript = String::from_utf8(bytes).unwrap();
    if args[1] == "check" && !args.contains(&"--reuse") {
        assert!(!status.success(), "{transcript}");
    }
    transcript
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
    assert!(!s.file().exists());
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
    let paused = terminal(&s, &["plan", "resume"], "yes\n");
    assert!(
        paused.contains("Paused") && !paused.contains("Resuming"),
        "{paused}"
    );
    s.ok(&["task", "cancel", "2"]);
    let skipped = terminal(&s, &["plan", "resume"], "");
    assert!(skipped.contains("Resume check #1"), "{skipped}");
    assert!(s.ok(&["plan", "report", "--last"]).contains("Check #2"));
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
    assert_eq!(bytes, fs::read(s.file()).unwrap());
}
