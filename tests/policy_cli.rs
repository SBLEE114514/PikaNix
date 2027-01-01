mod common;
use common::State;
use serde_json::{Value, json};
use std::fs;

const ALLOW: &[&str] = &[
    "policy",
    "set",
    "nixos.current-system",
    "--version",
    "1",
    "--decision",
    "allow",
];
const EXPLAIN: &[&str] = &[
    "policy",
    "explain",
    "1",
    "nixos.current-system",
    "--version",
    "1",
];

fn create(s: &State) {
    let mut args = common::CREATE.to_vec();
    args[5] = "nixos:current-system";
    s.ok(&[&args[..], &["--agent", "pika"]].concat());
}

#[test]
fn yq_rules_in_old_snapshots_are_rejected_and_fresh_rules_use_v10() {
    let s = State::new();
    s.ok(&[
        "policy",
        "set",
        "nix.try-jq",
        "--version",
        "1",
        "--decision",
        "allow",
    ]);
    let mut state: Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    assert_eq!(state["version"], 8);
    for rule in state["policy"]["rules"].as_array_mut().unwrap() {
        if rule["capability"] == "nix.try-jq" {
            rule["capability"] = "nix.try-yq-go".into();
            rule["resource"] = "nix:try-yq-go".into();
        }
    }
    let forged = serde_json::to_vec(&state).unwrap();
    fs::write(s.file(), &forged).unwrap();
    for args in [
        &["policy", "list"][..],
        &["task", "list"][..],
        &["status", "--all"][..],
        &["policy", "remove", "nix.try-yq-go", "--version", "1"][..],
    ] {
        let out = s.cli(args).output().unwrap();
        assert!(!out.status.success(), "{args:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("require v10"),
            "{args:?}: {out:?}"
        );
        assert_eq!(fs::read(s.file()).unwrap(), forged);
    }
    let mut attempt = common::CREATE.to_vec();
    attempt[5] = "nix:try-yq-go";
    let out = s.cli(&attempt).output().unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("require v10"),
        "{out:?}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), forged);

    let fresh = State::new();
    fresh.ok(&[
        "policy",
        "set",
        "nix.try-yq-go",
        "--version",
        "1",
        "--decision",
        "allow",
    ]);
    let state: Value = serde_json::from_slice(&fs::read(fresh.file()).unwrap()).unwrap();
    assert_eq!(state["version"], 10);
    assert!(
        fresh
            .ok(&["policy", "list"])
            .contains("nix.try-yq-go@1 nix:try-yq-go agent=any allow")
    );
    assert!(fresh.ok(&["status", "--all"]).contains("tryYqGoUsers"));
}

#[test]
fn status_separates_manual_preferences_from_the_system_policy_and_agent_rules() {
    let s = State::new();
    s.ok(&[ALLOW, &["--agent", "pika"]].concat());
    for expected in ["ask", "allow", "deny"] {
        if expected != "ask" {
            let mut rule = ALLOW.to_vec();
            rule[6] = expected;
            s.ok(&rule);
        }
        let before = fs::read(s.file()).unwrap();
        let text = s.ok(&["status", "--all"]);
        let row = text
            .lines()
            .find(|line| line.starts_with("nixos.current-system@1 "))
            .unwrap();
        let columns: Vec<_> = row.split_whitespace().collect();
        assert_eq!(columns[2], expected, "{text}");
        assert_eq!(columns[3], "readers");
        assert!(!text.contains("approved"));
        assert_eq!(fs::read(s.file()).unwrap(), before);
    }
}

#[test]
fn both_rules_are_explained_and_deny_wins_even_over_agent_allow() {
    let s = State::new();
    create(&s);
    let old = fs::read(s.file()).unwrap();
    let check = |decision: &str| {
        let output = s.ok(EXPLAIN);
        assert!(
            output.contains(&format!("User decision: {decision}")),
            "{output}"
        );
        assert!(
            output.contains("Task scope: nixos:current-system") && output.contains("Agent: pika")
        );
        output
    };
    assert!(check("ask").contains("default"));
    assert_eq!(old, fs::read(s.file()).unwrap());
    s.ok(&[ALLOW, &["--agent", "pika"]].concat());
    check("allow");
    let mut rule = ALLOW.to_vec();
    rule[6] = "ask";
    s.ok(&rule);
    let output = check("ask");
    assert!(
        output.contains("agent=pika allow") && output.contains("agent=any ask"),
        "{output}"
    );
    rule[6] = "deny";
    s.ok(&rule);
    check("deny");
    s.fails(&[
        "policy",
        "approve",
        "1",
        "nixos.current-system",
        "--version",
        "1",
        "--handoff",
        "0",
    ]);
    s.ok(&["policy", "remove", "nixos.current-system", "--version", "1"]);
    check("allow");
    s.ok(&["task", "handoff", "1", "--after", "0"]);
    assert!(s.ok(EXPLAIN).contains("User decision: ask"));
    assert!(
        s.ok(&[
            "policy",
            "explain",
            "1",
            "nix.build-probe",
            "--version",
            "1"
        ])
        .contains("outside task scope")
    );
    assert!(s.ok(&["policy", "list"]).contains("agent=pika allow"));
    s.fails(&[ALLOW, &["--agent", "other"]].concat());
    s.fails(&[
        "policy",
        "set",
        "nixos.current-system",
        "--version",
        "2",
        "--decision",
        "allow",
    ]);
    s.fails(&[
        "policy",
        "set",
        "nixos.current-system",
        "--version",
        "1",
        "--decision",
        "unknown",
    ]);
}

