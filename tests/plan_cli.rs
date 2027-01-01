mod common;
use common::{CREATE, State};
use serde_json::{Value, json};
use std::fs;

fn tasks() -> State {
    let s = State::new();
    s.ok(&["session", "create"]);
    for scope in ["nixos:current-system", "nix:store-space"] {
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
    assert_eq!(plan["steps"][1]["capability"], "nix.store-space");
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
    assert_run_blocked(&s, "1@0", "NeedsReview");
    assert!(
        pending.contains("Inspect") && !pending.contains("capability run"),
        "{pending}"
    );
    assert_eq!(fs::read_to_string(s.file()).unwrap(), old);
    s.ok(&["task", "handoff", "1", "--after", "0"]);
    let handoff = show(&s, &draft);
    assert_run_blocked(&s, "1@1", "NeedsReview");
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
    assert_run_blocked(&s, "1@0", "InProgress");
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

fn ask(s: &State, args: &[&str], input: &str) -> std::process::Output {
    use std::{io::Write, process::Stdio};
    let mut child = s
        .cli(&["agent", "ask"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

#[test]
fn ask_without_backend_never_parses_or_retains_input() {
    let s = State::new();
    for input in [
        "检查当前系统",
        "帮我看一下当前系统",
        "不要检查当前系统",
        "check system health",
        "先检查当前系统，再核验构建探针。",
        "private-line",
    ] {
        let out = ask(&s, &[], input);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            err.contains("--local-model")
                && err.contains("pikanix plan check --preview")
                && err.contains("pikanix capability list")
                && !err.contains(input),
            "{err}"
        );
    }
    let bad = ask(&s, &["--local-model", "relative.gguf"], "检查当前系统");
    assert!(!bad.status.success() && bad.stdout.is_empty());
    assert!(!s.file().exists());
}

#[test]
fn explicit_export_preserves_old_pins_without_proposing_a_build() {
    let s = State::new();
    let mut args = CREATE.to_vec();
    args[3] = "只查看已有结果";
    args[5] = "nix:probe";
    args[7] = "禁止发起构建";
    args.extend(["--agent", "pika"]);
    s.ok(&args);
    let before = fs::read(s.file()).unwrap();
    s.fails(&["agent", "plan", "1"]);
    let saved = s.ok(&["plan", "export", "1"]);
    assert!(saved.contains("nix.build-probe"));
    assert!(show(&s, &serde_json::from_str(&saved).unwrap()).contains("禁止发起构建"));
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn plan_create_commits_all_pinned_tasks_together_and_reuses_v1_drafts() {
    let s = State::new();
    s.ok(&["session", "create"]);
    let create = [
        "plan",
        "create",
        "nixos.current-system@1",
        "nix.build-probe@1",
        "--session",
        "1",
    ];
    s.ok(&["session", "close", "1"]);
    let original = fs::read(s.file()).unwrap();
    s.fails(&create);
    for pin in [
        "nix.build-probe",
        "nix.build-probe@2",
        "shell@1",
        "nixos.current-system@1",
    ] {
        s.fails(&["plan", "create", "nixos.current-system@1", pin]);
    }
    assert_eq!(fs::read(s.file()).unwrap(), original);
    s.ok(&["session", "reopen", "1"]);
    let draft = s.ok(&create);
    s.ok(&["session", "close", "1"]);
    let preview = show(&s, &serde_json::from_str(&draft).unwrap());
    assert_eq!(preview.matches("Agent: none").count(), 2);
    s.fails(&["agent", "plan", "1", "2"]);
    assert_eq!(draft, s.ok(&["plan", "export", "1", "2"]));
    assert!(preview.contains("--confirm 1@0,2@0"));
    assert_eq!(preview.matches("User decision: ask").count(), 2);
    assert_eq!(preview.matches("Created").count(), 2);
    assert!(s.ok(&["session", "show", "1"]).contains('2'));
}

#[test]
fn pika_rules_apply_to_new_plans_and_workflows_only_when_explicitly_selected() {
    let s = State::new();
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
    let pin = "nixos.current-system@1";
    s.ok(&["workflow", "register", "check@1", pin]);
    for command in [["plan", "create", pin], ["workflow", "start", "check@1"]] {
        let before = fs::read(s.file()).unwrap();
        s.fails(&[&command[..], &["--agent", "unknown"]].concat());
        assert_eq!(fs::read(s.file()).unwrap(), before);
        let manual = s.ok(&command);
        let pika = s.ok(&[&command[..], &["--agent", "pika"]].concat());
        for (draft, agent, decision) in [(manual, "none", "ask"), (pika, "pika", "allow")] {
            let preview = show(&s, &serde_json::from_str(&draft).unwrap());
            assert!(preview.contains(&format!("Agent: {agent}")), "{preview}");
            assert!(
                preview.contains(&format!("User decision: {decision}")),
                "{preview}"
            );
        }
    }
}

#[test]
fn run_validates_the_whole_plan_and_stops_on_changed_or_paused_work() {
    let s = tasks();
    let draft = s.ok(&["agent", "plan", "1", "2"]);
    let path = s.0.join("plan.json");
    fs::write(&path, &draft).unwrap();
    let run = |confirm: &str, reason: &str| assert_run_blocked(&s, confirm, reason);
    run("2@0,1@0", "confirmation");
    run("1@0", "confirmation");
    fs::write(&path, draft.replace("nix:store-space", "*")).unwrap();
    run("1@0,2@0=nix.store-space@1", "task scope");
    fs::write(&path, &draft).unwrap();
    s.ok(&["task", "revoke", "2", "--after", "0"]);
    run("1@0,2@0=nix.store-space@1", "confirmation");
    run("1@0,2@1=nix.store-space@1", "Paused");
    s.ok(&["task", "resume", "2", "--after", "1"]);
    run("1@0,2@0=nix.store-space@1", "confirmation");
    s.ok(&["task", "cancel", "1"]);
    run("1@0,2@2=nix.store-space@1", "Cancelled");
}

#[test]
fn a_lost_creation_reply_can_be_recovered_without_creating_more_tasks() {
    let s = State::new();
    let out = s
        .cli(&[
            "plan",
            "create",
            "nix.build-probe@1",
            "nixos.current-system@1",
        ])
        .stdout(
            fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap(),
        )
        .output()
        .unwrap();
    assert!(
        !out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("pikanix plan export 1 2")
    );
    let before = fs::read(s.file()).unwrap();
    let draft: Value = serde_json::from_str(&s.ok(&["plan", "export", "1", "2"])).unwrap();
    assert_eq!(draft["steps"][0]["resource"], "nix:probe");
    assert_eq!(draft["steps"][1]["resource"], "nixos:current-system");
    assert_eq!(show(&s, &draft).matches("Agent: none").count(), 2);
    assert_eq!(fs::read(s.file()).unwrap(), before);
    s.fails(&["task", "show", "3"]);
}

fn assert_run_blocked(s: &State, confirm: &str, reason: &str) {
    let path = s.0.join("plan.json");
    let before = fs::read(s.file()).unwrap();
    let o = s
        .cli(&["plan", "run", path.to_str().unwrap(), "--confirm", confirm])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        !o.status.success() && o.stdout.is_empty() && err.contains(reason),
        "{err}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn verified_steps_from_a_previous_executor_are_skipped_even_without_a_socket() {
    let s = tasks();
    let mut old: Value = serde_json::from_str(
        &include_str!("fixtures/tasks-v4.json")
            .replace("1000", &rustix::process::geteuid().as_raw().to_string()),
    )
    .unwrap();
    let t = &mut old["tasks"][0];
    t["executor"] = Value::Null;
    t["status"] = json!("ReadyForAcceptance");
    let action = &mut t["progress"]["actions"][0];
    action["execution"]["checked"] = action["execution"]["started"].clone();
    for key in ["receipt", "verification"] {
        action["attempts"][0][key] =
            json!({"source":"local-executor","outcome":"succeeded","evidence":"old"});
    }
    t["progress"]["artifacts"] = json!([{
        "id":"result.before","action":"before","attempt":1,"version":"1",
        "reference":"old","visibility":"owner-only","retain_until":90000
    }]);
    fs::write(s.file(), serde_json::to_vec(&old).unwrap()).unwrap();
    let path = s.0.join("plan.json");
    fs::write(&path, s.ok(&["agent", "plan", "1"])).unwrap();
    for completed in [false, true] {
        if completed {
            s.ok(&[
                "task",
                "complete",
                "1",
                "--through",
                "before",
                "--evidence",
                "accepted",
            ]);
        }
        let before = fs::read(s.file()).unwrap();
        assert!(
            s.ok(&["plan", "run", path.to_str().unwrap(), "--confirm", "1@0"])
                .contains("Already verified")
        );
        assert_eq!(fs::read(s.file()).unwrap(), before);
    }
}

#[test]
fn diagnostic_tasks_are_read_only_and_preview_the_original_request() {
    let s = State::new();
    let mut args = CREATE.to_vec();
    args.extend(["--read-only", "--agent", "pika"]);
    s.ok(&[
        "policy",
        "set",
        "nix.build-probe",
        "--version",
        "1",
        "--decision",
        "allow",
    ]);
    args[5] = "nix:probe";
    s.fails(&args);
    s.fails(&[
        "plan",
        "create",
        "--read-only",
        "nixos.current-system@1",
        "nix.build-probe@1",
    ]);
    args[5] = "nixos:system-generations";
    assert_eq!(s.ok(&args).trim(), "1");
    let draft: Value = serde_json::from_str(&s.ok(&["agent", "plan", "1"])).unwrap();
    let shown = show(&s, &draft);
    for text in [
        "编译项目",
        "禁止外传",
        "构建成功",
        "read-only",
        "Executor:",
        "1@0=nixos.system-generations@1",
    ] {
        assert!(shown.contains(text), "{shown}");
    }
    let draft = s.ok(&[
        "plan",
        "create",
        "--read-only",
        "nixos.system-generations@1",
        "systemd.failed-services@1",
        "nix.store-space@1",
    ]);
    let preview = show(&s, &serde_json::from_str(&draft).unwrap());
    assert!(preview.contains(
        "2@0=nixos.system-generations@1,3@0=systemd.failed-services@1,4@0=nix.store-space@1"
    ));
}

#[test]
fn restart_never_enters_a_plan_or_standing_allow() {
    let s = State::new();
    let cap = "systemd.restart-user-service";
    let mut args = CREATE.to_vec();
    args[5] = "systemd:restart-user-service";
    args.extend(["--agent", "pika"]);
    s.ok(&args);
    s.fails(&["agent", "plan", "1"]);
    s.fails(&[
        "policy",
        "set",
        cap,
        "--version",
        "1",
        "--decision",
        "allow",
    ]);
    s.fails(&[
        "policy",
        "approve",
        "1",
        cap,
        "--version",
        "1",
        "--handoff",
        "0",
    ]);
    s.fails(&["plan", "create", "systemd.restart-user-service@1"]);
    s.fails(&[
        "workflow",
        "register",
        "test@1",
        "systemd.restart-user-service@1",
    ]);
    let forged = json!({"schema":1,"owner":rustix::process::geteuid().as_raw(),"steps":[{"task":1,"capability":cap,"version":"1","resource":args[5]}]});
    let f = s.0.join("forged");
    fs::write(&f, forged.to_string()).unwrap();
    s.fails(&["plan", "show", f.to_str().unwrap()]);
    s.ok(&["policy", "set", cap, "--version", "1", "--decision", "deny"]);
}

#[test]
fn check_never_approves_from_a_pipe() {
    let s = State::new();
    s.fails(&["plan", "check"]);
    s.fails(&["plan", "check", "nix.build-probe@1"]);
    assert!(!s.file().exists());
}
