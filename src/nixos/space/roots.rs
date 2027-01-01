//! Observe the fixed persistent root tree without invoking Nix GC or
//! following user-selected paths. Only a complete count leaves this module.
use super::DIRECTORY;
use crate::domain::evidence::{MAX_GC_ROOTS, store_name};
use anyhow::{Result, ensure};
use rustix::fs::{
    AtFlags, CWD, Dir, FileType, Mode, OFlags, Stat, StatxFlags, fstat, openat, readlinkat, statx,
};
use std::{
    collections::HashSet,
    os::fd::{AsFd, OwnedFd},
    path::Path,
    time::{Duration, Instant},
};

const PIN: OFlags = OFlags::PATH.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

// The isolated user service may lack openat2. Pin each fixed component
// separately so /run and /nix/store can be independent mounts.
fn fixed(base: &Path, path: &str) -> Result<OwnedFd> {
    let flags = PIN | OFlags::DIRECTORY;
    let mut dir = openat(CWD, base, flags, Mode::empty())?;
    for part in path.split('/') {
        dir = openat(dir, part, flags, Mode::empty())?;
    }
    Ok(dir)
}

fn mount(fd: impl AsFd) -> Result<u64> {
    let info = statx(fd, c"", AtFlags::EMPTY_PATH, StatxFlags::MNT_ID)?;
    ensure!(
        info.stx_mask & StatxFlags::MNT_ID.bits() != 0,
        "unknown mount"
    );
    Ok(info.stx_mnt_id)
}

// Only readdir names, the two fixed system links or validated Store
// basenames reach here. Check the pinned object before walking or reading it.
fn child(dir: impl AsFd, name: impl rustix::path::Arg) -> Result<OwnedFd> {
    let entry = openat(&dir, name, PIN, Mode::empty())?;
    ensure!(mount(dir)? == mount(&entry)?, "unexpected mount");
    Ok(entry)
}

pub(super) fn count(base: &Path, deadline: Instant) -> Option<usize> {
    let now = Instant::now();
    let until = now + (deadline.saturating_duration_since(now) / 2).min(Duration::from_millis(250));
    let first = Scan::read(base, until, MAX_GC_ROOTS).ok()?;
    let second = Scan::read(base, until, MAX_GC_ROOTS).ok()?;
    (first == second && Instant::now() < until).then_some(first.targets.len())
}

type Stamp = (u64, u64, i64, u64);

fn stamp(s: Stat) -> Stamp {
    (s.st_dev, s.st_ino, s.st_ctime, s.st_ctime_nsec)
}

#[derive(PartialEq)]
struct Scan<'a> {
    base: &'a Path,
    until: Instant,
    remaining: usize,
    stamps: Vec<Stamp>,
    names: Vec<u8>,
    targets: HashSet<String>,
}

impl<'a> Scan<'a> {
    fn read(base: &'a Path, until: Instant, remaining: usize) -> Result<Self> {
        let mut scan = Self {
            base,
            until,
            remaining,
            stamps: vec![],
            names: vec![],
            targets: HashSet::new(),
        };
        scan.directory(fixed(base, "nix/var/nix/gcroots")?, 0)?;
        Ok(scan)
    }

    fn directory(&mut self, fd: OwnedFd, depth: usize) -> Result<()> {
        ensure!(depth < 16, "GC root tree too deep");
        let mut dir = Dir::new(openat(
            fd,
            ".",
            DIRECTORY | OFlags::NOFOLLOW,
            Mode::empty(),
        )?)?;
        let before = stamp(dir.stat()?);
        self.stamps.push(before);
        while let Some(entry) = dir.read().transpose()? {
            ensure!(Instant::now() < self.until, "GC root scan expired");
            let name = entry.file_name();
            if name == c"." || name == c".." {
                continue;
            }
            ensure!(self.remaining > 0, "too many GC root entries");
            self.remaining -= 1;
            // A rename can leave timestamps unchanged within one clock tick.
            // Compare names only in memory for the duration of this scan.
            self.names.extend_from_slice(name.to_bytes_with_nul());
            let entry = child(dir.fd()?, name)?;
            let info = fstat(&entry)?;
            match FileType::from_raw_mode(info.st_mode) {
                FileType::Directory => self.directory(entry, depth + 1)?,
                FileType::Symlink => {
                    self.stamps.push(stamp(info));
                    self.link(entry)?;
                }
                _ => anyhow::bail!("unsupported GC root"),
            }
        }
        ensure!(stamp(dir.stat()?) == before, "GC root directory changed");
        Ok(())
    }

