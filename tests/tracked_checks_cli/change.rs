use super::*;

const REPORT: &[&str] = &["plan", "report", "--change", "1"];
const PREVIEW: &[&str] = &["plan", "preview", "--from-store", "--change", "1"];
const JSON: &[&str] = &["plan", "report", "--change", "1", "--json"];

fn change_json(s: &State) -> Vec<Value> {
    let text = s.ok(JSON);
    assert_eq!(text.lines().count(), 1);
    let before = state(s);
    for secret in [
        "/nix/store",
        ".service",
        "ignore this receipt",
        "pikanix:",
        "inspect",
        "Check #",
        before["checks"][0]["tracking"]["boot"].as_str().unwrap(),
        before["tasks"][0]["goal"].as_str().unwrap(),
    ] {
        assert!(!text.contains(secret), "leaked {secret}: {text}");
    }
    let result: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(result["kind"], "saved_change");
    assert_eq!(result["schema"], 1);
    assert_eq!(result["baseline"], 1);
    let rows = result["observations"].as_array().unwrap();
    for row in rows {
        let id = row["report"]["check"].as_u64().unwrap();
        let single: Value =
            serde_json::from_str(&s.ok(&["plan", "report", "--check", &id.to_string(), "--json"]))
                .unwrap();
        assert_eq!(row["report"], single);
        assert_eq!(row["report"]["tracking"]["baseline"], 1);
    }
    rows.clone()
}

#[test]
fn json_requires_a_saved_baseline_and_rejects_store_access_and_bad_state_without_output() {
    let s = State::new();
    let reject = |args: &[&str]| {
        let output = s.cli(args).output().unwrap();
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{output:?}"
        );
    };
    reject(JSON);
    assert!(!s.file().parent().unwrap().exists());
    let _socket = local_socket(&s);
    complete_baseline(&s);
    simulate_reboot(&s);
    terminal(&s, &["plan", "verify", "1"], "yes\n");
    let before = fs::read(s.file()).unwrap();
    for args in [
        &["plan", "report", "--change", "1", "--json", "--from-store"][..],
        &["plan", "report", "--json", "--change", "2"],
        &["plan", "report", "--json", "--change", "1", "--last"],
        &["plan", "report", "--change", "1", "--check", "1", "--json"],
        &["plan", "report", "--json", "1"],
    ] {
        reject(args);
    }
    assert_eq!(fs::read(s.file()).unwrap(), before);
    let mut data = state(&s);
    data["checks"][1]["steps"][0]["task"] = 999.into();
    let damaged = save(&s, &data);
    reject(JSON);
    assert_eq!(fs::read(s.file()).unwrap(), damaged);
}

