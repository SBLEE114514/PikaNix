mod workflow;
use super::{
    context::{ContextRecord, Sessions},
    policy::{AuthorityRecord, PolicyRecord},
    progress::ProgressRecord,
};
use crate::{
    application::task::Repository,
    domain::{
        agent::Agent,
        capability::Capability,
        policy::{Decision, Preference},
        session::Session,
        task::{Change, Request, Status, Task, TaskContext},
    },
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

const OWNER_VERSION: u32 = 2;
const MANAGED_VERSION: u32 = 3;
const CONTEXT_VERSION: u32 = 4;
const POLICY_VERSION: u32 = 5;
const V4_BACKUP: &str = "tasks.v4.json.bak";
const V3_BACKUP: &str = "tasks.v3.json.bak";
const STATE: &str = "tasks.json";
const V1_BACKUP: &str = "tasks.v1.json.bak";
const V2_BACKUP: &str = "tasks.v2.json.bak";

struct Loaded {
    version: u32,
    original: Option<Vec<u8>>,
    tasks: Vec<Task>,
    sessions: Vec<Session>,
    rules: Vec<Preference>,
}

fn status_name(status: Status) -> &'static str {
    match status {
        Status::Created => "Created",
        Status::Paused => "Paused",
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
    #[serde(skip_serializing_if = "Option::is_none")]
    sessions: Option<Sessions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    policy: Option<PolicyRecord>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    paused: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    context: Option<ContextRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    authority: Option<AuthorityRecord>,
}

impl Record {
    fn from_task(t: &Task, version: u32) -> Self {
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
            paused: (version >= MANAGED_VERSION).then_some(t.paused),
            authority: (version == POLICY_VERSION).then(|| AuthorityRecord::encode(t)),
            context: (version >= CONTEXT_VERSION).then(|| t.context.into()),
            parent: t.parent,
            executor: t.executor.clone(),
            handoff: t.handoff,
        }
    }
}

impl Record {
    fn into_task(
        self,
        owner: u32,
        version: u32,
        session_count: usize,
        rules: &[Preference],
    ) -> Result<Task> {
        ensure!(self.owner == owner, "task owner mismatch");
        ensure!(
            self.parent.is_none()
                && if version >= MANAGED_VERSION {
                    self.paused.is_some()
                } else {
                    self.paused.is_none() && self.handoff == 0 && self.executor.is_none()
                },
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
        ensure!(
            self.context.is_some() == (version >= CONTEXT_VERSION),
            "task context does not match storage version"
        );
        if let Some(context) = self.context {
            task.context = context.decode(session_count)?;
        }
        task.paused = self.paused.unwrap_or(false);
        task.handoff = self.handoff;
        task.executor = self.executor;
        match (version, self.progress) {
            (1, None) => {}
            (
                OWNER_VERSION | MANAGED_VERSION | CONTEXT_VERSION | POLICY_VERSION,
                Some(progress),
            ) => progress.restore(&mut task, &self.status)?,
            _ => anyhow::bail!("progress does not match storage version"),
        }
        ensure!(
            version >= MANAGED_VERSION || task.actions.iter().all(|a| a.execution.is_none()),
            "execution metadata requires v3"
        );
        ensure!(
            self.status == status_name(task.status()),
            "unsupported task state"
        );
        ensure!(
            self.authority.is_some() == (version == POLICY_VERSION),
            "task authority does not match storage version"
        );
        if let Some(record) = self.authority {
            task.authority = record.decode(&task, rules)?;
        }
        Ok(task)
    }
}

pub struct Store {
    dir: PathBuf,
    owner: u32,
}
impl Store {
    #[cfg(test)]
    pub(crate) fn for_test(dir: PathBuf) -> Self {
        Self {
            dir,
            owner: rustix::process::geteuid().as_raw(),
        }
    }
}

impl crate::application::execution::ExecutionStore for Store {
    // The directory, policy and task are reloaded
    // under the same lock at reservation, submission and receipt commit.
    fn guarded<R>(
        &self,
        identity: (u64, u64),
        id: u64,
        edit: impl FnOnce(&mut Task, &[Preference]) -> Result<R>,
    ) -> Result<R> {
        let dir = self.lock()?;
        let meta = dir.metadata()?;
        ensure!((meta.dev(), meta.ino()) == identity, "different task store");
        let mut state = self.load(&dir)?;
        let task = state
            .tasks
            .iter_mut()
            .find(|t| t.id == id)
            .context("task not found")?;
        let original = task.clone();
        let result = edit(task, &state.rules)?;
        if task != &original {
            task.validate_history()?;
            self.save(&dir, &state)?;
        }
        Ok(result)
    }
}
pub(crate) struct PlanningSnapshot {
    pub identity: (u64, u64),
    pub tasks: Vec<Task>,
    pub rules: Vec<Preference>,
}

impl Store {
    pub(crate) fn planning_snapshot(&self) -> Result<PlanningSnapshot> {
        let dir = self.lock()?;
        let meta = dir.metadata()?;
        let state = self.load(&dir)?;
        Ok(PlanningSnapshot {
            identity: (meta.dev(), meta.ino()),
            tasks: state.tasks,
            rules: state.rules,
        })
    }

