mod common;
use common::{CREATE, State};
use serde_json::{Value, json};
use std::fs;

fn tasks() -> State {
    let s = State::new();
    s.ok(&["session", "create"]);
    for scope in ["nixos:current-system", "nix:probe"] {
        let mut args = CREATE.to_vec();
        args[5] = scope;
        args.extend(["--agent", "pika", "--session", "1"]);
        s.ok(&args);
    }
    s
}

fn show(s: &State, draft: &Value) -> String {
    let path = s.0.join("plan.json");
    fs::write(&path, serde_json::to_vec(draft).unwrap()).unwrap();
    s.ok(&["plan", "show", path.to_str().unwrap()])
}

#[test]
fn planning_is_offline_editable_and_does_not_assign_or_authorize_work() {
    let s = tasks();
    s.ok(&["session", "close", "1"]);
    let before = fs::read(s.file()).unwrap();
    let output = s.ok(&["agent", "plan", "1", "2"]);
    let mut plan: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(plan["schema"], 1);
    assert_eq!(
        plan["steps"][0],
        json!({"task":1,"capability":"nixos.current-system","version":"1","resource":"nixos:current-system"})
    );
    assert_eq!(plan["steps"][1]["capability"], "nix.build-probe");
    for private in [
        "编译项目",
        "禁止外传",
        "构建成功",
        "approval",
        "executor",
        "session",
        "policy",
        "baseline",
    ] {
        assert!(!output.contains(private));
    }
    let initial = show(&s, &plan);
    assert!(initial.contains("User decision: ask"));
    assert!(initial.contains("policy explain 1 nixos.current-system --version 1"));
    plan["steps"].as_array_mut().unwrap().reverse();
    let edited = show(&s, &plan);
    assert!(edited.find("Task 2").unwrap() < edited.find("Task 1").unwrap());
    plan["steps"].as_array_mut().unwrap().pop();
    assert!(!show(&s, &plan).contains("Task 1"));
    assert_eq!(fs::read(s.file()).unwrap(), before);
    s.fails(&["agent", "plan", "1", "1"]);
    s.fails(&["agent", "plan", "1", "3"]);
    s.ok(CREATE);
    s.fails(&["agent", "plan", "3"]);
    s.ok(&[CREATE, &["--agent", "pika"]].concat());
    s.fails(&["agent", "plan", "4"]);
}

#[test]
fn plan_tracks_current_policy_pause_takeover_and_cancellation_without_changing_the_file() {
    let s = tasks();
    let draft = serde_json::from_str(&s.ok(&["agent", "plan", "1"])).unwrap();
    s.ok(&[
        "policy",
        "set",
        "nixos.current-system",
        "--version",
        "1",
        "--decision",
        "deny",
        "--agent",
        "pika",
    ]);
    let denied = show(&s, &draft);
    assert!(denied.contains("User decision: deny") && !denied.contains("capability run"));
    s.ok(&["task", "revoke", "1", "--after", "0"]);
    let paused = show(&s, &draft);
    assert!(paused.contains("Paused") && !paused.contains("capability run"));
    s.ok(&["task", "resume", "1", "--after", "1"]);
    s.ok(&["task", "handoff", "1", "--after", "2"]);
    let manual = show(&s, &draft);
    assert!(
        manual.contains("Agent: none")
            && manual.contains("Handoff: 3")
            && manual.contains("User decision: ask"),
        "{manual}"
    );
    s.fails(&["agent", "plan", "1"]);
    s.ok(&["task", "cancel", "1"]);
    assert!(show(&s, &draft).contains("Cancelled"));
}

