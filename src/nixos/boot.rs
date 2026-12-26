//! Strict evidence for an administrator's boot change. The best-effort
//! generation report remains available on machines outside this subset.
mod images;
use super::generations::{efi_string, entry_system, read_boot_file, unique};
use crate::domain::evidence::{system_output, validate_boot};
use anyhow::{Context, Result, ensure};
pub(crate) use images::{Comparison, ImageReport};
use rustix::{
    fs::{CWD, Dir, Mode, OFlags, ResolveFlags, openat2},
    process::{geteuid, getuid},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
};

const MAX_ENTRIES: usize = 512;
const VARS: &str = "/sys/firmware/efi/efivars";
const LOADER: &str = "4a67b082-0a4c-41cf-b6c7-440b29bb8c4f";
const OVERRIDES: [&str; 4] = [
    "LoaderEntryOneShot-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f",
    "LoaderEntryDefault-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f",
    "LoaderBootCountPath-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f",
    "BootNext-8be4df61-93ca-11d2-aa0d-00e098032b8c",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BootFiles {
    pub entry: String,
    pub system: String,
    pub fingerprint: String,
    pub selected: Option<String>,
    entries: usize,
}

pub(super) struct Install<'a> {
    pub candidate: &'a str,
    pub reserve_rollback: bool,
}

pub(super) fn inspect(install: Option<Install<'_>>) -> Result<BootFiles> {
    ensure!(
        getuid().is_root() && geteuid().is_root(),
        "boot inspection requires root"
    );
    let boot = open_directory("/boot")?;
    let vars = open_directory(VARS)?;
    inspect_mounts(boot, vars, install)
}

fn open_directory(path: &str) -> Result<File> {
    let dir = File::from(openat2(
        CWD,
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?);
    let m = dir.metadata()?;
    ensure!(
        m.uid() == 0 && m.mode() & 0o022 == 0,
        "unsafe boot directory"
    );
    Ok(dir)
}

pub(crate) fn verify_images(
    reading: &crate::domain::activation::BootReading,
) -> Result<ImageReport> {
    ensure!(
        getuid().is_root() && geteuid().is_root(),
        "boot inspection requires root"
    );
    let boot = open_directory("/boot")?;
    images::compare(Path::new("/"), &boot, &reading.plan.entry, &reading.system)
}

fn inspect_mounts(boot: File, vars: File, install: Option<Install<'_>>) -> Result<BootFiles> {
    let mut table = String::new();
    File::open("/proc/self/mountinfo")?
        .take(1048577)
        .read_to_string(&mut table)?;
    ensure!(table.len() <= 1048576, "oversized mount table");
    mounts(&table)?;
    let (uuid, selected) = firmware(&vars)?;
    let dev = fs::metadata(format!("/dev/disk/by-partuuid/{uuid}"))?;
    ensure!(
        dev.file_type().is_block_device() && dev.rdev() == boot.metadata()?.dev(),
        "boot mount does not match the firmware ESP"
    );
    let files = inspect_files(Path::new("/"), &boot, &uuid, selected)?;
    if let Some(change) = install {
        let new = count_entries(change.candidate)?;
        let rollback = if change.reserve_rollback {
            count_entries(&files.system)?
        } else {
            0
        };
        check_capacity(&boot, files.entries, new, rollback)?;
    }
    Ok(files)
}

// The pinned NixOS installer creates loader.tmp exclusively and writes a
// new entry for each top-level specialisation. Preserve room to undo the
// change. A stale temp file must not prevent inspection or reconciliation.
fn check_capacity(boot: &File, present: usize, new: usize, rollback: usize) -> Result<()> {
    ensure!(
        matches!(read_boot_file(boot, Path::new("loader/loader.tmp"), 0), Err(e) if e.kind() == ErrorKind::NotFound),
        "inspect the unfinished loader update at /boot/loader/loader.tmp first"
    );
    ensure!(
        present + new + rollback <= MAX_ENTRIES,
        "insufficient room under the {MAX_ENTRIES}-entry inspection limit for this change and recovery"
    );
    Ok(())
}

fn count_entries(system: &str) -> Result<usize> {
    system_output(system)?;
    let bytes = read_boot_file(CWD, &Path::new(system).join("boot.json"), 2 * 1024 * 1024)
        .context("missing or unreadable NixOS boot specification")?;
    let spec = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("invalid NixOS boot specification"))?;
    spec_entries(&spec, system)
}

