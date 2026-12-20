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