#[test]
fn untrusted_draft_is_validated_in_full_before_rendering() {
    let s = tasks();
    let mut plan: Value = serde_json::from_str(&s.ok(&["agent", "plan", "1", "2"])).unwrap();
    let file = s.0.join("proposal");
    let before = fs::read(s.file()).unwrap();
    let reject = |bytes: &[u8]| {
        fs::write(&file, bytes).unwrap();
        let o = s
            .cli(&["plan", "show", file.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            !o.status.success() && o.stdout.is_empty() && !o.stderr.is_empty(),
            "{o:?}"
        );
    };
    for (key, value) in [
        ("/schema", json!(2)),
        ("/owner", json!(u32::MAX)),
        ("/steps", json!([])),
        ("/steps/1/task", json!(8)),
        ("/steps/1/version", json!("2")),
        ("/steps/1/capability", json!("shell")),
        ("/steps/1/resource", json!("*")),
        ("/steps/1", plan["steps"][0].clone()),
        (
            "/steps/1",
            json!({"task":2,"capability":"nixos.current-system","version":"1","resource":"nixos:current-system"}),
        ),
    ] {
        let mut broken = plan.clone();
        *broken.pointer_mut(key).unwrap() = value;
        reject(&serde_json::to_vec(&broken).unwrap());
    }
    reject(format!("{{\"schema\":1,{}", &plan.to_string()[1..]).as_bytes());
    let positional = json!([plan["schema"], plan["owner"], plan["steps"]]);
    reject(&serde_json::to_vec(&positional).unwrap());
    let mut large = serde_json::to_vec(&plan).unwrap();
    large.resize(65537, b' ');
    reject(&large);
    plan["steps"][1]["approved"] = json!(true);
    reject(&serde_json::to_vec(&plan).unwrap());
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn unresolved_managed_work_keeps_its_original_action_and_never_suggests_replay() {
    let s = tasks();
    let draft = serde_json::from_str(&s.ok(&["agent", "plan", "1"])).unwrap();
    let old = include_str!("fixtures/tasks-v4.json")
        .replace("1000", &rustix::process::geteuid().as_raw().to_string());
    fs::write(s.file(), &old).unwrap();
    let pending = show(&s, &draft);
    assert!(
        pending.contains("Inspect") && !pending.contains("capability run"),
        "{pending}"
    );
    assert_eq!(fs::read_to_string(s.file()).unwrap(), old);
    s.ok(&["task", "handoff", "1", "--after", "0"]);
    let handoff = show(&s, &draft);
    assert!(
        handoff.contains("Reconcile")
            && handoff.contains("before")
            && !handoff.contains("capability run"),
        "{handoff}"
    );
}

#[test]
fn a_paused_plan_points_to_the_current_resume_sequence_only() {
    let s = tasks();
    let draft = serde_json::from_str(&s.ok(&["agent", "plan", "1"])).unwrap();
    s.ok(&["task", "revoke", "1", "--after", "0"]);
    let paused = show(&s, &draft);
    assert!(
        paused.contains("pikanix task resume 1 --after 1"),
        "{paused}"
    );
    s.ok(&["task", "resume", "1", "--after", "1"]);
    let active = show(&s, &draft);
    assert!(
        active.contains("pikanix task revoke 1 --after 2") && !active.contains("task resume"),
        "{active}"
    );
    s.ok(&["task", "cancel", "1"]);
    let cancelled = show(&s, &draft);
    assert!(!cancelled.contains("task revoke") && !cancelled.contains("task resume"));
}

#[test]
fn manual_progress_cannot_be_treated_as_managed_evidence() {
    let s = tasks();
    let draft = serde_json::from_str(&s.ok(&["agent", "plan", "1"])).unwrap();
    s.ok(&[
        "action",
        "begin",
        "1",
        "inspect",
        "--capability",
        "owner.check",
        "--capability-version",
        "1",
        "--baseline",
        "old",
    ]);
    let view = show(&s, &draft);
    assert!(
        view.contains("Manual progress")
            && !view.contains("capability run")
            && !view.contains("capability reconcile"),
        "{view}"
    );
}

#[test]
fn local_inference_is_explicit_and_cannot_fall_back_or_change_tasks() {
    use std::{io::Write, process::Stdio};
    let s = tasks();
    let plain = s.ok(&["agent", "plan", "1", "2"]);
    let before = fs::read(s.file()).unwrap();
    let help = s.ok(&["agent", "plan", "--help"]);
    assert!(
        help.contains("--local-model") && help.contains("stdin"),
        "{help}"
    );
    let fake = s.0.join("missing.gguf");
    for (input, reason) in [
        ("\n", "instruction"),
        ("private-line\nsecond line", "instruction"),
        ("private-line", "model file"),
    ] {
        let mut child = s
            .cli(&[
                "agent",
                "plan",
                "1",
                "2",
                "--local-model",
                fake.to_str().unwrap(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && output.stdout.is_empty() && err.contains(reason),
            "{output:?}"
        );
        assert!(!err.contains("private-line"));
    }
    s.fails(&[
        "agent",
        "plan",
        "1",
        "2",
        "--local-model",
        "https://example.invalid/remote",
    ]);
    s.fails(&["agent", "plan", "1", "2", "--backend", "external"]);
    assert_eq!(s.ok(&["agent", "plan", "1", "2"]), plain);
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn stopped_tasks_are_inspectable_but_never_sent_to_an_inference_backend() {
    let s = tasks();
    s.ok(&["task", "revoke", "1", "--after", "0"]);
    for command in ["revoke", "cancel"] {
        if command == "cancel" {
            s.ok(&["task", "cancel", "1"]);
        }
        s.ok(&["agent", "plan", "1", "2"]);
        let o = s
            .cli(&["agent", "plan", "1", "2", "--local-model", "/missing.gguf"])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(
            !o.status.success()
                && o.stdout.is_empty()
                && String::from_utf8_lossy(&o.stderr).contains("task 1 is paused or closed"),
            "{o:?}"
        );
    }
}
