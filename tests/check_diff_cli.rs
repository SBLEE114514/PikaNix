mod common;
use common::State;
use serde_json::{Value, json};
use std::fs;

fn save(s: &State, data: &Value) -> Vec<u8> {
    let bytes = serde_json::to_vec(data).unwrap();
    fs::write(s.file(), &bytes).unwrap();
    bytes
}

fn legacy_progress() -> Value {
    let mut data: Value =
        serde_json::from_str(include_str!("fixtures/tasks-v5-diagnostic.json")).unwrap();
    data["tasks"][0]["progress"].take()
}

fn grouped(s: &State, sets: &[&[&str]]) -> Value {
    s.ok(common::CREATE);
    // Start with real v5 task metadata, including context and authority.
    s.ok(&[
        "policy",
        "set",
        "nix.build-probe",
        "--version",
        "1",
        "--decision",
        "deny",
    ]);
    let mut groups = Vec::new();
    for pins in sets {
        let mut args = vec!["plan", "create", "--read-only"];
        args.extend_from_slice(pins);
        let draft: Value = serde_json::from_str(&s.ok(&args)).unwrap();
        let mut steps = draft["steps"].clone();
        for step in steps.as_array_mut().unwrap() {
            step.as_object_mut().unwrap().remove("resource");
        }
        groups.push(json!({"id":groups.len()+1,"steps":steps}));
    }
    let mut data: Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    data["version"] = 6.into();
    data["checks"] = groups.into();
    data
}

fn groups(s: &State) -> Value {
    grouped(
        s,
        &[
            &["nixos.system-generations@1", "systemd.failed-services@1"],
            &["systemd.failed-services@1", "nixos.system-generations@1"],
        ],
    )
}

fn observe_task(task: &mut Value, progress: &Value, capability: &str, facts: Value) {
    let baseline = progress["actions"][0]["baseline"].as_str().unwrap();
    let reference = format!("pikanix:report:v1:{}/inspect | {baseline}", task["id"]);
    let mut saved = progress.clone();
    let action = &mut saved["actions"][0];
    action["capability"] = capability.into();
    action["execution"]["resource"] = task["scope"].clone();
    action["execution"]["facts"] = json!({"v1":facts});
    action["attempts"][0]["verification"]["evidence"] = reference.clone().into();
    action["attempts"][0]["receipt"]["evidence"] = "untrusted wording".into();
    saved["artifacts"][0]["reference"] = reference.into();
    task["progress"] = saved;
    task["status"] = "ReadyForAcceptance".into();
}

fn failed_services_facts(names: &[&str]) -> Value {
    json!({"failed-services":{
        "total": names.len(),
        "units": names.iter().map(|name| json!([name, "exit-code"])).collect::<Vec<_>>()
    }})
}

fn write_export(s: &State, file: &str, system: &str) -> String {
    let path = s.0.join(file);
    fs::write(
        &path,
        json!({
            "schema": 1, "system": system, "packages": [], "services": {},
            "boot": {"kernel": "/nix/store/22222222222222222222222222222222-kernel",
                     "initrd": null, "loader": "grub"}
        })
        .to_string(),
    )
    .unwrap();
    path.into_os_string().into_string().unwrap()
}

#[test]
fn offline_diff_rejects_invalid_pairs_without_printing_a_partial_comparison() {
    let s = State::new();
    let bytes = save(&s, &groups(&s));
    let output = s.ok(&["plan", "diff", "1", "2"]);
    assert!(
        output.contains("Check #1 -> Check #2")
            && output.contains("Unknown")
            && output.contains("task show 2"),
        "{output}"
    );
    for args in [
        &[][..],
        &["1"],
        &["1", "1"],
        &["1", "0"],
        &["2", "3"],
        &["3", "1"],
        &["1", "two"],
        &["1", "2", "3"],
    ] {
        let out = s.cli(&["plan", "diff"]).args(args).output().unwrap();
        assert!(
            !out.status.success() && out.stdout.is_empty() && !out.stderr.is_empty(),
            "{out:?}"
        );
    }
    assert_eq!(bytes, fs::read(s.file()).unwrap());
}

fn verified_groups(s: &State) -> Value {
    let mut data = groups(s);
    let progress = legacy_progress();
    let baseline = progress["actions"][0]["baseline"].as_str().unwrap();
    let generation = |number: u64| {
        json!({"generations":{
            "booted":baseline, "profile":baseline, "generation":number, "candidate":null
        }})
    };
    let services = |unit: &str| {
        json!({"failed-services":{
            "total":1, "units":[[unit, "exit-code"]]
        }})
    };
    for (task, facts) in data["tasks"].as_array_mut().unwrap()[1..].iter_mut().zip([
        generation(41),
        services("alpha.service"),
        services("bravo.service"),
        generation(43),
    ]) {
        let reference = format!("pikanix:report:v1:{}/inspect | {baseline}", task["id"]);
        let mut saved = progress.clone();
        let action = &mut saved["actions"][0];
        action["capability"] = match task["scope"].as_str().unwrap() {
            "nixos:system-generations" => "nixos.system-generations",
            "systemd:failed-services" => "systemd.failed-services",
            _ => unreachable!(),
        }
        .into();
        action["execution"]["resource"] = task["scope"].clone();
        action["execution"]["facts"] = json!({"v1":facts});
        action["attempts"][0]["verification"]["evidence"] = reference.clone().into();
        action["attempts"][0]["receipt"]["evidence"] = "untrusted wording".into();
        saved["artifacts"][0]["reference"] = reference.into();
        task["progress"] = saved;
        task["status"] = "ReadyForAcceptance".into();
    }
    data
}