// Check the fields that determine whether this reader could inspect the
// resulting entries. The administrator still has to trust the installer.
fn spec_entries(spec: &serde_json::Value, system: &str) -> Result<usize> {
    let variants = spec["org.nixos.specialisation.v1"]
        .as_object()
        .context("missing NixOS specialisations")?;
    ensure!(
        variants.len() < MAX_ENTRIES,
        "too many NixOS specialisations"
    );
    for value in std::iter::once(spec).chain(variants.values()) {
        let main = &value["org.nixos.bootspec.v1"];
        let output = main["toplevel"].as_str().context("missing system output")?;
        system_output(output)?;
        ensure!(
            main["init"].as_str().and_then(|s| s.strip_suffix("/init")) == Some(output)
                && value.get("org.nixos.extra-initrd.v1").is_none()
                && value["org.nixos.systemd-boot"].get("devicetree").is_none(),
            "unsupported NixOS boot specification"
        );
        let params = main["kernelParams"]
            .as_array()
            .context("missing kernel parameters")?;
        // The BLS reader accepts at most 16 KiB per entry. Keep half
        // for other fields and measure encoded bytes, not characters.
        let bytes = "init=/init".len()
            + output.len()
            + params
                .iter()
                .filter_map(|p| p.as_str())
                .map(|s| s.len() + 1)
                .sum::<usize>();
        ensure!(
            bytes <= 8192,
            "kernel options exceed the boot inspection limit"
        );
        ensure!(
            params.iter().all(
                |p| p.as_str().is_some_and(|s| !s.contains(['"', '\'', '\\'])
                    && !s.contains(char::is_control)
                    && !s.contains("init="))
            ),
            "cannot inspect ambiguous NixOS boot options"
        );
    }
    ensure!(
        spec["org.nixos.bootspec.v1"]["toplevel"].as_str() == Some(system),
        "boot specification refers to a different system"
    );
    Ok(variants.len() + 1)
}

fn mounts(table: &str) -> Result<()> {
    let mut boot = false;
    let mut vars = false;
    for line in table.lines() {
        let (head, tail) = line.split_once(" - ").context("invalid mount table")?;
        let mut fields = head.split_ascii_whitespace().skip(3);
        let root = fields.next();
        let path = fields.next().context("missing mount path")?;
        let options = fields.next().context("missing mount options")?;
        let kind = tail.split_ascii_whitespace().next();
        match path {
            "/boot" => {
                ensure!(
                    !boot
                        && root == Some("/")
                        && kind == Some("vfat")
                        && options.split(',').any(|o| o == "rw"),
                    "expected one writable ESP at /boot"
                );
                boot = true;
            }
            VARS => {
                ensure!(
                    !vars && root == Some("/") && kind == Some("efivarfs"),
                    "untrusted EFI mount"
                );
                vars = true;
            }
            _ => ensure!(
                !path.starts_with("/boot/")
                    && path != "/efi"
                    && !path.starts_with("/efi/")
                    && !path.starts_with("/sys/firmware/efi/efivars/"),
                "unsupported boot mount layout"
            ),
        }
    }
    ensure!(boot && vars, "missing ESP or EFI variables");
    Ok(())
}