#[test]
fn interrupted_upgrade_preserves_pending_actions_and_rejects_unknown_rules() {
    let s = State::new();
    s.ok(common::CREATE);
    let old = include_str!("fixtures/tasks-v4.json")
        .replace("1000", &rustix::process::geteuid().as_raw().to_string());
    let backup = s.file().with_file_name("tasks.v4.json.bak");
    fs::write(s.file(), &old).unwrap();
    fs::copy(s.file(), &backup).unwrap();
    fs::write(&backup, "conflict").unwrap();
    s.fails(ALLOW);
    assert_eq!(fs::read_to_string(s.file()).unwrap(), old);
    fs::write(&backup, &old).unwrap();
    s.ok(ALLOW);
    assert_eq!(fs::read_to_string(backup).unwrap(), old);
    let data: Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    assert_eq!(data["version"], 5);
    assert_eq!(
        data["tasks"][0]["progress"],
        serde_json::from_str::<Value>(&old).unwrap()["tasks"][0]["progress"]
    );
    assert!(s.ok(&["task", "show", "1"]).contains("NeedsReview"));
    for (path, value) in [
        ("/version", json!(4)),
        ("/policy/version", json!(2)),
        ("/policy/owner", json!(u32::MAX)),
        ("/policy/rules/0/resource", json!("*")),
        ("/policy/rules/0/version", json!("2")),
        ("/policy/rules/0/decision", json!("maybe")),
        ("/policy/rules/0/agent", json!("unknown")),
        (
            "/policy/rules",
            json!([data["policy"]["rules"][0], data["policy"]["rules"][0]]),
        ),
    ] {
        let mut broken = data.clone();
        *broken.pointer_mut(path).unwrap() = value;
        let bytes = serde_json::to_vec(&broken).unwrap();
        fs::write(s.file(), &bytes).unwrap();
        s.fails(EXPLAIN);
        s.fails(common::CREATE);
        assert_eq!(fs::read(s.file()).unwrap(), bytes);
    }
}

#[test]
fn old_snapshots_upgrade_directly_without_granting_pending_tasks() {
    for (version, sample) in [
        (1, include_str!("fixtures/tasks-v1.json")),
        (2, include_str!("fixtures/tasks-v2.json")),
        (3, include_str!("fixtures/tasks-v3.json")),
        (4, include_str!("fixtures/tasks-v4.json")),
    ] {
        let s = State::new();
        s.ok(common::CREATE);
        let original = sample.replace("1000", &rustix::process::geteuid().as_raw().to_string());
        fs::write(s.file(), &original).unwrap();
        let before = s.ok(&["task", "list"]);
        s.ok(&["policy", "list"]);
        assert_eq!(fs::read_to_string(s.file()).unwrap(), original);
        s.ok(&[
            "policy",
            "set",
            "nix.build-probe",
            "--version",
            "1",
            "--decision",
            "deny",
        ]);
        assert_eq!(s.ok(&["task", "list"]), before);
        let data: Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
        assert_eq!(data["version"], 5);
        assert!(
            data["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["authority"]["approval"].is_null())
        );
        assert_eq!(
            fs::read_to_string(
                s.file()
                    .with_file_name(format!("tasks.v{version}.json.bak"))
            )
            .unwrap(),
            original
        );
        s.ok(&["policy", "remove", "nix.build-probe", "--version", "1"]);
        let data: Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
        assert_eq!(data["version"], 5);
    }
}

#[test]
fn explain_separates_the_requested_increment_from_current_scope() {
    let s = State::new();
    create(&s);
    let output = s.ok(EXPLAIN);
    assert!(
        output.contains(
            "Requested scope: nixos.current-system@1 on nixos:current-system for task 1, handoff 0"
        ),
        "{output}"
    );
    let other = s.ok(&[
        "policy",
        "explain",
        "1",
        "nix.build-probe",
        "--version",
        "1",
    ]);
    assert!(other.contains("outside task scope") && !other.contains("Approve:"));
}
