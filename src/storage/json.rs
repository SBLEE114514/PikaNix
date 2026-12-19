use crate::{
    application::task::Repository,
    domain::task::{Request, Status, Task},
};
use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{AtFlags, Mode, OFlags, openat, renameat, unlinkat},
    io::Errno,
};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{DirBuilder, File},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::PathBuf,
};

const VERSION: u32 = 1;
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
            status: match t.status {
                Status::Created => "Created".into(),
            },
            parent: t.parent,
            executor: t.executor.clone(),
            handoff: t.handoff,
        }
    }
}

impl Record {
    fn into_task(self, owner: u32) -> Result<Task> {
        ensure!(self.owner == owner, "task owner mismatch");
        ensure!(
            self.status == "Created"
                && self.parent.is_none()
                && self.executor.is_none()
                && self.handoff == 0,
            "unsupported task state"
        );
        Task::create(
            self.id,
            self.owner,
            Request {
                goal: self.goal,
                scope: self.scope,
                constraints: self.constraints,
                acceptance: self.acceptance,
            },
        )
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

    fn load(&self, dir: &File) -> Result<Vec<Task>> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = match openat(dir, "tasks.json", flags, Mode::empty()) {
            Ok(fd) => File::from(fd),
            Err(Errno::NOENT) => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.uid() == self.owner && meta.mode() & 0o077 == 0,
            "expected private tasks.json owned by current user"
        );
        let data: Snapshot = serde_json::from_reader(file).context("invalid tasks.json")?;
        ensure!(
            data.version == VERSION,
            "unsupported task storage version {}",
            data.version
        );
        data.tasks
            .into_iter()
            .enumerate()
            .map(|(index, r)| {
                ensure!(r.id == index as u64 + 1, "invalid task ID sequence");
                r.into_task(self.owner)
            })
            .collect()
    }

    fn save(&self, dir: &File, tasks: &[Task]) -> Result<()> {
        let data = Snapshot {
            version: VERSION,
            tasks: tasks.iter().map(Record::from).collect(),
        };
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
            serde_json::to_writer_pretty(&mut file, &data)?;
            file.sync_all()?;
            renameat(dir, &tmp, dir, "tasks.json")?;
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
        let mut tasks = self.load(&dir)?;
        let task = Task::create(tasks.len() as u64 + 1, self.owner, request)?;
        tasks.push(task);
        self.save(&dir, &tasks)?;
        Ok(tasks.pop().expect("just inserted"))
    }
    fn list(&self) -> Result<Vec<Task>> {
        let dir = self.lock()?;
        self.load(&dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn interrupted_snapshot_does_not_block_next_write() {
        let dir = env::temp_dir().join(format!(
            "pikanix-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let store = Store {
            dir: dir.clone(),
            owner: rustix::process::geteuid().as_raw(),
        };
        let stale = dir.join(format!(".tasks-{}-1.tmp", std::process::id()));
        fs::write(&stale, "partial").unwrap();
        let result = store.insert(Request {
            goal: "build".into(),
            scope: ".".into(),
            constraints: vec!["local".into()],
            acceptance: "success".into(),
        });
        assert_eq!(fs::read_to_string(stale).unwrap(), "partial");
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(result.unwrap().id, 1);
    }
}