fn entry_id(name: &str) -> bool {
    name.strip_prefix("nixos-")
        .and_then(|s| s.strip_suffix(".conf"))
        .is_some_and(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

fn firmware(vars: &File) -> Result<(String, Option<String>)> {
    for key in OVERRIDES {
        ensure!(
            matches!(read_boot_file(vars, Path::new(key), 1024), Err(e) if e.kind() == ErrorKind::NotFound),
            "firmware override, boot counting or unreadable EFI variables"
        );
    }
    let read = |key: &str| -> Result<Option<String>> {
        match read_boot_file(vars, Path::new(&format!("{key}-{LOADER}")), 1024) {
            Ok(bytes) => Ok(Some(
                efi_string(&bytes, 6).context("invalid loader variable")?,
            )),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    };
    ensure!(
        read("LoaderInfo")?.is_some_and(|s| s.starts_with("systemd-boot ") && !s.contains('\0')),
        "expected systemd-boot"
    );
    let uuid = read("LoaderDevicePartUUID")?
        .context("missing ESP identifier")?
        .to_ascii_lowercase();
    validate_boot(&uuid)?;
    let selected = read("LoaderEntrySelected")?;
    ensure!(
        selected.as_deref().is_none_or(entry_id),
        "unsupported selected entry"
    );
    Ok((uuid, selected))
}

// Restrict settings to the formats emitted by the pinned NixOS builder.
// An unrecognised directive or alias could change which system is selected.
fn settings<'a>(bytes: &'a [u8], allowed: &[&str]) -> Result<&'a str> {
    let text = std::str::from_utf8(bytes)?;
    for line in text.lines() {
        let (key, value) = line.split_once(' ').context("invalid boot directive")?;
        ensure!(
            allowed.contains(&key)
                && !value.is_empty()
                && !value.contains(char::is_control)
                && unique(text, key) == Some(value),
            "ambiguous or unsupported boot directive"
        );
    }
    Ok(text)
}

fn entry_text<'a>(name: &str, bytes: &'a [u8]) -> Result<&'a str> {
    ensure!(
        name == format!("nixos-{:x}.conf", Sha256::digest(bytes)),
        "boot entry hash mismatch"
    );
    settings(
        bytes,
        &[
            "title",
            "version",
            "linux",
            "initrd",
            "options",
            "machine-id",
            "sort-key",
        ],
    )
}

fn image_name<'a>(text: &'a str, field: &'a str) -> Result<&'a str> {
    let file = unique(text, field)
        .and_then(|s| s.strip_prefix("/EFI/nixos/"))
        .context("unsupported boot image path")?;
    ensure!(
        file.ends_with(".efi")
            && file
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b)),
        "unsafe boot image path"
    );
    Ok(file)
}