#[test]
fn json_reports_are_versioned_local_summaries_with_no_raw_data() {
    let s = State::new();
    let request = ["plan", "report", "--last", "--json"];
    let empty = s.cli(&request).output().unwrap();
    assert!(!empty.status.success() && empty.stdout.is_empty());
    assert!(!s.file().parent().unwrap().exists());
    let mut data = verified_groups(&s);
    let failure = &mut data["tasks"][3]["progress"]["actions"][0];
    failure["execution"]["facts"]["v1"]["failed-services"]["total"] = 3.into();
    let bytes = save(&s, &data);
    let text = s.ok(&request);
    assert_eq!(text, s.ok(&["plan", "report", "--check", "2", "--json"]));
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({
            "kind":"saved_check", "schema":1, "check":2, "tracking":null,
            "progress":{"verified":2,"pending":0,"blocked":0,"closed_without_verification":0},
            "mixed_running_systems":false,
            "steps":[
                {"task":4, "capability":"systemd.failed-services","version":"1","progress":"verified",
                 "finding":{"kind":"failed_services","total":3,"unlisted":2}},
                {"task":5, "capability":"nixos.system-generations","version":"1","progress":"verified",
                 "finding":{"kind":"boot_targets","booted_matches_running":true,
                            "profile_matches_running":true,"candidate":null}}
            ]
        })
    );
    for args in [
        &["1", "--json"][..],
        &["--json", "--change", "1"],
        &["--json", "--last", "--from-store"],
        &["--json", "--check", "3"],
    ] {
        let out = s.cli(&["plan", "report"]).args(args).output().unwrap();
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{args:?} {out:?}"
        );
    }
    assert_eq!(bytes, fs::read(s.file()).unwrap());
    data["checks"][1]["steps"][0]["task"] = 999.into();
    let corrupt = save(&s, &data);
    let out = s.cli(&request).output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
    assert_eq!(corrupt, fs::read(s.file()).unwrap());
}

#[test]
fn group_findings_show_typed_observations_before_details_without_live_queries() {
    let s = State::new();
    let mut data = verified_groups(&s);
    let failed = &mut data["tasks"][3]["progress"]["actions"][0];
    failed["execution"]["facts"]["v1"]["failed-services"]["total"] = 3.into();
    let bytes = save(&s, &data);
    let report = s.ok(&["plan", "report", "--last"]);
    let status = s.ok(&["status"]);
    let (top, details) = report.split_once("Saved system checks").unwrap();
    for part in [
        "Saved findings for check #2",
        "Failed system services: 3 at first observation (2 unlisted)",
        "Booted matches running, profile matches running, candidate unknown",
        "Next boot unverified",
    ] {
        assert!(
            top.contains(part) && status.contains(part),
            "{report}\n{status}"
        );
    }
    for private in [
        "bravo.service",
        "/nix/store/",
        "untrusted wording",
        "Space available",
    ] {
        assert!(
            !top.contains(private) && !status.contains(private),
            "{report}\n{status}"
        );
    }
    assert!(details.contains("bravo.service") && details.contains("action show 4 inspect"));
    assert_eq!(bytes, fs::read(s.file()).unwrap());
}

fn space_group(s: &State) -> Value {
    let mut data = verified_groups(s);
    let space = &mut data["tasks"][4];
    space["scope"] = "nix:store-space".into();
    let action = &mut space["progress"]["actions"][0];
    action["capability"] = "nix.store-space".into();
    action["execution"]["resource"] = "nix:store-space".into();
    let facts = json!({"space":{
        "root":{"total":"101","available":"10"},
        "store":{"total":"100","available":"10"},
        "allocated":"500"
    }});
    action["execution"]["facts"]["v1"] = facts;
    data["checks"][1]["steps"][1]["capability"] = "nix.store-space".into();
    data
}

#[test]
fn group_findings_do_not_round_up_low_capacity_or_claim_cleanup_savings() {
    let s = State::new();
    let data = space_group(&s);
    let bytes = save(&s, &data);
    let text = s.ok(&["status"]);
    let summary: Value =
        serde_json::from_str(&s.ok(&["plan", "report", "--json", "--last"])).unwrap();
    assert_eq!(
        summary["steps"][1]["finding"],
        json!({"kind":"space","root_below_ten_percent":true,"store_below_ten_percent":false})
    );
    assert!(
        text.contains("Space available: / below 10%, /nix/store at least 10%"),
        "{text}"
    );
    assert!(
        !text.contains("500") && !text.contains("Booted ") && !text.contains("reclaim"),
        "{text}"
    );
    assert_eq!(bytes, fs::read(s.file()).unwrap());
}

