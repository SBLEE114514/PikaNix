//! Host-wide administrator journal. The directory inode stays locked across
//! snapshot replacement, the actual activation, and receipt publication.
use crate::domain::activation::{
    Activation, BootPlan, BootReading, Observation, Phase, Request, Source,
};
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
const BACKUP: &str = "journal.v1.json.bak";
// Bound the quadratic history check. A boot entry adds a plan and two
// readings of the profile and boot loader to the original runtime record.
pub(crate) const MAX_RECORDS: usize = 1024;
const V1_BYTES: u64 = 3 * 1024 * 1024;
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const RECEIPT_GROWTH: u64 = 4096;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    records: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    #[serde(with = "RequestRecord")]
    request: Request,
    #[serde(with = "PhaseRecord")]
    phase: Phase,
    #[serde(skip_serializing_if = "Option::is_none")]
    registered_generation: Option<u64>,
    observations: Vec<Reading>,
    acknowledged_on: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Reading(#[serde(with = "ObservationRecord")] Observation);

#[derive(Serialize, Deserialize)]
#[serde(remote = "Observation", deny_unknown_fields)]
struct ObservationRecord {
    boot: String,
    running: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "OptionalTarget"
    )]
    target: Option<BootReading>,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "BootPlan", deny_unknown_fields)]
struct Plan {
    entry: String,
    fingerprint: String,
    booted: String,
    selected: String,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "BootReading", deny_unknown_fields)]
struct Target {
    profile: String,
    generation: u64,
    system: String,
    #[serde(with = "Plan")]
    plan: BootPlan,
}

// Remote Serde definitions apply to the value inside the option. Omit
// absent v2 fields so ordinary runtime records keep their exact v1 shape.
struct OptionalPlan;
impl OptionalPlan {
    fn serialize<S: serde::Serializer>(value: &Option<BootPlan>, s: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(plan) => Plan::serialize(plan, s),
            None => s.serialize_none(),
        }
    }

    fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<BootPlan>, D::Error> {
        Plan::deserialize(d).map(Some)
    }
}

struct OptionalTarget;
impl OptionalTarget {
    fn serialize<S: serde::Serializer>(
        value: &Option<BootReading>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(target) => Target::serialize(target, s),
            None => s.serialize_none(),
        }
    }

    fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<BootReading>, D::Error> {
        Target::deserialize(d).map(Some)
    }
}

impl From<Activation> for Entry {
    fn from(a: Activation) -> Self {
        Self {
            request: a.request,
            phase: a.phase,
            registered_generation: a.registered_generation,
            observations: a.observations.into_iter().map(Reading).collect(),
            acknowledged_on: a.acknowledged_on,
        }
    }
}

