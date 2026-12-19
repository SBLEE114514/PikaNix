mod common;
use common::{CREATE, State, success};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, process::Stdio};

fn snapshot(s: &State) -> Value {
    serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap()
}

#[test]
fn only_pika_is_registered_and_discovery_needs_no_home_or_service() {
    let s = State::new();
    let mut cmd = s.cli(&["agent", "list"]);
    let out = success(
        cmd.env_remove("XDG_STATE_HOME")
            .env_remove("XDG_RUNTIME_DIR")
            .output()
            .unwrap(),
    );
    assert_eq!(out, "pika\tPika Agent\tdefault\n");
    let detail = s.ok(&["agent", "show", "pika"]);
    for field in ["Pika Agent", "Backend: none", "Permissions: none"] {
        assert!(detail.contains(field), "{detail}");
    }
    s.fails(&["agent", "show", "other"]);
    assert!(!s.file().exists());
}

#[test]
fn sessions_and_assignments_are_independent() {
    let s = State::new();
    assert!(s.ok(&["session", "list"]).is_empty());
    assert_eq!(s.ok(&["session", "create"]), "1\n");
    assert_eq!(s.ok(&["session", "create"]), "2\n");
    s.ok(CREATE);
    s.ok(&[CREATE, &["--agent", "pika"]].concat());
    s.ok(&[CREATE, &["--session", "1"]].concat());
    s.ok(&[CREATE, &["--session", "1", "--agent", "pika"]].concat());
    for (id, agent, session) in [
        ("1", "none", "none"),
        ("2", "pika", "none"),
        ("3", "none", "1"),
        ("4", "pika", "1"),
    ] {
        let row = s.ok(&["task", "show", id]);
        for field in [
            format!("Agent: {agent}"),
            format!("Session: {session}"),
            "Executor: none".into(),
            "Permissions: none".into(),
        ] {
            assert!(row.lines().any(|line| line == field), "{row}");
        }
    }
    let before = snapshot(&s);
    s.ok(&["session", "close", "1"]);
    assert_eq!(s.ok(&["session", "list"]), "1\tClosed\n2\tOpen\n");
    let detail = s.ok(&["session", "show", "1"]);
    assert!(
        detail.contains("Status: Closed") && detail.contains("Tasks: 3, 4"),
        "{detail}"
    );
    assert_eq!(snapshot(&s)["tasks"], before["tasks"]);
    s.fails(&[CREATE, &["--session", "1"]].concat());
    s.ok(&["task", "revoke", "4", "--after", "0"]);
    s.ok(&["session", "reopen", "1"]);
    assert!(s.ok(&["task", "show", "4"]).contains("Status: Paused"));
    assert_eq!(s.ok(&[CREATE, &["--session", "1"]].concat()), "5\n");
    assert_eq!(
        fs::metadata(s.file()).unwrap().permissions().mode() & 0o077,
        0
    );
}

#[test]
fn invalid_bindings_and_stale_handoffs_never_mutate() {
    let s = State::new();
    s.ok(CREATE);
    let original = fs::read(s.file()).unwrap();
    s.fails(&[CREATE, &["--agent", "other"]].concat());
    s.fails(&[CREATE, &["--session", "42"]].concat());
    s.fails(&["session", "close", "1"]);
    s.fails(&["task", "handoff", "1", "--to", "other", "--after", "0"]);
    s.fails(&["task", "revoke", "1", "--to", "pika", "--after", "0"]);
    assert_eq!(fs::read(s.file()).unwrap(), original);
    s.ok(&["task", "handoff", "1", "--to", "pika", "--after", "0"]);
    let show = || s.ok(&["task", "show", "1"]);
    assert!(show().contains("Agent: pika"));
    s.fails(&["task", "handoff", "1", "--after", "0"]);
    assert!(show().contains("Agent: pika"));
    s.ok(&["task", "handoff", "1", "--after", "1"]);
    assert!(show().contains("Agent: none") && show().contains("Handoff: 2"));
}

#[test]
fn unknown_session_versions_owners_and_dangling_links_fail_closed() {
    let s = State::new();
    s.ok(&["session", "create"]);
    s.ok(&[CREATE, &["--agent", "pika", "--session", "1"]].concat());
    let valid = snapshot(&s);
    for (field, value) in [
        ("/version", json!(3)),
        ("/sessions/version", json!(2)),
        (
            "/sessions/records/0/owner",
            json!(rustix::process::geteuid().as_raw() ^ 1),
        ),
        ("/sessions/records/0/id", json!(2)),
        ("/tasks/0/context/session", json!(42)),
        ("/tasks/0/context/session", json!(0)),
        ("/tasks/0/context/agent", json!("other")),
        ("/tasks/0/context", json!({"agent":"pika"})),
    ] {
        let mut data = valid.clone();
        *data.pointer_mut(field).unwrap() = value;
        let bytes = data.to_string();
        fs::write(s.file(), &bytes).unwrap();
        s.fails(&["session", "show", "1"]);
        s.fails(CREATE);
        assert_eq!(fs::read_to_string(s.file()).unwrap(), bytes);
    }
}

