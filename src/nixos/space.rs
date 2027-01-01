//! Fixed, read-only disk diagnostics. A filesystem's usage includes data
//! outside the Store. An inode's allocated blocks need not be reclaimable.
mod roots;
use crate::domain::evidence::{Capacity, Facts};
use anyhow::{Result, ensure};
use rustix::fs::{
    CWD, Dir, FileType, Mode, OFlags, ResolveFlags, fstat, fstatvfs, openat2, statvfs,
};
use std::{
    collections::HashSet,
    os::fd::OwnedFd,
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn inspect(deadline: Instant) -> Result<Facts> {
    inspect_at(Path::new("/"), Path::new("/nix/store"), deadline, 300_000)
}

fn capacity(total: u64, available: u64, unit: u64) -> Option<Capacity> {
    if total == 0 || unit == 0 || available > total {
        return None;
    }
    let bytes = |blocks| u128::from(unit) * u128::from(blocks);
    Some(Capacity {
        total: bytes(total),
        available: bytes(available),
    })
}

fn inspect_at(root: &Path, store: &Path, deadline: Instant, limit: usize) -> Result<Facts> {
    ensure!(Instant::now() < deadline, "space inspection expired");
    let fs = statvfs(root)?;
    let capacity_root = capacity(fs.f_blocks, fs.f_bavail, fs.f_frsize);
    let mut filesystem = None;
    let mut allocated = None;
    if let Ok(fd) = openat2(
        CWD,
        store,
        DIRECTORY,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    ) {
        if let Ok(fs) = fstatvfs(&fd) {
            filesystem = capacity(fs.f_blocks, fs.f_bavail, fs.f_frsize);
        }
        // Reserve time for recording the filesystem report even with a short
        // executor TTL. Check this cooperative budget between metadata reads.
        let now = Instant::now();
        let budget = (deadline.saturating_duration_since(now) / 2).min(Duration::from_secs(1));
        let mut scan = Scan {
            remaining: limit,
            deadline: now + budget,
            linked: HashSet::new(),
        };
        if let Ok(blocks) = scan.directory(fd, 0) {
            allocated = Some(blocks * 512);
        }
    }
    let gc_roots = roots::count(root, deadline);
    ensure!(Instant::now() < deadline, "space inspection expired");
    Ok(Facts::Space {
        root: capacity_root,
        store: filesystem,
        allocated,
        gc_roots,
    })
}

const DIRECTORY: OFlags = OFlags::DIRECTORY
    .union(OFlags::CLOEXEC)
    .union(OFlags::RDONLY);

struct Scan {
    remaining: usize,
    deadline: Instant,
    linked: HashSet<(u64, u64)>,
}

impl Scan {
    // Pin every entry without opening file contents or traversing links.
    // Mounts inside the Store, inaccessible entries and limits all invalidate
    // the estimate. Never substitute the partial sum.
    fn directory(&mut self, fd: OwnedFd, depth: usize) -> Result<u128> {
        ensure!(depth < 32, "store scan depth exceeded");
        let mut dir = Dir::new(fd)?;
        let mut blocks = u128::try_from(dir.stat()?.st_blocks)?;
        let resolve = ResolveFlags::NO_XDEV | ResolveFlags::NO_SYMLINKS;
        loop {
            ensure!(Instant::now() < self.deadline, "store scan timed out");
            let Some(entry) = dir.read().transpose()? else {
                return Ok(blocks);
            };
            let name = entry.file_name();
            if name == c"." || name == c".." {
                continue;
            }
            ensure!(self.remaining > 0, "store scan limit exceeded");
            self.remaining -= 1;
            let child = openat2(
                dir.fd()?,
                name,
                OFlags::CLOEXEC | OFlags::PATH | OFlags::NOFOLLOW,
                Mode::empty(),
                resolve,
            )?;
            let stat = fstat(&child)?;
            if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
                let nested = openat2(child, ".", DIRECTORY, Mode::empty(), resolve)?;
                blocks += self.directory(nested, depth + 1)?;
            } else if stat.st_nlink == 1 || self.linked.insert((stat.st_dev, stat.st_ino)) {
                blocks += u128::try_from(stat.st_blocks)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{MetadataExt, symlink},
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn capacity_preserves_exact_bytes_and_rejects_inconsistent_counters() {
        assert_eq!(
            capacity(100, 9, 512),
            Some(Capacity {
                total: 51200,
                available: 4608
            })
        );
        let max = u128::from(u64::MAX) * 4096;
        assert_eq!(
            capacity(u64::MAX, u64::MAX, 4096),
            Some(Capacity {
                total: max,
                available: max
            })
        );
        assert_eq!(capacity(0, 0, 4096), None);
        assert_eq!(capacity(100, 10, 0), None);
        assert_eq!(capacity(100, 101, 4096), None);
    }

    #[test]
    fn estimates_only_store_blocks_once_without_following_links_or_disclosing_names() {
        let root = std::env::temp_dir().join(format!(
            "pikanix-space-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let store = root.join("store");
        let dir = store.join("data");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("private\nname");
        fs::write(&file, [1; 8192]).unwrap();
        fs::hard_link(&file, store.join("duplicate")).unwrap();
        let link = store.join("outside");
        symlink(&root, &link).unwrap();
        let expected = [&store, &dir, &file, &link]
            .iter()
            .map(|p| fs::symlink_metadata(p).unwrap().blocks() * 512)
            .sum::<u64>();
        let deadline = Instant::now() + Duration::from_secs(10);
        let report = inspect_at(&root, &store, deadline, 4).unwrap();
        let Facts::Space {
            root: Some(_),
            store: Some(_),
            allocated,
            gc_roots: None,
        } = report
        else {
            panic!("missing filesystem capacity");
        };
        assert_eq!(allocated, Some(u128::from(expected)));

        let limited = inspect_at(&root, &store, deadline, 3).unwrap();
        assert!(matches!(
            limited,
            Facts::Space {
                root: Some(_),
                store: Some(_),
                allocated: None,
                gc_roots: None
            }
        ));
        let bad = inspect_at(&root, &link, deadline, 10).unwrap();
        assert!(matches!(
            bad,
            Facts::Space {
                root: Some(_),
                store: None,
                allocated: None,
                gc_roots: None
            }
        ));
        assert!(inspect_at(&root, &store, Instant::now(), 4).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
