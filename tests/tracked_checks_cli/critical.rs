use super::*;

const CRITICAL: &str = "systemd.critical-services@1";

#[test]
fn critical_approval_requires_the_generation_reviewed_by_the_owner() {
    let s = State::new();
    s.ok(&["plan", "create", "--read-only", CRITICAL]);
    let before = fs::read(s.file()).unwrap();
    let result = s
        .cli(&[
            "policy",
            "approve",
            "1",
            "systemd.critical-services",
            "--version",
            "1",
            "--handoff",
            "0",
        ])
        .output()
        .unwrap();
    let message = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success() && message.contains("--baseline"),
        "{message}"
    );
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn critical_services_require_explicit_selection_and_remain_outside_agent_suggestions() {
    let s = State::new();
    let _socket = local_socket(&s);
    let descriptor = s.ok(&["capability", "show", "systemd.critical-services"]);
    assert!(
        descriptor.contains("systemd:critical-services")
            && descriptor.contains("Authorization: required")
    );
    assert!(
        !s.ok(&["proposal", "catalog", "--include-diagnostics"])
            .contains("critical-services")
    );
    let file = candidate(&s);
    let basic = terminal(&s, &["plan", "track", &file], "no\n");
    assert!(!basic.contains(CRITICAL), "{basic}");
    let extended = terminal(&s, &["plan", "track", "--critical", &file], "no\n");
    assert!(extended.contains(CRITICAL), "{extended}");
    assert!(!s.file().exists());
    track(&s);
    let before = fs::read(s.file()).unwrap();
    let started = terminal(&s, &["plan", "track", "--critical", &file], "yes\n");
    assert!(started.contains("Check #2 saved"), "{started}");
    let data = state(&s);
    assert_eq!(data["version"], 9);
    assert_eq!(
        fs::read(s.0.join("pikanix/tasks.v7.json.bak")).unwrap(),
        before
    );
    assert_eq!(data["tasks"].as_array().unwrap().len(), 5);
    assert_eq!(
        data["checks"][1]["steps"][2],
        json!({"task":5,"capability":"systemd.critical-services","version":"1"})
    );
    assert_eq!(data["tasks"][4]["scope"], "systemd:critical-services");
    for task in data["tasks"].as_array().unwrap() {
        assert!(task["authority"]["approval"].is_null() && task["context"]["agent"].is_null());
    }
    let mut data = simulate_reboot(&s);
    data["checks"][1]["tracking"]["boot"] = PREVIOUS_BOOT.into();
    save(&s, &data);
    for (id, n) in [("1", 2), ("2", 3)] {
        let result = terminal(&s, &["plan", "verify", id], "yes\n");
        assert_eq!(result.contains(CRITICAL), n == 3, "{result}");
        assert_eq!(
            state(&s)["checks"].as_array().unwrap().last().unwrap()["steps"]
                .as_array()
                .unwrap()
                .len(),
            n
        );
    }
}

fn critical(data: &mut Value, index: usize, baseline: &str, units: Value) {
    observe_step(
        data,
        index,
        2,
        baseline,
        json!({"critical-services":{"units": units}}),
    );
}

