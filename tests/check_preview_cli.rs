mod common;
use common::State;
use serde_json::{Value, json};
use std::fs;

const OLD: &str = "/nix/store/11111111111111111111111111111111-nixos-system-before";
const NEW: &str = "/nix/store/22222222222222222222222222222222-nixos-system-after";
const SHARED: &str = "/nix/store/33333333333333333333333333333333-shared";
const ADDED: &str = "/nix/store/44444444444444444444444444444444-package";
const REMOVED: &str = "/nix/store/55555555555555555555555555555555-package";

fn closure(root: &str, package: &str) -> Value {
    json!({
        (root): {"narSize":100, "references":[root, package], "signatures":[]},
        (package): {"narSize":20, "references":[SHARED]},
        (SHARED): {"narSize":10, "references":[]}
    })
}

#[test]
fn store_preview_requires_exact_system_outputs_and_never_opens_user_exports() {
    let s = State::new();
    let params = ["plan", "preview", "--from-store"];
    let local = s.0.join("export.json");
    fs::write(&local, config(OLD, ADDED, "multi-user.target").to_string()).unwrap();
    for invalid in [
        local.to_str().unwrap(),
        "./result",
        "/run/current-system",
        &format!("{OLD}/../nixos-system-other"),
        &format!("{OLD}.drv"),
        ADDED,
    ] {
        let result = s.cli(&params).args([invalid, NEW]).output().unwrap();
        let message = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && result.stdout.is_empty());
        assert!(message.contains("exact NixOS system output"), "{message}");
    }
    s.fails(&["plan", "preview", "--from-store", "--config", OLD, NEW]);
    s.fails(&["plan", "track", "--from-store", "--config", NEW]);
    s.fails(&[
        "plan",
        "diff",
        "--from-store",
        "--config",
        "a",
        "b",
        "--last",
    ]);
    s.fails(&["plan", "diff", "--from-store", "--candidate", "c", "--last"]);
    assert!(!s.file().exists());
}

#[test]
fn preview_needs_only_the_two_exports_and_reports_changes_by_full_path() {
    let s = State::new();
    fs::write(s.0.join("before.json"), closure(OLD, REMOVED).to_string()).unwrap();
    let mut candidate = closure(NEW, ADDED);
    for size in 1..=4 {
        let path = format!("/nix/store/88888888888888888888888888888888-extra-{size}");
        candidate[NEW]["references"]
            .as_array_mut()
            .unwrap()
            .push(json!(path));
        candidate[path] = json!({"narSize":size,"references":[]});
    }
    fs::write(s.0.join("after.json"), candidate.to_string()).unwrap();
    for flags in [&[][..], &["--all"]] {
        let out = s
            .cli(&["plan", "preview", "before.json", "after.json"])
            .args(flags)
            .env_clear()
            .current_dir(&s.0)
            .output()
            .unwrap();
        let text = common::success(out);
        for expected in [OLD, NEW, "NAR", "130 -> 140", "Unverified"] {
            assert!(text.contains(expected), "{text}");
        }
        let (added, removed) = text.split_once("Removed").unwrap();
        assert!(added.contains("Added") && added.contains(ADDED) && removed.contains(REMOVED));
        assert_eq!(
            added.matches("-extra-").count(),
            if flags.is_empty() { 3 } else { 4 }
        );
        assert!(added.contains("-extra-2"), "{text}");
        assert_eq!(added.contains("-extra-1"), !flags.is_empty(), "{text}");
        assert!(!text.contains(SHARED), "{text}");
    }
    assert_eq!(fs::read_dir(&s.0).unwrap().count(), 2);
}

