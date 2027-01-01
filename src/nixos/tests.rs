use super::policy::parse_policy;
use super::*;

const HASH: &str = "0123456789abcdfghijklmnpqrsvwxyz";
fn fixture() -> serde_json::Value {
    serde_json::json!({"schema":1,"ttl":45,"currentSystem":{"version":"1","users":[1000]},
    "buildProbe":{"version":"1","users":[1001],"derivation":format!("/nix/store/{HASH}-pikanix-probe-v1.drv"),"output":format!("/nix/store/{HASH}-pikanix-probe-v1")}})
}

#[test]
fn policy_does_not_upgrade_read_into_build_and_rejects_unpinned_inputs() {
    let valid = fixture();
    let parse = |v: &serde_json::Value| parse_policy(v.to_string().as_bytes());
    let policy = parse(&valid).unwrap();
    assert_eq!(
        policy
            .rule(Capability::CurrentSystem, "system")
            .unwrap()
            .users,
        vec![1000]
    );
    assert_eq!(
        parse(&valid)
            .unwrap()
            .rule(Capability::BuildProbe, "system")
            .unwrap()
            .users,
        vec![1001]
    );
    let mut read_only = valid.clone();
    read_only["buildProbe"] = serde_json::Value::Null;
    assert!(
        parse(&read_only)
            .unwrap()
            .rule(Capability::BuildProbe, "system")
            .is_err()
    );
    for (pointer, bad) in [
        ("/schema", serde_json::json!(2)),
        ("/ttl", serde_json::json!(0)),
        ("/ttl", serde_json::json!(121)),
        ("/currentSystem/version", serde_json::json!("2")),
        ("/buildProbe/derivation", serde_json::json!("--help")),
        (
            "/buildProbe/derivation",
            serde_json::json!(format!("/nix/store/{HASH}-unapproved.drv")),
        ),
        (
            "/buildProbe/output",
            serde_json::json!(format!("/nix/store/{HASH}-pikanix-probe-v1/more")),
        ),
        ("/buildProbe/users", serde_json::json!([0])),
    ] {
        let mut invalid = valid.clone();
        *invalid.pointer_mut(pointer).unwrap() = bad;
        assert!(parse(&invalid).is_err(), "{pointer}");
    }
    let mut unknown = valid.clone();
    unknown["allowNetwork"] = true.into();
    assert!(parse(&unknown).is_err());
}

