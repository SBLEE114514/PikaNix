//! Follow only pinned Store components, including when a link is absolute.
use crate::{domain::evidence::valid_program_output, nixos::config::Installed};
use rustix::fs::{
    AtFlags, CWD, FileType, Mode, OFlags, Statx, StatxFlags, openat, readlinkat_raw, statx,
};
use std::{
    collections::BTreeSet,
    fs::File,
    os::fd::{AsRawFd, OwnedFd},
    path::Path,
    time::Instant,
};

const PIN: OFlags = OFlags::PATH.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const MAX_COMPONENTS: usize = 128;

// Hold the system directory used for the manifest until the last query.
pub(super) struct System<'a> {
    path: &'a str,
    store: OwnedFd,
    dir: File,
    stamp: Stamp,
}

impl<'a> System<'a> {
    pub(super) fn pin(base: &Path, path: &'a str) -> Option<Self> {
        let flags = PIN | OFlags::DIRECTORY;
        let root = openat(CWD, base, flags, Mode::empty()).ok()?;
        let nix = openat(root, "nix", flags, Mode::empty()).ok()?;
        let store = openat(nix, "store", flags, Mode::empty()).ok()?;
        let dir = openat(
            &store,
            path.strip_prefix("/nix/store/")?,
            flags,
            Mode::empty(),
        )
        .ok()?;
        let stamp = stamp(info(&dir)?);
        if stamp.0 != info(&store)?.stx_mnt_id {
            return None;
        }
        Some(Self {
            path,
            store,
            dir: dir.into(),
            stamp,
        })
    }

    pub(super) fn packages(&self, digest: &str, deadline: Instant) -> Option<BTreeSet<String>> {
        Installed::pinned_packages(self.path, &self.dir, self.stamp.0, digest, deadline).ok()
    }

    pub(super) fn output(&self, program: &str, deadline: Instant) -> Option<String> {
        let read = || walk(self, program, deadline);
        read()?.confirm(read()?)
    }
}

// Keep every object pinned across the second walk to prevent inode reuse.
type Stamp = (u64, (u32, u32), u64, i64, u32);
fn stamp(stat: Statx) -> Stamp {
    let device = (stat.stx_dev_major, stat.stx_dev_minor);
    let changed = stat.stx_ctime;
    (
        stat.stx_mnt_id,
        device,
        stat.stx_ino,
        changed.tv_sec,
        changed.tv_nsec,
    )
}

struct Hit {
    output: String,
    pins: Vec<(OwnedFd, Stamp)>,
}

impl Hit {
    fn confirm(self, second: Self) -> Option<String> {
        let same = self
            .pins
            .iter()
            .map(|p| p.1)
            .eq(second.pins.iter().map(|p| p.1));
        (same && self.output == second.output).then_some(self.output)
    }
}

fn info(fd: &OwnedFd) -> Option<Statx> {
    let fields = StatxFlags::TYPE | StatxFlags::MNT_ID | StatxFlags::INO | StatxFlags::CTIME;
    let stat = statx(fd, c"", AtFlags::EMPTY_PATH, fields).ok()?;
    (stat.stx_mask & fields.bits() == fields.bits()).then_some(stat)
}

fn has_execute_access(fd: &OwnedFd) -> bool {
    // rustix 1.1.4 accessat rejects AT_EMPTY_PATH. Never look up a name again
    // for this check. SAFETY: fd and the empty C string live through the call.
    unsafe {
        libc::syscall(
            libc::SYS_faccessat2,
            fd.as_raw_fd(),
            c"".as_ptr(),
            libc::X_OK,
            libc::AT_EMPTY_PATH | libc::AT_EACCESS,
        ) == 0
    }
}

fn walk(system: &System<'_>, program: &str, deadline: Instant) -> Option<Hit> {
    let mut hit = Hit {
        output: String::new(),
        pins: Vec::new(),
    };
    let mut dirs: Vec<usize> = Vec::new();
    // The policy has already validated program as one literal filename.
    let mut pending: Vec<_> = [
        program,
        "bin",
        "sw",
        system.path.strip_prefix("/nix/store/")?,
    ]
    .into_iter()
    .map(|s| s.as_bytes().to_vec())
    .collect();
    let mut links = 0;
    for _ in 0..MAX_COMPONENTS {
        if Instant::now() >= deadline {
            return None;
        }
        let name = pending.pop()?;
        match name.as_slice() {
            b"" | b"." => continue,
            b".." => {
                // Never ask the kernel to traverse a possibly moved parent.
                dirs.pop()?;
                continue;
            }
            _ => {}
        }
        let parent = match dirs.last() {
            Some(&index) => &hit.pins[index].0,
            None => {
                hit.output = format!("/nix/store/{}", std::str::from_utf8(&name).ok()?);
                if !valid_program_output(&hit.output) {
                    return None;
                }
                &system.store
            }
        };
        let fd = openat(parent, name, PIN, Mode::empty()).ok()?;
        let stat = info(&fd)?;
        let kind = FileType::from_raw_mode(stat.stx_mode.into());
        let stamp = stamp(stat);
        let index = hit.pins.len();
        if stamp.0 != system.stamp.0 || (index == 0 && stamp != system.stamp) {
            return None;
        }
        hit.pins.push((fd, stamp));
        let entry = &hit.pins[index].0;
        match kind {
            FileType::Directory if has_execute_access(entry) => dirs.push(index),
            FileType::RegularFile if pending.is_empty() && has_execute_access(entry) => {
                return (Instant::now() < deadline).then_some(hit);
            }
            // The approved system output itself must be a directory.
            FileType::Symlink if index != 0 && links < 40 => {
                links += 1;
                let mut bytes = [0u8; 4096];
                let n = readlinkat_raw(entry, c"", &mut bytes).ok()?;
                if n == bytes.len() {
                    return None;
                }
                let mut target = &bytes[..n];
                if target.starts_with(b"/") {
                    target = target.strip_prefix(b"/nix/store/")?;
                    dirs.clear();
                }
                for part in target.split(|b| *b == b'/').rev() {
                    if pending.len() == MAX_COMPONENTS {
                        return None;
                    }
                    pending.push(part.to_vec());
                }
            }
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests;
