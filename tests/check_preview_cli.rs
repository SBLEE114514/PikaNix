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

fn why_nodes(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| line.starts_with("/nix/store/"))
        .collect()
}

#[test]
fn duplicate_keys_reject_entry_paths_and_known_fields_but_ignore_extra_metadata() {
    let s = State::new();
    let key = |value: &str| serde_json::to_string(value).unwrap();
    let references = format!("[{},{}]", key(OLD), key(REMOVED));
    let root = format!(r#"{{"narSize":100,"references":{references}}}"#);
    let package = json!({"narSize":20,"references":[SHARED]}).to_string();
    let shared = json!({"narSize":10,"references":[]}).to_string();
    let valid = format!(
        "{{{}:{root},{}:{package},{}:{shared}}}",
        key(OLD),
        key(REMOVED),
        key(SHARED)
    );
    let write = |file: &str, data: &str| fs::write(s.0.join(file), data).unwrap();
    let run = |file: &str, target: &str| {
        s.cli(&["plan", "why", file, target])
            .env_clear()
            .current_dir(&s.0)
            .output()
            .unwrap()
    };
    write("valid.json", &valid);
    let expected = common::success(run("valid.json", SHARED));
    assert_eq!(why_nodes(&expected), [OLD, REMOVED, SHARED]);

    // Extra metadata is ignored as a map: duplicate keys inside it neither
    // block decoding nor change the chain or preview result.
    let metadata = root.replacen("}", r#","registrationTime":456,"registrationTime":123}"#, 1);
    assert_ne!(metadata, root);
    let extra = valid.replace(&root, &metadata);
    assert_ne!(extra, valid);
    write("extra.json", &extra);
    assert_eq!(common::success(run("extra.json", SHARED)), expected);
    let preview = |file: &str| {
        let path = s.0.join(file);
        let path = path.to_str().unwrap();
        common::success(
            s.cli(&["plan", "preview", path, path])
                .env_clear()
                .output()
                .unwrap(),
        )
    };
    assert_eq!(preview("extra.json"), preview("valid.json"));

    // Duplicate top-level entry paths and known fields are rejected before
    // any part of a chain is written.
    let duplicate_entry = format!("{{{}:{root},{}", key(OLD), &valid[1..]);
    let duplicate_narsize = valid.replace(
        &root,
        &root.replacen(r#""narSize":100"#, r#""narSize":100,"narSize":101"#, 1),
    );
    let duplicate_narhash = valid.replace(
        &root,
        &root.replacen(
            r#""narSize":100"#,
            r#""narSize":100,"narHash":"sha256-A","narHash":"sha256-B""#,
            1,
        ),
    );
    let duplicate_references = valid.replace(
        &root,
        &root.replacen(
            &format!(r#""references":{references}"#),
            &format!(r#""references":{references},"references":{references}"#),
            1,
        ),
    );
    for (file, data) in [
        ("entry.json", duplicate_entry),
        ("narsize.json", duplicate_narsize),
        ("narhash.json", duplicate_narhash),
        ("references.json", duplicate_references),
    ] {
        assert_ne!(data, valid, "{file}");
        write(file, &data);
        let out = run(file, SHARED);
        assert!(
            !out.status.success() && out.stdout.is_empty() && !out.stderr.is_empty(),
            "{file}: {out:?}"
        );
    }
    assert!(!s.0.join("pikanix").exists());
    assert!(!s.file().exists());
}

#[test]
fn why_finds_an_exact_shortest_reference_chain() {
    let s = State::new();
    fs::write(s.0.join("a.json"), closure(OLD, REMOVED).to_string()).unwrap();
    let out = s
        .cli(&["plan", "why", "a.json", SHARED])
        .env_clear()
        .current_dir(&s.0)
        .output()
        .unwrap();
    let text = common::success(out);
    assert_eq!(why_nodes(&text), [OLD, REMOVED, SHARED]);
    assert!(text.contains("Unverified"), "{text}");
    assert!(text.contains("Reference edges: 2"), "{text}");
    assert_eq!(fs::read_dir(&s.0).unwrap().count(), 1);
    assert!(!s.file().exists());
}

#[test]
fn why_handles_ties_cycles_and_missing_paths() {
    let s = State::new();
    const A: &str = "/nix/store/44444444444444444444444444444444-alpha";
    const B: &str = "/nix/store/55555555555555555555555555555555-beta";
    const C: &str = "/nix/store/66666666666666666666666666666666-gamma";
    const D: &str = "/nix/store/77777777777777777777777777777777-delta";
    const TARGET: &str = "/nix/store/88888888888888888888888888888888-target";
    // OLD -> A -> TARGET and OLD -> B -> TARGET tie at two edges; A <-> B
    // is a reachable cycle and OLD -> C -> D -> TARGET is longer.
    let graph = |reversed: bool| {
        let refs = |items: &[&str]| {
            let mut values = items.to_vec();
            if reversed {
                values.reverse();
            }
            json!(values)
        };
        let mut entries = [
            (
                OLD,
                json!({"narSize": 100, "references": refs(&[OLD, A, B, C])}),
            ),
            (A, json!({"narSize": 20, "references": refs(&[B, TARGET])})),
            (B, json!({"narSize": 20, "references": refs(&[A, TARGET])})),
            (C, json!({"narSize": 20, "references": refs(&[D])})),
            (D, json!({"narSize": 20, "references": refs(&[TARGET])})),
            (TARGET, json!({"narSize": 10, "references": refs(&[])})),
        ];
        if reversed {
            entries.reverse();
        }
        let mut text = String::from("{");
        for (index, (path, entry)) in entries.iter().enumerate() {
            if index > 0 {
                text.push(',');
            }
            text.push_str(&serde_json::to_string(path).unwrap());
            text.push(':');
            text.push_str(&entry.to_string());
        }
        text.push('}');
        text
    };
    fs::write(s.0.join("forward.json"), graph(false)).unwrap();
    fs::write(s.0.join("reverse.json"), graph(true)).unwrap();
    let run = |file: &str, target: &str| {
        s.cli(&["plan", "why", file, target])
            .env_clear()
            .current_dir(&s.0)
            .output()
            .unwrap()
    };
    let forward = common::success(run("forward.json", TARGET));
    assert_eq!(why_nodes(&forward), [OLD, A, TARGET]);
    assert!(forward.contains("Reference edges: 2"), "{forward}");
    assert_eq!(forward, common::success(run("reverse.json", TARGET)));

    // The root itself is a one-node chain even though it references itself.
    let root = common::success(run("forward.json", OLD));
    assert_eq!(why_nodes(&root), [OLD]);
    assert!(root.contains("Reference edges: 0"), "{root}");

    // A long chain is followed iteratively from the root to its last node.
    let node = |i: usize| format!("/nix/store/00000000000000000000000000000000-node-{i:04}");
    let mut long = serde_json::Map::new();
    long.insert(
        OLD.to_owned(),
        json!({"narSize": 100, "references": [node(0)]}),
    );
    for i in 0..1000 {
        let references = if i + 1 < 1000 {
            json!([node(i + 1)])
        } else {
            json!([])
        };
        long.insert(node(i), json!({"narSize": 20, "references": references}));
    }
    fs::write(s.0.join("long.json"), Value::Object(long).to_string()).unwrap();
    let last = node(999);
    let chain = common::success(run("long.json", &last));
    let nodes = why_nodes(&chain);
    assert_eq!(nodes.len(), 1001);
    assert_eq!(nodes.first(), Some(&OLD));
    assert_eq!(nodes.last(), Some(&last.as_str()));
    assert!(chain.contains("Reference edges: 1000"), "{chain}");

    // Exact Store paths only: short names, subpaths, another hash with the
    // same name and paths absent from the export are never guessed.
    fs::write(s.0.join("short.json"), closure(OLD, REMOVED).to_string()).unwrap();
    for target in [
        "/nix/store/99999999999999999999999999999999-shared".to_owned(),
        "shared".to_owned(),
        format!("{SHARED}/bin/rg"),
        ADDED.to_owned(),
    ] {
        let out = run("short.json", &target);
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{target}: {out:?}"
        );
        let message = String::from_utf8_lossy(&out.stderr);
        assert!(
            message.contains("not in this export"),
            "{target}: {message}"
        );
    }

    // Broken exports never print a partial chain.
    let valid = closure(OLD, REMOVED);
    let mut missing = valid.clone();
    missing[REMOVED]["references"] =
        json!(["/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-missing"]);
    let mut second_root = valid.clone();
    second_root[ADDED] = json!({"narSize": 20, "references": []});
    let valid_text = valid.to_string();
    let broken = [
        missing.to_string(),
        format!(r#"{{"{OLD}":{},{}"#, valid[OLD], &valid_text[1..]),
        second_root.to_string(),
        closure(ADDED, SHARED).to_string(),
        format!("{valid_text} {{}}"),
        valid_text[..40].to_owned(),
    ];
    for data in broken {
        fs::write(s.0.join("bad.json"), &data).unwrap();
        let out = run("bad.json", SHARED);
        assert!(
            !out.status.success() && out.stdout.is_empty() && !out.stderr.is_empty(),
            "{data}: {out:?}"
        );
    }
    assert!(!s.0.join("pikanix").exists());
    assert!(!s.file().exists());
}

#[test]
fn why_program_never_executes_or_skips_a_shadowing_binary() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    const RG: &str = "/nix/store/99999999999999999999999999999999-ripgrep-15";
    let s = State::new();
    let export = json!({
        OLD: {"narSize": 100, "references": [OLD, RG]},
        (RG): {"narSize": 20, "references": []},
    });
    fs::write(s.0.join("why.json"), export.to_string()).unwrap();
    let run = |args: &[&str], path: Option<&std::path::Path>| {
        let mut command = s.cli(args);
        command.env_clear().current_dir(&s.0);
        if let Some(path) = path {
            command.env("PATH", path);
        }
        command.output().unwrap()
    };
    let stderr = |out: &std::process::Output| String::from_utf8_lossy(&out.stderr).into_owned();

    // The export is valid and the exact-path mode does not consult PATH.
    let exact = common::success(run(&["plan", "why", "why.json", RG], None));
    assert_eq!(why_nodes(&exact), [OLD, RG]);

    let shadow = s.0.join("shadow");
    let other = s.0.join("other");
    let unrelated = s.0.join("unrelated");
    for dir in [&shadow, &other, &unrelated] {
        fs::create_dir(dir).unwrap();
    }
    let marker = s.0.join("ran");
    let other_marker = s.0.join("other-ran");
    for (dir, marker) in [(&shadow, &marker), (&other, &other_marker)] {
        let script = dir.join("rg");
        fs::write(
            &script,
            format!("#!/bin/sh\nprintf ran > '{}'\n", marker.display()),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    // Run the script through its interpreter so a concurrent test spawning a
    // child cannot make this control fail with ETXTBSY before files close.
    let control = Command::new("/bin/sh")
        .arg(shadow.join("rg"))
        .env_clear()
        .output()
        .unwrap();
    assert!(control.status.success(), "{control:?}");
    assert!(marker.exists());
    fs::remove_file(&marker).unwrap();

    // The first hit is outside the Store. The export does contain ripgrep,
    // but plan why must neither run the shadow nor fall through to it.
    let search = std::env::join_paths([&shadow, &other, &unrelated]).unwrap();
    let out = run(
        &["plan", "why", "why.json", "--program", "rg"],
        Some(std::path::Path::new(&search)),
    );
    assert!(!out.status.success(), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    let text = stderr(&out);
    assert!(text.contains("outside /nix/store"), "{text}");
    assert!(text.contains(&format!("{:?}", shadow.join("rg"))), "{text}");
    assert!(!text.contains("other"), "{text}");
    assert!(!text.contains("unrelated"), "{text}");
    assert!(
        !text.contains(RG) && !text.contains("Reference edges"),
        "{text}"
    );
    assert!(!marker.exists());
    assert!(!other_marker.exists());

    // A valid --program argument that cannot be located fails at the lookup,
    // distinct from an unknown option or missing argument parse error.
    let missing = run(&["plan", "why", "why.json", "--program", "rg"], None);
    assert_eq!(missing.status.code(), Some(1), "{missing:?}");
    assert!(missing.stdout.is_empty(), "{missing:?}");
    let text = stderr(&missing);
    assert!(text.contains("missing PATH"), "{text}");
    assert!(!text.contains("unexpected argument"), "{text}");

    let empty = s.0.join("empty");
    fs::create_dir(&empty).unwrap();
    let empty_path = std::env::join_paths([&empty]).unwrap();
    let miss = run(
        &["plan", "why", "why.json", "--program", "rg"],
        Some(std::path::Path::new(&empty_path)),
    );
    assert_eq!(miss.status.code(), Some(1), "{miss:?}");
    assert!(miss.stdout.is_empty(), "{miss:?}");
    let text = stderr(&miss);
    assert!(
        text.contains("no executable") && text.contains("\"rg\""),
        "{text}"
    );
    assert!(!text.contains("Reference edges"), "{text}");

    // Exactly one target is required.
    let none = run(&["plan", "why", "why.json"], None);
    assert_eq!(none.status.code(), Some(2), "{none:?}");
    assert!(none.stdout.is_empty(), "{none:?}");
    let text = stderr(&none);
    assert!(
        text.contains("required") && text.contains("--program"),
        "{text}"
    );

    let both = run(&["plan", "why", "why.json", RG, "--program", "rg"], None);
    assert_eq!(both.status.code(), Some(2), "{both:?}");
    assert!(both.stdout.is_empty(), "{both:?}");
    let text = stderr(&both);
    assert!(text.contains("--program"), "{text}");
    assert!(!text.contains("unexpected argument"), "{text}");

    // An executable subpath is not a member and is never guessed or trimmed.
    let subpath = format!("{RG}/bin/rg");
    let out = run(&["plan", "why", "why.json", &subpath], None);
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    assert!(
        stderr(&out).contains("not in this export"),
        "{}",
        stderr(&out)
    );

    // A path-like program name is rejected instead of being treated as a path.
    let out = run(
        &["plan", "why", "why.json", "--program", &subpath],
        Some(std::path::Path::new(&search)),
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    let text = stderr(&out);
    assert!(text.contains("program name"), "{text}");
    assert!(!text.contains("unexpected argument"), "{text}");

    assert!(!s.0.join("pikanix").exists());
    assert!(!s.file().exists());
}
