//! Compare an available executable with a reviewed package. Never run a
//! command, read shell start-up files or evaluate a project to do this.
use crate::application::environment::{Declaration, Scope};
use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{Access, AtFlags, CWD, accessat},
    io::Errno,
};
use std::{
    env, fs,
    io::ErrorKind,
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

fn verify_first(
    dirs: impl IntoIterator<Item = PathBuf>,
    binary: &str,
    expected: &Path,
) -> Executable {
    for dir in dirs {
        let path = dir.join(binary);
        // Absent entries and non-executable files do not shadow the next
        // directory. A link loop or an I/O error leaves precedence unknown.
        match fs::metadata(&path) {
            Ok(meta) if !meta.is_file() => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::PermissionDenied
                ) =>
            {
                continue;
            }
            Err(_) => return Executable::SearchFailed(path),
            Ok(_) => {}
        }
        match accessat(CWD, &path, Access::EXEC_OK, AtFlags::EACCESS) {
            Ok(()) => {}
            Err(Errno::ACCESS) => continue,
            Err(_) => return Executable::SearchFailed(path),
        }
        // Preserve the observed path even if GC removed the original output.
        // The first executable decides, including when comparison fails.
        return match (fs::canonicalize(&path), fs::canonicalize(expected)) {
            (Ok(found), Ok(target)) if found == target => Executable::Matches(path),
            (Ok(_), Ok(_)) => Executable::Different(path),
            _ => Executable::Unverified(path),
        };
    }
    Executable::Unavailable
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
        assert_eq!(check(), Executable::Matches(linked));
        fs::remove_file(&original).unwrap();
        assert_eq!(check(), Executable::Unavailable);
        fs::set_permissions(&shadow, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(check(), Executable::Unverified(shadow));
        assert!(!marker.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
