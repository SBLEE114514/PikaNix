use super::*;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const SYSTEM: &str = "/nix/store/00000000000000000000000000000000-nixos-system-host";
const TOOLS: &str = "/nix/store/11111111111111111111111111111111-system-path";
const WRAPPER: &str = "/nix/store/22222222222222222222222222222222-wrapper";

fn executable(path: &Path, script: &str) {
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn fixture(run: impl FnOnce(&Path, &Path, &Path)) {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("pikanix-origin-{}-{unique}", std::process::id()));
    fs::create_dir(&base).unwrap();
    let system = base.join(&SYSTEM[1..]);
    let bin = base.join(&TOOLS[1..]).join("bin");
    let wrapper = base.join(&WRAPPER[1..]).join("libexec/rg");
    fs::create_dir_all(&system).unwrap();
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
    symlink(TOOLS, system.join("sw")).unwrap();
    let marker = base.join("executed");
    executable(
        &wrapper,
        &format!("#!/bin/sh\n: > '{}'\nexec /bin/false\n", marker.display()),
    );
    symlink(
        format!("../../{}/./libexec/rg", &WRAPPER["/nix/store/".len()..]),
        bin.join("rg"),
    )
    .unwrap();
    run(&base, &bin, &wrapper);
    assert!(!marker.exists());
    fs::remove_dir_all(base).unwrap();
}

fn observe(base: &Path, name: &str) -> Option<Hit> {
    walk(
        &System::pin(base, SYSTEM)?,
        name,
        Instant::now() + Duration::from_secs(10),
    )
}

fn check(base: &Path, name: &str) -> Option<String> {
    System::pin(base, SYSTEM)?.output(name, Instant::now() + Duration::from_secs(10))
}

#[test]
fn resolves_absolute_and_relative_links_to_the_wrapper_without_running_it() {
    fixture(|base, bin, wrapper| {
        assert_eq!(check(base, "rg").as_deref(), Some(WRAPPER));
        executable(&bin.join("direct"), "");
        assert_eq!(check(base, "direct").as_deref(), Some(TOOLS));
        assert!(
            System::pin(base, SYSTEM)
                .unwrap()
                .output("rg", Instant::now())
                .is_none()
        );
        fs::set_permissions(wrapper, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(check(base, "rg"), None);
    });
}

#[test]
fn refuses_escape_even_if_the_path_reenters_the_store_and_ends_at_a_valid_program() {
    fixture(|base, bin, _| {
        let target = &WRAPPER["/nix/store/".len()..];
        for (name, link) in [
            ("relative", format!("../../../store/{target}/libexec/rg")),
            (
                "absolute",
                format!("/nix/store/../store/{target}/libexec/rg"),
            ),
            ("external", "/home/user/rg".to_owned()),
            ("directory", format!("{WRAPPER}/libexec")),
            ("trailing", format!("{WRAPPER}/libexec/rg/")),
            ("loop", "loop".to_owned()),
        ] {
            symlink(link, bin.join(name)).unwrap();
            assert_eq!(check(base, name), None, "{name}");
        }
        for entry in ["bad-name", "33333333333333333333333333333333-recipe.drv"] {
            executable(&base.join("nix/store").join(entry), "");
            symlink(format!("/nix/store/{entry}"), bin.join(entry)).unwrap();
            assert_eq!(check(base, entry), None);
        }
        assert_eq!(check(base, "absent"), None);
        // The system's sw link counts toward Linux's 40-link limit.
        for i in 0..40 {
            symlink(format!("link{}", i + 1), bin.join(format!("link{i}"))).unwrap();
        }
        executable(&bin.join("link40"), "");
        assert_eq!(check(base, "link0"), None);
        assert_eq!(check(base, "link1").as_deref(), Some(TOOLS));
    });
}

#[test]
fn a_replaced_system_cannot_use_the_previous_package_list() {
    fixture(|base, _, _| {
        let directory = base.join(&SYSTEM[1..]);
        let pinned = System::pin(base, SYSTEM).unwrap();
        fs::rename(&directory, base.join("old-system")).unwrap();
        fs::create_dir(&directory).unwrap();
        symlink(TOOLS, directory.join("sw")).unwrap();
        assert_eq!(
            pinned.output("rg", Instant::now() + Duration::from_secs(10)),
            None
        );
        assert_eq!(check(base, "rg").as_deref(), Some(WRAPPER));
    });
}

#[test]
fn rejects_replacement_of_the_file_or_an_intermediate_link_between_observations() {
    fixture(|base, bin, wrapper| {
        let first = observe(base, "rg").unwrap();
        let replacement = bin.join("new");
        executable(&replacement, "");
        fs::rename(&replacement, wrapper).unwrap();
        assert_eq!(first.confirm(observe(base, "rg").unwrap()), None);

        let first = observe(base, "rg").unwrap();
        symlink(format!("{WRAPPER}/libexec/rg"), &replacement).unwrap();
        fs::rename(&replacement, bin.join("rg")).unwrap();
        assert_eq!(first.confirm(observe(base, "rg").unwrap()), None);
        assert_eq!(check(base, "rg").as_deref(), Some(WRAPPER));
    });
}
