//! Compare an available executable with a reviewed package. Never run a
//! command, read shell start-up files or evaluate a project to do this.
use crate::application::environment::{Declaration, Scope};
use anyhow::{Context, Result, ensure};
use rustix::fs::{Access, AtFlags, CWD, accessat};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn verify_first(
    dirs: impl IntoIterator<Item = PathBuf>,
    binary: &str,
    expected: &Path,
) -> Result<()> {
    let target = fs::canonicalize(expected).context("trial output unavailable")?;
    for dir in dirs {
        let path = dir.join(binary);
        if !path.is_file() || accessat(CWD, &path, Access::EXEC_OK, AtFlags::EACCESS).is_err() {
            continue;
        }
        ensure!(
            fs::canonicalize(&path)? == target,
            "another {binary} takes precedence"
        );
        return Ok(());
    }
    anyhow::bail!("{binary} unavailable")
}

pub(crate) fn verify(d: &Declaration) -> Result<&'static str> {
    let binary = d.source.tool.binary();
    let expected = Path::new(&d.source.output).join("bin").join(binary);
    match d.scope {
        Scope::Project | Scope::User => {
            let paths = env::var_os("PATH").context("missing PATH")?;
            verify_first(env::split_paths(&paths), binary, &expected)?;
            Ok("this process's PATH")
        }
        Scope::System => {
            let running = super::current_system()?;
            verify_first([Path::new(&running).join("sw/bin")], binary, &expected)?;
            ensure!(
                super::current_system()? == running,
                "running system changed"
            );
            Ok("the running system's sw/bin")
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
        check().unwrap();
        fs::copy(&original, &shadow).unwrap();
        assert!(check().is_err());
        fs::set_permissions(&shadow, fs::Permissions::from_mode(0o644)).unwrap();
        check().unwrap();
        fs::remove_file(&original).unwrap();
        assert!(check().is_err());
        assert!(!marker.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
