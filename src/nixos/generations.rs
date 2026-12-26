//! NixOS activation, boot and profile links describe separate facts.
//! A boot loader can override the system profile, including for one boot.
use super::policy::system_path;
use crate::domain::evidence::{BootSource, Facts};
use anyhow::{Result, ensure};
use rustix::fs::{CWD, Dir, Mode, OFlags, ResolveFlags, openat2};
use std::{
    fs,
    io::{self, Read},
    os::fd::AsFd,
    os::unix::fs::PermissionsExt,
    path::Path,
};

const PROFILES: &str = "nix/var/nix/profiles";

pub(crate) fn boot_id() -> Result<String> {
    let text = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    let id = text.strip_suffix('\n').unwrap_or(&text);
    crate::domain::evidence::validate_boot(id)?;
    Ok(id.to_owned())
}

pub(super) fn inspect(current: &str) -> Result<Facts> {
    inspect_at(Path::new("/"), current)
}

// Only inspect a validated direct system closure. In particular, never
// canonicalize or print arbitrary link targets from a broken configuration.
fn closure(root: &Path, target: &Path) -> Option<String> {
    let value = target.to_str()?;
    system_path(value).ok()?;
    fs::symlink_metadata(root.join(value.strip_prefix('/')?))
        .ok()?
        .is_dir()
        .then(|| value.to_owned())
}

fn profile(root: &Path) -> Option<(Option<u64>, String)> {
    let profiles = root.join(PROFILES);
    let target = fs::read_link(profiles.join("system")).ok()?;
    let value = target.to_str()?;
    if value.starts_with("/nix/store/") {
        return Some((None, closure(root, &target)?));
    }
    // nix-env's conventional profile link may be relative or absolute.
    let link = value
        .strip_prefix("/nix/var/nix/profiles/")
        .unwrap_or(value);
    let digits = link.strip_prefix("system-")?.strip_suffix("-link")?;
    let generation = digits.parse::<u64>().ok()?;
    if generation == 0 || generation.to_string() != digits {
        return None;
    }
    let path = fs::read_link(profiles.join(link)).ok()?;
    Some((Some(generation), closure(root, &path)?))
}