#[test]
fn historical_baselines_must_name_system_outputs_to_support_comparisons() {
    let s = State::new();
    let original = verified_groups(&s);
    for invalid in [
        "old",
        "/nix/store/11111111111111111111111111111111-nixos-system-test.drv",
    ] {
        for i in [3, 4] {
            let mut data = original.clone();
            let progress = &mut data["tasks"][i]["progress"];
            let reference = format!("pikanix:report:v1:{}/inspect | {invalid}", i + 1);
            progress["actions"][0]["baseline"] = invalid.into();
            progress["actions"][0]["attempts"][0]["verification"]["evidence"] =
                reference.clone().into();
            progress["artifacts"][0]["reference"] = reference.into();
            let saved = save(&s, &data);
            let report = s.ok(&["plan", "report", "--last"]);
            let json: Value =
                serde_json::from_str(&s.ok(&["plan", "report", "--last", "--json"])).unwrap();
            assert_eq!(json["mixed_running_systems"], Value::Null);
            assert_eq!(json["progress"]["verified"], 2);
            assert_eq!(json["steps"][0]["finding"]["total"], 1);
            assert!(!report.contains("Different running systems"), "{report}");
            let diff = s.ok(&["plan", "diff", "--last"]);
            assert!(diff.contains("invalid running system path"), "{diff}");
            assert!(
                !diff.contains("observed different running systems"),
                "{diff}"
            );
            if i == 4 {
                assert!(json["steps"][1]["finding"]["booted_matches_running"].is_null());
                assert!(
                    !report.contains("differs from running")
                        && !report.contains("System versions differ"),
                    "{report}"
                );
            }
            assert_eq!(saved, fs::read(s.file()).unwrap());
        }
    }
}

#[test]
fn saved_findings_distinguish_mixed_systems_and_incomplete_targets() {
    let s = State::new();
    let mut data = verified_groups(&s);
    let later = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-nixos-system-later";
    let progress = &mut data["tasks"][4]["progress"];
    let action = &mut progress["actions"][0];
    action["baseline"] = later.into();
    let generation = &mut action["execution"]["facts"]["v1"]["generations"];
    generation["profile"] = Value::Null;
    generation["generation"] = Value::Null;
    let reference = format!("pikanix:report:v1:5/inspect | {later}");
    action["attempts"][0]["verification"]["evidence"] = reference.clone().into();
    progress["artifacts"][0]["reference"] = reference.into();
    let bytes = save(&s, &data);
    let status = s.ok(&["status"]);
    let summary: Value =
        serde_json::from_str(&s.ok(&["plan", "report", "--last", "--json"])).unwrap();
    assert_eq!(summary["mixed_running_systems"], true);
    assert_eq!(
        summary["steps"][1]["finding"]["profile_matches_running"],
        Value::Null
    );
    assert_eq!(
        summary["steps"][1]["finding"]["booted_matches_running"],
        false
    );
    for part in [
        "Different running systems across observations",
        "Booted differs from running, profile unknown, candidate unknown",
        "Failed system services: 1",
    ] {
        assert!(status.contains(part), "{status}");
    }
    assert_eq!(bytes, fs::read(s.file()).unwrap());
}

#[test]
fn last_pair_uses_creation_order_even_when_the_latest_check_is_incomplete() {
    let s = State::new();
    s.fails(&["plan", "diff", "--last"]);
    let data = verified_groups(&s);
    save(&s, &data);
    s.ok(&[
        "plan",
        "create",
        "--read-only",
        "nixos.system-generations@1",
    ]);
    let mut data: Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    data["checks"].as_array_mut().unwrap().push(json!({
        "id":3,"steps":[{"task":6,"capability":"nixos.system-generations","version":"1"}]
    }));
    let saved = save(&s, &data);
    let result = s.ok(&["plan", "diff", "--last"]);
    assert_eq!(result, s.ok(&["plan", "diff", "2", "3"]));
    assert!(
        result.contains("Check #2 -> Check #3") && result.contains("Unknown"),
        "{result}"
    );
    s.fails(&["plan", "diff", "1", "2", "--last"]);
    s.fails(&["plan", "diff", "--last", "1"]);
    assert_eq!(saved, fs::read(s.file()).unwrap());
    data["checks"].as_array_mut().unwrap().truncate(1);
    save(&s, &data);
    s.fails(&["plan", "diff", "--last"]);
}