#[test]
fn a_service_can_stop_without_appearing_in_either_failed_list() {
    let s = State::new();
    let _socket = local_socket(&s);
    let started = terminal(
        &s,
        &["plan", "track", "--critical", &candidate(&s)],
        "yes\n",
    );
    assert!(started.contains("Check #1 saved"), "{started}");
    let mut data = state(&s);
    observe(&mut data, 0, ORIGINAL, ORIGINAL, json!([]));
    save(&s, &data);
    let blocked = terminal(&s, &["plan", "verify", "--live", "1"], "yes\n");
    assert!(blocked.contains("incomplete baseline"), "{blocked}");
    critical(
        &mut data,
        0,
        ORIGINAL,
        json!([["api.service", "running"], ["removed.service", "running"]]),
    );
    let before = save(&s, &data);
    let missing = terminal(&s, &["plan", "verify", "--recovery", "1"], "yes\n");
    assert!(
        missing.contains("pikanix plan check nixos.system-generations@1 systemd.failed-services@1 systemd.critical-services@1")
            && missing.contains("pikanix plan diff 1 NEW"),
        "{missing}"
    );
    assert_eq!(before, fs::read(s.file()).unwrap());
    let live = terminal(&s, &["plan", "verify", "--live", "1"], "yes\n");
    assert!(live.contains(CRITICAL), "{live}");
    data = state(&s);
    observe(&mut data, 1, CANDIDATE, CANDIDATE, json!([]));
    critical(
        &mut data,
        1,
        CANDIDATE,
        json!([["api.service", "inactive"], ["new.service", "missing"]]),
    );
    let bytes = save(&s, &data);
    let status = s.ok(&["status"]);
    for part in [
        "Failed system services: 0",
        "Critical system services: 1 inactive, 1 missing",
        "Application health unverified",
    ] {
        assert!(status.contains(part), "{status}");
    }
    assert!(!status.contains("api.service") && !status.contains("new.service"));
    let text = s.ok(&["plan", "report", "--last", "--json"]);
    let json: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["tracking"], json!({"phase":"live","baseline":1}));
    assert_eq!(
        json["steps"][2]["finding"],
        json!({"kind":"critical_services", "counts":{"inactive":1,"missing":1}})
    );
    for private in [".service", CANDIDATE, PREVIOUS_BOOT, "/nix/store/"] {
        assert!(!text.contains(private), "{text}");
    }
    let result = terminal(&s, &["plan", "verify", "1"], "");
    assert!(
        result.contains("No failed services in either list."),
        "{result}"
    );
    for report in [
        result,
        s.ok(&["plan", "diff", "1", "2"]),
        s.ok(&["plan", "report", "--change", "1"]),
        s.ok(&["action", "compare", "3", "6"]),
    ] {
        for evidence in [
            "api.service: running -> inactive",
            "removed.service: running -> outside selection",
            "new.service: outside selection -> missing",
        ] {
            assert!(report.contains(evidence), "{report}");
        }
        assert!(
            !report.contains("recovered") && !report.contains("ignore this receipt"),
            "{report}"
        );
    }
    assert!(
        s.ok(&["plan", "report", "--check", "2"])
            .contains("api.service: inactive")
    );
    let service = json!({"unit":"/nix/store/55555555555555555555555555555555-unit-api",
                         "wantedBy":["multi-user.target"],"requiredBy":[]});
    let left = write_config(
        &s,
        "base.json",
        ORIGINAL,
        json!({"api.service":service, "removed.service":service}),
    );
    let mut changed = service.clone();
    changed["wantedBy"] = json!([]);
    let right = write_config(
        &s,
        "next.json",
        CANDIDATE,
        json!({"api.service":changed, "new.service":service}),
    );
    let args = ["plan", "diff", "1", "2", "--config", &left, &right];
    let related = s.ok(&args);
    let (_, changes) = related
        .split_once("Unverified declarations for changed critical services")
        .unwrap_or_else(|| panic!("{related}"));
    assert!(
        changes.contains("api.service: changed wantedBy") && changes.contains("Cause unverified"),
        "{related}"
    );
    assert!(
        !changes.contains("removed.service") && !changes.contains("new.service"),
        "{changes}"
    );
    let mut different = data.clone();
    critical(
        &mut different,
        1,
        ORIGINAL,
        json!([["api.service", "inactive"]]),
    );
    save(&s, &different);
    s.fails(&args);
    critical(
        &mut different,
        1,
        CANDIDATE,
        json!([["api.service", "unknown"]]),
    );
    save(&s, &different);
    assert!(!s.ok(&args).contains("api.service: changed wantedBy"));
    save(&s, &data);
    assert_eq!(fs::read(s.file()).unwrap(), bytes);
    let recovery = terminal(&s, &["plan", "verify", "--recovery", "1"], "yes\n");
    assert!(
        recovery.contains("Check #3 saved") && recovery.contains(CRITICAL),
        "{recovery}"
    );
    data = state(&s);
    observe(&mut data, 2, ORIGINAL, ORIGINAL, json!([]));
    critical(
        &mut data,
        2,
        ORIGINAL,
        json!([["api.service", "running"], ["removed.service", "unknown"]]),
    );
    save(&s, &data);
    let result = terminal(&s, &["plan", "verify", "1"], "");
    assert!(
        result.contains("api.service: inactive -> running")
            && result.contains("removed.service: running -> unknown"),
        "{result}"
    );
}

#[test]
fn an_unpaired_critical_read_cannot_replace_or_block_matching_failed_lists() {
    let s = State::new();
    let _socket = local_socket(&s);
    let base = [
        "plan",
        "check",
        "nixos.system-generations@1",
        "systemd.failed-services@1",
    ];
    let mut first = base.to_vec();
    first.push(CRITICAL);
    terminal(&s, &first, "");
    terminal(&s, &base, "");
    let mut data = state(&s);
    observe(&mut data, 0, ORIGINAL, ORIGINAL, json!([]));
    critical(
        &mut data,
        0,
        CANDIDATE,
        json!([["other.service", "running"]]),
    );
    observe(
        &mut data,
        1,
        CANDIDATE,
        CANDIDATE,
        json!([["new.service", "timeout"]]),
    );
    let before = save(&s, &data);
    let left = write_config(&s, "old.json", ORIGINAL, json!({}));
    let right = write_config(&s, "new.json", CANDIDATE, json!({}));
    let report = s.ok(&["plan", "diff", "1", "2", "--config", &left, &right]);
    assert!(
        report.contains("new.service: absent from both exports"),
        "{report}"
    );
    assert!(report.contains("different running systems"), "{report}");
    assert!(!report.contains("Unverified declarations for changed critical services"));
    assert_eq!(fs::read(s.file()).unwrap(), before);
}

#[test]
fn malformed_critical_facts_are_never_treated_as_a_complete_check() {
    let s = State::new();
    let _socket = local_socket(&s);
    let start = terminal(&s, &["plan", "check", CRITICAL], "");
    assert!(start.contains("Check #1 saved"), "{start}");
    let mut data = state(&s);
    let valid = json!([["api.service", "running"], ["web.service", "exited"]]);
    observe_step(
        &mut data,
        0,
        0,
        ORIGINAL,
        json!({"critical-services":{"units":valid}}),
    );
    save(&s, &data);
    let report = s.ok(&["plan", "report", "--check", "1"]);
    assert!(report.contains("web.service: exited"), "{report}");
    for malformed in [
        json!([["api.service", "running"]]),
        json!([["api.service", "running"], ["other.service", "exited"]]),
        json!([]),
        json!([["api.service", "unknown"], ["api.service", "running"]]),
        json!([["web.service", "running"], ["api.service", "inactive"]]),
        json!([["bad*.service", "failed"]]),
        json!([["api.service", "probably-running"]]),
        json!(
            (0..9)
                .map(|i| json!([format!("a{i}.service"), "running"]))
                .collect::<Vec<_>>()
        ),
    ] {
        let mut edited = data.clone();
        edited["tasks"][0]["progress"]["actions"][0]["execution"]["facts"]["v1"]["critical-services"]
            ["units"] = malformed;
        let bytes = save(&s, &edited);
        s.fails(&["plan", "report", "--check", "1"]);
        s.fails(common::CREATE);
        assert_eq!(fs::read(s.file()).unwrap(), bytes);
    }
}