#[test]
fn concurrent_session_allocation_does_not_lose_updates() {
    let s = State::new();
    let children: Vec<_> = (0..10)
        .map(|_| {
            s.cli(&["session", "create"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut ids: Vec<u64> = children
        .into_iter()
        .map(|c| {
            success(c.wait_with_output().unwrap())
                .trim()
                .parse()
                .unwrap()
        })
        .collect();
    ids.sort();
    assert_eq!(ids, (1..=10).collect::<Vec<_>>());
    assert_eq!(s.ok(&["session", "list"]).lines().count(), 10);
}

fn install_old(s: &State, fixture: &str) -> Vec<u8> {
    s.ok(CREATE);
    let mut data: Value = serde_json::from_str(fixture).unwrap();
    data["tasks"][0]["owner"] = json!(rustix::process::geteuid().as_raw());
    let bytes = serde_json::to_vec(&data).unwrap();
    fs::write(s.file(), &bytes).unwrap();
    bytes
}

#[test]
fn v1_to_v3_snapshots_upgrade_lazily_without_assigning_or_replaying() {
    for (version, fixture) in [
        (1, include_str!("fixtures/tasks-v1.json")),
        (2, include_str!("fixtures/tasks-v2.json")),
        (3, include_str!("fixtures/tasks-v3.json")),
    ] {
        let s = State::new();
        let original = install_old(&s, fixture);
        let old = s.ok(&["task", "show", "1"]);
        assert!(s.ok(&["session", "list"]).is_empty());
        assert_eq!(fs::read(s.file()).unwrap(), original);
        s.ok(&["session", "create"]);
        assert_eq!(
            fs::read(
                s.file()
                    .with_file_name(format!("tasks.v{version}.json.bak"))
            )
            .unwrap(),
            original
        );
        assert_eq!(snapshot(&s)["version"], 4);
        assert_eq!(s.ok(&["task", "show", "1"]), old);
        assert!(old.contains("Agent: none"));
        if version == 3 {
            s.ok(&["task", "handoff", "1", "--after", "0", "--to", "pika"]);
            assert!(
                s.ok(&["task", "show", "1"])
                    .contains("capability reconcile 1 before")
            );
            let history = s.ok(&["action", "show", "1", "before"]);
            assert!(history.contains("Receipt: none") && !history.contains("Attempt 2"));
        }
    }
}

#[test]
fn interrupted_v4_upgrade_requires_exact_backup_and_preserves_it() {
    for matching in [true, false] {
        let s = State::new();
        let old = install_old(&s, include_str!("fixtures/tasks-v3.json"));
        let backup = s.file().with_file_name("tasks.v3.json.bak");
        fs::copy(s.file(), &backup).unwrap();
        if matching {
            s.ok(CREATE);
            assert_eq!(snapshot(&s)["version"], 4);
            s.ok(&["session", "create"]);
            assert_eq!(fs::read(&backup).unwrap(), old);
            fs::remove_file(s.file()).unwrap();
            s.fails(CREATE);
        } else {
            fs::write(&backup, "unrelated").unwrap();
            s.fails(CREATE);
            s.fails(&["session", "create"]);
            assert_eq!(fs::read(s.file()).unwrap(), old);
            assert_eq!(fs::read(&backup).unwrap(), b"unrelated");
        }
    }
}

#[test]
fn failed_output_reports_committed_session_and_retry_is_observable() {
    let s = State::new();
    let sink = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let out = s.cli(&["session", "create"]).stdout(sink).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("session 1 saved"));
    assert_eq!(s.ok(&["session", "list"]), "1\tOpen\n");
}

#[test]
fn concurrent_close_and_link_have_one_consistent_outcome() {
    let s = State::new();
    s.ok(&["session", "create"]);
    let link = s
        .cli(&[CREATE, &["--session", "1"]].concat())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    s.ok(&["session", "close", "1"]);
    let result = link.wait_with_output().unwrap();
    let session = s.ok(&["session", "show", "1"]);
    assert!(session.contains("Status: Closed"));
    if result.status.success() {
        assert!(session.contains("Tasks: 1"));
        assert!(s.ok(&["task", "show", "1"]).contains("Session: 1"));
    } else {
        assert!(String::from_utf8_lossy(&result.stderr).contains("session is closed"));
        assert!(session.contains("Tasks: none"));
        assert!(s.ok(&["task", "list"]).is_empty());
    }
}

#[test]
fn recovery_advice_preserves_the_current_planner() {
    let s = State::new();
    install_old(&s, include_str!("fixtures/tasks-v3.json"));
    s.ok(&["session", "create"]);
    let mut data = snapshot(&s);
    data["tasks"][0]["context"]["agent"] = json!("pika");
    fs::write(s.file(), data.to_string()).unwrap();
    assert!(
        s.ok(&["task", "show", "1"])
            .contains("task handoff 1 --after 0 --to pika")
    );
}