fn inspect_files(
    root: &Path,
    boot: &File,
    uuid: &str,
    selected: Option<String>,
) -> Result<BootFiles> {
    let loader = read_boot_file(boot, Path::new("loader/loader.conf"), 16384)?;
    let config = settings(&loader, &["timeout", "default", "editor", "console-mode"])?;
    let entry = unique(config, "default")
        .filter(|id| entry_id(id))
        .context("expected a literal NixOS default")?;
    let mut dir = Dir::new(openat2(
        boot,
        "loader/entries",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
    )?)?;
    let mut names = Vec::new();
    for file in dir.by_ref() {
        let file = file?;
        let name = file.file_name().to_str()?;
        if !matches!(name, "." | "..") {
            ensure!(
                names.len() < MAX_ENTRIES && entry_id(name),
                "unsupported boot entry set"
            );
            names.push(name.to_owned());
        }
    }
    let entries = names.len();
    names.sort_unstable();
    let mut system = None;
    let mut hash = Sha256::new();
    let mut include = |bytes: &[u8]| {
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    };
    include(uuid.as_bytes());
    include(&loader);
    for name in names {
        let bytes = read_boot_file(dir.fd()?, Path::new(&name), 16384)?;
        let text = entry_text(&name, &bytes)?;
        for field in ["linux", "initrd"] {
            let file = image_name(text, field)?;
            // Check presence only. The fingerprint describes loader choices,
            // not the authenticity or contents of the kernel and initrd.
            let image = File::from(openat2(
                boot,
                format!("EFI/nixos/{file}"),
                OFlags::PATH | OFlags::CLOEXEC,
                Mode::empty(),
                ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
            )?)
            .metadata()?;
            ensure!(
                image.is_file() && image.len() != 0 && image.mode() & 0o022 == 0,
                "invalid boot image"
            );
        }
        let output = entry_system(root, text).context("invalid NixOS boot entry")?;
        system_output(&output)?;
        if name == entry {
            ensure!(system.replace(output).is_none(), "duplicate default entry");
        }
        include(name.as_bytes());
        include(&bytes);
    }
    Ok(BootFiles {
        entries,
        entry: entry.to_owned(),
        system: system.context("default boot entry missing")?,
        fingerprint: format!("{:x}", hash.finalize()),
        selected,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::{PermissionsExt, symlink},
        time::SystemTime,
    };

    pub(super) const SYSTEM: &str =
        "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-nixos-system-machine";
    const UUID: &str = "12345678-1234-1234-1234-123456789abc";
    const MOUNTS: &str = "11 1 8:1 / /boot rw,nosuid - vfat /dev/vda1 rw\n12 2 0:7 / /sys/firmware/efi/efivars rw - efivarfs efivarfs rw\n";

    pub(super) fn fixture(run: impl FnOnce(&Path)) {
        let id = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("pikanix-boot-{}-{id}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(root.join("loader/entries")).unwrap();
        fs::create_dir_all(root.join("EFI/nixos")).unwrap();
        for image in ["kernel.efi", "initrd.efi"] {
            let file = root.join("EFI/nixos").join(image);
            fs::write(&file, "fixture").unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o644)).unwrap();
        }
        let system = root.join(&SYSTEM[1..]);
        fs::create_dir_all(&system).unwrap();
        fs::write(system.join("init"), "").unwrap();
        fs::set_permissions(system.join("init"), fs::Permissions::from_mode(0o555)).unwrap();
        run(&root);
        fs::remove_dir_all(root).unwrap();
    }

    fn entry(root: &Path, extra: &str) -> String {
        let text = format!(
            "title NixOS\nversion Generation 1\nlinux /EFI/nixos/kernel.efi\ninitrd /EFI/nixos/initrd.efi\noptions init={SYSTEM}/init secret=private{extra}\nsort-key nixos"
        );
        let name = format!("nixos-{:x}.conf", Sha256::digest(text.as_bytes()));
        fs::write(root.join("loader/entries").join(&name), text).unwrap();
        name
    }

    fn scan(root: &Path) -> Result<BootFiles> {
        inspect_files(root, &File::open(root)?, UUID, None)
    }

    pub(super) fn image_spec(root: &Path, change: impl FnOnce(&mut serde_json::Value)) {
        let mut spec = serde_json::json!({
            "org.nixos.bootspec.v1": {
                "toplevel": SYSTEM, "init": format!("{SYSTEM}/init"),
                "kernel": format!("{SYSTEM}/bzImage"),
                "initrd": format!("{SYSTEM}/initrd"),
                "kernelParams": ["secret=private"]
            }
        });
        change(&mut spec);
        let dir = root.join(&SYSTEM[1..]);
        for file in ["initrd", "bzImage", "boot.json"] {
            let path = dir.join(file);
            let bytes = if file == "boot.json" {
                serde_json::to_vec(&spec).unwrap()
            } else {
                b"fixture".to_vec()
            };
            fs::write(&path, bytes).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o444)).unwrap();
        }
    }

    #[test]
    fn image_comparison_keeps_independent_mismatches_and_does_not_disclose_options() {
        use super::images::{Comparison, compare};
        fixture(|root| {
            let name = entry(root, "");
            let esp = File::open(root).unwrap();
            let inspect = |name: &str| compare(root, &esp, name, SYSTEM).unwrap();
            image_spec(root, |_| {});
            assert!(inspect(&name).matches());
            let extra = entry(root, " quiet");
            let report = inspect(&extra);
            assert_eq!(report.options, Comparison::Different);
            assert!(!format!("{report:?}").contains("private"));
            let kernel = root.join("EFI/nixos/kernel.efi");
            fs::write(&kernel, b"fixTure").unwrap();
            let report = inspect(&name);
            assert!(!report.matches());
            assert_eq!(report.kernel, Comparison::Different);
            assert_eq!(report.initrd, Comparison::Match);
            fs::write(root.join("EFI/nixos/initrd.efi"), b"fixture-extra").unwrap();
            assert_eq!(inspect(&name).initrd, Comparison::Different);
            fs::remove_file(&kernel).unwrap();
            symlink(root.join(&SYSTEM[1..]).join("bzImage"), &kernel).unwrap();
            assert_eq!(inspect(&name).kernel, Comparison::Unknown);
            fs::write(
                root.join("loader/entries").join(&name),
                "not the reviewed entry",
            )
            .unwrap();
            assert!(compare(root, &esp, &name, SYSTEM).is_err());
        });
    }

    #[test]
    fn image_comparison_checks_the_final_partial_block_and_rejects_unbounded_files() {
        use super::images::{Comparison, compare};
        fixture(|root| {
            let name = entry(root, "");
            let esp = File::open(root).unwrap();
            image_spec(root, |_| {});
            let source = root.join(&SYSTEM[1..]).join("bzImage");
            let kernel = root.join("EFI/nixos/kernel.efi");
            let mut data = vec![42; 65537];
            fs::set_permissions(&source, fs::Permissions::from_mode(0o644)).unwrap();
            fs::write(&source, &data).unwrap();
            fs::write(&kernel, &data).unwrap();
            let inspect = || compare(root, &esp, &name, SYSTEM).unwrap();
            assert_eq!(inspect().kernel, Comparison::Unknown);
            fs::set_permissions(&source, fs::Permissions::from_mode(0o444)).unwrap();
            assert!(inspect().matches());
            data[65536] = 43;
            fs::write(&kernel, &data).unwrap();
            assert_eq!(inspect().kernel, Comparison::Different);
            File::create(&kernel)
                .unwrap()
                .set_len(512 * 1024 * 1024 + 1)
                .unwrap();
            assert_eq!(inspect().kernel, Comparison::Unknown);
        });
    }

    #[test]
    fn image_comparison_rejects_untrusted_sources_and_skips_personalised_initrds() {
        use super::images::{Comparison, compare};
        for path in [
            "/dev/zero",
            "/nix/store/../../file",
            &format!("{SYSTEM}/../bad"),
            &format!("{SYSTEM}/alias"),
        ] {
            fixture(|root| {
                let name = entry(root, "");
                image_spec(root, |spec| {
                    let main = &mut spec["org.nixos.bootspec.v1"];
                    main["kernel"] = path.into();
                    main["initrdSecrets"] = "/do-not-run".into();
                });
                symlink("bzImage", root.join(&SYSTEM[1..]).join("alias")).unwrap();
                let report = compare(root, &File::open(root).unwrap(), &name, SYSTEM).unwrap();
                assert_eq!(report.kernel, Comparison::Unknown, "{path}");
                assert_eq!(report.initrd, Comparison::Personalized);
                assert!(!report.matches());
            })
        }
        fixture(|root| {
            let name = entry(root, "");
            image_spec(root, |spec| {
                spec["org.nixos.bootspec.v1"]["toplevel"] = "/other".into()
            });
            assert!(compare(root, &File::open(root).unwrap(), &name, SYSTEM).is_err());
        });
    }

    #[test]
    fn fingerprint_binds_the_loader_and_other_generations_without_disclosing_options() {
        fixture(|root| {
            let name = entry(root, "");
            let loader = root.join("loader/loader.conf");
            fs::write(
                &loader,
                format!("timeout 3\ndefault {name}\nconsole-mode keep\n"),
            )
            .unwrap();
            let before = scan(root).unwrap();
            assert_eq!(before.system, SYSTEM);
            assert_eq!(before.entry, name);
            assert_eq!(before.fingerprint.len(), 64);
            assert_eq!(before.fingerprint, scan(root).unwrap().fingerprint);
            let other = entry(root, " quiet");
            let after = scan(root).unwrap();
            assert_ne!(before.fingerprint, after.fingerprint);
            fs::write(&loader, format!("timeout 0\ndefault {name}\n")).unwrap();
            assert_ne!(after.fingerprint, scan(root).unwrap().fingerprint);
            fs::copy(
                root.join("loader/entries").join(other),
                root.join("loader/entries").join(name),
            )
            .unwrap();
            let error = scan(root).unwrap_err();
            assert!(!format!("{error:#}").contains("private"));
        });
    }

    #[test]
    fn leftover_loader_temp_blocks_writes_but_not_inspection() {
        fixture(|root| {
            let name = entry(root, "");
            fs::write(root.join("loader/loader.conf"), format!("default {name}\n")).unwrap();
            let boot = File::open(root).unwrap();
            let before = scan(root).unwrap();
            check_capacity(&boot, before.entries, 1, 1).unwrap();
            fs::write(root.join("loader/loader.tmp"), "partial").unwrap();
            assert_eq!(scan(root).unwrap(), before);
            assert!(check_capacity(&boot, before.entries, 1, 1).is_err());
        });
    }

    #[test]
    fn leave_room_to_register_both_the_candidate_and_the_retained_profile() {
        fixture(|root| {
            let boot = File::open(root).unwrap();
            check_capacity(&boot, 509, 1, 2).unwrap();
            assert!(check_capacity(&boot, 510, 1, 2).is_err());
            check_capacity(&boot, 510, 2, 0).unwrap();
            assert!(check_capacity(&boot, 512, 1, 0).is_err());
        });
    }

    #[test]
    fn inspect_boot_specs_including_specialisations_before_registering_a_generation() {
        let spec = serde_json::json!({
            "org.nixos.bootspec.v1": {
                "init": format!("{SYSTEM}/init"),
                "toplevel": SYSTEM,
                "kernelParams": ["quiet"]
            },
            "org.nixos.specialisation.v1": {}
        });
        let mut candidate = spec.clone();
        let entries = |value: &serde_json::Value| spec_entries(value, SYSTEM);
        assert_eq!(entries(&candidate).unwrap(), 1);
        candidate["org.nixos.specialisation.v1"]["pika"] = spec.clone();
        assert_eq!(entries(&candidate).unwrap(), 2);
        for bad in [
            "rdinit=/other",
            "bad=\"secret\"",
            "line\nbreak",
            "test\\escape",
        ] {
            let mut changed = candidate.clone();
            changed["org.nixos.specialisation.v1"]["pika"]["org.nixos.bootspec.v1"]["kernelParams"]
                [0] = bad.into();
            let error = entries(&changed).unwrap_err();
            assert!(!format!("{error:#}").contains("secret"));
        }
        let mut oversized = candidate.clone();
        oversized["org.nixos.specialisation.v1"]["pika"]["org.nixos.bootspec.v1"]["kernelParams"] =
            serde_json::json!(["x".repeat(16384)]);
        assert!(entries(&oversized).is_err());
        oversized = candidate.clone();
        oversized["org.nixos.bootspec.v1"]["kernelParams"] = serde_json::json!(["界".repeat(3000)]);
        assert!(entries(&oversized).is_err());
        candidate["org.nixos.specialisation.v1"]["pika"]["org.nixos.extra-initrd.v1"] =
            serde_json::json!({"paths":["/other"]});
        assert!(entries(&candidate).is_err());
        candidate = spec.clone();
        candidate["org.nixos.systemd-boot"] = serde_json::json!({"devicetree":"/other"});
        assert!(entries(&candidate).is_err());
        candidate = spec;
        candidate["org.nixos.bootspec.v1"]["init"] = "/other/init".into();
        assert!(entries(&candidate).is_err());
    }

    #[test]
    fn incomplete_esp_cannot_authorize_a_change() {
        fixture(|root| {
            let name = entry(root, "");
            fs::write(root.join("loader/loader.conf"), format!("default {name}\n")).unwrap();
            fs::remove_file(root.join("EFI/nixos/initrd.efi")).unwrap();
            assert!(scan(root).is_err());
        });
    }

    #[test]
    fn rejects_counted_aliased_missing_and_ambiguous_entries() {
        fixture(|root| {
            let name = entry(root, "");
            let loader = root.join("loader/loader.conf");
            for bad in [
                "default nixos-*",
                "preferred old",
                "DEFAULT old",
                "unknown old",
            ] {
                fs::write(&loader, format!("default {name}\n{bad}\n")).unwrap();
                assert!(scan(root).is_err());
            }
            fs::write(&loader, format!("default {name}\n")).unwrap();
            let entries = root.join("loader/entries");
            for bad in [
                name.replace(".conf", "+2.conf"),
                name.to_uppercase(),
                "other.conf".into(),
            ] {
                fs::write(entries.join(&bad), "bad").unwrap();
                assert!(scan(root).is_err());
                fs::remove_file(entries.join(bad)).unwrap();
            }
            fs::remove_file(entries.join(&name)).unwrap();
            assert!(scan(root).is_err());
            symlink(&loader, entries.join(name)).unwrap();
            assert!(scan(root).is_err());
        });
        for extra in [
            " init=/other",
            " rdinit=/other",
            "\noptions quiet",
            "\nefi /other",
            "\nlinux /other",
            "\0",
        ] {
            fixture(|root| {
                let name = entry(root, extra);
                fs::write(root.join("loader/loader.conf"), format!("default {name}\n")).unwrap();
                assert!(scan(root).is_err());
            });
        }
    }

    #[test]
    fn firmware_overrides_block_inspection_and_selected_is_optional_but_strict() {
        fixture(|root| {
            let vars = File::open(root).unwrap();
            let set = |key: &str, value: &str| {
                let mut bytes = 6u32.to_le_bytes().to_vec();
                bytes.extend(
                    format!("{value}\0")
                        .encode_utf16()
                        .flat_map(u16::to_le_bytes),
                );
                fs::write(root.join(format!("{key}-{LOADER}")), bytes).unwrap();
            };
            set("LoaderDevicePartUUID", UUID);
            set("LoaderInfo", "systemd-boot 262.2");
            assert_eq!(firmware(&vars).unwrap(), (UUID.into(), None));
            let name = entry(root, "");
            set("LoaderEntrySelected", &name);
            assert_eq!(firmware(&vars).unwrap().1.as_deref(), Some(name.as_str()));
            for key in OVERRIDES {
                fs::write(root.join(key), []).unwrap();
                assert!(firmware(&vars).is_err());
                fs::remove_file(root.join(key)).unwrap();
            }
            set("LoaderEntrySelected", "../private");
            assert!(firmware(&vars).is_err());
            set("LoaderEntrySelected", &name);
            set("LoaderInfo", "another loader");
            assert!(firmware(&vars).is_err());
        });
    }

    #[test]
    fn requires_one_writable_esp_and_efi_variables_without_shadow_mounts() {
        mounts(MOUNTS).unwrap();
        for invalid in [
            MOUNTS.replace("vfat", "ext4"),
            MOUNTS.replace("/boot rw", "/boot ro"),
            MOUNTS.replace("efivarfs", "tmpfs"),
            MOUNTS.replace("/ /boot", "/sub /boot"),
            format!("{MOUNTS}{MOUNTS}"),
            format!("{MOUNTS}13 1 8:2 / /boot/loader rw - vfat /dev/vdb1 rw\n"),
            format!("{MOUNTS}13 1 8:2 / /efi rw - vfat /dev/vdb1 rw\n"),
        ] {
            assert!(mounts(&invalid).is_err());
        }
    }
}