#[test]
fn diagnostics_and_restart_require_independent_explicit_rules() {
    let mut data = fixture();
    let rules = [
        ("generationReaders", Capability::Generations, 1101),
        ("serviceReaders", Capability::FailedServices, 1102),
        ("spaceReaders", Capability::Space, 1103),
        ("restartUserService", Capability::Restart, 1104),
    ];
    for (key, cap, uid) in rules {
        assert!(
            parse_policy(data.to_string().as_bytes())
                .unwrap()
                .rule(cap, "system")
                .is_err()
        );
        data[key] = serde_json::json!({"users": [uid], "version": "1"});
    }
    data["restartUserService"]["unit"] = "backup@daily.service".into();
    for (key, cap, uid) in rules {
        let rule = parse_policy(data.to_string().as_bytes())
            .unwrap()
            .rule(cap, "system")
            .unwrap();
        assert_eq!(rule.users, vec![uid]);
        assert_eq!(rule.version, "1");
        assert!(rule.probe.is_none());
        assert_eq!(
            rule.unit.as_deref(),
            (cap == Capability::Restart).then_some("backup@daily.service")
        );
        for (field, value) in [
            ("users", serde_json::json!([0])),
            ("users", serde_json::json!([4294967295_u32])),
            ("users", serde_json::json!([])),
            ("version", serde_json::json!("2")),
            ("extra", serde_json::json!(true)),
        ] {
            let mut invalid = data.clone();
            invalid[key][field] = value;
            assert!(
                parse_policy(invalid.to_string().as_bytes()).is_err(),
                "{key}.{field}"
            );
        }
        let mut null = data.clone();
        null[key] = serde_json::Value::Null;
        assert!(parse_policy(null.to_string().as_bytes()).is_err());
    }
    for bad in [
        "pikanix-executor.service",
        "--all.service",
        "foo@.service",
        "a/b.service",
        "foo.socket",
    ] {
        data["restartUserService"]["unit"] = bad.into();
        assert!(parse_policy(data.to_string().as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn program_origin_requires_distinct_users_and_a_bounded_canonical_selection() {
    use serde_json::json;
    let cap = Capability::ProgramOrigin;
    let mut data = fixture();
    let parse = |v: &serde_json::Value| parse_policy(v.to_string().as_bytes());
    assert!(parse(&data).unwrap().rule(cap, "system").is_err());
    data["programOrigin"] = json!({"users":[1001],"programs":["c++","rg"],"version":"1"});
    let rule = parse(&data).unwrap().rule(cap, "system").unwrap();
    assert!(rule.permits(1001, cap) && !rule.permits(1000, cap));
    assert_eq!(rule.programs, ["c++", "rg"]);
    let mut published = data.clone();
    published["programOrigin"]["declarationsSha256"] = json!("b".repeat(64));
    assert_ne!(
        rule,
        parse(&published).unwrap().rule(cap, "system").unwrap()
    );
    for (field, value) in [
        ("declarationsSha256", json!(null)),
        ("declarationsSha256", json!("a".repeat(63))),
        ("declarationsSha256", json!("A".repeat(64))),
        ("declarationsSha256", json!("g".repeat(64))),
        ("users", json!([])),
        ("users", json!([0])),
        ("users", json!([1001, 1001])),
        ("users", json!([4294967295u32])),
        ("version", json!("2")),
        ("programs", json!([])),
        ("programs", json!(["b", "a"])),
        ("programs", json!(["a", "a"])),
        (
            "programs",
            json!(["a", "b", "c", "d", "e", "f", "g", "h", "i"]),
        ),
        ("programs", json!(["rg -V"])),
        ("programs", json!(["./rg"])),
        ("programs", json!(["*"])),
        ("programs", json!(["a".repeat(256)])),
        ("name", json!("rg")),
    ] {
        let mut bad = data.clone();
        bad["programOrigin"][field] = value;
        assert!(parse(&bad).is_err(), "{bad}");
    }
}

#[test]
fn critical_services_require_an_independent_canonical_policy() {
    use serde_json::json;
    let parse = |v: &serde_json::Value| parse_policy(v.to_string().as_bytes());
    let cap = Capability::CriticalServices;
    let mut policy = fixture();
    policy["serviceReaders"] = json!({"users":[1001], "version":"1"});
    assert!(parse(&policy).unwrap().rule(cap, "system").is_err());
    policy["criticalServices"] = json!({
        "users":[101, 1000], "version":"1", "units":["a.service", "worker@daily.service"]
    });
    let rule = parse(&policy).unwrap().rule(cap, "system").unwrap();
    assert_eq!(rule.users, [101, 1000]);
    assert_eq!(rule.critical, ["a.service", "worker@daily.service"]);
    assert!(rule.unit.is_none());
    let other = parse(&policy)
        .unwrap()
        .rule(Capability::FailedServices, "system")
        .unwrap();
    assert_eq!(other.users, [1001]);
    assert!(other.critical.is_empty());
    for (key, value) in [
        ("users", json!([])),
        ("users", json!([0])),
        ("users", json!([4294967295_u32])),
        ("users", json!([42, 42])),
        ("users", json!([42, 4])),
        ("version", json!("2")),
        ("units", json!([])),
        ("units", json!(["a.service", "a.service"])),
        ("units", json!(["b.service", "a.service"])),
        ("units", json!(["worker@.service"])),
        ("units", json!(["--help.service"])),
        ("units", json!(["*.service"])),
        ("units", json!(["a.timer"])),
        ("units", json!(["a.service\nb.service"])),
        ("command", json!("status")),
    ] {
        let mut changed = policy.clone();
        changed["criticalServices"][key] = value;
        assert!(parse(&changed).is_err(), "{key}");
    }
    let mut names = (0..8)
        .map(|n| format!("app{n}.service"))
        .collect::<Vec<_>>();
    policy["criticalServices"]["units"] = json!(names);
    assert!(parse(&policy).is_ok());
    names.push("app8.service".into());
    policy["criticalServices"]["units"] = json!(names);
    assert!(parse(&policy).is_err());
    policy["criticalServices"] = json!(null);
    assert!(parse(&policy).is_err());
}

#[test]
fn current_system_path_must_be_a_direct_nixos_store_object() {
    let valid = format!("/nix/store/{HASH}-nixos-system-host-26.11.1");
    assert!(system_path(&valid).is_ok());
    for bad in [
        "../foo",
        &format!("{valid}/etc/passwd"),
        &format!("{valid}\n"),
        "/tmp/nixos-system",
        &format!("/nix/store/{HASH}-random"),
        &valid.replace("012", "e12"),
    ] {
        assert!(system_path(bad).is_err(), "{bad}");
    }
}

#[test]
fn rejects_failed_client_extra_output_and_timeouts() {
    use std::time::Duration;
    let deadline = Instant::now() + Duration::from_secs(2);
    let child = |args: &[&str]| {
        Command::new("/bin/sh")
            .args(args)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    };
    assert_eq!(
        collect(child(&["-c", "echo one"]), deadline).unwrap(),
        "one\n"
    );
    assert!(collect(child(&["-c", "echo one; exit 1"]), deadline).is_err());
    assert!(collect(child(&["-c", "printf '%5000s' flood"]), deadline).is_err());
    assert!(collect(child(&["-c", "while :; do :; done"]), Instant::now()).is_err());
}

#[test]
fn trial_policy_separates_users_and_binds_both_store_paths_to_each_tool() {
    use crate::domain::{capability::Tool, evidence::Facts};
    let system = format!("/nix/store/{HASH}-nixos-system-test");
    let sandbox = format!("/nix/store/{HASH}-bubblewrap-0.11.0");
    let closure = format!("/nix/store/{HASH}-closure-info");
    let parse = |v: &serde_json::Value| parse_policy(v.to_string().as_bytes());
    let mut policy = fixture();
    for (key, tool, owner, package) in [
        ("tryJq", Tool::Jq, 2001, "jq-1.8.2-bin"),
        ("tryRipgrep", Tool::Ripgrep, 2002, "ripgrep-15.1.0"),
        ("tryYqGo", Tool::YqGo, 2003, "yq-go-4.45.1"),
    ] {
        let cap = Capability::Trial(tool);
        assert!(parse(&policy).unwrap().rule(cap, &system).is_err());
        let output = format!("/nix/store/{HASH}-{package}");
        policy[key] = serde_json::json!({
            "version": "1", "users": [owner], "output": output,
            "sandbox": sandbox, "closure": closure
        });
        let rule = parse(&policy).unwrap().rule(cap, &system).unwrap();
        assert_eq!(rule.users, [owner]);
        assert_eq!(rule.trial.unwrap().output, output);
        for (field, bad) in [
            ("version", serde_json::json!("2")),
            ("users", serde_json::json!([])),
            ("users", serde_json::json!([0])),
            ("sandbox", serde_json::json!("/bin/sh")),
            ("closure", serde_json::json!(output)),
            ("output", serde_json::json!(sandbox)),
            ("output", serde_json::json!(format!("{output}/bin"))),
            (
                "output",
                serde_json::json!(format!("/nix/store/{HASH}-wrong-4.45.1")),
            ),
            ("args", serde_json::json!(["--version"])),
            ("stdin", serde_json::json!("service:\n  port: 8080\n")),
            ("shell", serde_json::json!("sh")),
            ("path", serde_json::json!("/bin/sh")),
            ("env", serde_json::json!({"PATH": "/bin"})),
            ("network", serde_json::json!(true)),
        ] {
            let mut changed = policy.clone();
            changed[key][field] = bad;
            assert!(parse(&changed).is_err(), "{key}.{field}");
        }
        let baseline = format!("{system} | trial={output}");
        let facts = Facts::Trial {
            output: output.clone(),
            sample: Some(tool.expected_sample().into()),
        };
        assert!(facts.matches(cap, &baseline, false));
        assert!(!facts.matches(cap, &baseline, true));
        let observation = Facts::Trial {
            output: output.clone(),
            sample: None,
        };
        assert!(!observation.matches(cap, &baseline, false));
        assert!(observation.matches(cap, &baseline, true));
        let fake = Facts::Trial {
            output: output.clone(),
            sample: Some("different".into()),
        };
        assert!(!fake.matches(cap, &baseline, false));
        assert!(!facts.matches(cap, &format!("{baseline}2"), false));
        assert!(!facts.matches(cap, &format!("unknown | trial={output}"), false));
        assert!(!cap.matches_untyped(&baseline, &output, false));
        let wrong_tool = Tool::ALL.into_iter().find(|&other| other != tool).unwrap();
        assert!(!facts.matches(Capability::Trial(wrong_tool), &baseline, false));
    }
}

#[test]
fn yq_trial_uses_only_the_fixed_sample() {
    assert_eq!(Tool::parse("yq-go").unwrap(), Tool::YqGo);
    assert!(Tool::parse("yq").is_err());
    assert_eq!(Tool::YqGo.name(), "yq-go");
    assert_eq!(Tool::YqGo.binary(), "yq");
    assert_eq!(Tool::YqGo.expected_sample(), "8080");
    let cap = Capability::Trial(Tool::YqGo);
    assert_eq!(cap.name(), "nix.try-yq-go");
    assert_eq!(cap.version(), "1");
    assert_eq!(cap.resource(), "nix:try-yq-go");
    assert!(!cap.read_only());
    assert!(cap.requires_receipt());
    assert_eq!(Capability::lookup("nix.try-yq-go").unwrap(), cap);
    let (input, args) = sample(Tool::YqGo);
    assert_eq!(input, "service:\n  port: 8080\n");
    assert_eq!(args, &["eval", "-o=json", ".service.port", "-"]);
    assert!(Tool::YqGo.valid_output(&format!("/nix/store/{HASH}-yq-go-4.45.1")));
    for bad in [
        format!("/nix/store/{HASH}-yq-4.45.1"),
        format!("/nix/store/{HASH}-ripgrep-15.1.0"),
        format!("/nix/store/{HASH}-yq-go-4.45.1.drv"),
        format!("/nix/store/{HASH}-yq-go"),
    ] {
        assert!(!Tool::YqGo.valid_output(&bad), "{bad}");
    }
}

#[test]
fn trials_bind_only_the_runtime_closure_and_never_rerun_on_recovery() {
    struct NoDispatch;
    impl Dispatch for NoDispatch {
        fn submit<T>(&self, _: impl FnOnce() -> Result<T>) -> Result<T> {
            panic!("reconciliation must not dispatch the sample")
        }
    }
    for (tool, package, binary) in [
        (Tool::Jq, "jq-1.8.2-bin", "jq"),
        (Tool::Ripgrep, "ripgrep-15.1.0", "rg"),
        (Tool::YqGo, "yq-go-4.45.1", "yq"),
    ] {
        let output = format!("/nix/store/{HASH}-{package}");
        let pin = Trial {
            output: output.clone(),
            sandbox: format!("/nix/store/{HASH}-bubblewrap-0.11.0"),
            closure: format!("/nix/store/{HASH}-closure-info"),
        };
        let command = trial_command(tool, &pin, &output).unwrap();
        assert_eq!(
            command.get_program(),
            std::ffi::OsStr::new(&format!("{}/bin/bwrap", pin.sandbox))
        );
        let args = command.get_args().collect::<Vec<_>>();
        assert!(args.iter().any(|s| *s == "--unshare-all"));
        assert!(args.iter().any(|s| *s == "--clearenv"));
        assert!(
            args.iter()
                .any(|s| *s == std::ffi::OsStr::new(&format!("{output}/bin/{binary}")))
        );
        let (_, expected_args) = sample(tool);
        for arg in expected_args {
            assert!(
                args.iter().any(|s| *s == std::ffi::OsStr::new(arg)),
                "{tool:?} {arg:?}"
            );
        }
        assert!(trial_command(tool, &pin, "").is_err());
        assert!(trial_command(tool, &pin, &format!("{output}\n/home/user")).is_err());
        assert_eq!(
            trial(tool, Mode::Reconcile, &pin, Instant::now(), &NoDispatch).unwrap(),
            Facts::Trial {
                output,
                sample: None
            }
        );
    }
}

#[test]
fn a_writer_inherited_until_exec_cannot_truncate_a_receipt_or_stall_forever() {
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(b"one\n").unwrap();
    let inherited = writer.try_clone().unwrap();
    drop(writer);
    let close = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        drop(inherited);
    });
    let result = read_result(reader, Instant::now() + Duration::from_secs(2));
    close.join().unwrap();
    assert_eq!(result.unwrap(), "one\n");
    let (reader, _held) = std::io::pipe().unwrap();
    assert!(read_result(reader, Instant::now()).is_err());
}
