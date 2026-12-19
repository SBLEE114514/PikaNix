use super::progress::ProgressRecord;
use crate::{
    application::task::Repository,
    domain::task::{Change, Request, Status, Task},
};
use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{AtFlags, Mode, OFlags, RenameFlags, openat, renameat, renameat_with, unlinkat},
    io::Errno,
};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{DirBuilder, File},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::PathBuf,
};

const VERSION: u32 = 2;
const STATE: &str = "tasks.json";
const BACKUP: &str = "tasks.v1.json.bak";

struct Loaded {
    version: u32,
    original: Option<Vec<u8>>,
    tasks: Vec<Task>,
}

fn status_name(status: Status) -> &'static str {
    match status {
        Status::Created => "Created",
        Status::InProgress => "InProgress",
        Status::NeedsReview => "NeedsReview",
        Status::Retryable => "Retryable",
        Status::ReadyForAcceptance => "ReadyForAcceptance",
        Status::Completed => "Completed",
        Status::Failed => "Failed",
        Status::Cancelled => "Cancelled",
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    tasks: Vec<Record>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: u64,
    owner: u32,
    goal: String,
    scope: String,
    constraints: Vec<String>,
    acceptance: String,
    status: String,
    parent: Option<u64>,
    executor: Option<String>,
    handoff: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<ProgressRecord>,
}

impl From<&Task> for Record {
    fn from(t: &Task) -> Self {
        let r = &t.request;
        Self {
            id: t.id,
            owner: t.owner,
            goal: r.goal.clone(),
            scope: r.scope.clone(),
            constraints: r.constraints.clone(),
            acceptance: r.acceptance.clone(),
            status: status_name(t.status()).into(),
            progress: Some(ProgressRecord::from(t)),
            parent: t.parent,
            executor: t.executor.clone(),
            handoff: t.handoff,
        }
    }
}

impl Record {
    fn into_task(self, owner: u32, version: u32) -> Result<Task> {
        ensure!(self.owner == owner, "task owner mismatch");
        ensure!(
            self.parent.is_none() && self.executor.is_none() && self.handoff == 0,
            "unsupported task state"
        );
        let mut task = Task::create(
            self.id,
            self.owner,
            Request {
                goal: self.goal,
                scope: self.scope,
                constraints: self.constraints,
                acceptance: self.acceptance,
            },
        )?;
        match (version, self.progress) {
            (1, None) => {}
            (VERSION, Some(progress)) => progress.restore(&mut task, &self.status)?,
            _ => anyhow::bail!("progress does not match storage version"),
        }
        ensure!(
            self.status == status_name(task.status()),
            "unsupported task state"
        );
        Ok(task)
    }
}