#[test]
fn previous_uses_creation_order_and_exact_steps() {
    let s = State::new();
    let mut data = grouped(
        &s,
        &[
            &["systemd.failed-services@1"],
            &["nixos.system-generations@1", "systemd.failed-services@1"],
            &["systemd.failed-services@1"],
            &["nix.store-space@1"],
            &["systemd.failed-services@1"],
        ],
    );
    let progress = legacy_progress();
    let baseline = progress["actions"][0]["baseline"]
        .as_str()
        .unwrap()
        .to_string();
    let steps: Vec<(usize, u64, String)> = data["checks"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .flat_map(|(index, group)| {
            group["steps"].as_array().unwrap().iter().map(move |step| {
                (
                    index,
                    step["task"].as_u64().unwrap(),
                    step["capability"].as_str().unwrap().to_string(),
                )
            })
        })
        .collect();
    for (group, id, capability) in steps {
        if group == 2 {
            // Check #3 stays unverified.
            continue;
        }
        let facts = match capability.as_str() {
            "nixos.system-generations" => json!({"generations":{
                "booted": baseline.clone(), "profile": baseline.clone(),
                "generation": 42, "candidate": null
            }}),
            "systemd.failed-services" => {
                let names: &[&str] = match group {
                    0 => &["alpha.service"],
                    1 => &["bravo.service"],
                    _ => &["alpha.service", "charlie.service"],
                };
                failed_services_facts(names)
            }
            "nix.store-space" => json!({"space":{
                "root": {"total": "101", "available": "10"},
                "store": {"total": "100", "available": "10"},
                "allocated": "500"
            }}),
            other => panic!("unexpected capability {other}"),
        };
        let task = &mut data["tasks"][id as usize - 1];
        observe_task(task, &progress, &capability, facts);
    }
    let saved = save(&s, &data);
    let previous = s.ok(&["plan", "diff", "--previous"]);
    assert_eq!(previous, s.ok(&["plan", "diff", "3", "5"]));
    assert!(previous.contains("Check #3 -> Check #5"), "{previous}");
    assert!(previous.contains("Unknown"), "{previous}");
    // The newest matching check (#3) is unverified. Never backfill its missing
    // evidence from the earlier matching check (#1).
    assert!(
        !previous.contains("Newly failed") && !previous.contains("charlie.service"),
        "{previous}"
    );
    assert_eq!(
        s.ok(&["plan", "diff", "--previous", "3"]),
        s.ok(&["plan", "diff", "1", "3"])
    );
    assert_eq!(
        s.ok(&["plan", "diff", "--last"]),
        s.ok(&["plan", "diff", "4", "5"])
    );
    assert_eq!(saved, fs::read(s.file()).unwrap());
}

#[test]
fn previous_requires_the_same_step_order_and_keeps_paused_or_cancelled_groups() {
    let s = State::new();
    let original = groups(&s);
    let bytes = save(&s, &original);
    // Check #2 reverses the capabilities of check #1.
    let out = s.cli(&["plan", "diff", "--previous"]).output().unwrap();
    assert!(
        !out.status.success() && out.stdout.is_empty() && !out.stderr.is_empty(),
        "{out:?}"
    );
    assert_eq!(bytes, fs::read(s.file()).unwrap());

    // Check #3 uses the same order as check #2, so it can match it.
    let draft: Value = serde_json::from_str(&s.ok(&[
        "plan",
        "create",
        "--read-only",
        "systemd.failed-services@1",
        "nixos.system-generations@1",
    ]))
    .unwrap();
    let mut steps = draft["steps"].clone();
    for step in steps.as_array_mut().unwrap() {
        step.as_object_mut().unwrap().remove("resource");
    }
    let mut data: Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    data["checks"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":3,"steps":steps}));
    save(&s, &data);
    let previous = s.ok(&["plan", "diff", "--previous"]);
    assert_eq!(previous, s.ok(&["plan", "diff", "2", "3"]));
    assert!(previous.contains("Check #2 -> Check #3"), "{previous}");

    let matched: Vec<u64> = data["checks"][1]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["task"].as_u64().unwrap())
        .collect();
    for id in &matched {
        s.ok(&["task", "revoke", &id.to_string(), "--after", "0"]);
    }
    assert_eq!(
        s.ok(&["plan", "diff", "--previous"]),
        s.ok(&["plan", "diff", "2", "3"])
    );
    for id in &matched {
        s.ok(&["task", "cancel", &id.to_string()]);
    }
    assert_eq!(
        s.ok(&["plan", "diff", "--previous"]),
        s.ok(&["plan", "diff", "2", "3"])
    );
}

#[test]
fn previous_accepts_the_same_additional_inputs_as_an_explicit_pair() {
    let s = State::new();
    let data = verified_groups(&s);
    save(&s, &data);
    let draft: Value = serde_json::from_str(&s.ok(&[
        "plan",
        "create",
        "--read-only",
        "systemd.failed-services@1",
        "nixos.system-generations@1",
    ]))
    .unwrap();
    let mut steps = draft["steps"].clone();
    for step in steps.as_array_mut().unwrap() {
        step.as_object_mut().unwrap().remove("resource");
    }
    let mut data: Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    data["checks"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":3,"steps":steps}));
    let progress = legacy_progress();
    let baseline = progress["actions"][0]["baseline"]
        .as_str()
        .unwrap()
        .to_string();
    let generation_task = data["checks"][2]["steps"][1]["task"].as_u64().unwrap();
    observe_task(
        &mut data["tasks"][generation_task as usize - 1],
        &progress,
        "nixos.system-generations",
        json!({"generations":{
            "booted": baseline.clone(), "profile": baseline.clone(),
            "generation": 44, "candidate": null
        }}),
    );
    let failed_task = data["checks"][2]["steps"][0]["task"].as_u64().unwrap();
    observe_task(
        &mut data["tasks"][failed_task as usize - 1],
        &progress,
        "systemd.failed-services",
        failed_services_facts(&["delta.service"]),
    );
    save(&s, &data);

    let previous = s.ok(&["plan", "diff", "--previous"]);
    assert_eq!(previous, s.ok(&["plan", "diff", "2", "3"]));
    let left = write_export(&s, "left.json", &baseline);
    let right = write_export(&s, "right.json", &baseline);
    assert_eq!(
        s.ok(&["plan", "diff", "--previous", "--config", &left, &right]),
        s.ok(&["plan", "diff", "2", "3", "--config", &left, &right])
    );
    let candidate = "/nix/store/33333333333333333333333333333333-nixos-system-next";
    let candidate_file = s.0.join("candidate.json");
    fs::write(
        &candidate_file,
        json!({(candidate):{"narSize":123,"references":[]}}).to_string(),
    )
    .unwrap();
    let candidate_file = candidate_file.to_str().unwrap();
    let with_candidate = s.ok(&["plan", "diff", "--previous", "--candidate", candidate_file]);
    assert_eq!(
        with_candidate,
        s.ok(&["plan", "diff", "2", "3", "--candidate", candidate_file])
    );
    assert!(
        with_candidate.contains("Check #3 against candidate"),
        "{with_candidate}"
    );
    let via_previous = s
        .cli(&["plan", "diff", "--previous", "--from-store"])
        .output()
        .unwrap();
    let explicit = s
        .cli(&["plan", "diff", "2", "3", "--from-store"])
        .output()
        .unwrap();
    assert_eq!(via_previous.status.code(), explicit.status.code());
    assert_eq!(via_previous.stdout, explicit.stdout);
}

#[test]
fn previous_rejects_invalid_selection_before_output() {
    let s = State::new();
    let data = verified_groups(&s);
    let saved = save(&s, &data);
    for args in [
        &["--previous", "--last"][..],
        &["--previous", "2", "--last"],
        &["--previous", "2", "3"],
        &["--previous", "1", "2"],
    ] {
        let out = s.cli(&["plan", "diff"]).args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?} {out:?}");
        assert!(
            out.stdout.is_empty() && !out.stderr.is_empty(),
            "{args:?} {out:?}"
        );
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains("unexpected argument"),
            "{args:?} {out:?}"
        );
    }
    for args in [
        &["--previous", "0"][..],
        &["--previous", "3"],
        &["--previous", "1"],
        &["--previous", "99"],
    ] {
        let out = s.cli(&["plan", "diff"]).args(args).output().unwrap();
        assert!(
            !out.status.success() && out.stdout.is_empty() && !out.stderr.is_empty(),
            "{args:?} {out:?}"
        );
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains("unexpected argument"),
            "{args:?} {out:?}"
        );
    }
    assert_eq!(saved, fs::read(s.file()).unwrap());

    // A single group has no earlier comparison.
    let mut single = data.clone();
    single["checks"].as_array_mut().unwrap().truncate(1);
    let single_bytes = save(&s, &single);
    let out = s.cli(&["plan", "diff", "--previous"]).output().unwrap();
    assert!(
        !out.status.success() && out.stdout.is_empty() && !out.stderr.is_empty(),
        "{out:?}"
    );
    assert_eq!(single_bytes, fs::read(s.file()).unwrap());

    // A corrupt capability version blocks the selection before any report is written.
    let mut corrupt = data.clone();
    corrupt["checks"][0]["steps"][0]["version"] = "unsupported".into();
    let corrupt_bytes = save(&s, &corrupt);
    let out = s
        .cli(&["plan", "diff", "--previous", "2"])
        .output()
        .unwrap();
    assert!(
        !out.status.success() && out.stdout.is_empty() && !out.stderr.is_empty(),
        "{out:?}"
    );
    assert_eq!(corrupt_bytes, fs::read(s.file()).unwrap());
}

