//! Compare an available executable with a reviewed package, or locate a program
//! on this process's PATH. Never run a command, read shell start-up files or
//! evaluate a project to do this.
use crate::application::environment::{Declaration, Scope};
use crate::domain::evidence::store_name;
use anyhow::{Context, Result, bail, ensure};
use rustix::{
    fs::{Access, AtFlags, CWD, accessat},
    io::Errno,
};
use std::{
    env, fs,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Executable {
    Matches(PathBuf),
    Different(PathBuf),
    Unverified(PathBuf),
    SearchFailed(PathBuf),
    Unavailable,
}

/// A single observation of the first executable on this process's PATH.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Located {
    /// Where the search found the program, before resolving symbolic links.
    pub path: PathBuf,
    /// The canonical path this observation resolved to.
    pub resolved: PathBuf,
}

fn valid_program_name(binary: &str) -> bool {
    let bytes = binary.as_bytes();
    (1..=255).contains(&bytes.len())
        && (bytes[0].is_ascii_alphanumeric() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b"_+-.".contains(c))
}

// Absent entries and non-executable files do not shadow the next directory.
// A link loop or an I/O error leaves precedence unknown.
fn first_executable(
    dirs: impl IntoIterator<Item = PathBuf>,
    binary: &str,
) -> std::result::Result<Option<(PathBuf, fs::Metadata)>, PathBuf> {
    for dir in dirs {
        let path = dir.join(binary);
        let meta = match fs::metadata(&path) {
            Ok(meta) if !meta.is_file() => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::PermissionDenied
                ) =>
            {
                continue;
            }
            Err(_) => return Err(path),
            Ok(meta) => meta,
        };
        match accessat(CWD, &path, Access::EXEC_OK, AtFlags::EACCESS) {
            Ok(()) => {}
            Err(Errno::ACCESS) => continue,
            Err(_) => return Err(path),
        }
        return Ok(Some((path, meta)));
    }
    Ok(None)
}

// Compare file identity without trusting the observed string paths.
fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

/// Locate one program name on this process's PATH without running it.
///
/// The result only describes this observation: a missing PATH, no hit, an
/// uncertain earlier entry or a hit that changes while resolving is an error,
/// never a reason to prefer a later PATH entry.
pub(crate) fn locate(binary: &str) -> Result<Located> {
    ensure!(
        valid_program_name(binary),
        "expected one ASCII program name of 1 to 255 bytes, not a path, wildcard or arguments: {binary:?}"
    );
    let paths = env::var_os("PATH").context("missing PATH")?;
    let (path, observed) = match first_executable(env::split_paths(&paths), binary) {
        Ok(Some(hit)) => hit,
        Ok(None) => bail!("no executable {binary:?} on this process's PATH"),
        Err(path) => bail!("cannot determine which {binary:?} comes first; unverified at {path:?}"),
    };
    let resolved = resolve_hit(&path, &observed)?;
    Ok(Located { path, resolved })
}

// Keep the original search observation through resolution. A profile link
// can move between checking execute access and canonicalizing the hit.
fn resolve_hit(path: &Path, observed: &fs::Metadata) -> Result<PathBuf> {
    let resolved = fs::canonicalize(path).with_context(|| format!("cannot resolve {path:?}"))?;
    let target = fs::metadata(&resolved)
        .with_context(|| format!("cannot inspect resolved path {resolved:?}"))?;
    ensure!(
        same_file(observed, &target),
        "first executable changed while resolving {path:?}"
    );
    accessat(CWD, &resolved, Access::EXEC_OK, AtFlags::EACCESS)
        .with_context(|| format!("cannot confirm execute access at {resolved:?}"))?;
    let after =
        fs::metadata(path).with_context(|| format!("first executable changed at {path:?}"))?;
    ensure!(
        same_file(observed, &after),
        "first executable changed while resolving {path:?}"
    );
    Ok(resolved)
}

impl Located {
    pub(crate) fn store_entry(&self) -> std::result::Result<&Path, &'static str> {
        store_root(&self.resolved).ok_or_else(|| {
            if self.resolved.starts_with("/nix/store") {
                "inside /nix/store without a recognizable Store entry"
            } else {
                "outside /nix/store"
            }
        })
    }
}

/// Return the first `/nix/store/<entry>` component of an already normalized
/// path. Bytes outside the entry name are never converted to text.
pub(crate) fn store_root(resolved: &Path) -> Option<&Path> {
    let entry = resolved
        .strip_prefix("/nix/store")
        .ok()?
        .components()
        .next()?;
    store_name(&format!("/nix/store/{}", entry.as_os_str().to_str()?)).ok()?;
    let store = Path::new("/nix/store");
    resolved.ancestors().find(|ancestor| {
        ancestor.parent() == Some(store) && ancestor.file_name() == Some(entry.as_os_str())
    })
}

fn verify_first(
    dirs: impl IntoIterator<Item = PathBuf>,
    binary: &str,
    expected: &Path,
) -> Executable {
    let (path, observed) = match first_executable(dirs, binary) {
        Ok(Some(hit)) => hit,
        Ok(None) => return Executable::Unavailable,
        Err(path) => return Executable::SearchFailed(path),
    };
    // Preserve the observed path even if GC removed the original output.
    // The first executable decides, including when comparison fails.
    match (resolve_hit(&path, &observed), fs::canonicalize(expected)) {
        (Ok(found), Ok(target)) if found == target => Executable::Matches(path),
        (Ok(_), Ok(_)) => Executable::Different(path),
        _ => Executable::Unverified(path),
    }
}

