mod common;
use common::State;
use serde_json::{Value, json};
use std::fs;

const SYSTEM: &str = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-nixos-system-";

fn history(cap: &str, from: Value, to: Value) -> Value {
    let owner = rustix::process::geteuid().as_raw();
    let mut data: Value =
        serde_json::from_str(include_str!("fixtures/tasks-v5-diagnostic.json")).unwrap();
    data["policy"]["owner"] = owner.into();
    let template = data["tasks"][0].clone();
    data["tasks"] = json!([null, null]);
    let resource = cap.replacen('.', ":", 1);
    for (i, facts) in [from, to].into_iter().enumerate() {
        let id = i + 1;
        let baseline = format!("{SYSTEM}{id}");
        let mut t = template.clone();
        t["id"] = id.into();
        t["owner"] = owner.into();
        t["scope"] = resource.clone().into();
        t["authority"]["approval"] = Value::Null;
        let a = &mut t["progress"]["actions"][0];
        a["baseline"] = baseline.clone().into();
        a["capability"] = cap.into();
        a["execution"]["resource"] = resource.clone().into();
        let reference = if facts.is_null() {
            baseline
        } else {
            a["execution"]["facts"] = json!({"v1":facts});
            format!("pikanix:report:v1:{id}/inspect | {baseline}")
        };
        a["attempts"][0]["verification"]["evidence"] = reference.clone().into();
        t["progress"]["artifacts"][0]["reference"] = reference.into();
        data["tasks"][i] = t;
    }
    data
}
fn save(s: &State, data: &Value) {
    if !s.file().exists() {
        s.ok(common::CREATE);
    }
    fs::write(s.file(), serde_json::to_vec(data).unwrap()).unwrap();
    s.ok(&["task", "list"]);
}
fn compare(s: &State) -> String {
    let before = fs::read(s.file()).unwrap();
    let report = s.ok(&["action", "compare", "1", "2"]);
    assert_eq!(before, fs::read(s.file()).unwrap());
    report
}
fn services(total: usize, units: Value) -> Value {
    json!({"failed-services":{"total":total,"units":units}})
}

#[test]
fn compares_initial_failure_lists_with_later_detail_kept_separate() {
    let s = State::new();
    let data = history(
        "systemd.failed-services",
        services(
            2,
            json!([["old.service", "timeout"], ["same.service", "signal"]]),
        ),
        services(
            2,
            json!([["new.service", "active"], ["same.service", "exit-code"]]),
        ),
    );
    save(&s, &data);
    let report = compare(&s);
    for part in [
        "New failure: new.service",
        "now active",
        "No longer listed: old.service",
        "Listed in both: same.service",
        "signal -> exit-code",
        "Running system: changed",
        "pikanix action show 1 inspect",
        "pikanix action show 2 inspect",
    ] {
        assert!(report.contains(part), "{report}");
    }
    let reverse = s.ok(&["action", "compare", "2", "1"]);
    assert!(reverse.contains("New failure: old.service"));
}

#[test]
fn missing_names_cannot_prove_a_failure_is_new_or_gone() {
    let s = State::new();
    for (left, right) in [(2, 2), (2, 1), (1, 2)] {
        let data = history(
            "systemd.failed-services",
            services(left, json!([["old.service", "unknown"]])),
            services(right, json!([["new.service", "timeout"]])),
        );
        save(&s, &data);
        let report = compare(&s);
        assert!(report.contains("incomplete"), "{report}");
        assert_eq!(report.contains("New failure: new.service"), left == 1);
        assert_eq!(report.contains("No longer listed: old.service"), right == 1);
        assert_eq!(report.contains("Unknown before: new.service"), left != 1);
        assert_eq!(report.contains("Unknown after: old.service"), right != 1);
    }
}

#[test]
fn separates_booted_running_and_candidate_and_preserves_unknown_fields() {
    let s = State::new();
    let facts = |booted: Value, source: &str| {
        json!({"generations":{
            "booted":booted,"profile":format!("{SYSTEM}2"),"generation":42,"candidate":[source,format!("{SYSTEM}2")]
        }})
    };
    let data = history(
        "nixos.system-generations",
        facts(Value::Null, "default"),
        facts(json!(format!("{SYSTEM}2")), "one-shot"),
    );
    save(&s, &data);
    let report = compare(&s);
    for part in [
        "Running system: changed",
        "Booted system: unknown",
        "System profile: unchanged",
        "Boot candidate: changed",
        "Next boot: unknown",
    ] {
        assert!(report.contains(part), "{report}");
    }
}

#[test]
fn compares_space_without_assuming_same_filesystem_or_reclaimable_bytes() {
    let s = State::new();
    let disk = |available: &str| json!({"space":{"root":{"total":"100","available":available},"store":null,"allocated":null}});
    save(&s, &history("nix.store-space", disk("10"), disk("9")));
    let report = compare(&s);
    assert!(
        report.contains("10 B -> 9 B") && report.contains("low-space=no -> yes"),
        "{report}"
    );
    assert!(
        report.contains("/nix/store available: unknown") && report.contains("reclaimable=unknown")
    );
}