#[test]
fn invalid_or_contradictory_exports_fail_before_printing_any_changes() {
    let s = State::new();
    s.ok(common::CREATE);
    let original = fs::read(s.file()).unwrap();
    let before = s.0.join("before.json");
    let after = s.0.join("after.json");
    let args = [
        "plan",
        "preview",
        before.to_str().unwrap(),
        after.to_str().unwrap(),
    ];
    fs::write(&before, closure(OLD, REMOVED).to_string()).unwrap();
    let valid = closure(NEW, ADDED);
    fs::write(&after, valid.to_string()).unwrap();
    s.ok(&args);
    let reject = |data: String| {
        fs::write(&after, &data).unwrap();
        let out = s.cli(&args).output().unwrap();
        assert!(
            !out.status.success() && out.stdout.is_empty() && !out.stderr.is_empty(),
            "{data}: {out:?}"
        );
    };
    const OTHER: &str = "/nix/store/66666666666666666666666666666666-nixos-system-other";
    const EXTRA: &str = "/nix/store/77777777777777777777777777777777-extra";
    for (path, value) in [
        (ADDED, json!({"narSize":20,"references":[SHARED, REMOVED]})),
        (ADDED, json!({"narSize":0,"references":[SHARED]})),
        (SHARED, json!({"narSize":11,"references":[]})),
        (OTHER, json!({"narSize":100,"references":[SHARED]})),
    ] {
        let mut bad = valid.clone();
        bad[path] = value;
        reject(bad.to_string());
    }
    let mut inconsistent = valid.clone();
    inconsistent[NEW]["references"] = json!([SHARED]);
    inconsistent[SHARED]["references"] = json!([ADDED]);
    inconsistent[ADDED]["references"] = json!([]);
    reject(inconsistent.to_string());

    // Every island member is referenced, but neither is reachable from NEW.
    let mut island = valid.clone();
    island[NEW]["references"] = json!([NEW, SHARED]);
    island[ADDED]["references"] = json!([EXTRA]);
    island[EXTRA] = json!({"narSize":20,"references":[ADDED]});
    reject(island.to_string());
    reject(closure(EXTRA, ADDED).to_string());
    reject(closure(NEW, "/tmp/package").to_string());
    reject(format!("{valid} {{}}"));
    reject(format!(
        r#"{{"{NEW}":{},{}"#,
        valid[NEW],
        &valid.to_string()[1..]
    ));

    let link = s.0.join("link");
    std::os::unix::fs::symlink(&before, &link).unwrap();
    for file in [&s.0, &link] {
        s.fails(&["plan", "preview", file.to_str().unwrap(), args[2]]);
    }
    let mut baseline = closure(OLD, REMOVED);
    baseline[SHARED]["narHash"] = "sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into();
    fs::write(&before, baseline.to_string()).unwrap();
    let mut conflicting = valid;
    conflicting[SHARED]["narHash"] = baseline[SHARED]["narHash"].clone();
    fs::write(&after, conflicting.to_string()).unwrap();
    s.ok(&args);
    conflicting[SHARED]["narHash"] = "sha256-BAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into();
    reject(conflicting.to_string());

    // The size guard must reject the sparse file before JSON decoding.
    fs::File::create(&after)
        .unwrap()
        .set_len(32 * 1024 * 1024 + 1)
        .unwrap();
    let out = s.cli(&args).output().unwrap();
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("32 MiB"),
        "{out:?}"
    );
    assert_eq!(original, fs::read(s.file()).unwrap());
}

fn config(root: &str, package: &str, target: &str) -> Value {
    json!({"schema":1,"system":root,"packages":[SHARED,package],"services":{
        "worker@.service":{"unit":SHARED,"wantedBy":[target],"requiredBy":[]}
    },"boot":{"kernel":SHARED,"initrd":null,"loader":"grub"}})
}
#[test]
fn config_preview_separates_packages_service_dependencies_and_boot_without_state() {
    let s = State::new();
    let before = config(OLD, REMOVED, "basic.target");
    let mut after = config(NEW, ADDED, "multi-user.target");
    after["boot"]["loader"] = "systemd-boot".into();
    after["boot"]["initrd"] = ADDED.into();
    after["services"]["new.service"] = json!({"unit":ADDED,"wantedBy":[],"requiredBy":[]});
    for (name, v) in [("old", before), ("new", after)] {
        fs::write(s.0.join(name), v.to_string()).unwrap();
    }
    let text = common::success(
        s.cli(&["plan", "preview", "--config", "old", "new"])
            .current_dir(&s.0)
            .env_clear()
            .output()
            .unwrap(),
    );
    for part in [
        "Unverified",
        OLD,
        NEW,
        ADDED,
        REMOVED,
        "Changed service: worker@.service",
        "Added service: new.service",
        "basic.target",
        "multi-user.target",
        "grub -> systemd-boot",
        "Initrd: disabled ->",
        "Next boot: unknown",
    ] {
        assert!(text.contains(part), "{text}");
    }
    assert!(!s.file().exists());
}
#[test]
fn invalid_configuration_exports_never_emit_partial_reports() {
    let s = State::new();
    let before = config(OLD, REMOVED, "basic.target");
    let after = config(NEW, ADDED, "basic.target");
    fs::write(s.0.join("old"), before.to_string()).unwrap();
    for invalid in [
        after.to_string().replace(NEW,OLD),
        after.to_string().replace("worker@.service","evil\\n.service"),
        after.to_string().replace("basic.target","/foo.target"),
        after.to_string().replace("basic.target","basic.target\\u001b"),
        after.to_string().replace("\"schema\":1","\"schema\":2"),
        after.to_string().replace("\"initrd\":null,",""),
        after.to_string().replace("\"services\":{","\"services\":{\"worker@.service\":{\"unit\":\"bad\",\"wantedBy\":[],\"requiredBy\":[]},"),
        after.to_string().replace(ADDED,SHARED),
        after.to_string().replace(ADDED,"/tmp/not-store"),
        after.to_string().replace("\"schema\":1","\"schema\":1,\"command\":\"private-value\"")
    ]{
        fs::write(s.0.join("new"),&invalid).unwrap();
        let out=s.cli(&["plan","preview","--config","old","new"]).current_dir(&s.0).output().unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(),"{invalid}");
        assert!(!String::from_utf8_lossy(&out.stderr).contains("private-value"));
    }
}