    pub(crate) fn rules(&self) -> Result<Vec<Preference>> {
        Ok(self.load(&self.lock()?)?.rules)
    }

    pub(crate) fn set_rule(
        &self,
        capability: Capability,
        agent: Option<Agent>,
        decision: Option<Decision>,
    ) -> Result<()> {
        let dir = self.lock()?;
        let mut state = self.load(&dir)?;
        if let Some(decision) = decision {
            decision.check_for(capability)?;
        }
        let pos = state
            .rules
            .iter()
            .position(|r| r.capability == capability && r.agent == agent);
        if pos.map(|i| state.rules[i].decision) == decision {
            return Ok(());
        }
        if let Some(i) = pos {
            state.rules.remove(i);
        }
        if let Some(decision) = decision {
            state.rules.push(Preference {
                capability,
                agent,
                decision,
            });
        }
        for t in &mut state.tasks {
            if t.closure.is_none()
                && t.request.scope == capability.resource()
                && (agent.is_none() || t.context.agent == agent)
            {
                t.authority.invalidate()?;
            }
        }
        self.save(&dir, &state)
    }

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

    pub(crate) fn identity(&self) -> Result<(u64, u64)> {
        let dir = self.lock()?;
        let meta = dir.metadata()?;
        Ok((meta.dev(), meta.ino()))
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
                self.read_private(dir, V1_BACKUP)?.is_none()
                    && self.read_private(dir, V2_BACKUP)?.is_none()
                    && self.read_private(dir, V3_BACKUP)?.is_none()
                    && self.read_private(dir, V4_BACKUP)?.is_none(),
                "{STATE} missing but a backup exists; inspect snapshots before continuing"
            );
            return Ok(Loaded {
                version: OWNER_VERSION,
                original: None,
                tasks: vec![],
                sessions: vec![],
                rules: vec![],
            });
        };
        let data: Snapshot = serde_json::from_slice(&original).context("invalid tasks.json")?;
        ensure!(
            matches!(
                data.version,
                1 | OWNER_VERSION | MANAGED_VERSION | CONTEXT_VERSION | POLICY_VERSION
            ),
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
        ensure!(
            data.sessions.is_some() == (data.version >= CONTEXT_VERSION),
            "sessions do not match storage version"
        );
        ensure!(
            data.policy.is_some() == (data.version == POLICY_VERSION),
            "policy does not match storage version"
        );
        let rules = data
            .policy
            .map(|p| p.decode(self.owner))
            .transpose()?
            .unwrap_or_default();
        let sessions = data
            .sessions
            .map(|s| s.decode(self.owner))
            .transpose()?
            .unwrap_or_default();
        let tasks = data
            .tasks
            .into_iter()
            .enumerate()
            .map(|(index, r)| {
                ensure!(r.id == index as u64 + 1, "invalid task ID sequence");
                r.into_task(self.owner, data.version, sessions.len(), &rules)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Loaded {
            version: data.version,
            original: Some(original),
            rules,
            sessions,
            tasks,
        })
    }

    fn save(&self, dir: &File, state: &Loaded) -> Result<()> {
        // A matching source-version backup means migration was interrupted.
        // Finish it on the next edit, even if that edit needs no new fields.
        let version = if state.version == POLICY_VERSION
            || !state.rules.is_empty()
            || state.tasks.iter().any(|t| t.authority.approval.is_some())
            || (state.version == CONTEXT_VERSION && self.read_private(dir, V4_BACKUP)?.is_some())
        {
            POLICY_VERSION
        } else if state.version >= CONTEXT_VERSION
            || !state.sessions.is_empty()
            || state.tasks.iter().any(|t| t.context.agent.is_some())
            || (state.version == MANAGED_VERSION && self.read_private(dir, V3_BACKUP)?.is_some())
        {
            CONTEXT_VERSION
        } else if state.version == MANAGED_VERSION
            || (state.version == OWNER_VERSION && self.read_private(dir, V2_BACKUP)?.is_some())
            || state
                .tasks
                .iter()
                .any(|t| t.handoff > 0 || t.actions.iter().any(|a| a.execution.is_some()))
        {
            MANAGED_VERSION
        } else {
            OWNER_VERSION
        };
        if let Some(old) = state
            .original
            .as_deref()
            .filter(|_| state.version < version)
        {
            let backup = match state.version {
                1 => V1_BACKUP,
                OWNER_VERSION => V2_BACKUP,
                MANAGED_VERSION => V3_BACKUP,
                CONTEXT_VERSION => V4_BACKUP,
                _ => anyhow::bail!("unsupported upgrade"),
            };
            if self.read_private(dir, backup)?.is_none() {
                self.replace(dir, old, None, backup)?;
            }
            ensure!(
                self.read_private(dir, backup)?.as_deref() == Some(old),
                "existing {backup} does not match current data; preserve both files and inspect before upgrading"
            );
        }
        let data = Snapshot {
            version,
            policy: (version == POLICY_VERSION)
                .then(|| PolicyRecord::encode(self.owner, &state.rules)),
            sessions: (version >= CONTEXT_VERSION).then(|| Sessions::encode(&state.sessions)),
            tasks: state
                .tasks
                .iter()
                .map(|t| Record::from_task(t, version))
                .collect(),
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
        dir.sync_all().with_context(|| {
            format!("{name} replaced but durability uncertain; inspect saved state before retrying")
        })
    }
}

impl Store {
    pub(crate) fn insert_many(
        &self,
        requests: Vec<Request>,
        context: TaskContext,
    ) -> Result<Vec<Task>> {
        self.insert_locked(&self.lock()?, requests, context)
    }

    fn insert_locked(
        &self,
        dir: &File,
        requests: Vec<Request>,
        context: TaskContext,
    ) -> Result<Vec<Task>> {
        ensure!(!requests.is_empty(), "empty task selection");
        let mut state = self.load(dir)?;
        if let Some(id) = context.session {
            let session = state
                .sessions
                .iter()
                .find(|s| s.id == id)
                .context("session not found")?;
            ensure!(!session.closed, "session is closed");
        }
        let start = state.tasks.len();
        for request in requests {
            let mut task = Task::create(state.tasks.len() as u64 + 1, self.owner, request)?;
            task.context = context;
            state.tasks.push(task);
        }
        self.save(dir, &state)?;
        Ok(state.tasks.split_off(start))
    }
}

impl Repository for Store {
    fn insert(&self, request: Request, context: TaskContext) -> Result<Task> {
        Ok(self
            .insert_many(vec![request], context)?
            .pop()
            .expect("just inserted"))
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
    fn create_session(&self) -> Result<Session> {
        let dir = self.lock()?;
        let mut state = self.load(&dir)?;
        let session = Session {
            id: state.sessions.len() as u64 + 1,
            owner: self.owner,
            closed: false,
        };
        state.sessions.push(session.clone());
        self.save(&dir, &state)?;
        Ok(session)
    }
    fn set_closed(&self, id: u64, closed: bool) -> Result<Session> {
        let dir = self.lock()?;
        let mut state = self.load(&dir)?;
        let session = state
            .sessions
            .iter_mut()
            .find(|s| s.id == id)
            .context("session not found")?;
        if session.closed == closed {
            return Ok(session.clone());
        }
        session.closed = closed;
        let result = session.clone();
        self.save(&dir, &state)?;
        Ok(result)
    }
    fn sessions(&self) -> Result<(Vec<Session>, Vec<Task>)> {
        let dir = self.lock()?;
        let state = self.load(&dir)?;
        Ok((state.sessions, state.tasks))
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
        let result = store.insert(
            Request {
                goal: "build".into(),
                scope: ".".into(),
                constraints: vec!["local".into()],
                acceptance: "success".into(),
            },
            Default::default(),
        );
        assert_eq!(fs::read_to_string(stale).unwrap(), "partial");
        fs::remove_dir_all(&store.dir).unwrap();
        assert_eq!(result.unwrap().id, 1);
    }
}
