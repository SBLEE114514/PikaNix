#[path = "tracked_checks_cli/change.rs"]
mod change;
mod common;
#[path = "tracked_checks_cli/critical.rs"]
mod critical;
#[path = "common/terminal.rs"]
mod terminal;

use common::State;
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Write},
    sync::Barrier,
    thread,
};
use terminal::{local_socket, terminal};

const CANDIDATE: &str = "/nix/store/11111111111111111111111111111111-nixos-system-next";
const KERNEL: &str = "/nix/store/22222222222222222222222222222222-kernel";
const GENERATIONS: &str = "nixos.system-generations@1";
const SERVICES: &str = "systemd.failed-services@1";
const PREVIOUS_BOOT: &str = "10000000-0000-4000-8000-000000000001";

fn candidate(s: &State) -> String {
    let path = s.0.join("candidate.json");
    let closure = json!({
        (CANDIDATE): {"narSize": 123, "references": [KERNEL]},
        (KERNEL): {"narSize": 456, "references": []}
    });
    fs::write(&path, closure.to_string()).unwrap();
    path.into_os_string().into_string().unwrap()
}

fn state(s: &State) -> Value {
    serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap()
}

fn track(s: &State) {
    let created = terminal(s, &["plan", "track", &candidate(s)], "yes\n");
    assert!(created.contains("Check #1 saved"), "{created}");
}

fn simulate_reboot(s: &State) -> Value {
    // Change the recorded boot only in the private fixture.
    let mut data = state(s);
    data["checks"][0]["tracking"]["boot"] = PREVIOUS_BOOT.into();
    fs::write(s.file(), serde_json::to_vec(&data).unwrap()).unwrap();
    data
}