    fn pin(&mut self, parent: &str, name: &str) -> Result<OwnedFd> {
        let fd = child(fixed(self.base, parent)?, name)?;
        self.stamps.push(stamp(fstat(&fd)?));
        Ok(fd)
    }

    fn link(&mut self, fd: OwnedFd) -> Result<()> {
        let mut target = readlinkat(fd, c"", Vec::new())?.into_string()?;
        if matches!(
            target.as_str(),
            "/run/current-system" | "/run/booted-system"
        ) {
            let system = self.pin("run", &target["/run/".len()..])?;
            target = readlinkat(system, c"", Vec::new())?.into_string()?;
        }
        store_name(&target)?;
        let item = self.pin("nix/store", &target["/nix/store/".len()..])?;
        ensure!(
            matches!(
                FileType::from_raw_mode(fstat(item)?.st_mode),
                FileType::Directory | FileType::RegularFile
            ),
            "unsupported Store target"
        );
        self.targets.insert(target);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn gc_roots_require_a_complete_stable_tree_and_deduplicate_only_by_store_path() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("pikanix-gcroots-{}-{unique}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let roots = base.join("nix/var/nix/gcroots");
        let until = Instant::now() + Duration::from_secs(10);
        let observed = || count(&base, until);
        assert_eq!(observed(), None);
        fs::create_dir_all(roots.join("auto")).unwrap();
        assert_eq!(observed(), Some(0));
        fs::rename(base.join("nix/var"), base.join("real")).unwrap();
        symlink("../real", base.join("nix/var")).unwrap();
        assert_eq!(observed(), None);
        fs::remove_file(base.join("nix/var")).unwrap();
        fs::rename(base.join("real"), base.join("nix/var")).unwrap();
        let a = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-first";
        let b = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-second";
        fs::create_dir(base.join("run")).unwrap();
        fs::create_dir(base.join("nix/store")).unwrap();
        fs::write(base.join(&a[1..]), []).unwrap();
        fs::hard_link(base.join(&a[1..]), base.join(&b[1..])).unwrap();
        symlink(a, roots.join("direct")).unwrap();
        symlink(a, base.join("run/current-system")).unwrap();
        symlink("/run/current-system", roots.join("system")).unwrap();
        assert_eq!(observed(), Some(1));
        let first = Scan::read(&base, until, 4).unwrap();
        symlink(b, roots.join("extra")).unwrap();
        assert!(first != Scan::read(&base, until, 4).unwrap());
        assert_eq!(observed(), Some(2));
        let both = Scan::read(&base, until, 4).unwrap();
        fs::rename(roots.join("extra"), roots.join("renamed")).unwrap();
        assert!(both != Scan::read(&base, until, 4).unwrap());
        assert!(Scan::read(&base, until, 3).is_err());
        assert_eq!(count(&base, Instant::now()), None);
        let auto = roots.join("auto/private");
        symlink("/home/alice/untrusted", &auto).unwrap();
        assert_eq!(observed(), None);
        assert!(auto.is_symlink());
        fs::remove_file(&auto).unwrap();
        fs::remove_file(base.join(&a[1..])).unwrap();
        assert_eq!(observed(), None);
        assert!(roots.join("direct").is_symlink());
        fs::remove_dir_all(base).unwrap();
    }
}
