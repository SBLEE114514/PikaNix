mod common;
use common::{CREATE, State, success};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Output, Stdio},
};

const READ: &str = "nixos.current-system@1";
const BUILD: &str = "nix.build-probe@1";

fn review(s: &State, args: &[&str], data: &[u8]) -> Output {
    let mut child = s
        .cli(&["proposal", "review"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Invalid --only pins are rejected before stdin is read. The child can
    // close its pipe first, especially in optimized builds.
    let written = child.stdin.take().unwrap().write_all(data);
    let output = child.wait_with_output().unwrap();
    if let Err(error) = written {
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
        assert!(!output.status.success());
    }
    output
}

fn rejected(out: Output) {
    assert!(
        !out.status.success() && out.stdout.is_empty() && !out.stderr.is_empty(),
        "{out:?}"
    );
    assert!(!String::from_utf8_lossy(&out.stderr).contains("private-line"));
}

#[test]
fn external_client_needs_only_a_static_catalog_and_cannot_assign_or_execute() {
    let s = State::new();
    let catalog = s.ok(&["proposal", "catalog"]);
    let info: Value = serde_json::from_str(&catalog).unwrap();
    assert_eq!(
        info,
        json!({"protocol":1,"capabilities":[
            {"pin":READ,"resource":"nixos:current-system","effect":"Inspect the running NixOS system store path"}
        ]})
    );
    let pins: Vec<_> = info["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .map(|v| &v["pin"])
        .collect();
    let body = json!({"protocol":1,"operations":pins}).to_string();
    let preview = success(review(&s, &[], body.as_bytes()));
    assert!(preview.contains("Untrusted") && preview.contains(READ) && !preview.contains(BUILD));
    let full = s.ok(&["proposal", "catalog", "--include-probe"]);
    assert!(full.contains(BUILD));
    assert!(!preview.contains("pikanix plan create") && !preview.contains("--confirm"));
    assert!(!s.file().parent().unwrap().exists());
    assert_eq!(s.ok(&["agent", "list"]), "pika\tPika Agent\tdefault\n");
    let mut args = CREATE.to_vec();
    args[5] = "nixos:current-system";
    args.extend(["--agent", "pika"]);
    s.ok(&args);
    s.ok(&[
        "policy",
        "set",
        "nixos.current-system",
        "--version",
        "1",
        "--decision",
        "allow",
        "--agent",
        "pika",
    ]);
    let before = fs::read(s.file()).unwrap();
    assert_eq!(catalog, s.ok(&["proposal", "catalog"]));
    assert_eq!(preview, success(review(&s, &[], body.as_bytes())));
    assert_eq!(before, fs::read(s.file()).unwrap());
    let path = s.0.join("untrusted.json");
    fs::write(&path, &body).unwrap();
    s.fails(&["plan", "show", path.to_str().unwrap()]);
    s.fails(&["plan", "run", path.to_str().unwrap(), "--confirm", "1@0"]);
    rejected(review(&s, &[], s.ok(&["agent", "plan", "1"]).as_bytes()));
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn diagnostic_suggestions_are_opt_in_and_preserve_check_order_without_dispatch() {
    let s = State::new();
    let pins = [
        "nix.store-space@1",
        "nixos.system-generations@1",
        "systemd.failed-services@1",
    ];
    let extra = s.ok(&["proposal", "catalog", "--include-diagnostics"]);
    let catalog: Value = serde_json::from_str(&extra).unwrap();
    let entries = catalog["capabilities"].as_array().unwrap();
    assert_eq!(entries.len(), 4);
    for pin in pins {
        assert!(entries.iter().any(|entry| entry["pin"] == pin));
    }
    assert!(!extra.contains(BUILD) && !extra.contains("restart"));
    let body = json!({"protocol":1,"operations":pins}).to_string();
    rejected(review(&s, &[], body.as_bytes()));
    rejected(review(&s, &["--only", pins[0]], body.as_bytes()));
    let allowed = ["--only", pins[2], pins[1], pins[0]];
    let output = success(review(&s, &allowed, body.as_bytes()));
    assert!(
        output
            .lines()
            .any(|s| s == format!("pikanix plan check --reuse {}", pins.join(" ")))
    );
    assert!(!output.contains("--agent") && !output.contains("--confirm"));
    for pin in [
        "systemd.restart-user-service@1",
        "nix.store-space@2",
        "nixos.program-origin@1",
    ] {
        let body = json!({"protocol":1,"operations":[pin]}).to_string();
        rejected(review(&s, &["--only", pin], body.as_bytes()));
    }
    let mixed = json!({"protocol":1,"operations":[pins[0],BUILD]}).to_string();
    rejected(review(&s, &allowed, mixed.as_bytes()));
    let output = success(review(&s, &["--only", pins[0], BUILD], mixed.as_bytes()));
    assert!(!output.contains("plan check"));
    assert!(!s.file().parent().unwrap().exists());
}

#[test]
fn owner_can_restrict_the_review_without_granting_permission() {
    let s = State::new();
    let read = json!({"protocol":1,"operations":[READ]}).to_string();
    let both = json!({"protocol":1,"operations":[READ,BUILD]}).to_string();
    assert!(success(review(&s, &["--only", READ], read.as_bytes())).contains(READ));
    rejected(review(&s, &[], both.as_bytes()));
    assert!(success(review(&s, &["--only", READ, BUILD], both.as_bytes())).contains(BUILD));
    let expanded = review(&s, &["--only", READ], both.as_bytes());
    assert!(String::from_utf8_lossy(&expanded.stderr).contains("--only"));
    rejected(expanded);
    for (args, body) in [
        (vec!["--only", BUILD], read.as_bytes()),
        (vec!["--only", "nixos.current-system@2"], read.as_bytes()),
        (vec!["--only", READ, READ], read.as_bytes()),
    ] {
        rejected(review(&s, &args, body));
    }
    assert!(!s.file().exists());
}

#[test]
fn malformed_or_privileged_input_is_rejected_in_full_without_echo() {
    let s = State::new();
    let valid = json!({"protocol":1,"operations":[READ]});
    for key in [
        "task",
        "resource",
        "owner",
        "agent",
        "session",
        "approved",
        "policy",
        "command",
        "handoff",
        "executor",
        "receipt",
        "completed",
        "summary",
        "model",
        "only",
        "private-line",
    ] {
        let mut payload = valid.clone();
        payload[key] = json!("private-line");
        rejected(review(&s, &[], payload.to_string().as_bytes()));
    }
    for ops in [
        json!([]),
        json!([READ, READ]),
        json!([READ, BUILD, READ]),
        json!([READ, "nix.build-probe@2"]),
        json!([READ, "private-line@1"]),
        json!(["nix.build-probe"]),
        json!([READ,{"pin":BUILD,"approved":true}]),
        json!(["nix.build-probe@1\nprivate-line"]),
    ] {
        rejected(review(
            &s,
            &[],
            json!({"protocol":1,"operations":ops})
                .to_string()
                .as_bytes(),
        ));
    }
    for raw in [
        r#"{"protocol":2,"operations":["nixos.current-system@1"]}"#,
        r#"{"protocol":1,"protocol":1,"operations":["nixos.current-system@1"]}"#,
        r#"{"protocol":1,"operations":[],"operations":["nixos.current-system@1"]}"#,
        r#"[1,["nixos.current-system@1"]]"#,
        r#"{"protocol":1,"operations":["nixos.current-system@1"]}{}"#,
        r#"{"protocol":1,"operations":["nixos.current-system@1"]} private-line"#,
    ] {
        rejected(review(&s, &[], raw.as_bytes()));
    }
    let mut padded = valid.to_string().into_bytes();
    padded.resize(4096, b' ');
    success(review(&s, &[], &padded));
    padded.push(b' ');
    rejected(review(&s, &[], &padded));
    rejected(review(&s, &[], b"\xff"));
    assert!(!s.file().parent().unwrap().exists());
}

#[test]
fn reviewing_never_needs_a_working_store_or_opens_the_executor_socket() {
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};
    let s = State::new();
    fs::set_permissions(&s.0, fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(s.0.join("pikanix-executor.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let catalog = s.ok(&["proposal", "catalog"]);
    s.ok(CREATE);
    fs::write(s.file(), b"private-line").unwrap();
    assert_eq!(catalog, s.ok(&["proposal", "catalog"]));
    let payload = json!({"protocol":1,"operations":[READ]}).to_string();
    let preview = success(review(&s, &[], payload.as_bytes()));
    assert!(!preview.contains("private-line"));
    json_review(
        review(&s, &["--json"], payload.as_bytes()),
        true,
        "within_selection",
        json!([{"capability":"nixos.current-system","version":"1"}]),
    );
    assert_eq!(fs::read(s.file()).unwrap(), b"private-line");
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

fn json_review(out: Output, accepted: bool, reason: &str, capabilities: Value) {
    assert_eq!(
        out.status.code(),
        Some(if accepted { 0 } else { 1 }),
        "{out:?}"
    );
    assert!(out.stderr.is_empty(), "{out:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        json!({
            "kind": "proposal_review",
            "schema": 1,
            "accepted": accepted,
            "reason": reason,
            "capabilities": capabilities,
        })
    );
}

#[test]
fn proposal_review_json_schema_preserves_order_and_does_not_grant_access() {
    let s = State::new();
    let full = json!({"protocol":1,"operations":[
        "systemd.failed-services@1", BUILD, READ, "nix.store-space@1", "nixos.system-generations@1"
    ]});
    let args = [
        "--only",
        READ,
        BUILD,
        "nix.store-space@1",
        "nixos.system-generations@1",
        "systemd.failed-services@1",
        "--json",
    ];
    json_review(
        review(&s, &args, full.to_string().as_bytes()),
        true,
        "within_selection",
        json!([
            {"capability":"systemd.failed-services","version":"1"},
            {"capability":"nix.build-probe","version":"1"},
            {"capability":"nixos.current-system","version":"1"},
            {"capability":"nix.store-space","version":"1"},
            {"capability":"nixos.system-generations","version":"1"}
        ]),
    );
    let mut padded = json!({"protocol":1,"operations":[READ]})
        .to_string()
        .into_bytes();
    padded.resize(4096, b' ');
    json_review(
        review(&s, &["--json"], &padded),
        true,
        "within_selection",
        json!([{"capability":"nixos.current-system","version":"1"}]),
    );
    padded.push(b' ');
    json_review(
        review(&s, &["--json"], &padded),
        false,
        "too_large",
        json!([]),
    );
    assert!(!s.file().parent().unwrap().exists());
}

#[test]
fn proposal_review_json_rejects_in_full_without_echo_or_partial_matches() {
    let s = State::new();
    let sensitive = "/home/private-line/98112/example.service";
    for (reason, input) in [
        ("invalid_object", json!([1, [READ]])),
        (
            "invalid_object",
            json!({"protocol":1,"operations":[READ],"task":98112}),
        ),
        (
            "invalid_object",
            json!({"protocol":1,"operations":[READ],"receipt":sensitive}),
        ),
        (
            "unsupported_protocol",
            json!({"protocol":2,"operations":[READ]}),
        ),
        ("invalid_operations", json!({"protocol":1,"operations":[]})),
        (
            "invalid_operations",
            json!({"protocol":1,"operations":[READ,READ]}),
        ),
        (
            "invalid_operations",
            json!({"protocol":1,"operations":[READ,sensitive]}),
        ),
        (
            "invalid_operations",
            json!({"protocol":1,"operations":[READ,"nix.store-space@2"]}),
        ),
        (
            "invalid_operations",
            json!({"protocol":1,"operations":["systemd.critical-services@1"]}),
        ),
        (
            "outside_selection",
            json!({"protocol":1,"operations":[READ,BUILD]}),
        ),
    ] {
        json_review(
            review(&s, &["--json"], input.to_string().as_bytes()),
            false,
            reason,
            json!([]),
        );
    }
    for bytes in [
        b"\xff".as_slice(),
        br#"{"protocol":1,"protocol":1,"operations":["nixos.current-system@1"]}"#,
        br#"{"protocol":1,"operations":["nixos.current-system@1"]}{}"#,
    ] {
        json_review(
            review(&s, &["--json"], bytes),
            false,
            "invalid_object",
            json!([]),
        );
    }
    for flags in [
        vec!["--json", "--only", sensitive],
        vec!["--json", "--only", READ, READ],
    ] {
        json_review(
            review(&s, &flags, b"\xff"),
            false,
            "invalid_selection",
            json!([]),
        );
    }
    assert!(!s.file().parent().unwrap().exists());
}

#[test]
fn proposal_review_json_read_error_never_prints_a_path_or_backtrace() {
    let s = State::new();
    // A directory fd is valid stdin, but Linux rejects the first read with EISDIR.
    let out = s
        .cli(&["proposal", "review", "--json"])
        .env("RUST_BACKTRACE", "full")
        .stdin(fs::File::open(&s.0).unwrap())
        .output()
        .unwrap();
    json_review(out, false, "read_failed", json!([]));
    assert!(!s.file().parent().unwrap().exists());
}

#[test]
fn json_usage_errors_do_not_echo_arguments_or_claim_a_review() {
    let s = State::new();
    let secret = "/home/private-line/98112/example.service";
    for args in [
        vec!["--json", "--only", READ, BUILD, READ, BUILD, READ, secret],
        vec![secret, "--json"],
        vec!["--json=/home/private-line/98112/example.service"],
    ] {
        let out = review(&s, &args, b"");
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            "error: invalid arguments for proposal review --json\n"
        );
    }
    assert!(!s.file().parent().unwrap().exists());
}