#[test]
fn saved_observations_survive_cancellation_pause_and_subsequent_manual_work() {
    let s = State::new();
    save(&s, &verified_groups(&s));
    s.ok(&["task", "cancel", "2"]);
    s.ok(&["task", "revoke", "3", "--after", "0"]);
    s.ok(&[
        "action",
        "begin",
        "4",
        "manual",
        "--capability",
        "followup",
        "--capability-version",
        "1",
        "--baseline",
        "local",
    ]);
    let bytes = fs::read(s.file()).unwrap();
    let history = s.ok(&["plan", "history"]);
    assert_eq!(history.matches("2/2 verified").count(), 2, "{history}");
    assert!(history.contains("Paused") && history.contains("Cancelled"));
    let diff = s.ok(&["plan", "diff", "--last"]);
    for expected in [
        "41 -> 43",
        "Newly failed: bravo.service",
        "action show 4 inspect",
    ] {
        assert!(diff.contains(expected), "{diff}");
    }
    assert!(!diff.contains("manual"));
    assert_eq!(fs::read(s.file()).unwrap(), bytes);
}

#[test]
fn comparison_aligns_capabilities_in_the_requested_direction_and_links_both_records() {
    let s = State::new();
    let bytes = save(&s, &verified_groups(&s));
    let before = s.ok(&["plan", "report", "--check", "1"]);
    assert!(before.contains("alpha.service"), "{before}");
    let diff = s.ok(&["plan", "diff", "1", "2"]);
    for text in [
        "41 -> 43",
        "Newly failed: bravo.service",
        "No longer listed as failed: alpha.service",
        "action show 2 inspect",
        "action show 5 inspect",
    ] {
        assert!(diff.contains(text), "{diff}");
    }
    assert!(!diff.contains("untrusted wording"));
    let reverse = s.ok(&["plan", "diff", "2", "1"]);
    assert!(
        reverse.contains("Check #2 -> Check #1")
            && reverse.contains("43 -> 41")
            && reverse.contains("Newly failed: alpha.service"),
        "{reverse}"
    );
    assert_eq!(bytes, fs::read(s.file()).unwrap());
}

