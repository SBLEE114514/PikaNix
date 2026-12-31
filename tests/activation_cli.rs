mod common;

use common::State;

const INSTANCE: &str = "0123456789abcdef0123456789abcdef";
const CANDIDATE: &str = "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-nixos-system-trial";

#[test]
fn recovery_is_read_only_and_never_accepts_an_approval_or_new_candidate() {
    let s = State::new();
    let help = s.ok(&["activation", "recovery", "--help"]);
    assert!(
        help.contains("without saving") && help.contains("rollback"),
        "{help}"
    );
    for args in [
        &[INSTANCE][..],
        &["--candidate", CANDIDATE],
        &["--owner", "1000"],
        &["--action", "restore"],
        &["--apply"],
    ] {
        let out = s
            .cli(&["activation", "recovery"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(out.stdout.is_empty());
    }
    assert!(!s.file().exists());
}

#[test]
fn boot_image_comparison_is_an_explicit_status_check_with_no_caller_supplied_files() {
    let s = State::new();
    assert!(
        s.ok(&["activation", "boot-status", "--help"])
            .contains("--verify-images")
    );
    for args in [
        &["boot-status", "--verify-images", CANDIDATE][..],
        &["boot-status", "--verify-images", "--kernel", "/file"],
        &[
            "boot",
            INSTANCE,
            "--candidate",
            CANDIDATE,
            "--verify-images",
        ],
        &["review", INSTANCE, "--verify-images"],
    ] {
        let output = s.cli(&["activation"]).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
    }
    assert!(!s.file().exists());
}

#[test]
fn inspection_flags_cannot_accidentally_save_or_approve_a_host_request() {
    let s = State::new();
    for op in [
        "prepare",
        "prepare-boot",
        "prepare-rollback",
        "prepare-boot-rollback",
    ] {
        let help = s.ok(&["activation", op, "--help"]);
        assert!(
            help.contains("--preview") && help.contains("--declarations"),
            "{help}"
        );
        let mut cmd = s.cli(&["activation", op, "--action", "audit", "--declarations"]);
        if op.ends_with("rollback") {
            cmd.arg(INSTANCE);
        } else {
            cmd.args(["--owner", "1000", "--task", "17", "--handoff", "0"]);
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("--preview"),
            "{out:?}"
        );
    }
    assert!(
        s.ok(&["activation", "review", "--help"])
            .contains("--declarations")
    );
    for op in ["test", "boot", "rollback", "boot-rollback"] {
        for flag in ["--preview", "--declarations"] {
            let out = s
                .cli(&["activation", op, INSTANCE, "--candidate", CANDIDATE, flag])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2), "{out:?}");
        }
    }
    assert!(!s.file().exists());
}

#[test]
fn no_user_authority_or_implicit_elevation_for_host_activation() {
    let s = State::new();
    let help = s.ok(&["activation", "--help"]);
    for command in [
        "build",
        "prepare",
        "show",
        "recovery",
        "revoke",
        "test",
        "reconcile",
        "prepare-boot",
        "boot",
        "prepare-boot-rollback",
        "boot-rollback",
    ] {
        assert!(help.contains(command), "{help}");
    }
    assert!(!s.ok(&["capability", "list"]).contains("activation"));
    assert!(
        !s.ok(&["proposal", "catalog", "--include-diagnostics"])
            .contains("activation")
    );
    if rustix::process::getuid().is_root() {
        return; // Privileged paths are exercised only in the NixOS test guest.
    }
    // Even a real, owner-writable local task does not authorize a host request.
    s.ok(common::CREATE);
    let before = std::fs::read(s.file()).unwrap();
    let uid = rustix::process::getuid().as_raw().to_string();
    for args in [
        &["build", "--owner", &uid][..],
        &["recovery"],
        &[
            "prepare",
            "--owner",
            &uid,
            "--task",
            "1",
            "--action",
            "trial",
            "--handoff",
            "0",
        ],
        &["show"],
        &["boot-status", "--verify-images"],
        &[
            "prepare-rollback",
            INSTANCE,
            "--action",
            "restore",
            "--preview",
        ],
        &[
            "prepare-boot-rollback",
            INSTANCE,
            "--action",
            "restore",
            "--preview",
            "--declarations",
        ],
        &["review", INSTANCE, "--declarations"],
        &["test", INSTANCE, "--candidate", CANDIDATE],
        &[
            "prepare-boot",
            "--owner",
            &uid,
            "--task",
            "1",
            "--action",
            "next",
            "--handoff",
            "0",
        ],
        &["prepare-boot-rollback", INSTANCE, "--action", "restore"],
        &["boot", INSTANCE, "--candidate", CANDIDATE],
        &["boot-rollback", INSTANCE, "--candidate", CANDIDATE],
        &["revoke", INSTANCE],
        &["reconcile", INSTANCE],
    ] {
        let out = s.cli(&["activation"]).args(args).output().unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("root"),
            "{out:?}"
        );
    }
    assert_eq!(std::fs::read(s.file()).unwrap(), before);
}

#[test]
fn do_not_accept_expressions_arbitrary_commands_or_implicit_activation() {
    let s = State::new();
    for args in [
        &[
            "activation",
            "build",
            "--owner",
            "1000",
            "--expr",
            "private",
        ][..],
        &["activation", "prepare", "--owner", "1000", "--task", "1"],
        &["activation", "test", INSTANCE],
        &["activation", "boot", INSTANCE],
        &["activation", "boot-rollback", INSTANCE],
        &[
            "activation",
            "boot",
            INSTANCE,
            "--candidate",
            CANDIDATE,
            "--reboot",
        ],
        &[
            "activation",
            "boot",
            INSTANCE,
            "--candidate",
            CANDIDATE,
            "--profile",
            "other",
        ],
        &[
            "activation",
            "prepare-boot",
            "--owner",
            "1000",
            "--task",
            "1",
        ],
        &[
            "activation",
            "test",
            INSTANCE,
            "--candidate",
            CANDIDATE,
            "--shell",
            "sh",
        ],
        &["activation", "run", INSTANCE],
    ] {
        s.fails(args);
    }
    assert!(!s.file().exists());
}
