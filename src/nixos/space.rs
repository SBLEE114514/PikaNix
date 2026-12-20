//! Fixed, read-only disk diagnostics. A filesystem's usage includes data
//! outside the Store. An inode's allocated blocks need not be reclaimable.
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

pub(super) fn inspect(deadline: Instant) -> Result<String> {
    inspect_at(Path::new("/"), Path::new("/nix/store"), deadline, 300_000)
}

fn capacity(total: u64, available: u64, unit: u64) -> String {
    if total == 0 || unit == 0 || available > total {
        return "unknown".into();
    }
    let bytes = |blocks| u128::from(unit) * u128::from(blocks);
    let low = if u128::from(available) * 10 < u128::from(total) {
        "yes"
    } else {
        "no"
    };
    format!(
        "total={} B available={} B low-space={low}",
        bytes(total),
        bytes(available)
    )
}

fn inspect_at(root: &Path, store: &Path, deadline: Instant, limit: usize) -> Result<String> {
    ensure!(Instant::now() < deadline, "space inspection expired");
    let fs = statvfs(root)?;
    let root = capacity(fs.f_blocks, fs.f_bavail, fs.f_frsize);
    let mut filesystem = "unknown".into();
    let mut allocated = "unknown".into();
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
            allocated = format!("{} B", blocks * 512);
        }
    }
    ensure!(Instant::now() < deadline, "space inspection expired");
    Ok(format!(
        "Filesystem / {root} | Filesystem /nix/store {filesystem} | Store allocated estimate={allocated} | reclaimable=unknown"
    ))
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
    fn warns_below_ten_percent_of_user_available_space_without_rounding_or_overflow() {
        assert_eq!(
            capacity(100, 9, 512),
            "total=51200 B available=4608 B low-space=yes"
        );
        assert!(capacity(100, 10, 512).ends_with("low-space=no"));
        assert!(capacity(u64::MAX, u64::MAX, 4096).ends_with("low-space=no"));
        assert_eq!(capacity(0, 0, 4096), "unknown");
        assert_eq!(capacity(100, 101, 4096), "unknown");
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
        assert!(report.contains("Filesystem / total="));
        assert!(report.contains("Filesystem /nix/store total="));
        assert!(
            report.contains(&format!("Store allocated estimate={expected} B")),
            "{report}"
        );
        assert!(report.contains("reclaimable=unknown"));
        assert!(report.len() <= 2048 && !report.contains(char::is_control));
        assert!(!report.contains("private"));

        let limited = inspect_at(&root, &store, deadline, 3).unwrap();
        assert!(limited.contains("Store allocated estimate=unknown"));
        let bad = inspect_at(&root, &link, deadline, 10).unwrap();
        assert!(bad.contains("Filesystem /nix/store unknown"));
        assert!(bad.contains("Store allocated estimate=unknown"));
        assert!(inspect_at(&root, &store, Instant::now(), 4).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