#[test]
fn old_text_and_partial_failure_lists_never_imply_changes_or_recovery() {
    let s = State::new();
    let mut data = verified_groups(&s);
    data["tasks"][1]["progress"] = legacy_progress();
    let action = &mut data["tasks"][2]["progress"]["actions"][0];
    action["execution"]["facts"]["v1"]["failed-services"]["total"] = 2.into();
    let bytes = save(&s, &data);
    let diff = s.ok(&["plan", "diff", "1", "2"]);
    assert!(diff.matches("Unknown").count() >= 2, "{diff}");
    for text in [
        "generation 42",
        "42 -> 43",
        "alpha.service",
        "bravo.service",
    ] {
        assert!(!diff.contains(text), "{diff}");
    }
    assert_eq!(bytes, fs::read(s.file()).unwrap());
    data["checks"][1]["steps"][0]["version"] = "unsupported".into();
    let invalid = save(&s, &data);
    s.fails(&["plan", "diff", "1", "2"]);
    assert_eq!(invalid, fs::read(s.file()).unwrap());
}

#[test]
fn a_capability_absent_from_one_group_stays_unknown_even_with_other_saved_results() {
    let s = State::new();
    let mut data = verified_groups(&s);
    // Leave the other verified tasks in storage, outside these two groups.
    for group in data["checks"].as_array_mut().unwrap() {
        group["steps"].as_array_mut().unwrap().pop();
    }
    let bytes = save(&s, &data);
    let diff = s.ok(&["plan", "diff", "1", "2"]);
    assert!(
        diff.contains("nixos.system-generations@1")
            && diff.contains("systemd.failed-services@1")
            && diff.matches("Unknown").count() >= 2
            && !diff.contains("41 -> 43")
            && !diff.contains("Newly failed"),
        "{diff}"
    );
    assert_eq!(bytes, fs::read(s.file()).unwrap());
}