pub(super) fn read_boot_file(dir: impl AsFd, path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = fs::File::from(openat2(
        dir,
        path,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?);
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != metadata.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

// efivarfs prefixes a NUL-terminated UTF-16LE variable with its attributes.
pub(super) fn efi_string(bytes: &[u8], attributes: u32) -> Option<String> {
    let data = bytes
        .strip_prefix(&attributes.to_le_bytes())?
        .strip_suffix(&[0, 0])?;
    let (words, []) = data.as_chunks::<2>() else {
        return None;
    };
    char::decode_utf16(words.iter().map(|&b| u16::from_le_bytes(b)))
        .collect::<std::result::Result<_, _>>()
        .ok()
}

fn requested_entry(root: &Path) -> Option<(BootSource, String)> {
    let var = root
        .join("sys/firmware/efi/efivars/LoaderEntryOneShot-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f");
    match read_boot_file(CWD, &var, 1024) {
        Ok(bytes) => Some((BootSource::OneShot, efi_string(&bytes, 7)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let bytes = read_boot_file(CWD, &root.join("boot/loader/loader.conf"), 16384).ok()?;
            let config = std::str::from_utf8(&bytes).ok()?;
            if config.contains('\0') || settings(config, "preferred").next().is_some() {
                return None;
            }
            Some((BootSource::Default, unique(config, "default")?.to_owned()))
        }
        Err(_) => None,
    }
}

fn read_entry(root: &Path, id: &str) -> Option<Vec<u8>> {
    let stem = id.strip_suffix(".conf")?;
    let name = stem.strip_prefix("nixos-")?;
    if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
        return None;
    }
    let mut dir = Dir::new(
        openat2(
            CWD,
            root.join("boot/loader/entries"),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )
        .ok()?,
    )
    .ok()?;
    // A counted filename or case variant can refer to the same entry ID.
    // Decline those and stop if the directory cannot be checked completely.
    let mut found = false;
    let mut count = 0;
    for entry in dir.by_ref() {
        let entry = entry.ok()?;
        let filename = entry.file_name().to_str().ok()?;
        if matches!(filename, "." | "..") {
            continue;
        }
        count += 1;
        if count > 512 {
            return None;
        }
        let plain = filename.split_once('+').map_or(filename, |(base, _)| base);
        if filename.eq_ignore_ascii_case(id) || plain.eq_ignore_ascii_case(stem) {
            if found || filename != id {
                return None;
            }
            found = true;
        }
    }
    if !found {
        return None;
    }
    read_boot_file(dir.fd().ok()?, Path::new(id), 16384).ok()
}

// Restrict discovery to literal NixOS Type #1 entries under /boot. Neither
// firmware selection nor the active ESP can be inferred from these files.
fn boot_candidate(root: &Path) -> Option<(BootSource, String)> {
    let (source, id) = requested_entry(root)?;
    let bytes = read_entry(root, &id)?;
    let text = std::str::from_utf8(&bytes).ok()?;
    Some((source, entry_system(root, text)?))
}

pub(super) fn entry_system(root: &Path, text: &str) -> Option<String> {
    if text.contains('\0')
        || !unique(text, "linux")?.starts_with('/')
        || settings(text, "efi").next().is_some()
    {
        return None;
    }
    // NixOS puts init first. Avoid reconstructing arbitrary command lines,
    // and never include additional kernel options in the report.
    let options = unique(text, "options")?;
    if options.contains(['"', '\'', '\\']) || options.matches("init=").count() != 1 {
        return None;
    }
    let path = options
        .split_ascii_whitespace()
        .next()?
        .strip_prefix("init=")?
        .strip_suffix("/init")?;
    let system = closure(root, Path::new(path))?;
    let init = fs::symlink_metadata(root.join(path.strip_prefix('/')?).join("init")).ok()?;
    (init.is_file() && init.permissions().mode() & 0o111 != 0).then_some(system)
}

fn settings<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> {
    text.lines().filter_map(move |line| {
        let line = line.trim();
        let (name, value) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        name.eq_ignore_ascii_case(key).then_some(value.trim())
    })
}

pub(super) fn unique<'a>(text: &'a str, key: &'a str) -> Option<&'a str> {
    let mut values = settings(text, key);
    let first = values.next()?;
    values.next().is_none().then_some(first)
}

fn inspect_at(root: &Path, current: &str) -> Result<Facts> {
    system_path(current)?;
    let check_running = || -> Result<()> {
        ensure!(
            fs::read_link(root.join("run/current-system"))?.to_str() == Some(current),
            "running system changed during generation check"
        );
        Ok(())
    };
    check_running()?;
    let booted = fs::read_link(root.join("run/booted-system"))
        .ok()
        .and_then(|target| closure(root, &target));
    let (generation, profile) = profile(root)
        .map(|(generation, path)| (generation, Some(path)))
        .unwrap_or_default();
    let candidate = boot_candidate(root);
    check_running()?;
    Ok(Facts::Generations {
        booted,
        profile,
        generation,
        candidate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::symlink,
        time::{SystemTime, UNIX_EPOCH},
    };

    const A: &str = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-nixos-system-example-a";
    const B: &str = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-nixos-system-example-b";

    fn report(booted: Option<&str>, profile: Option<&str>, generation: Option<&str>) -> Facts {
        with_fixture(|root| {
            let profiles = root.join("nix/var/nix/profiles");
            if let Some(path) = booted {
                symlink(path, root.join("run/booted-system")).unwrap();
            }
            if let Some(path) = profile {
                symlink(path, profiles.join("system")).unwrap();
            }
            if let Some(path) = generation {
                symlink(path, profiles.join("system-42-link")).unwrap();
            }
        })
    }

    fn with_fixture(setup: impl FnOnce(&Path)) -> Facts {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("pikanix-generations-{}-{now}", std::process::id()));
        let profiles = root.join("nix/var/nix/profiles");
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(&profiles).unwrap();
        fs::create_dir(root.join("run")).unwrap();
        for path in [A, B] {
            fs::create_dir_all(root.join(&path[1..])).unwrap();
        }
        symlink(A, root.join("run/current-system")).unwrap();
        setup(&root);
        assert!(inspect_at(&root, B).is_err());
        let result = inspect_at(&root, A).unwrap();
        fs::remove_dir_all(&root).unwrap();
        result
    }

    const ENTRY: &str =
        "nixos-0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.conf";
    fn setup_loader(root: &Path, oneshot: Option<&str>) {
        let loader = root.join("boot/loader");
        fs::create_dir_all(loader.join("entries")).unwrap();
        fs::write(loader.join("loader.conf"), format!("default {ENTRY}\n")).unwrap();
        for (entry, path) in [(ENTRY, A), ("nixos-generation-42.conf", B)] {
            let init = root.join(&path[1..]).join("init");
            fs::write(&init, "").unwrap();
            fs::set_permissions(&init, fs::Permissions::from_mode(0o555)).unwrap();
            let entry_text = format!(
                "title NixOS\nlinux /kernel\ninitrd /initrd\noptions init={path}/init quiet private=hidden"
            );
            fs::write(loader.join("entries").join(entry), entry_text).unwrap();
        }
        if let Some(id) = oneshot {
            let vars = root.join("sys/firmware/efi/efivars");
            fs::create_dir_all(&vars).unwrap();
            let mut bytes = 7u32.to_le_bytes().to_vec();
            bytes.extend(format!("{id}\0").encode_utf16().flat_map(u16::to_le_bytes));
            fs::write(
                vars.join("LoaderEntryOneShot-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f"),
                bytes,
            )
            .unwrap();
        }
    }

    #[test]
    fn candidate_distinguishes_efi_request_from_configured_default() {
        for (id, source, path) in [
            (None, BootSource::Default, A),
            (Some("nixos-generation-42.conf"), BootSource::OneShot, B),
        ] {
            assert_eq!(
                with_fixture(|root| setup_loader(root, id)),
                Facts::Generations {
                    booted: None,
                    profile: None,
                    generation: None,
                    candidate: Some((source, path.into())),
                }
            );
        }
    }

    const UNKNOWN: Facts = Facts::Generations {
        booted: None,
        profile: None,
        generation: None,
        candidate: None,
    };

    #[test]
    fn ambiguous_or_invalid_boot_evidence_is_never_guessed() {
        for id in [
            "nixos-*",
            "../nixos-generation-42.conf",
            "nixos-missing.conf",
            "nixos-generation-42.conf\0hidden",
        ] {
            let facts = with_fixture(|root| setup_loader(root, Some(id)));
            assert_eq!(facts, UNKNOWN);
        }
        for extra in [
            " init=/private",
            "\noptions quiet",
            "\nefi /other",
            "\nefi /other\nefi /again",
            " rdinit=/other",
        ] {
            let facts = with_fixture(|root| {
                setup_loader(root, Some(ENTRY));
                fs::write(
                    root.join("boot/loader/entries").join(ENTRY),
                    format!("linux /kernel\ninitrd /initrd\noptions init={A}/init{extra}"),
                )
                .unwrap();
            });
            assert_eq!(facts, UNKNOWN);
        }
        let facts = with_fixture(|root| {
            setup_loader(root, Some(ENTRY));
            fs::write(
                root.join("boot/loader/entries")
                    .join(ENTRY.replace(".conf", "+2.conf")),
                "",
            )
            .unwrap();
        });
        assert_eq!(facts, UNKNOWN);
    }

    #[test]
    fn rejects_missing_init_and_linked_or_oversized_boot_files() {
        let facts = with_fixture(|root| {
            setup_loader(root, None);
            fs::remove_file(root.join(&A[1..]).join("init")).unwrap();
        });
        assert_eq!(facts, UNKNOWN);
        let facts = with_fixture(|root| {
            setup_loader(root, None);
            let entry = root.join("boot/loader/entries").join(ENTRY);
            fs::remove_file(&entry).unwrap();
            symlink("nixos-generation-42.conf", entry).unwrap();
        });
        assert_eq!(facts, UNKNOWN);
        let facts = with_fixture(|root| {
            setup_loader(root, None);
            fs::write(
                root.join("boot/loader/loader.conf"),
                format!("default {ENTRY}\n#{}", "x".repeat(16384)),
            )
            .unwrap();
        });
        assert_eq!(facts, UNKNOWN);
    }

    #[test]
    fn a_matching_profile_cannot_predict_the_next_boot() {
        assert_eq!(
            report(Some(A), Some("system-42-link"), Some(A)),
            Facts::Generations {
                booted: Some(A.into()),
                profile: Some(A.into()),
                generation: Some(42),
                candidate: None,
            }
        );
    }

    #[test]
    fn booted_and_profile_can_differ_from_running_independently() {
        for (booted, link, profile) in [
            (B, "/nix/var/nix/profiles/system-42-link", A),
            (A, "system-42-link", B),
        ] {
            assert_eq!(
                report(Some(booted), Some(link), Some(profile)),
                Facts::Generations {
                    booted: Some(booted.into()),
                    profile: Some(profile.into()),
                    generation: Some(42),
                    candidate: None,
                }
            );
        }
    }

    #[test]
    fn direct_profile_targets_do_not_imply_a_generation_number() {
        assert_eq!(
            report(None, Some(A), None),
            Facts::Generations {
                booted: None,
                profile: Some(A.into()),
                generation: None,
                candidate: None,
            }
        );
    }

    #[test]
    fn absent_dangling_and_untrusted_links_are_not_reported_as_evidence() {
        let dangling = format!("{A}-missing");
        for (booted, profile, generation) in [
            (None, None, None),
            (Some(dangling.as_str()), Some("system-42-link"), None),
            (
                Some("/tmp/private"),
                Some("../profiles/system-42-link"),
                Some(A),
            ),
            (
                Some("/run/current-system"),
                Some("system-42-link"),
                Some("/tmp/private\n"),
            ),
            (Some("/not/a/system"), Some("system-042-link"), Some(A)),
        ] {
            assert_eq!(report(booted, profile, generation), UNKNOWN);
        }
    }
}