impl From<Entry> for Activation {
    fn from(entry: Entry) -> Self {
        Self {
            registered_generation: entry.registered_generation,
            request: entry.request,
            phase: entry.phase,
            observations: entry.observations.into_iter().map(|o| o.0).collect(),
            acknowledged_on: entry.acknowledged_on,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Request", deny_unknown_fields)]
struct RequestRecord {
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
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "OptionalPlan"
    )]
    boot_plan: Option<BootPlan>,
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
enum PhaseRecord {
    SettingProfile,
    ProfileFailed,
    ProfileOnly,
    Pending,
    Revoked,
    Dispatched,
    Succeeded,
    Failed,
}

fn capacity(count: usize, rollback: bool) -> Result<()> {
    ensure!(
        count <= MAX_RECORDS,
        "activation history full, keep this journal and use native NixOS recovery"
    );
    ensure!(
        count < MAX_RECORDS || rollback,
        "last activation entry reserved for rollback"
    );
    Ok(())
}

fn validate(records: &[Activation]) -> Result<()> {
    capacity(
        records.len(),
        records
            .last()
            .is_some_and(|a| a.request.source.restores().is_some()),
    )?;
    for (i, record) in records.iter().enumerate() {
        record.validate()?;
        Activation::prepare(&records[..i], record.request.clone())?;
    }
    Ok(())
}

// A v1 reader would reject a rollback on a later handoff even though
// the record has the same fields. Upgrade before publishing that decision.
fn requires_v2(records: &[Activation]) -> bool {
    records.iter().enumerate().any(|(i, a)| {
        let r = &a.request;
        r.boot_plan.is_some()
            || r.source.restores().is_some_and(|id| {
                records[..i]
                    .iter()
                    .rev()
                    .find(|p| p.request.instance == id)
                    .is_some_and(|p| p.request.handoff != r.handoff)
            })
    })
}

fn decode(bytes: &[u8]) -> Result<(u32, Vec<Activation>)> {
    let data: Snapshot = serde_json::from_slice(bytes).context("invalid activation journal")?;
    ensure!(
        matches!(data.version, 1 | 2),
        "unsupported activation journal version"
    );
    if data.version == 1 {
        ensure!(
            bytes.len() as u64 <= V1_BYTES
                && data.records.iter().all(|e| {
                    e.request.boot_plan.is_none()
                        && e.registered_generation.is_none()
                        && e.observations.iter().all(|o| o.0.target.is_none())
                        && !matches!(
                            e.phase,
                            Phase::SettingProfile | Phase::ProfileOnly | Phase::ProfileFailed
                        )
                }),
            "boot activation requires journal v2"
        );
    }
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
    ensure!(
        data.version == 2 || !requires_v2(&records),
        "rollback after handoff requires journal v2"
    );
    Ok((data.version, records))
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

fn read(dir: &File, name: &str) -> Result<Option<Vec<u8>>> {
    let flags =
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY;
    let file = match openat(dir, name, flags, Mode::empty()) {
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

// A pre-existing backup may end in a live runtime request. Keep its
// identity and first observation fixed, but allow its outcome to advance.
fn preserves_v1((old, current): (&Activation, &Activation)) -> bool {
    if old == current {
        return true;
    }
    if !old.blocks() || old.request != current.request {
        return false;
    }
    match old.phase {
        Phase::Pending => true,
        Phase::Dispatched if old.observations.is_empty() => current.phase != Phase::Pending,
        _ => {
            old.phase == current.phase
                && (old.observations.is_empty()
                    || old.observations.first() == current.observations.first())
        }
    }
}

// A matching backup beside a v1 journal is a migration interrupted before
// the main rename. Finish it on the next edit, including a runtime rollback.
fn history(dir: &File, original: Option<&[u8]>) -> Result<(u32, Vec<Activation>, bool)> {
    let backup = read(dir, BACKUP)?;
    let Some(bytes) = original else {
        ensure!(
            backup.is_none(),
            "activation journal missing, preserve the v1 backup"
        );
        return Ok((1, Vec::new(), false));
    };
    let (version, records) = decode(bytes)?;
    if let Some(saved) = &backup {
        if version == 1 {
            ensure!(
                saved == bytes,
                "activation journal conflicts with v1 backup"
            );
        } else {
            let (format, prefix) = decode(saved)?;
            ensure!(
                format == 1
                    && records.len() >= prefix.len()
                    && prefix.iter().zip(&records).all(preserves_v1),
                "activation history conflicts with v1 backup"
            );
        }
    }
    Ok((version, records, backup.is_some()))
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

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.check()?;
        ensure!(
            self.file.metadata()?.len() == 0,
            "activation staging file changed"
        );
        self.file.write_all(bytes)?;
        self.file.sync_all()?;
        self.check()
    }
}

fn preserve(dir: &File, bytes: &[u8]) -> Result<()> {
    if read(dir, BACKUP)?.is_none() {
        let mut copy = Staging::new(dir)?;
        copy.write(bytes)?;
        renameat_with(dir, &copy.name, dir, BACKUP, RenameFlags::NOREPLACE)?;
    }
    dir.sync_all()
        .context("activation backup durability uncertain")?;
    ensure!(
        read(dir, BACKUP)?.as_deref() == Some(bytes),
        "activation journal conflicts with v1 backup"
    );
    Ok(())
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

// A concurrent fork may retain a duplicate descriptor until exec. Do
// not let an unrelated child extend our lock after the receipt is closed.
impl Drop for Journal {
    fn drop(&mut self) {
        drop(self.receipt.get_mut().take());
        let _ = self.dir.unlock();
    }
}

impl Journal {
    pub(crate) fn check_slot(&self, rollback: bool) -> Result<()> {
        capacity(self.records.len() + 1, rollback)
    }

    pub(crate) fn into_records(mut self) -> Vec<Activation> {
        std::mem::take(&mut self.records)
    }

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
        let mut journal = Self {
            records: Vec::new(),
            path: path.to_owned(),
            dir,
            original: RefCell::new(None),
            receipt: RefCell::new(None),
        };
        let original = read(&journal.dir, NAME)?;
        journal.records = history(&journal.dir, original.as_deref())?.1;
        *journal.original.get_mut() = original;
        Ok(journal)
    }

    pub(crate) fn commit(&self) -> Result<()> {
        validate(&self.records)?;
        let mut original = self.original.borrow_mut();
        let (prior_version, previous, interrupted) = history(&self.dir, original.as_deref())?;
        let mut receipt = self.receipt.borrow_mut();
        let dispatch = transition(&previous, &self.records, receipt.is_some())?;
        let version = if interrupted || requires_v2(&self.records) {
            2
        } else {
            prior_version
        };
        let bytes = serde_json::to_vec(&Snapshot {
            version,
            records: self.records.iter().cloned().map(Entry::from).collect(),
        })?;
        let size = bytes.len() as u64;
        let limit = if version == 1 { V1_BYTES } else { MAX_BYTES };
        ensure!(size <= limit, "activation history full");
        // Reserve the loader receipt before consuming the profile receipt.
        // If allocation fails the caller can still report a profile-only exit.
        let next = if dispatch {
            ensure!(size + RECEIPT_GROWTH <= limit, "activation history full");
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
        let mut tmp = match receipt.take() {
            Some(file) => file,
            None => Staging::new(&self.dir)?,
        };
        tmp.write(&bytes)?;
        let locked = self.dir.metadata()?;
        let current = directory(&self.path)?.metadata()?;
        ensure!(
            (current.dev(), current.ino()) == (locked.dev(), locked.ino()),
            "activation directory changed"
        );
        ensure!(
            read(&self.dir, NAME)? == *original,
            "activation journal changed during update"
        );
        if prior_version == 1
            && version == 2
            && let Some(bytes) = original.as_deref()
        {
            preserve(&self.dir, bytes)?;
            ensure!(
                read(&self.dir, NAME)? == *original,
                "activation journal changed during upgrade"
            );
        }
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
    let boot = before.request.boot_plan.is_some();
    let can_report = can_receipt && before.observations.is_empty();
    let no_reading = after.observations.is_empty();
    // The sole change to a registered generation is the positive profile
    // receipt, durably recorded before the loader is allowed to start.
    if (before.phase, after.phase) == (SettingProfile, Dispatched) {
        ensure!(
            boot && can_report
                && no_reading
                && before.registered_generation.is_none()
                && after
                    .registered_generation
                    .is_some_and(|g| g > 0 && Some(g) != before.request.generation),
            "missing original profile receipt or new generation"
        );
        return Ok(true);
    }
    ensure!(
        before.registered_generation == after.registered_generation,
        "registered generation changed"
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
        (Pending, SettingProfile) if boot && no_reading => Ok(true),
        (Pending, Dispatched) if !boot && no_reading => Ok(true),
        (Pending, Revoked) => Ok(false),
        (SettingProfile, Revoked | ProfileFailed | ProfileOnly)
            if boot && can_report && no_reading =>
        {
            Ok(false)
        }
        (Dispatched, Revoked) if !boot && can_report && no_reading => Ok(false),
        (Dispatched, ProfileOnly) if boot && can_report && no_reading => Ok(false),
        (Dispatched, Succeeded | Failed) if can_report && after.observations.len() <= 1 => {
            Ok(false)
        }
        (a, b)
            if a == b
                && before.blocks()
                && !no_reading
                && (if before.observations.is_empty() {
                    after.observations.len() == 1
                } else {
                    before.observations.first() == after.observations.first()
                }) =>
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
            boot_plan: None,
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
    fn an_inherited_descriptor_cannot_extend_the_host_lock_after_drop() {
        let temp = Temp::new();
        let journal = pending(&temp);
        let inherited = journal.dir.try_clone().unwrap();
        assert!(Journal::open_in(&temp.0).is_err());
        drop(journal);
        let next = Journal::open_in(&temp.0).unwrap();
        drop(inherited);
        assert!(Journal::open_in(&temp.0).is_err());
        drop(next);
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
            r#"{"version":3,"records":[]}"#.into(),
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

    const OLD: &[u8] = br#"{
      "version": 1, "records": [{
        "request": {
          "uid":1000, "task":1, "action":"test", "handoff":0,
          "instance":"00000000000000000000000000000001",
          "baseline":"/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-nixos-system-old",
          "candidate":"/nix/store/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-nixos-system-new",
          "source":{"build":"/nix/store/cccccccccccccccccccccccccccccccc-nixos-system-new.drv"},
          "boot":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
          "profile":"/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-nixos-system-old",
          "generation":42, "issued":100, "expires":200
        },
        "phase":"succeeded", "acknowledged_on":null,
        "observations":[{
          "boot":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
          "running":"/nix/store/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-nixos-system-new"
        }]
      }]
    }
    "#;

    fn private(temp: &Temp, name: &str, bytes: &[u8]) {
        use std::os::unix::fs::OpenOptionsExt;
        File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(temp.0.join(name))
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }

    fn boot_request(id: u64) -> Request {
        let mut r = request(id);
        let entry = format!("nixos-{}.conf", "b".repeat(64));
        r.boot_plan = Some(BootPlan {
            selected: entry.clone(),
            entry,
            fingerprint: "c".repeat(64),
            booted: r.profile.clone(),
        });
        r.generation = Some(1);
        r
    }

    fn append(temp: &Temp, request: Request) -> Result<Journal> {
        let mut journal = Journal::open_in(&temp.0)?;
        let a = Activation::prepare(&journal.records, request)?;
        journal.records.push(a);
        journal.commit()?;
        Ok(journal)
    }

    fn advance(journal: &mut Journal, phase: Phase, registered: Option<u64>) -> Result<()> {
        let last = journal.records.last_mut().unwrap();
        last.phase = phase;
        last.registered_generation = registered;
        journal.commit()
    }

    fn snapshot(temp: &Temp) -> serde_json::Value {
        serde_json::from_slice(&fs::read(temp.0.join(NAME)).unwrap()).unwrap()
    }

    #[test]
    fn a_new_handoff_needs_fresh_rollback_authority_and_v2_before_it_can_be_saved() {
        let temp = Temp::new();
        private(&temp, NAME, OLD);
        let mut fresh = request(2);
        fresh.task = 1;
        fresh.action = "fresh".into();
        fresh.handoff = 3;
        let mut journal = append(&temp, fresh).unwrap();
        advance(&mut journal, Phase::Revoked, None).unwrap();
        drop(journal);
        let saved = fs::read(temp.0.join(NAME)).unwrap();
        assert_eq!(snapshot(&temp)["version"], 1);
        let mut restore = request(3);
        restore.task = 1;
        restore.action = "undo".into();
        restore.source = Source::Restore(request(1).instance);
        std::mem::swap(&mut restore.candidate, &mut restore.baseline);
        for handoff in [0, 2, 4] {
            restore.handoff = handoff;
            assert!(append(&temp, restore.clone()).is_err());
        }
        restore.handoff = 3;
        drop(append(&temp, restore).unwrap());
        let mut data = snapshot(&temp);
        assert_eq!(data["version"], 2);
        assert_eq!(fs::read(temp.0.join(BACKUP)).unwrap(), saved);
        data["version"] = 1.into();
        assert!(decode(&serde_json::to_vec(&data).unwrap()).is_err());
    }

    #[test]
    fn runtime_updates_stay_v1_until_the_first_boot_request() {
        let temp = Temp::new();
        let path = temp.0.join(NAME);
        let backup = temp.0.join("journal.v1.json.bak");
        private(&temp, NAME, OLD);
        let old = Journal::open_in(&temp.0).unwrap().into_records();
        assert_eq!(old[0].request, request(1));
        assert_eq!(old[0].running(), Some(request(1).candidate.as_str()));
        assert_eq!(fs::read(&path).unwrap(), OLD);
        let mut journal = append(&temp, request(2)).unwrap();
        advance(&mut journal, Phase::Revoked, None).unwrap();
        drop(journal);
        let legacy = snapshot(&temp);
        assert_eq!(legacy["version"], 1);
        assert_eq!(
            legacy["records"][0],
            serde_json::from_slice::<serde_json::Value>(OLD).unwrap()["records"][0]
        );
        assert!(!backup.exists());
        let original = fs::read(&path).unwrap();

        let mut journal = append(&temp, boot_request(3)).unwrap();
        assert_eq!(snapshot(&temp)["version"], 2);
        assert_eq!(fs::read(&backup).unwrap(), original);
        assert_eq!(fs::metadata(&backup).unwrap().mode() & 0o7777, 0o600);
        advance(&mut journal, Phase::Revoked, None).unwrap();
        drop(journal);
        let journal = append(&temp, request(4)).unwrap();
        assert_eq!(snapshot(&temp)["version"], 2);
        assert_eq!(journal.records[0], old[0]);
        assert_eq!(journal.records[2].request, boot_request(3));
        assert_eq!(fs::read(backup).unwrap(), original);
    }

    #[test]
    fn old_runtime_trial_can_be_followed_by_boot_and_a_separately_approved_rollback() {
        let temp = Temp::new();
        private(&temp, NAME, OLD);
        let mut boot = boot_request(2);
        boot.baseline = boot.candidate.clone();
        boot.generation = Some(42);
        let original = boot.boot_plan.clone().unwrap();
        let mut changed = original.clone();
        changed.entry = format!("nixos-{}.conf", "a".repeat(64));
        changed.fingerprint = "d".repeat(64);
        let mut rollback = boot.clone();
        rollback.instance = request(3).instance;
        rollback.action = "restore-boot".into();
        rollback.source = Source::Restore(boot.instance.clone());
        rollback.profile = boot.candidate.clone();
        rollback.candidate = boot.profile.clone();
        rollback.generation = Some(43);
        rollback.boot_plan = Some(changed.clone());
        for (r, generation, plan) in [(boot, 43, changed), (rollback, 44, original)] {
            let mut journal = append(&temp, r.clone()).unwrap();
            let i = journal.records.len() - 1;
            journal.records[i]
                .dispatch(&r.instance, &r.candidate, &r, 110)
                .unwrap();
            journal.commit().unwrap();
            journal.records[i]
                .dispatch_loader(&r.instance, generation)
                .unwrap();
            journal.commit().unwrap();
            let reading = BootReading {
                profile: r.candidate.clone(),
                system: r.candidate,
                generation,
                plan,
            };
            journal.records[i]
                .boot_receipt(&r.instance, true, Some(r.baseline), Some(reading))
                .unwrap();
            journal.commit().unwrap();
        }
        let history = Journal::open_in(&temp.0).unwrap().into_records();
        assert_eq!(history.len(), 3);
        assert!(
            history
                .iter()
                .all(|a| a.phase == Phase::Succeeded && !a.blocks())
        );
        assert_eq!(history[0].request, request(1));
        assert_eq!(history[2].registered_generation, Some(44));
        assert_eq!(fs::read(temp.0.join("journal.v1.json.bak")).unwrap(), OLD);
    }

    #[test]
    fn matching_backup_finishes_interrupted_upgrade_without_replay() {
        let mut restore = request(2);
        restore.task = 1;
        restore.action = "restore".into();
        restore.source = Source::Restore(request(1).instance);
        std::mem::swap(&mut restore.candidate, &mut restore.baseline);
        for next in [boot_request(2), request(2), restore] {
            let temp = Temp::new();
            private(&temp, NAME, OLD);
            private(&temp, "journal.v1.json.bak", OLD);
            assert_eq!(Journal::open_in(&temp.0).unwrap().records.len(), 1);
            assert_eq!(fs::read(temp.0.join(NAME)).unwrap(), OLD);
            let journal = append(&temp, next).unwrap();
            assert_eq!(snapshot(&temp)["version"], 2);
            assert_eq!(journal.records[0].phase, Phase::Succeeded);
            assert_eq!(journal.records[1].phase, Phase::Pending);
            drop(journal);
            assert_eq!(fs::read(temp.0.join("journal.v1.json.bak")).unwrap(), OLD);
            fs::remove_file(temp.0.join("journal.v1.json.bak")).unwrap();
            let mut journal = Journal::open_in(&temp.0).unwrap();
            advance(&mut journal, Phase::Revoked, None).unwrap();
            assert_eq!(snapshot(&temp)["version"], 2);
        }
    }

    #[test]
    fn completing_an_existing_runtime_intent_does_not_invalidate_its_backup() {
        let temp = Temp::new();
        drop(pending(&temp));
        let bytes = fs::read(temp.0.join(NAME)).unwrap();
        private(&temp, "journal.v1.json.bak", &bytes);
        let mut journal = Journal::open_in(&temp.0).unwrap();
        advance(&mut journal, Phase::Dispatched, None).unwrap();
        advance(&mut journal, Phase::Failed, None).unwrap();
        drop(journal);
        let journal = Journal::open_in(&temp.0).unwrap();
        assert_eq!(journal.records[0].phase, Phase::Failed);
        assert_eq!(snapshot(&temp)["version"], 2);
        assert_eq!(fs::read(temp.0.join("journal.v1.json.bak")).unwrap(), bytes);
    }

    #[test]
    fn a_migrated_dispatch_must_not_reappear_as_pending() {
        let temp = Temp::new();
        let mut journal = pending(&temp);
        let pending = snapshot(&temp);
        advance(&mut journal, Phase::Dispatched, None).unwrap();
        drop(journal);
        private(
            &temp,
            "journal.v1.json.bak",
            &fs::read(temp.0.join(NAME)).unwrap(),
        );
        let mut journal = Journal::open_in(&temp.0).unwrap();
        let r = request(1);
        journal.records[0]
            .observe(&r.instance, r.candidate, &r.boot)
            .unwrap();
        journal.commit().unwrap();
        drop(journal);
        assert_eq!(snapshot(&temp)["version"], 2);
        assert_eq!(
            Journal::open_in(&temp.0).unwrap().records[0].phase,
            Phase::Dispatched
        );
        let mut stale = pending;
        stale["version"] = 2.into();
        fs::write(temp.0.join(NAME), stale.to_string()).unwrap();
        assert!(Journal::open_in(&temp.0).is_err());
    }

    #[test]
    fn migrated_history_rejects_a_backup_with_a_different_request() {
        let temp = Temp::new();
        private(&temp, NAME, OLD);
        drop(append(&temp, boot_request(2)).unwrap());
        let mut changed: serde_json::Value = serde_json::from_slice(OLD).unwrap();
        changed["records"][0]["request"]["task"] = 3.into();
        fs::write(temp.0.join("journal.v1.json.bak"), changed.to_string()).unwrap();
        assert!(Journal::open_in(&temp.0).is_err());
    }

    #[test]
    fn backup_cannot_replace_missing_history_or_conflict_with_it() {
        let temp = Temp::new();
        let path = temp.0.join(NAME);
        let backup = temp.0.join("journal.v1.json.bak");
        private(&temp, "journal.v1.json.bak", OLD);
        assert!(Journal::open_in(&temp.0).is_err());
        assert!(!path.exists());
        private(&temp, NAME, OLD);
        fs::set_permissions(&backup, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(append(&temp, boot_request(2)).is_err());
        fs::remove_file(&backup).unwrap();
        symlink(&path, &backup).unwrap();
        assert!(append(&temp, boot_request(2)).is_err());
        fs::remove_file(&backup).unwrap();
        let mut journal = Journal::open_in(&temp.0).unwrap();
        journal
            .records
            .push(Activation::prepare(&journal.records, boot_request(2)).unwrap());
        let conflict = OLD.trim_ascii();
        private(&temp, "journal.v1.json.bak", conflict);
        assert!(journal.commit().is_err());
        assert_eq!(fs::read(&path).unwrap(), OLD);
        assert_eq!(fs::read(&backup).unwrap(), conflict);
    }

    #[test]
    fn loader_needs_a_new_generation_and_its_own_receipt_slot() {
        let temp = Temp::new();
        let mut journal = append(&temp, boot_request(1)).unwrap();
        assert_eq!(snapshot(&temp)["version"], 2);
        assert!(!temp.0.join("journal.v1.json.bak").exists());
        assert!(advance(&mut journal, Phase::Dispatched, Some(2)).is_err());
        advance(&mut journal, Phase::SettingProfile, None).unwrap();
        assert!(journal.receipt.borrow().is_some());
        for invalid in [None, Some(1)] {
            assert!(advance(&mut journal, Phase::Dispatched, invalid).is_err());
        }
        advance(&mut journal, Phase::Dispatched, Some(2)).unwrap();
        assert!(journal.receipt.borrow().is_some());
        assert!(advance(&mut journal, Phase::Revoked, None).is_err());
        assert!(advance(&mut journal, Phase::Succeeded, Some(3)).is_err());
        advance(&mut journal, Phase::Succeeded, Some(2)).unwrap();
        assert!(journal.receipt.borrow().is_none());
        let expected = journal.records.clone();
        drop(journal);
        assert_eq!(Journal::open_in(&temp.0).unwrap().records, expected);
    }

    #[test]
    fn profile_and_loader_stops_are_distinct_and_only_the_original_handle_may_record_them() {
        for (loader, phase) in [
            (false, Phase::Revoked),
            (false, Phase::ProfileFailed),
            (false, Phase::ProfileOnly),
            (true, Phase::ProfileOnly),
            (true, Phase::Failed),
            (true, Phase::Succeeded),
        ] {
            for reopen in [false, true] {
                let temp = Temp::new();
                let mut journal = append(&temp, boot_request(1)).unwrap();
                advance(&mut journal, Phase::SettingProfile, None).unwrap();
                if loader {
                    advance(&mut journal, Phase::Dispatched, Some(2)).unwrap();
                }
                let before = journal.records.clone();
                if reopen {
                    drop(journal);
                    journal = Journal::open_in(&temp.0).unwrap();
                }
                assert_eq!(
                    advance(&mut journal, phase, loader.then_some(2)).is_ok(),
                    !reopen
                );
                let expected = if reopen {
                    before
                } else {
                    journal.records.clone()
                };
                drop(journal);
                assert_eq!(Journal::open_in(&temp.0).unwrap().records, expected);
            }
        }
    }

    #[test]
    fn profile_interruption_allows_only_observations_without_a_loader_dispatch() {
        let temp = Temp::new();
        let r = boot_request(1);
        let mut journal = append(&temp, r.clone()).unwrap();
        advance(&mut journal, Phase::SettingProfile, None).unwrap();
        drop(journal);
        let mut journal = Journal::open_in(&temp.0).unwrap();
        assert!(advance(&mut journal, Phase::Dispatched, Some(2)).is_err());
        journal.records[0].observations.push(Observation {
            boot: r.boot.clone(),
            running: r.baseline.clone(),
            target: Some(BootReading {
                profile: r.profile.clone(),
                generation: 1,
                system: r.baseline.clone(),
                plan: r.boot_plan.clone().unwrap(),
            }),
        });
        advance(&mut journal, Phase::SettingProfile, None).unwrap();
        let expected = journal.records.clone();
        assert!(advance(&mut journal, Phase::ProfileFailed, None).is_err());
        drop(journal);
        assert_eq!(Journal::open_in(&temp.0).unwrap().records, expected);
        let saved = snapshot(&temp);
        for pointer in [
            "/version",
            "/records/0/request/boot_plan",
            "/records/0/observations/0/target/plan",
        ] {
            let mut changed = saved.clone();
            if pointer == "/version" {
                changed["version"] = 1.into();
            } else {
                changed.pointer_mut(pointer).unwrap()["unknown"] = true.into();
            }
            fs::write(temp.0.join(NAME), changed.to_string()).unwrap();
            assert!(Journal::open_in(&temp.0).is_err());
        }
    }

    fn nearly_full() -> Vec<Entry> {
        let mut entries = vec![];
        for id in 1..MAX_RECORDS as u64 - 1 {
            let r = request(id);
            let mut a = Activation::prepare(&[], r.clone()).unwrap();
            a.revoke(&r.instance).unwrap();
            entries.push(Entry::from(a));
        }
        entries
    }

    #[test]
    fn last_slot_also_supports_a_boot_rollback_and_its_loader_receipt() {
        let temp = Temp::new();
        let mut entries = nearly_full();
        let r = boot_request(MAX_RECORDS as u64 - 1);
        let mut activation = Activation::prepare(&[], r.clone()).unwrap();
        let mut plan = r.boot_plan.clone().unwrap();
        plan.entry = format!("nixos-{}.conf", "a".repeat(64));
        plan.fingerprint = "d".repeat(64);
        activation.phase = Phase::Succeeded;
        activation.registered_generation = Some(2);
        activation.observations.push(Observation {
            boot: r.boot.clone(),
            running: r.baseline.clone(),
            target: Some(BootReading {
                profile: r.candidate.clone(),
                generation: 2,
                system: r.candidate.clone(),
                plan: plan.clone(),
            }),
        });
        entries.push(Entry::from(activation));
        private(
            &temp,
            NAME,
            &serde_json::to_vec(&Snapshot {
                version: 2,
                records: entries,
            })
            .unwrap(),
        );
        let mut rollback = request(MAX_RECORDS as u64);
        rollback.task = r.task;
        rollback.action = "restore-boot".into();
        rollback.source = Source::Restore(r.instance);
        rollback.boot = "ffffffff-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into();
        rollback.candidate = r.profile;
        rollback.baseline = r.candidate.clone();
        rollback.profile = r.candidate;
        rollback.generation = Some(2);
        plan.booted = rollback.baseline.clone();
        plan.selected = plan.entry.clone();
        rollback.boot_plan = Some(plan);
        let mut journal = append(&temp, rollback).unwrap();
        advance(&mut journal, Phase::SettingProfile, None).unwrap();
        advance(&mut journal, Phase::Dispatched, Some(3)).unwrap();
        advance(&mut journal, Phase::Succeeded, Some(3)).unwrap();
        drop(journal);
        let history = Journal::open_in(&temp.0).unwrap().into_records();
        assert_eq!(history.len(), MAX_RECORDS);
        assert_eq!(history.last().unwrap().registered_generation, Some(3));
    }

    #[test]
    fn the_last_slot_is_reserved_for_recovery_and_can_publish_its_receipt() {
        let temp = Temp::new();
        let bytes = serde_json::to_vec(&Snapshot {
            version: 1,
            records: nearly_full(),
        })
        .unwrap();
        private(&temp, NAME, &bytes);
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
        assert_eq!(snapshot(&temp)["version"], 1);
        assert!(!temp.0.join("journal.v1.json.bak").exists());
    }
}