#[test]
fn candidate_uses_only_second_groups_verified_generation_and_separates_boot_from_runtime() {
    let s = State::new();
    let mut data = verified_groups(&s);
    let path = s.0.join("candidate.json");
    let candidate = "/nix/store/33333333333333333333333333333333-nixos-system-next";
    fs::write(
        &path,
        json!({(candidate):{"narSize":123,"references":[]}}).to_string(),
    )
    .unwrap();
    let args = [
        "plan",
        "diff",
        "1",
        "2",
        "--candidate",
        path.to_str().unwrap(),
    ];
    let facts =
        &mut data["tasks"][4]["progress"]["actions"][0]["execution"]["facts"]["v1"]["generations"];
    facts["booted"] = candidate.into();
    facts["profile"] = Value::Null;
    facts["generation"] = Value::Null;
    facts["candidate"] = json!(["one-shot", candidate]);
    let saved = save(&s, &data);
    let local = s.ok(&["plan", "report", "--last", "--json"]);
    let summary: Value = serde_json::from_str(&local).unwrap();
    assert_eq!(
        summary["steps"][1]["finding"]["candidate"],
        json!({"source":"efi_one_shot","matches_running":false})
    );
    assert!(!local.contains(candidate));
    let text = s.ok(&args);
    for expected in [
        candidate,
        "Unverified",
        "Check #2 against candidate",
        "Booted: match",
        "Running: different",
        "System profile: Unknown",
        "Boot entry: match",
        "Next boot: unknown",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    assert_eq!(saved, fs::read(s.file()).unwrap());
    let reverse = s.ok(&["plan", "diff", "2", "1", "--candidate", args[5]]);
    assert!(
        reverse.contains("Booted: different") && !reverse.contains("Booted: match"),
        "{reverse}"
    );
    data["tasks"][4]["progress"] = legacy_progress();
    save(&s, &data);
    let legacy = s.ok(&args);
    assert!(
        legacy.contains("Check #2 against candidate: Unknown") && !legacy.contains("Booted: match"),
        "{legacy}"
    );
    fs::write(path.as_path(), "{}").unwrap();
    let bad = s.cli(&args).output().unwrap();
    assert!(!bad.status.success() && bad.stdout.is_empty());
}

fn status_header(s: &State) -> String {
    s.ok(&["status"])
        .lines()
        .take(3)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn status_counts_nothing_before_the_first_saved_check() {
    let s = State::new();
    let empty = "Steps with issues: 0\nSteps without issues: 0\nSteps with unknowns: 0";
    assert_eq!(status_header(&s), empty);
    assert!(!s.file().parent().unwrap().exists());
    s.ok(common::CREATE);
    assert_eq!(status_header(&s), empty);
}

#[test]
fn status_counts_only_the_latest_check_and_distinguishes_verification_from_health() {
    let s = State::new();
    let mut data = verified_groups(&s);
    // Both verified, but a service failed and the boot candidate is absent.
    save(&s, &data);
    assert_eq!(
        status_header(&s),
        "Steps with issues: 1\nSteps without issues: 0\nSteps with unknowns: 1"
    );
    let progress = legacy_progress();
    observe_task(
        &mut data["tasks"][3],
        &progress,
        "systemd.failed-services",
        failed_services_facts(&[]),
    );
    let action = &mut data["tasks"][4]["progress"]["actions"][0];
    action["execution"]["facts"]["v1"]["generations"]["candidate"] =
        json!(["one-shot", action["baseline"]]);
    let bytes = save(&s, &data);
    let clear = "Steps with issues: 0\nSteps without issues: 2\nSteps with unknowns: 0";
    assert_eq!(status_header(&s), clear);
    assert!(s.ok(&["status", "--all"]).starts_with(clear));
    assert_eq!(fs::read(s.file()).unwrap(), bytes);
}

#[test]
fn status_preserves_gaps_alongside_known_issues_and_skipped_steps() {
    let s = State::new();
    let mut data = grouped(
        &s,
        &[&[
            "nix.store-space@1",
            "nixos.system-generations@1",
            "systemd.failed-services@1",
            "nixos.current-system@1",
        ]],
    );
    let progress = legacy_progress();
    observe_task(
        &mut data["tasks"][1],
        &progress,
        "nix.store-space",
        json!({"space":{"root":{"total":"101","available":"10"},"store":null,"allocated":null}}),
    );
    data["tasks"][2]["progress"] = progress.clone();
    data["tasks"][2]["status"] = "ReadyForAcceptance".into();
    observe_task(
        &mut data["tasks"][3],
        &progress,
        "systemd.failed-services",
        failed_services_facts(&[]),
    );
    let bytes = save(&s, &data);
    assert_eq!(
        status_header(&s),
        "Steps with issues: 1\nSteps without issues: 1\nSteps with unknowns: 3"
    );
    assert_eq!(fs::read(s.file()).unwrap(), bytes);
}

#[test]
fn failed_service_details_are_versioned_local_and_preserved_on_edit() {
    let s = State::new();
    let mut data = verified_groups(&s);
    data["version"] = 10.into();
    data["declarations"] = json!([]);
    let bytes = save(&s, &data);
    let action = ["action", "show", "4", "inspect"];
    let report = ["plan", "report", "--last", "--json"];
    let public = s.ok(&report);
    let diff = s.ok(&["plan", "diff", "1", "2"]);
    assert!(
        s.ok(&action)
            .contains("bravo.service: exit-code NRestarts=unknown ExecMainExitTimestamp=unknown")
    );
    assert_eq!(bytes, fs::read(s.file()).unwrap());

    let unit = json!({"unit":"bravo.service","result":"exit-code","n_restarts":0,
                      "exec_main_exit_unix_s":1700000001});
    data["tasks"][3]["progress"]["actions"][0]["execution"]["facts"] =
        json!({"v2":{"failed-services":{"total":1,"units":[unit]}}});
    let forged = save(&s, &data);
    s.fails(&action);
    s.fails(common::CREATE);
    assert_eq!(forged, fs::read(s.file()).unwrap());
    data["version"] = 11.into();
    save(&s, &data);
    let detail = "bravo.service: exit-code NRestarts=0 ExecMainExitTimestamp=@1700000001";
    assert!(s.ok(&action).contains(detail));
    assert!(s.ok(&["plan", "report", "--last"]).contains(detail));
    assert_eq!(public, s.ok(&report));
    assert_eq!(diff, s.ok(&["plan", "diff", "1", "2"]));
    s.ok(common::CREATE);
    let saved: Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    assert_eq!(saved["version"], 11);
    assert_eq!(saved["tasks"][3], data["tasks"][3]);
    assert_eq!(saved["tasks"][2], data["tasks"][2]);

    let path = "/tasks/3/progress/actions/0/execution/facts/v2/failed-services/units/0";
    let mut duplicate = data.clone();
    duplicate["tasks"][3]["progress"]["actions"][0]["execution"]["facts"]["v2"]["failed-services"] =
        json!({"total":2,"units":[unit,unit]});
    duplicate.pointer_mut(path).unwrap()["n_restarts"] = 1.into();
    save(&s, &duplicate);
    s.fails(&report);
    s.fails(common::CREATE);

    data.pointer_mut(path).unwrap()["exec_main_exit_unix_s"] = Value::Null;
    save(&s, &data);
    assert!(
        s.ok(&action)
            .contains("NRestarts=0 ExecMainExitTimestamp=unknown")
    );
    for (key, bad) in [
        ("result", json!("active")),
        ("extra", json!(42)),
        ("n_restarts", json!("0")),
        ("n_restarts", Value::Null),
        ("exec_main_exit_unix_s", json!(0)),
        ("n_restarts", json!(-1)),
    ] {
        let mut changed = data.clone();
        changed.pointer_mut(path).unwrap()[key] = bad;
        let corrupt = save(&s, &changed);
        s.fails(&action);
        s.fails(common::CREATE);
        assert_eq!(corrupt, fs::read(s.file()).unwrap());
    }
}

#[test]
fn interrupted_service_upgrade_reuses_only_a_matching_v10_backup() {
    interrupted_diagnostic_upgrade(10);
}

#[test]
fn interrupted_root_count_upgrade_reuses_only_a_matching_v11_backup() {
    interrupted_diagnostic_upgrade(11);
}

#[test]
fn interrupted_origin_upgrade_reuses_only_a_matching_v12_backup() {
    interrupted_diagnostic_upgrade(12);
}

fn interrupted_diagnostic_upgrade(version: u32) {
    let s = State::new();
    let mut data = verified_groups(&s);
    data["version"] = version.into();
    data["declarations"] = json!([]);
    let bytes = save(&s, &data);
    let backup = s
        .file()
        .with_file_name(format!("tasks.v{version}.json.bak"));
    fs::copy(s.file(), &backup).unwrap();
    fs::write(&backup, b"changed").unwrap();
    s.fails(common::CREATE);
    assert_eq!(bytes, fs::read(s.file()).unwrap());
    assert_eq!(b"changed", fs::read(&backup).unwrap().as_slice());
    fs::write(&backup, &bytes).unwrap();
    s.ok(common::CREATE);
    let upgraded: Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
    assert_eq!(upgraded["version"], version + 1);
    assert_eq!(upgraded["tasks"].as_array().unwrap().len(), 6);
    assert_eq!(bytes, fs::read(&backup).unwrap());
    fs::remove_file(s.file()).unwrap();
    s.fails(common::CREATE);
    assert!(!s.file().exists());
}

#[test]
fn gc_roots_keep_unknown_distinct_from_zero_and_stay_out_of_json() {
    let s = State::new();
    let mut data = space_group(&s);
    let legacy = save(&s, &data);
    let show = ["action", "show", "5", "inspect"];
    let report = ["plan", "report", "--last", "--json"];
    let public = s.ok(&report);
    assert!(
        s.ok(&show)
            .contains("gc_roots=unknown | reclaimable=unknown")
    );
    assert_eq!(fs::read(s.file()).unwrap(), legacy);

    let facts = &mut data["tasks"][4]["progress"]["actions"][0]["execution"]["facts"];
    *facts = serde_json::from_str(include_str!("fixtures/space-v2.json")).unwrap();
    let path = "/tasks/4/progress/actions/0/execution/facts/v2/space/gc_roots";
    data["declarations"] = json!([]);
    for version in [10, 11] {
        data["version"] = version.into();
        let forged = save(&s, &data);
        s.fails(&show);
        s.fails(common::CREATE);
        assert_eq!(fs::read(s.file()).unwrap(), forged);
    }
    data["version"] = 12.into();
    for count in [0, 3] {
        *data.pointer_mut(path).unwrap() = count.into();
        save(&s, &data);
        let detail = format!("estimate=500 B | gc_roots={count} | reclaimable=unknown");
        assert!(s.ok(&show).contains(&detail));
        assert!(s.ok(&["plan", "report", "--last"]).contains(&detail));
        assert_eq!(public, s.ok(&report));
        s.ok(common::CREATE);
        let saved: Value = serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap();
        assert_eq!(saved["version"], 12);
        assert_eq!(saved["tasks"][4], data["tasks"][4]);
    }
    for bad in [Value::Null, json!("1"), json!(-1), json!(4097)] {
        *data.pointer_mut(path).unwrap() = bad;
        let malformed = save(&s, &data);
        s.fails(&show);
        s.fails(common::CREATE);
        assert_eq!(fs::read(s.file()).unwrap(), malformed);
    }
}
