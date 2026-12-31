use super::*;

const REPORT: &[&str] = &["plan", "report", "--change", "1"];
const PREVIEW: &[&str] = &["plan", "preview", "--from-store", "--change", "1"];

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
    assert_eq!(fs::read(s.file()).unwrap(), bytes);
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
    assert_eq!(fs::read(s.file()).unwrap(), before);
}