pub(crate) fn verify(d: &Declaration) -> Result<Executable> {
    let binary = d.source.tool.binary();
    let expected = Path::new(&d.source.output).join("bin").join(binary);
    match d.scope {
        Scope::Project | Scope::User => {
            let paths = env::var_os("PATH").context("missing PATH")?;
            Ok(verify_first(env::split_paths(&paths), binary, &expected))
        }
        Scope::System => {
            let running = super::current_system()?;
            let first = verify_first([Path::new(&running).join("sw/bin")], binary, &expected);
            ensure!(
                super::current_system()? == running,
                "running system changed"
            );
            Ok(first)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn the_first_executable_decides_and_no_untrusted_program_runs() {
        let root = env::temp_dir().join(format!(
            "pikanix-path-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        let shadow = root.join("jq");
        let original = root.join("jq-bin");
        let linked = bin.join("jq");
        let marker = root.join("must-not-run");
        fs::write(
            &original,
            format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        )
        .unwrap();
        fs::set_permissions(&original, fs::Permissions::from_mode(0o755)).unwrap();
        symlink(&original, &linked).unwrap();
        let check = || verify_first([root.clone(), bin.clone()], "jq", &original);
        assert_eq!(check(), Executable::Matches(linked.clone()));
        symlink("jq", &shadow).unwrap();
        assert_eq!(check(), Executable::SearchFailed(shadow.clone()));
        fs::remove_file(&shadow).unwrap();
        symlink("missing", &shadow).unwrap();
        assert_eq!(check(), Executable::Matches(linked.clone()));
        fs::remove_file(&shadow).unwrap();
        // A non-directory on PATH is an ordinary miss.
        assert_eq!(
            verify_first([original.clone(), bin.clone()], "jq", &original),
            Executable::Matches(linked.clone())
        );
        fs::copy(&original, &shadow).unwrap();
        assert_eq!(check(), Executable::Different(shadow.clone()));
        fs::set_permissions(&shadow, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(check(), Executable::Matches(linked.clone()));
        let (path, observed) = first_executable([bin.clone()], "jq").unwrap().unwrap();
        fs::remove_file(&linked).unwrap();
        symlink(&shadow, &linked).unwrap();
        assert!(resolve_hit(&path, &observed).is_err());
        fs::remove_file(&linked).unwrap();
        symlink(&original, &linked).unwrap();
        fs::set_permissions(&original, fs::Permissions::from_mode(0o644)).unwrap();
        let error = resolve_hit(&path, &observed).unwrap_err();
        assert!(
            error.to_string().contains("cannot confirm execute access"),
            "{error}"
        );
        // A different executable has execute permission but not the observed
        // file identity; resolution must not treat it as the same hit.
        fs::set_permissions(&original, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(resolve_hit(&path, &observed).is_ok());
        fs::set_permissions(&shadow, fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_file(&linked).unwrap();
        symlink(&shadow, &linked).unwrap();
        let error = resolve_hit(&path, &observed).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("first executable changed while resolving"),
            "{error}"
        );
        fs::remove_file(&linked).unwrap();
        symlink(&original, &linked).unwrap();
        fs::set_permissions(&shadow, fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(&original, fs::Permissions::from_mode(0o644)).unwrap();
        fs::remove_file(&original).unwrap();
        assert_eq!(check(), Executable::Unavailable);
        fs::set_permissions(&shadow, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(check(), Executable::Unverified(shadow));
        assert!(!marker.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn store_root_uses_the_first_exact_store_component() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let root = Path::new("/nix/store/11111111111111111111111111111111-ripgrep-15");
        assert_eq!(store_root(&root.join("bin/rg")), Some(root));
        assert_eq!(store_root(root), Some(root));
        let internal = Located {
            path: "rg".into(),
            resolved: "/nix/store/.links/non-entry".into(),
        };
        assert!(
            internal
                .store_entry()
                .unwrap_err()
                .starts_with("inside /nix/store")
        );
        assert_eq!(
            store_root(Path::new(
                "/tmp/nix/store/11111111111111111111111111111111-rg/bin/rg"
            )),
            None
        );
        assert_eq!(store_root(Path::new("/nix/store/bad-rg/bin/rg")), None);
        // Similar prefixes are not the Store root.
        assert_eq!(
            store_root(Path::new(
                "/nix/stores/11111111111111111111111111111111-rg/bin/rg"
            )),
            None
        );
        assert_eq!(
            store_root(Path::new(
                "/nix/store-extra/11111111111111111111111111111111-rg/rg"
            )),
            None
        );
        // Only the first Store entry counts, even below a nested directory.
        let nested = root.join("libexec/nix/store/22222222222222222222222222222222-other/bin/x");
        assert_eq!(store_root(&nested), Some(root));
        // Bytes outside the entry name need no string conversion.
        let odd = root.join("bin").join(OsStr::from_bytes(b"rg\n\x1b\xff"));
        assert_eq!(store_root(&odd), Some(root));
        // The entry name itself must be a valid Store path.
        let bad_entry = Path::new("/nix/store")
            .join(OsStr::from_bytes(b"11111111111111111111111111111111-\xff"));
        assert_eq!(store_root(&bad_entry.join("bin/rg")), None);
    }
}
