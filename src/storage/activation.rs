//! Host-wide administrator journal. The directory inode stays locked across
//! snapshot replacement, the actual activation, and receipt publication.
use crate::domain::activation::{Activation, Observation, Phase, Request, Source};
use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{
        AtFlags, CWD, FallocateFlags, Mode, OFlags, RenameFlags, ResolveFlags, fallocate, openat,
        openat2, renameat_with, statat, unlinkat,
    },
    io::Errno,
    process::{geteuid, getuid},
    rand::{GetRandomFlags, getrandom},
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    fs::File,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const NAME: &str = "journal.json";
const VERSION: u32 = 1;
// Bound the quadratic history check. Each v1 entry, including a full
// pair of observations, fits within 3 KiB (six bounded Store paths).
pub(crate) const MAX_RECORDS: usize = 1024;
const MAX_BYTES: u64 = 3 * 1024 * 1024;
const RECEIPT_GROWTH: u64 = 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    records: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    #[serde(with = "RequestV1")]
    request: Request,
    #[serde(with = "PhaseV1")]
    phase: Phase,
    observations: Vec<Reading>,
    acknowledged_on: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Reading(#[serde(with = "ObservationV1")] Observation);

#[derive(Serialize, Deserialize)]
#[serde(remote = "Observation", deny_unknown_fields)]
struct ObservationV1 {
    boot: String,
    running: String,
}

impl From<Activation> for Entry {
    fn from(a: Activation) -> Self {
        Self {
            request: a.request,
            phase: a.phase,
            observations: a.observations.into_iter().map(Reading).collect(),
            acknowledged_on: a.acknowledged_on,
        }
    }
}

impl From<Entry> for Activation {
    fn from(entry: Entry) -> Self {
        Self {
            request: entry.request,
            phase: entry.phase,
            observations: entry.observations.into_iter().map(|o| o.0).collect(),
            acknowledged_on: entry.acknowledged_on,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Request", deny_unknown_fields)]
struct RequestV1 {
    uid: u32,
    task: u64,
    action: String,
    handoff: u64,
    instance: String,
    baseline: String,
    candidate: String,
    #[serde(with = "SourceV1")]
    source: Source,
    boot: String,
    profile: String,
    generation: Option<u64>,
    issued: u64,
    expires: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Source", rename_all = "lowercase")]
enum SourceV1 {
    Build(String),
    Restore(String),
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Phase", rename_all = "lowercase")]
enum PhaseV1 {
    Pending,
    Revoked,
    Dispatched,
    Succeeded,
    Failed,
}

fn validate(records: &[Activation]) -> Result<()> {
    ensure!(
        records.len() <= MAX_RECORDS,
        "activation history full, keep this journal and use native NixOS recovery"
    );
    if records.len() == MAX_RECORDS {
        ensure!(
            records[MAX_RECORDS - 1].request.source.restores().is_some(),
            "last activation entry reserved for runtime rollback"
        );
    }
    for (i, record) in records.iter().enumerate() {
        record.validate()?;
        Activation::prepare(&records[..i], record.request.clone())?;
    }
    Ok(())
}

fn decode(bytes: &[u8]) -> Result<Vec<Activation>> {
    let data: Snapshot = serde_json::from_slice(bytes).context("invalid activation journal")?;
    ensure!(
        data.version == VERSION,
        "unsupported activation journal version"
    );
    // Reject positional records and silently omitted nullable fields too.
    ensure!(
        serde_json::from_slice::<serde_json::Value>(bytes)? == serde_json::to_value(&data)?,
        "invalid activation journal shape"
    );
    let records = data
        .records
        .into_iter()
        .map(Activation::from)
        .collect::<Vec<_>>();
    validate(&records)?;
    Ok(records)
}

fn directory(path: &Path) -> Result<File> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let dir = File::from(openat2(
        CWD,
        path,
        flags,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?);
    let m = dir.metadata()?;
    ensure!(
        m.uid() == geteuid().as_raw() && m.mode() & 0o7777 == 0o700,
        "expected private 0700 activation directory"
    );
    Ok(dir)
}

fn read(dir: &File) -> Result<Option<Vec<u8>>> {
    let flags =
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY;
    let file = match openat(dir, NAME, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let m = file.metadata()?;
    ensure!(
        m.is_file()
            && m.nlink() == 1
            && m.uid() == geteuid().as_raw()
            && m.mode() & 0o7777 == 0o600,
        "expected a private activation journal"
    );
    ensure!(m.len() <= MAX_BYTES, "oversized activation journal");
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == m.len(),
        "activation journal size changed"
    );
    Ok(Some(bytes))
}

struct Staging {
    dir: File,
    name: String,
    file: File,
}

impl Staging {
    fn new(dir: &File) -> Result<Self> {
        let dir = dir.try_clone()?;
        let mut nonce = [0; 16];
        ensure!(
            getrandom(&mut nonce[..], GetRandomFlags::empty())? == nonce.len(),
            "short random read"
        );
        let name = format!(".activation-{:032x}.tmp", u128::from_ne_bytes(nonce));
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        let file = File::from(openat(&dir, &name, flags, Mode::RUSR | Mode::WUSR)?);
        Ok(Self { dir, name, file })
    }

    fn check(&self) -> Result<()> {
        let m = self.file.metadata()?;
        let named = statat(&self.dir, &self.name, AtFlags::SYMLINK_NOFOLLOW)?;
        ensure!(
            m.nlink() == 1
                && m.uid() == geteuid().as_raw()
                && m.mode() & 0o7777 == 0o600
                && (m.dev(), m.ino()) == (named.st_dev, named.st_ino),
            "activation staging file changed"
        );
        Ok(())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if self.check().is_ok() {
            let _ = unlinkat(&self.dir, &self.name, AtFlags::empty());
        }
    }
}

pub(crate) struct Journal {
    pub records: Vec<Activation>,
    path: PathBuf,
    dir: File,
    original: RefCell<Option<Vec<u8>>>,
    receipt: RefCell<Option<Staging>>,
}

impl Journal {
    pub(crate) fn open() -> Result<Self> {
        ensure!(
            getuid().is_root() && geteuid().is_root(),
            "activation journal requires root"
        );
        Self::open_in(Path::new("/var/lib/pikanix-activation"))
    }

    fn open_in(path: &Path) -> Result<Self> {
        let dir = directory(path)?;
        dir.try_lock().context("activation journal busy")?;
        let original = read(&dir)?;
        let records = original
            .as_deref()
            .map(decode)
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            records,
            path: path.to_owned(),
            dir,
            original: RefCell::new(original),
            receipt: RefCell::new(None),
        })
    }

    pub(crate) fn commit(&self) -> Result<()> {
        validate(&self.records)?;
        let mut original = self.original.borrow_mut();
        let previous = original
            .as_deref()
            .map(decode)
            .transpose()?
            .unwrap_or_default();
        let mut receipt = self.receipt.borrow_mut();
        let dispatch = transition(&previous, &self.records, receipt.is_some())?;
        let bytes = serde_json::to_vec(&Snapshot {
            version: VERSION,
            records: self.records.iter().cloned().map(Entry::from).collect(),
        })?;
        let size = bytes.len() as u64;
        ensure!(size <= MAX_BYTES, "activation history full");
        let mut tmp = match receipt.take() {
            Some(file) => file,
            None => Staging::new(&self.dir)?,
        };
        tmp.check()?;
        ensure!(
            tmp.file.metadata()?.len() == 0,
            "activation staging file changed"
        );
        tmp.file.write_all(&bytes)?;
        tmp.file.sync_all()?;
        // Allocate the next atomic replacement before approving a dispatch.
        // A reopened journal has no such file and cannot supply an exit code.
        let next = if dispatch {
            ensure!(
                size + RECEIPT_GROWTH <= MAX_BYTES,
                "activation history full"
            );
            let staged = Staging::new(&self.dir)?;
            staged.check()?;
            fallocate(
                &staged.file,
                FallocateFlags::KEEP_SIZE,
                0,
                size + RECEIPT_GROWTH,
            )
            .context("cannot reserve space for activation receipt")?;
            Some(staged)
        } else {
            None
        };
        let locked = self.dir.metadata()?;
        let current = directory(&self.path)?.metadata()?;
        ensure!(
            (current.dev(), current.ino()) == (locked.dev(), locked.ino()),
            "activation directory changed"
        );
        ensure!(
            read(&self.dir)? == *original,
            "activation journal changed during update"
        );
        tmp.check()?;
        let flags = if original.is_none() {
            RenameFlags::NOREPLACE
        } else {
            RenameFlags::empty()
        };
        renameat_with(&self.dir, &tmp.name, &self.dir, NAME, flags)?;
        self.dir
            .sync_all()
            .context("activation journal replaced but durability uncertain")?;
        *receipt = next;
        *original = Some(bytes);
        Ok(())
    }
}

// A valid snapshot alone cannot establish that a prior dispatch was preserved.
fn transition(old: &[Activation], new: &[Activation], can_receipt: bool) -> Result<bool> {
    use Phase::*;
    let (after, prefix) = new.split_last().context("empty activation update")?;
    if prefix == old {
        ensure!(after.phase == Pending, "missing pending activation");
        return Ok(false);
    }
    let (before, history) = old.split_last().context("invalid activation update")?;
    ensure!(
        history == prefix && before.request == after.request,
        "activation history changed"
    );
    if before.acknowledged_on != after.acknowledged_on {
        ensure!(
            before.blocks()
                && before.phase == after.phase
                && before.observations == after.observations,
            "acknowledgement cannot alter prior observations"
        );
        return Ok(false);
    }
    match (before.phase, after.phase) {
        (Pending, Dispatched) if after.observations.is_empty() => Ok(true),
        (Pending, Revoked) => Ok(false),
        (Dispatched, Revoked | Succeeded | Failed)
            if can_receipt && before.observations.is_empty() =>
        {
            Ok(false)
        }
        (a, b)
            if a == b
                && before.blocks()
                && !after.observations.is_empty()
                && (before.observations.is_empty()
                    || before.observations.first() == after.observations.first()) =>
        {
            Ok(false)
        }
        _ => anyhow::bail!("invalid activation journal transition"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let time = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path =
                std::env::temp_dir().join(format!("activation-{}-{time}", std::process::id()));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn request(id: u64) -> Request {
        Request {
            uid: 1000,
            task: id,
            action: "test".into(),
            handoff: 0,
            instance: format!("{id:032x}"),
            baseline: "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-nixos-system-old".into(),
            candidate: "/nix/store/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-nixos-system-new".into(),
            source: Source::Build(
                "/nix/store/cccccccccccccccccccccccccccccccc-nixos-system-new.drv".into(),
            ),
            boot: "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into(),
            profile: "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-nixos-system-old".into(),
            generation: Some(42),
            issued: 100,
            expires: 200,
        }
    }

    fn pending(temp: &Temp) -> Journal {
        let mut journal = Journal::open_in(&temp.0).unwrap();
        journal
            .records
            .push(Activation::prepare(&[], request(1)).unwrap());
        journal.commit().unwrap();
        journal
    }

    #[test]
    fn lock_survives_atomic_replacement_and_dropped_receipt_cannot_replay() {
        let temp = Temp::new();
        let path = temp.0.join("journal.json");
        let mut journal = pending(&temp);
        assert!(Journal::open_in(&temp.0).is_err());
        let old = fs::metadata(&path).unwrap();
        assert_eq!(old.mode() & 0o7777, 0o600);
        let r = request(1);
        journal.records[0]
            .dispatch(&r.instance, &r.candidate, &r, 110)
            .unwrap();
        journal.commit().unwrap();
        assert_ne!(old.ino(), fs::metadata(&path).unwrap().ino());
        assert!(Journal::open_in(&temp.0).is_err());
        drop(journal);

        let mut journal = Journal::open_in(&temp.0).unwrap();
        let a = &mut journal.records[0];
        assert_eq!(a.phase, Phase::Dispatched);
        assert!(a.dispatch(&r.instance, &r.candidate, &r, 111).is_err());
        a.observe(&r.instance, r.candidate.clone(), &r.boot)
            .unwrap();
        journal.commit().unwrap();
        drop(journal);
        let journal = Journal::open_in(&temp.0).unwrap();
        assert_eq!(journal.records[0].running(), Some(r.candidate.as_str()));
        assert!(Activation::prepare(&journal.records, request(2)).is_err());
    }

    #[test]
    fn invalid_snapshots_never_reset_host_history() {
        let temp = Temp::new();
        drop(pending(&temp));
        let path = temp.0.join("journal.json");
        let valid: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let entry = &valid["records"][0];
        let mut missing = valid.clone();
        missing["records"][0]
            .as_object_mut()
            .unwrap()
            .remove("observations");
        for bad in [
            "{".to_string(),
            r#"{"version":1,"version":1,"records":[]}"#.into(),
            r#"{"version":2,"records":[]}"#.into(),
            r#"{"version":1,"records":[],"extra":true}"#.into(),
            r#"[1,[]]"#.into(),
            missing.to_string(),
            serde_json::json!({"version":1,"records":[entry,entry]}).to_string(),
            valid.to_string().replace("pending", "unknown"),
            valid.to_string().replace("nixos-system-old", "invalid"),
        ] {
            fs::write(&path, &bad).unwrap();
            assert!(Journal::open_in(&temp.0).is_err(), "{bad}");
            assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        }
        fs::File::create(&path)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert!(Journal::open_in(&temp.0).is_err());
    }

    #[test]
    fn rejects_links_and_exposed_files_or_directories() {
        let temp = Temp::new();
        let path = temp.0.join("journal.json");
        drop(pending(&temp));
        symlink(&temp.0, temp.0.join("alias")).unwrap();
        assert!(Journal::open_in(&temp.0.join("alias")).is_err());
        for (target, open, private) in [(&temp.0, 0o755, 0o700), (&path, 0o644, 0o600)] {
            fs::set_permissions(target, fs::Permissions::from_mode(open)).unwrap();
            assert!(Journal::open_in(&temp.0).is_err());
            fs::set_permissions(target, fs::Permissions::from_mode(private)).unwrap();
        }
        let other = temp.0.join("other");
        fs::hard_link(&path, &other).unwrap();
        assert!(Journal::open_in(&temp.0).is_err());
        fs::remove_file(&path).unwrap();
        symlink(&other, &path).unwrap();
        assert!(Journal::open_in(&temp.0).is_err());
    }

    #[test]
    fn commit_never_erases_past_requests_or_overwrites_external_edits() {
        let temp = Temp::new();
        let path = temp.0.join("journal.json");
        let mut journal = pending(&temp);
        let original = fs::read(&path).unwrap();
        let a = journal.records.pop().unwrap();
        assert!(journal.commit().is_err());
        journal.records.push(a.clone());
        journal.records[0].request.task = 2;
        assert!(journal.commit().is_err());
        journal.records[0] = a.clone();
        journal.records.push(a);
        assert!(journal.commit().is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        journal.records.pop();
        journal.records[0].revoke(&request(1).instance).unwrap();
        fs::write(&path, b"externally changed").unwrap();
        assert!(journal.commit().is_err());
        assert_eq!(fs::read(path).unwrap(), b"externally changed");
    }

    #[test]
    fn only_the_dispatching_handle_can_publish_a_command_receipt() {
        let temp = Temp::new();
        let mut journal = pending(&temp);
        for id in 1..=2 {
            let r = request(id);
            if id == 2 {
                let next = Activation::prepare(&journal.records, r.clone()).unwrap();
                journal.records.push(next);
                journal.commit().unwrap();
            }
            journal
                .records
                .last_mut()
                .unwrap()
                .dispatch(&r.instance, &r.candidate, &r, 110)
                .unwrap();
            journal.commit().unwrap();
            if id == 2 {
                drop(journal);
                journal = Journal::open_in(&temp.0).unwrap();
            }
            journal
                .records
                .last_mut()
                .unwrap()
                .receipt(&r.instance, true, Some(r.candidate))
                .unwrap();
            assert_eq!(journal.commit().is_ok(), id == 1);
        }
        drop(journal);
        let saved = Journal::open_in(&temp.0).unwrap();
        assert_eq!(saved.records[0].phase, Phase::Succeeded);
        assert_eq!(saved.records[1].phase, Phase::Dispatched);
    }

    #[test]
    fn staged_symlink_blocks_publication() {
        let temp = Temp::new();
        let path = temp.0.join("journal.json");
        let mut journal = pending(&temp);
        let r = request(1);
        journal.records[0]
            .dispatch(&r.instance, &r.candidate, &r, 110)
            .unwrap();
        journal.commit().unwrap();
        let saved = fs::read(&path).unwrap();
        let staged = fs::read_dir(&temp.0)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p != &path)
            .unwrap();
        fs::remove_file(&staged).unwrap();
        symlink("absent", &staged).unwrap();
        journal.records[0]
            .receipt(&r.instance, true, Some(r.candidate))
            .unwrap();
        assert!(journal.commit().is_err());
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert!(staged.is_symlink());
    }

    #[test]
    fn moved_directory_never_accepts_an_intent_from_the_old_lock() {
        let temp = Temp::new();
        let mut journal = pending(&temp);
        let other = Temp::new();
        fs::rename(&temp.0, other.0.join("moved")).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&temp.0).unwrap();
        journal.records[0].revoke(&request(1).instance).unwrap();
        assert!(journal.commit().is_err());
    }

    #[test]
    fn only_the_original_handle_can_prove_the_program_never_started() {
        for reopen in [true, false] {
            let temp = Temp::new();
            let mut journal = pending(&temp);
            let r = request(1);
            journal.records[0]
                .dispatch(&r.instance, &r.candidate, &r, 110)
                .unwrap();
            journal.commit().unwrap();
            if reopen {
                drop(journal);
                journal = Journal::open_in(&temp.0).unwrap();
            }
            journal.records[0]
                .withdraw_before_start(&r.instance)
                .unwrap();
            assert_eq!(journal.commit().is_ok(), !reopen);
            drop(journal);
            let saved = Journal::open_in(&temp.0).unwrap();
            assert_eq!(saved.records[0].blocks(), reopen);
            assert_eq!(
                Activation::prepare(&saved.records, request(2)).is_ok(),
                !reopen
            );
        }
    }

    #[test]
    fn the_last_slot_is_reserved_for_recovery_and_can_publish_its_receipt() {
        let temp = Temp::new();
        let mut entries = vec![];
        for id in 1..MAX_RECORDS as u64 - 1 {
            let r = request(id);
            let mut a = Activation::prepare(&[], r.clone()).unwrap();
            a.revoke(&r.instance).unwrap();
            entries.push(Entry::from(a));
        }
        let bytes = serde_json::to_vec(&Snapshot {
            version: 1,
            records: entries,
        })
        .unwrap();
        use std::os::unix::fs::OpenOptionsExt;
        File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(temp.0.join("journal.json"))
            .unwrap()
            .write_all(&bytes)
            .unwrap();
        let mut journal = Journal::open_in(&temp.0).unwrap();
        let r = request(MAX_RECORDS as u64 - 1);
        let last = Activation::prepare(&journal.records, r.clone()).unwrap();
        journal.records.push(last);
        journal.commit().unwrap();
        journal
            .records
            .last_mut()
            .unwrap()
            .dispatch(&r.instance, &r.candidate, &r, 110)
            .unwrap();
        journal.commit().unwrap();
        journal
            .records
            .last_mut()
            .unwrap()
            .receipt(&r.instance, true, Some(r.candidate))
            .unwrap();
        journal.commit().unwrap();
        let next = Activation::prepare(&journal.records, request(MAX_RECORDS as u64)).unwrap();
        journal.records.push(next);
        assert!(journal.commit().is_err());
        journal.records.pop();
        let mut restore = request(MAX_RECORDS as u64);
        restore.task = r.task;
        restore.action = "restore".into();
        std::mem::swap(&mut restore.candidate, &mut restore.baseline);
        restore.source = Source::Restore(r.instance);
        journal
            .records
            .push(Activation::prepare(&journal.records, restore.clone()).unwrap());
        journal.commit().unwrap();
        journal
            .records
            .last_mut()
            .unwrap()
            .dispatch(&restore.instance, &restore.candidate, &restore, 110)
            .unwrap();
        journal.commit().unwrap();
        journal
            .records
            .last_mut()
            .unwrap()
            .receipt(&restore.instance, true, Some(restore.candidate))
            .unwrap();
        journal.commit().unwrap();
        let next = Activation::prepare(&journal.records, request(MAX_RECORDS as u64 + 1)).unwrap();
        journal.records.push(next);
        assert!(journal.commit().is_err());
        drop(journal);
        let reopened = Journal::open_in(&temp.0).unwrap();
        assert_eq!(reopened.records.last().unwrap().phase, Phase::Succeeded);
    }
}