pub struct Store {
    dir: PathBuf,
    owner: u32,
}
impl Store {
    pub fn local() -> Result<Self> {
        let root = env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .map(|p| p.join(".local/state"))
            })
            .context("set an absolute XDG_STATE_HOME or HOME")?;
        Ok(Self {
            dir: root.join("pikanix"),
            owner: rustix::process::geteuid().as_raw(),
        })
    }

    // Lock the directory inode, which remains stable across tasks.json replacement.
    fn lock(&self) -> Result<File> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        let dir = File::options()
            .read(true)
            .custom_flags((OFlags::NOFOLLOW | OFlags::DIRECTORY).bits() as i32)
            .open(&self.dir)?;
        let meta = dir.metadata()?;
        ensure!(
            meta.uid() == self.owner && meta.mode() & 0o077 == 0,
            "expected private state directory owned by current user: {}",
            self.dir.display()
        );
        dir.lock()?;
        Ok(dir)
    }

    fn read_private(&self, dir: &File, name: &str) -> Result<Option<Vec<u8>>> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let mut file = match openat(dir, name, flags, Mode::empty()) {
            Ok(fd) => File::from(fd),
            Err(Errno::NOENT) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.uid() == self.owner && meta.mode() & 0o077 == 0,
            "expected private {name} owned by current user"
        );
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    fn load(&self, dir: &File) -> Result<Loaded> {
        let Some(original) = self.read_private(dir, STATE)? else {
            ensure!(
                self.read_private(dir, BACKUP)?.is_none(),
                "{STATE} missing but {BACKUP} exists; inspect both snapshots before continuing"
            );
            return Ok(Loaded {
                version: VERSION,
                original: None,
                tasks: vec![],
            });
        };
        let data: Snapshot = serde_json::from_slice(&original).context("invalid tasks.json")?;
        ensure!(
            matches!(data.version, 1 | VERSION),
            "unsupported task storage version {}",
            data.version
        );
        // Deserialize to the typed record first to catch duplicate keys. Then
        // reject shapes Serde would silently normalize (positional structs
        // and missing nullable fields). Key order and whitespace don't matter.
        ensure!(
            serde_json::from_slice::<serde_json::Value>(&original)? == serde_json::to_value(&data)?,
            "invalid tasks.json record shape"
        );
        let tasks = data
            .tasks
            .into_iter()
            .enumerate()
            .map(|(index, r)| {
                ensure!(r.id == index as u64 + 1, "invalid task ID sequence");
                r.into_task(self.owner, data.version)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Loaded {
            version: data.version,
            original: Some(original),
            tasks,
        })
    }

    fn save(&self, dir: &File, state: &Loaded) -> Result<()> {
        if state.version == 1 {
            let old = state.original.as_deref().context("missing v1 snapshot")?;
            if self.read_private(dir, BACKUP)?.is_none() {
                self.replace(dir, old, None, BACKUP)?;
            }
            ensure!(
                self.read_private(dir, BACKUP)?.as_deref() == Some(old),
                "existing {BACKUP} does not match v1 data; preserve both files and inspect before upgrading"
            );
        }
        let data = Snapshot {
            version: VERSION,
            tasks: state.tasks.iter().map(Record::from).collect(),
        };
        let bytes = serde_json::to_vec_pretty(&data)?;
        self.replace(dir, &bytes, state.original.as_deref(), STATE)
    }

    fn replace(&self, dir: &File, bytes: &[u8], original: Option<&[u8]>, name: &str) -> Result<()> {
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        let mut attempt = 1u64;
        let (tmp, mut file) = loop {
            let name = format!(".tasks-{}-{attempt}.tmp", std::process::id());
            match openat(dir, &name, flags, Mode::RUSR | Mode::WUSR) {
                Ok(fd) => break (name, File::from(fd)),
                Err(Errno::EXIST) => attempt += 1,
                Err(e) => return Err(e.into()),
            }
        };
        let result = (|| -> Result<()> {
            file.write_all(bytes)?;
            file.sync_all()?;
            if let Some(expected) = original {
                ensure!(
                    self.read_private(dir, name)?.as_deref() == Some(expected),
                    "{name} changed during update; reload before retrying"
                );
                renameat(dir, &tmp, dir, name)?;
            } else {
                renameat_with(dir, &tmp, dir, name, RenameFlags::NOREPLACE)?;
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = unlinkat(dir, &tmp, AtFlags::empty());
        }
        result?;
        dir.sync_all()
            .context("task file replaced but durability uncertain; check task list before retrying")
    }
}

impl Repository for Store {
    fn insert(&self, request: Request) -> Result<Task> {
        let dir = self.lock()?;
        let mut state = self.load(&dir)?;
        let task = Task::create(state.tasks.len() as u64 + 1, self.owner, request)?;
        state.tasks.push(task);
        self.save(&dir, &state)?;
        Ok(state.tasks.pop().expect("just inserted"))
    }
    fn update(&self, id: u64, change: Change) -> Result<Task> {
        let dir = self.lock()?;
        let mut state = self.load(&dir)?;
        let task = state
            .tasks
            .iter_mut()
            .find(|t| t.id == id)
            .with_context(|| format!("task {id} not found"))?;
        let mut updated = task.clone();
        updated.apply(change)?;
        if &updated != task {
            updated.validate_history()?;
            *task = updated.clone();
            self.save(&dir, &state)?;
        }
        Ok(updated)
    }
    fn list(&self) -> Result<Vec<Task>> {
        let dir = self.lock()?;
        Ok(self.load(&dir)?.tasks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn temporary_store() -> Store {
        let dir = env::temp_dir().join(format!(
            "pikanix-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Store {
            dir,
            owner: rustix::process::geteuid().as_raw(),
        }
    }

    #[test]
    fn a_manual_edit_between_load_and_commit_is_preserved() {
        let store = temporary_store();
        let dir = store.lock().unwrap();
        let path = store.dir.join(STATE);
        let initial = store.load(&dir).unwrap();
        store.save(&dir, &initial).unwrap();
        let before = store.load(&dir).unwrap();
        let edited = br#"{"version":2,"tasks":[]} "#;
        fs::write(&path, edited).unwrap();
        let error = store.save(&dir, &before).unwrap_err();
        assert!(error.to_string().contains("changed during update"));
        assert_eq!(fs::read(&path).unwrap(), edited);
        assert_eq!(fs::read_dir(&store.dir).unwrap().count(), 1);
        fs::remove_dir_all(store.dir).unwrap();
    }

    #[test]
    fn interrupted_snapshot_does_not_block_next_write() {
        let store = temporary_store();
        let dir = &store.dir;
        let stale = dir.join(format!(".tasks-{}-1.tmp", std::process::id()));
        fs::write(&stale, "partial").unwrap();
        let result = store.insert(Request {
            goal: "build".into(),
            scope: ".".into(),
            constraints: vec!["local".into()],
            acceptance: "success".into(),
        });
        assert_eq!(fs::read_to_string(stale).unwrap(), "partial");
        fs::remove_dir_all(&store.dir).unwrap();
        assert_eq!(result.unwrap().id, 1);
    }
}