#[test]
fn only_distinct_verified_managed_observations_of_the_same_capability_are_compared() {
    let s = State::new();
    let data = history("nixos.current-system", Value::Null, Value::Null);
    save(&s, &data);
    assert!(compare(&s).contains("Running system: changed"));
    let mut mixed = history(
        "systemd.failed-services",
        services(0, json!([])),
        services(0, json!([])),
    );
    mixed["tasks"][0] = data["tasks"][0].clone();
    save(&s, &mixed);
    s.ok(&["plan", "create", "--read-only", "nixos.current-system@1"]);
    for (a, b) in [("1", "1"), ("1", "2"), ("1", "3"), ("1", "99")] {
        let out = s.cli(&["action", "compare", a, b]).output().unwrap();
        assert!(!out.status.success() && out.stdout.is_empty());
    }
}

#[test]
fn reject_ambiguous_actions_and_legacy_prose_without_falling_back() {
    let s = State::new();
    let mut data = history("nixos.current-system", Value::Null, Value::Null);
    let progress = &mut data["tasks"][0]["progress"];
    let mut action = progress["actions"][0].clone();
    action["id"] = "other".into();
    progress["actions"].as_array_mut().unwrap().push(action);
    let mut artifact = progress["artifacts"][0].clone();
    artifact["id"] = "result.other".into();
    artifact["action"] = "other".into();
    progress["artifacts"].as_array_mut().unwrap().push(artifact);
    save(&s, &data);
    s.fails(&["action", "compare", "1", "2"]);
    let output = s.ok(&["action", "compare", "1", "2", "--before-action", "other"]);
    assert!(output.contains("pikanix action show 1 other"));
    s.fails(&["action", "compare", "1", "2", "--before-action", "missing"]);
    let legacy: Value =
        serde_json::from_str(include_str!("fixtures/tasks-v5-diagnostic.json")).unwrap();
    let mut typed = history(
        "nixos.system-generations",
        json!({}),
        json!({"generations":{"booted":null,"profile":null,"generation":null,"candidate":null}}),
    );
    typed["tasks"][0]["progress"] = legacy["tasks"][0]["progress"].clone();
    save(&s, &typed);
    let out = s.cli(&["action", "compare", "1", "2"]).output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("legacy"));
}

#[test]
fn a_verified_owner_note_is_not_a_system_observation() {
    let s = State::new();
    save(
        &s,
        &history("nixos.current-system", Value::Null, Value::Null),
    );
    s.ok(&["plan", "create", "--read-only", "nixos.current-system@1"]);
    s.ok(&[
        "action",
        "begin",
        "3",
        "note",
        "--capability",
        "nixos.current-system",
        "--capability-version",
        "1",
        "--baseline",
        "example",
    ]);
    for kind in ["receipt", "verify"] {
        s.ok(&[
            "action",
            kind,
            "3",
            "note",
            "--attempt",
            "1",
            "--outcome",
            "succeeded",
            "--evidence",
            "example",
        ]);
    }
    let before = fs::read(s.file()).unwrap();
    s.fails(&["action", "compare", "1", "3", "--after-action", "note"]);
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn an_ambiguous_service_list_is_not_counted_as_complete() {
    let s = State::new();
    let data = history(
        "systemd.failed-services",
        services(
            2,
            json!([["same.service", "unknown"], ["same.service", "exit-code"]]),
        ),
        services(0, json!([])),
    );
    save(&s, &data);
    s.fails(&["action", "compare", "1", "2"]);
}

#[test]
fn seven_manual_steps_collapse_to_three() {
    // The VM runs both routes under the default ask policy. Here replay the
    // offline reads after the single interactive check, with two distinct
    // baselines so a stale result cannot satisfy the comparison.
    let s = State::new();
    let mut data = history("nixos.current-system", Value::Null, Value::Null);
    data["version"] = 6.into();
    data["checks"] = json!([
        {"id": 1, "steps": [{"task": 1, "capability": "nixos.current-system", "version": "1"}]},
        {"id": 2, "steps": [{"task": 2, "capability": "nixos.current-system", "version": "1"}]}
    ]);
    save(&s, &data);
    let original = s.ok(&["action", "show", "2", "inspect"]);
    let evidence = original
        .lines()
        .find_map(|line| line.strip_prefix("  Verification: Succeeded  Evidence: "))
        .unwrap();
    assert_eq!(evidence, format!("{SYSTEM}2"));

    let before = fs::read(s.file()).unwrap();
    let follow_up = [&["status"][..], &["plan", "report", "--last"]];
    let total_calls = 1 + follow_up.len();
    assert!(total_calls <= 3);
    let [status, report] = follow_up.map(|args| s.ok(args));
    assert!(status.contains("Running system path verified."), "{status}");
    assert_eq!(
        report
            .lines()
            .filter_map(|line| line.strip_prefix("Result: "))
            .collect::<Vec<_>>(),
        [evidence]
    );
    assert_eq!(fs::read(s.file()).unwrap(), before);

    // The baseline alone is not a result, even if the earlier check succeeded.
    let t = &mut data["tasks"][1];
    t["status"] = "NeedsReview".into();
    t["executor"] = t["progress"]["actions"][0]["execution"]["started"]["instance"].clone();
    t["progress"]["artifacts"] = json!([]);
    let action = &mut t["progress"]["actions"][0];
    action["execution"]["checked"] = Value::Null;
    action["attempts"][0]["receipt"] = Value::Null;
    action["attempts"][0]["verification"] = Value::Null;
    save(&s, &data);
    let report = s.ok(follow_up[1]);
    assert!(
        report.contains("Unknown") && !report.contains("Result:"),
        "{report}"
    );
}
