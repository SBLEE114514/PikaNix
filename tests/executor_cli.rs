mod common;

use common::State;
use std::{
    fs,
    io::{Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    time::Duration,
};

const RUN: &[&str] = &[
    "capability",
    "run",
    "1",
    "read",
    "nixos.current-system",
    "--version",
    "1",
    "--handoff",
    "0",
];

fn accept(listener: &UnixListener) -> UnixStream {
    listener.set_nonblocking(true).unwrap();
    let (stream, _) = (0..300)
        .find_map(|_| {
            if let Ok(client) = listener.accept() {
                return Some(client);
            }
            std::thread::sleep(Duration::from_millis(10));
            None
        })
        .expect("no executor request");
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
}

fn local() -> State {
    let s = State::new();
    fs::set_permissions(&s.0, fs::Permissions::from_mode(0o700)).unwrap();
    s.ok(&[
        "task",
        "create",
        "--scope",
        "nixos:current-system",
        "--goal",
        "Inspect NixOS",
        "--constraint",
        "local-only",
        "--acceptance",
        "Store path checked",
    ]);
    s
}

#[test]
fn status_ping_sends_only_a_fixed_frame_and_rejects_unconfirmed_responses() {
    use std::process::Stdio;
    let s = local();
    let before = fs::read(s.file()).unwrap();
    let path = s.0.join("pikanix-executor.sock");
    let listener = UnixListener::bind(&path).unwrap();
    for (reply, expected) in [
        (r#"{"pong":1,"protocol":2}"#, true),
        (r#"{"pong":1,"protocol":3}"#, false),
        (r#"{"pong":1,"protocol":2,"task":1}"#, false),
        ("", false),
    ] {
        let child = s
            .cli(&["status", "--ping"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stream = accept(&listener);
        let mut wire = String::new();
        stream.read_to_string(&mut wire).unwrap();
        assert_eq!(wire, r#"{"ping":1}"#);
        stream.write_all(reply.as_bytes()).unwrap();
        drop(stream);
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.success(), expected, "{out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).contains("Executor replied"),
            expected
        );
        assert_eq!(fs::read(s.file()).unwrap(), before);
    }
    drop(listener);
    let stopped = s.cli(&["status", "--ping"]).output().unwrap();
    assert!(!stopped.status.success());
    assert!(String::from_utf8_lossy(&stopped.stderr).contains("response not confirmed"));
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn status_ping_times_out_for_a_silent_peer_without_a_second_connection() {
    use std::process::Stdio;
    let s = local();
    let listener = UnixListener::bind(s.0.join("pikanix-executor.sock")).unwrap();
    let child = s
        .cli(&["status", "--ping"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _silent = accept(&listener);
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("response not confirmed"));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("plan check --reuse"));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn local_client_has_no_fallback_when_the_executor_is_missing() {
    let s = local();
    s.ok(common::CREATE);
    s.fails(&[
        "capability",
        "run",
        "1",
        "read",
        "shell",
        "--version",
        "1",
        "--handoff",
        "0",
    ]);
    let before = fs::read(s.file()).unwrap();
    let out = s.cli(RUN).output().unwrap();
    assert!(
        !out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("executor unavailable"),
        "{out:?}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn request_binds_store_and_handoff_and_omits_private_task_text() {
    let s = local();
    s.ok(&[
        "policy",
        "set",
        "nixos.current-system",
        "--version",
        "1",
        "--decision",
        "allow",
    ]);
    let listener = UnixListener::bind(s.0.join("pikanix-executor.sock")).unwrap();
    let child = s
        .cli(RUN)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stream = accept(&listener);
    let mut frame = String::new();
    stream.read_to_string(&mut frame).unwrap();
    assert!(!frame.contains("Inspect NixOS") && !frame.contains("Store path checked"));
    let req: serde_json::Value = serde_json::from_str(&frame).unwrap();
    assert_eq!(req["protocol"], 2);
    assert_eq!(req["policy_revision"], 1);
    assert!(req["submitted_ms"].is_u64());
    assert_eq!(req["task"], 1);
    assert_eq!(req["action"], "read");
    assert_eq!(req["handoff"], 0);
    assert!(req["inode"].is_u64());
    assert!(req["device"].is_u64());
    // A protocol mismatch cannot manufacture a result.
    stream
        .write_all(br#"{"protocol":1,"task":1,"action":"read","status":"Verified"}"#)
        .unwrap();
    drop(stream);
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("executor reply mismatch"),
        "{out:?}"
    );
    assert!(s.ok(&["task", "show", "1"]).contains("Status: Created"));
}

#[test]
fn executor_rejects_client_policy_overrides_and_invalid_runtime_directories() {
    let s = local();
    let help = s.ok(&["executor", "serve", "--help"]);
    assert!(help.contains("policy"));
    s.fails(&["executor", "serve", "--policy", "/tmp/untrusted"]);
    fs::set_permissions(&s.0, fs::Permissions::from_mode(0o755)).unwrap();
    s.fails(&["executor", "serve"]);
    s.fails(RUN);
}

#[test]
fn a_socket_reply_alone_cannot_prove_execution() {
    let s = local();
    let listener = UnixListener::bind(s.0.join("pikanix-executor.sock")).unwrap();
    let child = s
        .cli(RUN)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stream = accept(&listener);
    let mut request = Vec::new();
    stream.read_to_end(&mut request).unwrap();
    stream
        .write_all(br#"{"protocol":2,"task":1,"action":"read","status":"Verified"}"#)
        .unwrap();
    drop(stream);
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert!(s.ok(&["task", "show", "1"]).contains("Status: Created"));
}