#[test]
fn tracked_preview_requires_a_baseline_and_explicit_store_access() {
    let s = State::new();
    for invalid in [
        &["--change", "1"][..],
        &["--change", "1", "--config"],
        &["--from-store", "--config", "--change", "1"],
        &["--config", "--change", "1", ORIGINAL, CANDIDATE],
        &["--from-store", "--change", "0"],
        &["--from-store", "--change", "1", ORIGINAL, CANDIDATE],
        &["--from-store", "--change", "1", ORIGINAL],
        &["--from-store", ORIGINAL],
        &[],
    ] {
        let result = s
            .cli(&[&["plan", "preview"][..], invalid].concat())
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2), "{invalid:?}: {result:?}");
    }
    let result = s.cli(PREVIEW).output().unwrap();
    assert!(!result.status.success() && result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("no tracked baseline"));
    assert!(!s.file().parent().unwrap().exists());
    let _socket = local_socket(&s);
    terminal(&s, &["plan", "check", GENERATIONS, SERVICES], "");
    let before = fs::read(s.file()).unwrap();
    let result = s.cli(PREVIEW).output().unwrap();
    assert!(!result.status.success() && result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("expected a tracked baseline"));
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn tracked_preview_never_substitutes_a_later_boot_or_missing_evidence() {
    let s = State::new();
    let _socket = local_socket(&s);
    track(&s);
    let before = fs::read(s.file()).unwrap();
    let result = s.cli(PREVIEW).output().unwrap();
    assert!(!result.status.success() && result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("verified system generations"));
    assert_eq!(before, fs::read(s.file()).unwrap());
    let mut data = state(&s);
    observe(&mut data, 0, ORIGINAL, ORIGINAL, json!([]));
    save(&s, &data);
    let report = s.ok(REPORT);
    assert!(
        report.contains("pikanix plan preview --change 1 --from-store"),
        "{report}"
    );
    let first = s.cli(PREVIEW).arg("--all").output().unwrap();
    assert!(!first.status.success());
    assert!(String::from_utf8_lossy(&first.stderr).contains(ORIGINAL));

    simulate_reboot(&s);
    terminal(&s, &["plan", "verify", "1"], "yes\n");
    let mut data = state(&s);
    observe(&mut data, 1, CANDIDATE, CANDIDATE, json!([]));
    let before = save(&s, &data);
    let again = s.cli(PREVIEW).arg("--all").output().unwrap();
    assert!(
        !again.status.success() && again.stdout == first.stdout && again.stderr == first.stderr
    );
    let after = s
        .cli(&["plan", "preview", "--from-store", "--change", "2"])
        .output()
        .unwrap();
    assert!(!after.status.success() && after.stdout.is_empty());
    assert!(String::from_utf8_lossy(&after.stderr).contains("expected a tracked baseline"));
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn change_report_requires_an_explicit_baseline_without_initializing_state() {
    let s = State::new();
    let result = s.cli(REPORT).output().unwrap();
    assert!(!result.status.success() && result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("tracked baseline"));
    for invalid in [
        &["--change", "0"][..],
        &["--change", "1", "--last"],
        &["--change", "1", "--check", "1"],
        &["--change", "1", "1"],
        &["--from-store", "--last"],
        &["--from-store", "--check", "1"],
        &["--from-store", "1"],
    ] {
        s.fails(&[&["plan", "report"][..], invalid].concat());
    }
    assert!(!s.file().parent().unwrap().exists());

    let _socket = local_socket(&s);
    terminal(&s, &["plan", "check", GENERATIONS, SERVICES], "");
    s.fails(REPORT);
    let data = state(&s);
    assert_eq!(data["version"], 6);
}

#[test]
fn change_report_preserves_missing_observations_and_does_not_query_the_executor() {
    let s = State::new();
    let socket = local_socket(&s);
    track(&s);
    drop(socket);
    let path = s.0.join("pikanix-executor.sock");
    fs::remove_file(&path).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let before = fs::read(s.file()).unwrap();
    let text = s.ok(REPORT);
    for hint in [
        "Check #1 Baseline",
        "0/2 verified",
        "Booted: Unknown",
        "Running: Unknown",
        "System profile: Unknown",
        "Failed: Unknown",
        "No follow-up",
        "pikanix plan report --check 1",
        "pikanix plan verify 1",
    ] {
        assert!(text.contains(hint), "missing {hint} in {text}");
    }
    assert!(!text.contains("Running vs baseline: match"));
    let observations = change_json(&s);
    assert_eq!(observations.len(), 1);
    let initial = &observations[0];
    assert_eq!(initial["boot"], 1);
    assert_eq!(initial["report"]["progress"]["pending"], 2);
    assert_eq!(
        initial["matches_candidate"],
        json!({"booted":null,"running":null,"system_profile":null,"boot_entry":null})
    );
    assert_eq!(initial["running_matches_baseline"], Value::Null);
    assert_eq!(initial["running_matches_previous_follow_up"], Value::Null);
    let no_pair = s.cli(REPORT).arg("--from-store").output().unwrap();
    assert!(!no_pair.status.success());
    assert_eq!(no_pair.stdout, text.as_bytes());
    let status = s.ok(&["status"]);
    assert!(
        status.contains("pikanix plan report --change 1"),
        "{status}"
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(before, fs::read(s.file()).unwrap());
}

#[test]
fn change_report_follows_only_explicit_links_and_retains_history_on_store_failure() {
    let s = State::new();
    let _socket = local_socket(&s);
    complete_baseline(&s);
    terminal(&s, &["plan", "verify", "1", "--live"], "yes\n");
    let mut data = state(&s);
    observe(
        &mut data,
        1,
        CANDIDATE,
        CANDIDATE,
        json!([["bad.service", "signal"]]),
    );
    save(&s, &data);
    terminal(&s, &["plan", "check", "nix.store-space@1"], "");
    terminal(&s, &["plan", "track", &candidate(&s)], "yes\n");
    terminal(&s, &["plan", "verify", "1", "--recovery"], "yes\n");
    let mut data = state(&s);
    observe(&mut data, 4, ORIGINAL, ORIGINAL, json!([]));
    let original = save(&s, &data);
    let text = s.ok(REPORT);
    for hint in [
        "Check #1 Baseline   Boot 1   2/2 verified",
        "Check #2 Live   Boot 1   2/2 verified",
        "Check #5 Recovery check   Boot 1   2/2 verified",
        "Booted: different   Running: match   System profile: different   Failed: 1",
        "Running vs baseline: match",
        "Running vs previous: different",
        "No longer listed as failed: bad.service (signal)",
        "pikanix plan diff 1 5",
        "pikanix plan diff 2 5",
        "pikanix action show 8 inspect",
    ] {
        assert!(text.contains(hint), "missing {hint} in {text}");
    }
    for hidden in [
        "Check #3",
        "Check #4",
        "ignore this receipt",
        "rolled back",
        "recovered successfully",
    ] {
        assert!(!text.contains(hidden), "{text}");
    }
    s.fails(&["plan", "report", "--change", "2"]);
    let observations = change_json(&s);
    assert_eq!(observations.len(), 3);
    for (row, (id, phase)) in
        observations
            .iter()
            .zip([(1, "baseline"), (2, "live"), (5, "recovery")])
    {
        assert_eq!(row["report"]["check"], id);
        assert_eq!(row["report"]["tracking"]["phase"], phase);
        assert_eq!(row["boot"], 1);
        assert_eq!(row["failed_services_on_same_system"], true);
    }
    assert_eq!(
        observations[1]["matches_candidate"],
        json!({"booted":false,"running":true,"system_profile":false,"boot_entry":null})
    );
    assert_eq!(observations[1]["running_matches_baseline"], false);
    assert_eq!(
        observations[1]["running_matches_previous_follow_up"],
        Value::Null
    );
    assert_eq!(observations[2]["running_matches_baseline"], true);
    assert_eq!(observations[2]["running_matches_previous_follow_up"], false);
    let output = s.cli(REPORT).arg("--from-store").output().unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.starts_with(text.as_bytes()));
    assert!(String::from_utf8_lossy(&output.stderr).contains("declarations unknown"));
    assert_eq!(original, fs::read(s.file()).unwrap());
}

#[test]
fn change_report_keeps_incomplete_latest_boot_instead_of_using_older_success() {
    let s = State::new();
    let _socket = local_socket(&s);
    complete_baseline(&s);
    simulate_reboot(&s);
    terminal(&s, &["plan", "verify", "1"], "yes\n");
    let mut data = state(&s);
    observe(&mut data, 1, CANDIDATE, CANDIDATE, json!([]));
    data["checks"][1]["tracking"]["boot"] = "20000000-0000-4000-8000-000000000002".into();
    save(&s, &data);
    terminal(&s, &["plan", "verify", "1"], "yes\n");
    let mut data = state(&s);
    observe_step(
        &mut data,
        2,
        1,
        ORIGINAL,
        json!({"failed-services":{"total": 2,"units":[["bad.service","timeout"]]}}),
    );
    let bytes = save(&s, &data);
    let text = s.ok(REPORT);
    for hint in [
        "Check #2 After reboot   Boot 2   2/2 verified",
        "Check #3 After reboot   Boot 3   1/2 verified",
        "Running: Unknown   System profile: Unknown   Failed: 2",
        "Running vs baseline: Unknown",
        "Running vs previous: Unknown",
        "Unknown (incomplete failed service lists)",
    ] {
        assert!(text.contains(hint), "missing {hint} in {text}");
    }
    assert!(!text.contains("Newly failed: bad.service"), "{text}");
    let observations = change_json(&s);
    assert_eq!(observations.len(), 3);
    assert_eq!(observations[1]["boot"], 2);
    let last = &observations[2];
    assert_eq!(last["boot"], 3);
    assert_eq!(
        last["report"]["steps"][1]["finding"],
        json!({"kind":"failed_services","total":2,"unlisted":1})
    );
    assert!(last["matches_candidate"]["running"].is_null());
    assert!(last["running_matches_baseline"].is_null());
    assert!(last["running_matches_previous_follow_up"].is_null());
    assert!(last["failed_services_on_same_system"].is_null());
    assert_eq!(fs::read(s.file()).unwrap(), bytes);
}

#[test]
fn change_report_separates_boot_entry_from_running_and_never_bridges_an_evidence_gap() {
    let s = State::new();
    let _socket = local_socket(&s);
    complete_baseline(&s);
    simulate_reboot(&s);
    for index in 1..=3 {
        terminal(&s, &["plan", "verify", "1"], "yes\n");
        let mut data = state(&s);
        if index != 2 {
            observe(&mut data, index, ORIGINAL, ORIGINAL, json!([]));
        }
        if index == 1 {
            let targets = &mut data["tasks"][2]["progress"]["actions"][0]["execution"]["facts"]["v1"]
                ["generations"];
            targets["candidate"] = json!(["one-shot", CANDIDATE]);
            targets["profile"] = Value::Null;
            targets["generation"] = Value::Null;
        }
        if index != 3 {
            data["checks"][index]["tracking"]["boot"] =
                format!("{}0000000-0000-4000-8000-000000000000", index + 1).into();
        }
        save(&s, &data);
    }
    let before = fs::read(s.file()).unwrap();
    let rows = change_json(&s);
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows[1]["matches_candidate"],
        json!({"booted":false,"running":false,"system_profile":null,"boot_entry":true})
    );
    assert_eq!(
        rows[1]["report"]["steps"][0]["finding"]["candidate"]["source"],
        "efi_one_shot"
    );
    assert_eq!(rows[2]["report"]["progress"]["pending"], 2);
    assert_eq!(rows[3]["running_matches_baseline"], true);
    assert!(rows[3]["running_matches_previous_follow_up"].is_null());
    assert!(s.ok(REPORT).contains("Running vs previous: Unknown"));
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn change_report_distinguishes_a_verified_legacy_action_from_a_typed_observation() {
    let s = State::new();
    let _socket = local_socket(&s);
    let mut data = complete_baseline(&s);
    let mut legacy: Value =
        serde_json::from_str(include_str!("../fixtures/tasks-v5-diagnostic.json")).unwrap();
    data["tasks"][0]["progress"] = legacy["tasks"][0]["progress"].take();
    let before = save(&s, &data);
    let rows = change_json(&s);
    assert_eq!(rows[0]["report"]["progress"]["verified"], 2);
    assert_eq!(
        rows[0]["report"]["steps"][0]["finding"]["kind"],
        "legacy_text"
    );
    assert!(rows[0]["matches_candidate"]["running"].is_null());
    assert!(rows[0]["failed_services_on_same_system"].is_null());
    let report = s.ok(REPORT);
    for expected in [
        "2/2 verified",
        "1/2 structured observations",
        "Running: Unknown",
        "Missing evidence: nixos.system-generations",
    ] {
        assert!(report.contains(expected), "{report}");
    }
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn change_report_invalid_legacy_paths_do_not_hide_independent_observations() {
    let s = State::new();
    let _socket = local_socket(&s);
    let mut data = complete_baseline(&s);
    observe(
        &mut data,
        0,
        "private legacy label",
        ORIGINAL,
        json!([["failed.service", "signal"]]),
    );
    let saved = save(&s, &data);
    let rows = change_json(&s);
    assert_eq!(rows[0]["matches_candidate"]["booted"], false);
    assert!(rows[0]["matches_candidate"]["running"].is_null());
    assert!(rows[0]["failed_services_on_same_system"].is_null());
    assert_eq!(rows[0]["report"]["steps"][1]["finding"]["total"], 1);
    assert!(!s.ok(JSON).contains("private legacy label"));
    assert_eq!(fs::read(s.file()).unwrap(), saved);
}

#[test]
fn change_report_distinguishes_missing_critical_checks_and_mixed_service_evidence() {
    let s = State::new();
    let _socket = local_socket(&s);
    terminal(
        &s,
        &["plan", "track", "--critical", &candidate(&s)],
        "yes\n",
    );
    let mut data = state(&s);
    observe(
        &mut data,
        0,
        ORIGINAL,
        CANDIDATE,
        json!([["failed.service", "signal"]]),
    );
    let before = save(&s, &data);
    let text = s.ok(REPORT);
    for hint in [
        "2/3 verified",
        "Failed: 1",
        "Missing evidence: systemd.critical-services",
        "systemd.failed-services observed a different running system",
    ] {
        assert!(text.contains(hint), "missing {hint} in {text}");
    }
    let observations = change_json(&s);
    assert_eq!(observations[0]["failed_services_on_same_system"], false);
    assert!(observations[0]["critical_services_on_same_system"].is_null());
    assert_eq!(observations[0]["report"]["mixed_running_systems"], true);
    assert_eq!(fs::read(s.file()).unwrap(), before);
}