#[test]
fn exporting_a_pending_task_cannot_detach_it_from_its_original_boot() {
    let s = State::new();
    let _socket = local_socket(&s);
    track(&s);
    let path = s.0.join("saved.json");
    fs::write(&path, s.ok(&["plan", "export", "2"])).unwrap();
    let file = path.to_str().unwrap();
    // A valid ordinary step before the stale step must not start either.
    s.ok(&["plan", "create", "nixos.current-system@1"]);
    let mixed = s.0.join("mixed.json");
    fs::write(&mixed, s.ok(&["plan", "export", "3", "2"])).unwrap();
    simulate_reboot(&s);
    let before = fs::read(s.file()).unwrap();
    let review = s.ok(&["plan", "show", file]);
    assert!(
        review.contains("different boot") && review.contains("plan verify"),
        "{review}"
    );
    assert!(
        !review.contains("Next:") && !review.contains("--confirm"),
        "{review}"
    );
    for args in [
        &[
            "policy",
            "explain",
            "2",
            "systemd.failed-services",
            "--version",
            "1",
        ][..],
        &[
            "plan",
            "run",
            file,
            "--confirm",
            "2@0=systemd.failed-services@1",
        ],
        &[
            "plan",
            "run",
            mixed.to_str().unwrap(),
            "--confirm",
            "3@0,2@0=systemd.failed-services@1",
        ],
    ] {
        let out = s.cli(args).output().unwrap();
        assert!(
            !out.status.success()
                && String::from_utf8_lossy(&out.stderr).contains("different boot"),
            "{out:?}"
        );
    }
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn declining_a_first_tracked_check_does_not_create_a_state_directory() {
    let s = State::new();
    let _socket = local_socket(&s);
    let (status, text) = terminal::run(&s, &["plan", "track", &candidate(&s)], "\n");
    assert!(
        status.success() && text.contains("No tasks created"),
        "{text}"
    );
    assert!(!s.file().parent().unwrap().exists());
}

#[test]
fn a_workflow_cannot_capture_a_tracked_baseline_or_resume_it_as_an_ordinary_check() {
    let s = State::new();
    let _socket = local_socket(&s);
    track(&s);
    let before = fs::read(s.file()).unwrap();
    s.fails(&["workflow", "register", "checks@1", "--from-check", "1"]);
    assert!(!s.0.join("pikanix/workflows.json").exists());
    s.ok(&["workflow", "register", "checks@1", GENERATIONS, SERVICES]);
    let preview = terminal(&s, &["workflow", "check", "checks@1"], "\n");
    assert!(
        preview.contains("Create a new check") && !preview.contains("Resume check #1"),
        "{preview}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn status_points_to_the_saved_baseline_after_a_boot_change() {
    let s = State::new();
    let _socket = local_socket(&s);
    track(&s);
    let before = simulate_reboot(&s);
    let text = s.ok(&["status"]);
    assert!(
        text.contains("pikanix plan verify 1") && !text.contains("plan resume"),
        "{text}"
    );
    assert_eq!(state(&s), before);
    assert!(
        text.contains("Earlier boot") && text.contains("unknown"),
        "{text}"
    );
}

#[test]
fn status_skips_unrecoverable_missing_observations_when_looking_for_pending_work() {
    let s = State::new();
    let _socket = local_socket(&s);
    terminal(&s, &["plan", "check", "nix.store-space@1"], "");
    terminal(&s, &["plan", "track", &candidate(&s)], "yes\n");
    let mut data = state(&s);
    data["checks"][1]["tracking"]["boot"] = PREVIOUS_BOOT.into();
    save(&s, &data);
    terminal(&s, &["plan", "verify", "2"], "yes\n");
    let mut data = state(&s);
    observe(&mut data, 2, CANDIDATE, CANDIDATE, json!([]));
    let saved = save(&s, &data);
    let text = s.ok(&["status"]);
    assert_eq!(text.matches("pikanix plan verify 2").count(), 1, "{text}");
    assert!(
        text.contains("plan report --check 3") && text.contains("plan resume 1"),
        "{text}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), saved);
}

fn confirm_together(s: &State, left: &[&str], right: &[&str]) -> (String, String) {
    let start = Barrier::new(2);
    thread::scope(|scope| {
        let first = scope.spawn(|| {
            start.wait();
            terminal(s, left, "yes\n")
        });
        start.wait();
        let second = terminal(s, right, "yes\n");
        (first.join().unwrap(), second)
    })
}

fn assert_tracked_group(group: &Value, id: u64, first: u64, phase: Value) {
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    assert_eq!(
        group,
        &json!({
            "id": id,
            "steps": [
                {"task": first, "capability": "nixos.system-generations", "version": "1"},
                {"task": first + 1, "capability": "systemd.failed-services", "version": "1"}
            ],
            "tracking": {"boot": boot.trim(), "phase": phase}
        })
    );
}

fn reject_pipe(s: &State, args: &[&str]) {
    let (read, mut write) = io::pipe().unwrap();
    write.write_all(b"yes\nyes\nyes\n").unwrap();
    drop(write);
    let output = s.cli(args).stdin(read).output().unwrap();
    assert!(
        !output.status.success()
            && String::from_utf8_lossy(&output.stderr).contains("interactive terminal"),
        "{output:?}"
    );
}

#[test]
fn track_requires_a_valid_candidate_and_explicit_terminal_confirmation() {
    let s = State::new();
    let _socket = local_socket(&s);
    let path = candidate(&s);
    let args = ["plan", "track", &path];
    for input in ["", "\n", "y\n", "no\n"] {
        let preview = terminal(&s, &args, input);
        for expected in ["Create baseline check", CANDIDATE, GENERATIONS, SERVICES] {
            assert!(preview.contains(expected), "{preview}");
        }
        assert!(!s.file().exists());
    }
    reject_pipe(&s, &args);
    assert!(!s.file().exists());

    // A system-looking root alone does not make this a complete closure.
    let broken = json!({(CANDIDATE): {"narSize": 123, "references": [KERNEL]}});
    fs::write(&path, broken.to_string()).unwrap();
    let text = terminal(&s, &args, "yes\n");
    assert!(!text.contains("Create baseline check"), "{text}");
    assert!(!s.file().exists());
    for root in [
        format!("{CANDIDATE}.drv"),
        CANDIDATE.trim_end_matches("next").to_string(),
    ] {
        fs::write(
            &path,
            json!({(root):{"narSize":1,"references":[]}}).to_string(),
        )
        .unwrap();
        s.fails(&["plan", "preview", &path, &path]);
        let text = terminal(&s, &args, "yes\n");
        assert!(
            !text.contains("Create baseline check") && !s.file().exists(),
            "{text}"
        );
    }
}

#[test]
fn tracking_saves_only_two_manual_reads_and_never_approves_them_as_a_group() {
    let s = State::new();
    let socket = local_socket(&s);
    track(&s);
    let data = state(&s);
    assert_eq!(data["version"], 7);
    assert_eq!(data["checks"].as_array().unwrap().len(), 1);
    assert_tracked_group(&data["checks"][0], 1, 1, json!({"before": CANDIDATE}));
    let tasks = data["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    for task in tasks {
        assert!(task["authority"]["approval"].is_null());
        assert!(task["context"]["agent"].is_null());
        assert_eq!(task["progress"]["actions"], json!([]));
    }

    drop(socket);
    fs::remove_file(s.0.join("pikanix-executor.sock")).unwrap();
    fs::remove_file(s.0.join("candidate.json")).unwrap();
    let before = fs::read(s.file()).unwrap();
    let history = s.ok(&["plan", "history"]);
    let report = s.ok(&["plan", "report", "--check", "1"]);
    assert!(history.contains("Check #1"), "{history}");
    assert!(
        report.contains(CANDIDATE) && report.contains("Unknown"),
        "{report}"
    );
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn reading_store_declarations_requires_generation_evidence_and_preserves_groups() {
    let s = State::new();
    let _socket = local_socket(&s);
    track(&s);
    let other = terminal(&s, &["plan", "track", &candidate(&s)], "yes\n");
    assert!(other.contains("Check #2 saved"), "{other}");
    let bytes = fs::read(s.file()).unwrap();
    let result = s
        .cli(&["plan", "diff", "--from-store", "1", "2"])
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success() && result.stdout.is_empty());
    assert!(error.contains("verified system generations"), "{error}");
    assert_eq!(fs::read(s.file()).unwrap(), bytes);
}

#[test]
fn previous_excludes_tracked_checks() {
    let s = State::new();
    let _socket = local_socket(&s);
    // Ordinary, tracked and ordinary groups with the same ordered steps.
    let first = terminal(&s, &["plan", "check", GENERATIONS, SERVICES], "");
    assert!(first.contains("Check #1 saved"), "{first}");
    let tracked = terminal(&s, &["plan", "track", &candidate(&s)], "yes\n");
    assert!(tracked.contains("Check #2 saved"), "{tracked}");
    let third = terminal(&s, &["plan", "check", GENERATIONS, SERVICES], "");
    assert!(third.contains("Check #3 saved"), "{third}");

    // The ordinary anchor crosses the tracked group to find check #1.
    let previous = s.ok(&["plan", "diff", "--previous"]);
    assert_eq!(previous, s.ok(&["plan", "diff", "1", "3"]));
    assert!(previous.contains("Check #1 -> Check #3"), "{previous}");

    // An explicitly named tracked anchor is never reused as an ordinary baseline.
    let explicit = s
        .cli(&["plan", "diff", "--previous", "2"])
        .output()
        .unwrap();
    assert!(
        !explicit.status.success() && explicit.stdout.is_empty(),
        "{explicit:?}"
    );
    let error = String::from_utf8_lossy(&explicit.stderr);
    assert!(error.contains("pikanix plan report --check 2"), "{error}");

    // A latest tracked group fails instead of silently changing the anchor.
    let last = terminal(&s, &["plan", "track", &candidate(&s)], "yes\n");
    assert!(last.contains("Check #4 saved"), "{last}");
    let out = s.cli(&["plan", "diff", "--previous"]).output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(error.contains("pikanix plan report --check 4"), "{error}");
}

#[test]
fn config_tracking_validates_the_export_and_saves_only_the_system_path() {
    let s = State::new();
    let _socket = local_socket(&s);
    s.ok(common::CREATE);
    let before = fs::read(s.file()).unwrap();
    let path = s.0.join("config.json");
    let args = ["plan", "track", "--config", path.to_str().unwrap()];
    let mut config = json!({
        "schema": 1, "system": CANDIDATE, "packages": [], "services": {},
        "boot": {"kernel": KERNEL, "initrd": null, "loader": "invalid"}
    });
    fs::write(&path, config.to_string()).unwrap();
    terminal(&s, &args, "yes\n");
    assert_eq!(before, fs::read(s.file()).unwrap());
    config["boot"]["loader"] = "grub".into();
    fs::write(&path, config.to_string()).unwrap();
    let saved = terminal(&s, &args, "yes\n");
    assert!(
        saved.contains("Check #1 saved") && saved.contains(CANDIDATE),
        "{saved}"
    );
    let data = state(&s);
    assert_eq!(data["checks"][0]["tracking"]["phase"]["before"], CANDIDATE);
    assert_eq!(data["checks"][0]["steps"][0]["task"], 2);
    assert!(!data.to_string().contains(KERNEL));
}

#[test]
fn concurrent_reuse_does_not_take_over_the_baseline_being_verified() {
    let s = State::new();
    let _socket = local_socket(&s);
    track(&s);
    let baseline = state(&s);
    let reuse = ["plan", "check", "--reuse", GENERATIONS, SERVICES];
    let (resume, fresh) = confirm_together(&s, &["plan", "verify", "1"], &reuse);
    assert!(resume.contains("Resume check #1"), "{resume}");
    assert!(fresh.contains("Check #2 saved"), "{fresh}");
    let after = state(&s);
    assert_eq!(after["checks"][0], baseline["checks"][0]);
    assert_eq!(after["checks"].as_array().unwrap().len(), 2);
    assert!(after["checks"][1].get("tracking").is_none());
    let before = fs::read(s.file()).unwrap();
    let resume = terminal(&s, &["plan", "verify"], "\n");
    assert!(resume.contains("Resume check #1"), "{resume}");
    let ordinary = terminal(&s, &["plan", "verify", "2"], "yes\n");
    assert!(!ordinary.contains("Resuming check"), "{ordinary}");
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn simultaneous_verifications_create_one_group_per_baseline_and_boot() {
    let s = State::new();
    let _socket = local_socket(&s);
    track(&s);
    simulate_reboot(&s);
    let (a, b) = confirm_together(&s, &["plan", "verify"], &["plan", "verify", "1"]);
    let data = state(&s);
    assert_eq!(data["checks"].as_array().unwrap().len(), 2, "{a}\n{b}");
    assert_eq!(data["tasks"].as_array().unwrap().len(), 4, "{a}\n{b}");
    assert_tracked_group(&data["checks"][1], 2, 3, json!({"after": 1}));
    let before = fs::read(s.file()).unwrap();
    let reuse = ["plan", "check", "--reuse", GENERATIONS, SERVICES];
    let preview = terminal(&s, &reuse, "\n");
    assert!(preview.contains("Create a new check"), "{preview}");
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn verify_never_infers_a_baseline_from_an_ordinary_check_with_the_same_steps() {
    let s = State::new();
    let _socket = local_socket(&s);
    terminal(&s, &["plan", "check", GENERATIONS, SERVICES], "");
    let before = fs::read(s.file()).unwrap();
    let result = terminal(&s, &["plan", "verify"], "yes\n");
    assert!(result.contains("no tracked baseline"), "{result}");
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn verify_defaults_to_the_newest_baseline_and_respects_an_explicit_older_choice() {
    let s = State::new();
    let _socket = local_socket(&s);
    track(&s);
    let second = terminal(&s, &["plan", "track", &candidate(&s)], "yes\n");
    assert!(second.contains("Check #2 saved"), "{second}");
    terminal(&s, &["plan", "check", GENERATIONS, SERVICES], "");
    let before = fs::read(s.file()).unwrap();
    let latest = terminal(&s, &["plan", "verify"], "\n");
    assert!(latest.contains("Resume check #2"), "{latest}");
    let first = terminal(&s, &["plan", "verify", "1"], "\n");
    assert!(first.contains("Resume check #1"), "{first}");
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn verify_after_reboot_requires_review_then_resumes_the_same_verification_check() {
    let s = State::new();
    let socket = local_socket(&s);
    track(&s);
    terminal(&s, &["plan", "check", "nix.store-space@1"], "");
    let data = simulate_reboot(&s);
    let before = fs::read(s.file()).unwrap();
    fs::remove_file(s.0.join("candidate.json")).unwrap();
    let old = terminal(&s, &["plan", "resume", "1"], "yes\n");
    assert!(
        old.contains("different boot")
            && old.contains("pikanix plan verify 1")
            && !old.contains("Resuming check"),
        "{old}"
    );
    let verify = ["plan", "verify"];
    reject_pipe(&s, &verify);
    for input in ["", "y\n", "no\n"] {
        let preview = terminal(&s, &verify, input);
        assert!(
            preview.contains("Create verification check") && preview.contains(CANDIDATE),
            "{preview}"
        );
    }
    assert_eq!(before, fs::read(s.file()).unwrap());
    let saved = terminal(&s, &verify, "yes\n");
    assert!(saved.contains("Check #3 saved"), "{saved}");
    let baseline: Value =
        serde_json::from_str(&s.ok(&["plan", "report", "--check", "1", "--json"])).unwrap();
    let after_boot: Value =
        serde_json::from_str(&s.ok(&["plan", "report", "--last", "--json"])).unwrap();
    assert_eq!(
        baseline["tracking"],
        json!({"phase":"baseline","baseline":1})
    );
    assert_eq!(
        after_boot["tracking"],
        json!({"phase":"after_reboot","baseline":1})
    );
    let after = state(&s);
    assert_eq!(
        &after["tasks"].as_array().unwrap()[..3],
        data["tasks"].as_array().unwrap()
    );
    assert_eq!(after["tasks"].as_array().unwrap().len(), 5);
    assert_eq!(after["checks"][0], data["checks"][0]);
    assert_tracked_group(&after["checks"][2], 3, 4, json!({"after": 1}));
    let bytes = fs::read(s.file()).unwrap();
    for args in [&verify[..], &["plan", "verify", "1"]] {
        let resume = terminal(&s, args, "yes\n");
        assert!(resume.contains("Resume check #3"), "{resume}");
    }
    let after_as_before = terminal(&s, &["plan", "verify", "3"], "yes\n");
    assert!(
        !after_as_before.contains("Resuming check"),
        "{after_as_before}"
    );
    assert_eq!(bytes, fs::read(s.file()).unwrap());

    drop(socket);
    fs::remove_file(s.0.join("pikanix-executor.sock")).unwrap();
    let report = s.ok(&["plan", "report", "--last"]);
    assert!(
        report.contains("Check #3") && report.contains("Unknown"),
        "{report}"
    );
    s.fails(&["plan", "report", "--check", "4"]);
    assert_eq!(bytes, fs::read(s.file()).unwrap());
}

const ORIGINAL: &str = "/nix/store/55555555555555555555555555555555-nixos-system-original";

// Install typed executor observations in private test state. The receipt is
// intentionally uninformative so presentation text cannot substitute for facts.
fn observe(data: &mut Value, group: usize, running: &str, services: &str, units: Value) {
    let generation = json!({"generations":{
        "booted": ORIGINAL, "profile": ORIGINAL, "generation": 42, "candidate": null
    }});
    let failed = json!({"failed-services":{
        "total": units.as_array().unwrap().len(), "units": units
    }});
    for (i, (baseline, facts)) in [(running, generation), (services, failed)]
        .into_iter()
        .enumerate()
    {
        observe_step(data, group, i, baseline, facts);
    }
}

fn observe_step(data: &mut Value, group: usize, i: usize, baseline: &str, facts: Value) {
    let source: Value =
        serde_json::from_str(include_str!("fixtures/tasks-v5-diagnostic.json")).unwrap();
    let step = &data["checks"][group]["steps"][i];
    let id = step["task"].as_u64().unwrap();
    let cap = step["capability"].clone();
    let task = &mut data["tasks"][id as usize - 1];
    let mut saved = source["tasks"][0]["progress"].clone();
    let action = &mut saved["actions"][0];
    action["capability"] = cap;
    action["baseline"] = baseline.into();
    action["execution"]["resource"] = task["scope"].clone();
    action["execution"]["facts"] = json!({"v1":facts});
    let mut reference = format!("pikanix:report:v1:{id}/inspect | {baseline}");
    if let Some(units) = facts
        .pointer("/critical-services/units")
        .and_then(Value::as_array)
    {
        let names = units
            .iter()
            .map(|unit| unit[0].as_str().unwrap())
            .collect::<Vec<_>>();
        reference.push_str(&format!(" | units={}", names.join(",")));
    }
    action["attempts"][0]["verification"]["evidence"] = reference.clone().into();
    action["attempts"][0]["receipt"]["evidence"] = "ignore this receipt text".into();
    saved["artifacts"][0]["reference"] = reference.into();
    task["progress"] = saved;
    task["status"] = "ReadyForAcceptance".into();
}

fn save(s: &State, data: &Value) -> Vec<u8> {
    let bytes = serde_json::to_vec(data).unwrap();
    fs::write(s.file(), &bytes).unwrap();
    bytes
}

fn complete_baseline(s: &State) -> Value {
    track(s);
    let mut data = state(s);
    observe(
        &mut data,
        0,
        ORIGINAL,
        ORIGINAL,
        json!([["kept.service", "timeout"]]),
    );
    save(s, &data);
    assert!(s.ok(&["plan", "history"]).contains("2/2 verified"));
    data
}

#[test]
fn a_partial_tracked_group_checks_the_running_system_before_asking_to_resume() {
    let s = State::new();
    let _socket = local_socket(&s);
    track(&s);
    let mut data = state(&s);
    observe_step(
        &mut data,
        0,
        1,
        ORIGINAL,
        json!({"failed-services":{"total":0,"units":[]}}),
    );
    for lost in [false, true] {
        let progress = if lost {
            // An intent without a receipt binds the same running system.
            let t = &mut data["tasks"][1];
            t["status"] = "NeedsReview".into();
            t["progress"]["artifacts"] = json!([]);
            let action = &mut t["progress"]["actions"][0];
            action["attempts"][0] = json!({"number":1,"receipt":null,"verification":null});
            action["execution"]["checked"] = Value::Null;
            action["execution"].as_object_mut().unwrap().remove("facts");
            t["executor"] = action["execution"]["started"]["instance"].clone();
            "0/2 verified   1 pending   1 blocked"
        } else {
            "1/2 verified   1 pending   0 blocked"
        };
        let saved = save(&s, &data);
        for op in ["resume", "verify"] {
            let (status, text) = terminal::run(&s, &["plan", op, "1"], "no\n");
            assert!(text.contains(progress), "{text}");
            assert!(
                !text.contains("Resume check #1?") && !status.success(),
                "{text}"
            );
            assert!(text.contains("plan report --check 1"), "{text}");
            assert_eq!(saved, fs::read(s.file()).unwrap());
        }
    }
}

#[test]
fn live_verification_is_explicit_distinct_and_resumable_without_a_reboot_claim() {
    let s = State::new();
    let _socket = local_socket(&s);
    let initial = complete_baseline(&s);
    let before = fs::read(s.file()).unwrap();
    let normal = terminal(&s, &["plan", "verify"], "yes\n");
    assert!(
        normal.contains("Same boot") && normal.contains("Nothing to resume"),
        "{normal}"
    );
    let live = ["plan", "verify", "--live"];
    reject_pipe(&s, &live);
    let preview = terminal(&s, &live, "no\n");
    assert!(
        preview.contains("Create live check") && preview.contains(CANDIDATE),
        "{preview}"
    );
    assert_eq!(before, fs::read(s.file()).unwrap());
    let (a, b) = confirm_together(&s, &live, &["plan", "verify", "--live", "1"]);
    let mut data = state(&s);
    assert_eq!(data["checks"].as_array().unwrap().len(), 2, "{a}\n{b}");
    assert_tracked_group(&data["checks"][1], 2, 3, json!({"live": 1}));
    assert_eq!(
        &data["tasks"].as_array().unwrap()[..2],
        initial["tasks"].as_array().unwrap()
    );
    let resume = terminal(&s, &["plan", "verify"], "no\n");
    assert!(
        resume.contains("Resume check #2") && resume.contains("Same boot"),
        "{resume}"
    );
    observe(
        &mut data,
        1,
        CANDIDATE,
        CANDIDATE,
        json!([["new.service", "exit-code"], ["kept.service", "oom-kill"]]),
    );
    let before = save(&s, &data);
    fs::remove_file(s.0.join("candidate.json")).unwrap();
    let text = terminal(&s, &live, "");
    assert_eq!(text.matches(CANDIDATE).count(), 1, "{text}");
    assert!(!text.contains("ReadyForAcceptance"), "{text}");
    for required in [
        "Same boot",
        "Nothing to resume",
        "plan report --check 2",
        "Running: match",
        "Booted: different",
        "System profile: different",
        "Newly failed: new.service (exit-code)",
        "Listed in both: kept.service (timeout -> oom-kill)",
        "Cause unverified",
        "action show 4 inspect",
    ] {
        assert!(text.contains(required), "missing {required} in {text}");
    }
    assert!(!text.contains("ignore this receipt text") && !text.contains("Different boot"));
    let offline = s.ok(&["plan", "diff", "1", "2"]);
    assert!(
        offline.contains("Running: match") && offline.contains("Same boot"),
        "{offline}"
    );
    let wrong = s.0.join("different.json");
    fs::write(
        &wrong,
        json!({(ORIGINAL):{"narSize":1,"references":[]}}).to_string(),
    )
    .unwrap();
    s.fails(&[
        "plan",
        "diff",
        "1",
        "2",
        "--candidate",
        wrong.to_str().unwrap(),
    ]);
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn live_verification_cannot_backfill_an_incomplete_baseline_or_cross_boot_boundaries() {
    let s = State::new();
    let _socket = local_socket(&s);
    track(&s);
    let live = ["plan", "verify", "--live"];
    let before = fs::read(s.file()).unwrap();
    let blocked = terminal(&s, &live, "yes\n");
    assert!(blocked.contains("incomplete baseline"), "{blocked}");
    assert_eq!(before, fs::read(s.file()).unwrap());
    simulate_reboot(&s);
    let before = fs::read(s.file()).unwrap();
    let blocked = terminal(&s, &live, "yes\n");
    assert!(blocked.contains("different boot"), "{blocked}");
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn mixed_running_paths_in_one_check_do_not_attribute_services_to_a_generation() {
    let s = State::new();
    let _socket = local_socket(&s);
    complete_baseline(&s);
    simulate_reboot(&s);
    terminal(&s, &["plan", "verify"], "yes\n");
    let mut data = state(&s);
    observe(
        &mut data,
        1,
        CANDIDATE,
        ORIGINAL,
        json!([["different.service", "timeout"]]),
    );
    let before = save(&s, &data);
    let diff = s.ok(&["plan", "diff", "1", "2"]);
    assert!(diff.contains("Running: match"), "{diff}");
    assert!(
        diff.contains("Check #2 observed different running systems")
            && diff.contains("action show 4 inspect"),
        "{diff}"
    );
    assert!(!diff.contains("Newly failed: different.service"), "{diff}");
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn same_boot_recovery_observes_once_after_separate_action_and_compares_matching_history_only() {
    let s = State::new();
    let _socket = local_socket(&s);
    complete_baseline(&s);
    let recovery = ["plan", "verify", "--recovery"];
    let bytes = fs::read(s.file()).unwrap();
    reject_pipe(&s, &recovery);
    s.fails(&["plan", "verify", "--live", "--recovery"]);
    let none = terminal(&s, &recovery, "yes\n");
    assert!(none.contains("no verification on this boot"), "{none}");
    assert!(
        none.contains("pikanix plan check nixos.system-generations@1 systemd.failed-services@1")
            && none.contains("pikanix plan diff 1 NEW")
            && !none.contains("plan verify --live"),
        "{none}"
    );
    assert_eq!(bytes, fs::read(s.file()).unwrap());
    terminal(&s, &["plan", "verify", "--live"], "yes\n");
    let blocked = terminal(&s, &recovery, "yes\n");
    assert!(blocked.contains("incomplete verification"), "{blocked}");
    assert!(
        blocked.contains("pikanix plan check nixos.system-generations@1 systemd.failed-services@1")
            && blocked.contains("pikanix plan diff 1 "),
        "{blocked}"
    );
    let mut data = state(&s);
    observe(
        &mut data,
        1,
        CANDIDATE,
        CANDIDATE,
        json!([["failure.service", "signal"]]),
    );
    save(&s, &data);
    // An unrelated group between observations must not become the reference.
    terminal(&s, &["plan", "check", "nix.store-space@1"], "");
    let before = fs::read(s.file()).unwrap();
    let review = terminal(&s, &recovery, "no\n");
    for expected in ["Create recovery check", "No rollback", ORIGINAL] {
        assert!(review.contains(expected), "{review}");
    }
    assert_eq!(before, fs::read(s.file()).unwrap());
    let (a, b) = confirm_together(&s, &recovery, &["plan", "verify", "1", "--recovery"]);
    let mut data = state(&s);
    assert_eq!(data["checks"].as_array().unwrap().len(), 4, "{a}\n{b}");
    assert_tracked_group(&data["checks"][3], 4, 6, json!({"recovery":1}));
    let report: Value =
        serde_json::from_str(&s.ok(&["plan", "report", "--last", "--json"])).unwrap();
    assert_eq!(report["tracking"], json!({"phase":"recovery","baseline":1}));
    let resume = terminal(&s, &["plan", "verify"], "\n");
    assert!(resume.contains("Resume check #4"), "{resume}");
    observe(
        &mut data,
        3,
        ORIGINAL,
        ORIGINAL,
        json!([["kept.service", "timeout"]]),
    );
    let saved = save(&s, &data);
    for args in [&recovery[..], &["plan", "verify"]] {
        let transcript = terminal(&s, args, "");
        for expected in [
            "Check #1 -> Check #4",
            "Running vs baseline: match",
            "Service changes since check #2",
            "No longer listed as failed: failure.service (signal)",
            "Configuration source and application data: unverified",
            "pikanix plan diff 1 4",
        ] {
            assert!(
                transcript.contains(expected),
                "missing {expected} in {transcript}"
            );
        }
        assert!(!transcript.contains("Service changes since check #3"));
    }
    assert_eq!(saved, fs::read(s.file()).unwrap());
}

#[test]
fn verification_across_multiple_boots_uses_previous_link_and_does_not_claim_rollback() {
    let s = State::new();
    let _socket = local_socket(&s);
    complete_baseline(&s);
    simulate_reboot(&s);
    terminal(&s, &["plan", "verify"], "yes\n");
    let mut data = state(&s);
    observe(
        &mut data,
        1,
        CANDIDATE,
        CANDIDATE,
        json!([["failure.service", "signal"]]),
    );
    data["checks"][1]["tracking"]["boot"] = "20000000-0000-4000-8000-000000000002".into();
    save(&s, &data);
    let next = terminal(&s, &["plan", "verify"], "yes\n");
    assert!(next.contains("Check #3 saved"), "{next}");
    let mut data = state(&s);
    assert_tracked_group(&data["checks"][2], 3, 5, json!({"after":1}));
    observe(&mut data, 2, ORIGINAL, ORIGINAL, json!([]));
    let saved = save(&s, &data);
    let text = terminal(&s, &["plan", "verify"], "");
    for expected in [
        "Running: different",
        "Running vs baseline: match",
        "Service changes since check #2",
        "No longer listed as failed: failure.service (signal)",
        "Configuration source and application data: unverified",
    ] {
        assert!(text.contains(expected), "missing {expected} in {text}");
    }
    assert!(!text.contains("rolled back") && !text.contains("recovered successfully"));
    assert_eq!(saved, fs::read(s.file()).unwrap());
}

#[test]
fn invalid_links_and_boot_ids_block_reads_and_writes_without_changing_storage() {
    let s = State::new();
    let _socket = local_socket(&s);
    complete_baseline(&s);
    simulate_reboot(&s);
    terminal(&s, &["plan", "verify"], "yes\n");
    let data = state(&s);
    for (pointer, invalid) in [
        ("/version", json!(6)),
        (
            "/checks/0/tracking/phase/before",
            json!(format!("{CANDIDATE}.drv")),
        ),
        (
            "/checks/0/tracking/phase/before",
            json!("/run/current-system"),
        ),
        (
            "/checks/0/tracking/boot",
            json!("00000000-0000-0000-0000-000000000000"),
        ),
        ("/checks/0/tracking/boot", json!("invalid")),
        ("/checks/1/tracking/boot", json!(PREVIOUS_BOOT)),
        ("/checks/1/tracking/phase", json!({"after":0})),
        ("/checks/1/tracking/phase", json!({"after":2})),
        ("/checks/1/tracking/phase", json!({"after":u64::MAX})),
        ("/checks/1/tracking/phase", json!({"live":1})),
        ("/checks/1/tracking/phase", json!({"recovery":1})),
        ("/checks/1/tracking/phase", json!({"future":1})),
        ("/checks/1/steps", json!([data["checks"][1]["steps"][0]])),
    ] {
        let mut wrong = data.clone();
        *wrong.pointer_mut(pointer).unwrap() = invalid;
        let original = save(&s, &wrong);
        s.fails(&["plan", "history"]);
        s.fails(common::CREATE);
        assert_eq!(original, fs::read(s.file()).unwrap(), "{pointer}");
    }
}

fn write_config(s: &State, file: &str, system: &str, services: Value) -> String {
    let path = s.0.join(file);
    fs::write(
        &path,
        json!({
            "schema": 1, "system": system, "packages": [], "services": services,
            "boot": {"kernel": KERNEL, "initrd": null, "loader": "grub"}
        })
        .to_string(),
    )
    .unwrap();
    path.into_os_string().into_string().unwrap()
}

#[test]
fn offline_diagnosis_relates_only_new_failures_to_the_matching_declarations() {
    let s = State::new();
    let socket = local_socket(&s);
    complete_baseline(&s);
    simulate_reboot(&s);
    terminal(&s, &["plan", "verify"], "yes\n");
    drop(socket);
    fs::remove_file(s.0.join("pikanix-executor.sock")).unwrap();
    let mut data = state(&s);
    observe(
        &mut data,
        1,
        CANDIDATE,
        CANDIDATE,
        json!([
            ["kept.service", "exit-code"],
            ["backup.service", "timeout"],
            ["added.service", "signal"],
            ["removed.service", "exit-code"],
            ["missing.service", "unknown"],
            ["unchanged.service", "oom-kill"]
        ]),
    );
    let saved = save(&s, &data);
    let unit = |path: &str| json!({"unit":path, "wantedBy":[], "requiredBy":[]});
    let original_unit = "/nix/store/55555555555555555555555555555555-unit-old";
    let changed_unit = "/nix/store/66666666666666666666666666666666-unit-new";
    let old = unit(original_unit);
    let mut new = unit(changed_unit);
    new["wantedBy"] = json!(["multi-user.target"]);
    new["requiredBy"] = json!(["network.target"]);
    let left = write_config(
        &s,
        "left.json",
        ORIGINAL,
        json!({
            "backup.service":old,"kept.service":old,"removed.service":old,
            "unchanged.service":old,"unrelated.service":old
        }),
    );
    let right = write_config(
        &s,
        "right.json",
        CANDIDATE,
        json!({
            "backup.service":new,"kept.service":new,"added.service":new,"unchanged.service":old
        }),
    );
    let args = ["plan", "diff", "1", "2", "--config", &left, &right];
    let result = s.ok(&args);
    assert_eq!(
        result,
        s.ok(&["plan", "diff", "--last", "--config", &left, &right])
    );
    let (_, related) = result
        .split_once("Unverified declarations for newly failed services")
        .unwrap();
    for line in [
        "backup.service: changed unit, wantedBy, requiredBy",
        "added.service: added",
        "removed.service: removed",
        "missing.service: absent from both exports",
        "unchanged.service: unchanged",
        "Cause unverified",
    ] {
        assert!(related.contains(line), "missing {line} in {result}");
    }
    for hidden in [
        "kept.service",
        "unrelated.service",
        "multi-user.target",
        "network.target",
        original_unit,
        changed_unit,
    ] {
        assert!(!related.contains(hidden), "{related}");
    }
    assert_eq!(saved, fs::read(s.file()).unwrap());
    let ordinary = s.ok(&["plan", "diff", "1", "2"]);
    assert!(!ordinary.contains("declarations for newly failed"));
    for args in [
        &["plan", "diff", "--last", "--config", &right, &left][..],
        &["plan", "diff", "--last", "--config", &left],
        &[
            "plan",
            "diff",
            "--last",
            "--config",
            &left,
            &right,
            "--candidate",
            &candidate(&s),
        ],
    ] {
        let output = s.cli(args).output().unwrap();
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{output:?}"
        );
    }
    assert_eq!(saved, fs::read(s.file()).unwrap());
    // Valid exports cannot compensate for truncated lists or mixed runtime evidence.
    for (running, total) in [(CANDIDATE, 2), (ORIGINAL, 1)] {
        observe(
            &mut data,
            1,
            CANDIDATE,
            running,
            json!([["backup.service", "timeout"]]),
        );
        data["tasks"][3]["progress"]["actions"][0]["execution"]["facts"]["v1"]["failed-services"]
            ["total"] = total.into();
        let bytes = save(&s, &data);
        let output = s.cli(&args).output().unwrap();
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{output:?}"
        );
        assert_eq!(bytes, fs::read(s.file()).unwrap());
    }
}

#[test]
fn tracking_and_preview_require_named_configuration_fields_before_creating_checks() {
    let s = State::new();
    let _socket = local_socket(&s);
    let path = write_config(&s, "config.json", CANDIDATE, json!({}));
    let args = ["plan", "track", "--config", &path];
    let mut data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut unnamed_boot = data.clone();
    unnamed_boot["boot"] = json!([KERNEL, null, "grub"]);
    let mut unnamed_service = data.clone();
    unnamed_service["services"]["test.service"] = json!([KERNEL, [], []]);
    let mut drv = data.clone();
    drv["system"] = format!("{CANDIDATE}.drv").into();
    data = json!([1, CANDIDATE, [], {}, data["boot"]]);
    for invalid in [data, unnamed_boot, unnamed_service, drv] {
        fs::write(&path, invalid.to_string()).unwrap();
        let text = terminal(&s, &args, "yes\n");
        assert!(
            !text.contains("Create baseline check") && !s.file().exists(),
            "{text}"
        );
        s.fails(&["plan", "preview", "--config", &path, &path]);
    }
}

#[test]
fn interrupted_v6_tracking_upgrade_preserves_old_tasks_and_does_not_replay_checks() {
    let s = State::new();
    let _socket = local_socket(&s);
    terminal(&s, &["plan", "check", "nix.store-space@1"], "");
    let original = fs::read(s.file()).unwrap();
    let old = state(&s);
    assert_eq!(old["version"], 6);
    let backup = s.file().with_file_name("tasks.v6.json.bak");
    let path = candidate(&s);
    let args = ["plan", "track", &path];
    terminal(&s, &args, "no\n");
    assert!(!backup.exists());
    assert_eq!(original, fs::read(s.file()).unwrap());
    for attempt in 0..2 {
        if attempt == 1 {
            // Crash after syncing the backup but before publishing v7.
            fs::write(s.file(), &original).unwrap();
        }
        let text = terminal(&s, &args, "yes\n");
        assert!(text.contains("Check #2 saved"), "{text}");
        let upgraded = state(&s);
        assert_eq!(upgraded["version"], 7);
        assert_eq!(upgraded["checks"][0], old["checks"][0]);
        assert_eq!(upgraded["tasks"][0], old["tasks"][0]);
        assert_eq!(upgraded["tasks"].as_array().unwrap().len(), 3);
        assert_eq!(upgraded["checks"].as_array().unwrap().len(), 2);
        assert_eq!(fs::read(&backup).unwrap(), original);
    }
    let saved = fs::read(s.file()).unwrap();
    let text = terminal(&s, &["plan", "verify"], "no\n");
    assert!(text.contains("Resume check #2"), "{text}");
    assert_eq!(saved, fs::read(s.file()).unwrap());
    assert_eq!(fs::read(&backup).unwrap(), original);
}

#[test]
fn repeated_verification_keeps_known_service_counts_when_changes_are_unknown() {
    let s = State::new();
    let socket = local_socket(&s);
    track(&s);
    simulate_reboot(&s);
    terminal(&s, &["plan", "verify"], "yes\n");
    drop(socket);
    fs::remove_file(s.0.join("pikanix-executor.sock")).unwrap();
    let mut data = state(&s);
    observe(
        &mut data,
        1,
        CANDIDATE,
        CANDIDATE,
        json!([["demo.service", "exit-code"]]),
    );
    for (total, summary) in [
        (1, "Check #2 failed services: 1"),
        (3, "Check #2 failed services: 3 (2 names omitted)"),
    ] {
        data["tasks"][3]["progress"]["actions"][0]["execution"]["facts"]["v1"]["failed-services"]
            ["total"] = total.into();
        let saved = save(&s, &data);
        let text = terminal(&s, &["plan", "verify"], "");
        assert!(
            text.contains(summary) && text.contains("action show 4 inspect"),
            "{text}"
        );
        assert!(
            text.contains("Unknown") && !text.contains("Newly failed:"),
            "{text}"
        );
        assert_eq!(fs::read(s.file()).unwrap(), saved);
    }
}
