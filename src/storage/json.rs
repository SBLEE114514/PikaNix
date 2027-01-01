mod checks;
#[cfg(test)]
mod critical;
pub(crate) mod environment;
mod workflow;
#[cfg(test)]
mod yq;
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
        evidence::Facts,
        policy::{Decision, Preference},
        session::Session,
        task::{Change, Request, Status, Task, TaskContext},
    },
};
use anyhow::{Context, Result, ensure};
pub(crate) use checks::CheckGroup;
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
const CHECK_VERSION: u32 = 6;
const TRACK_VERSION: u32 = 7;
const ENVIRONMENT_VERSION: u32 = 8;
const CRITICAL_VERSION: u32 = 9;
const YQ_VERSION: u32 = 10;
const SERVICE_METRICS_VERSION: u32 = 11;
const GC_ROOTS_VERSION: u32 = 12;
const PROGRAM_ORIGIN_VERSION: u32 = 13;
const V12_BACKUP: &str = "tasks.v12.json.bak";
const V11_BACKUP: &str = "tasks.v11.json.bak";
const V10_BACKUP: &str = "tasks.v10.json.bak";
const V9_BACKUP: &str = "tasks.v9.json.bak";
const V8_BACKUP: &str = "tasks.v8.json.bak";
const V7_BACKUP: &str = "tasks.v7.json.bak";
const V6_BACKUP: &str = "tasks.v6.json.bak";
const V5_BACKUP: &str = "tasks.v5.json.bak";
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
    checks: Vec<CheckGroup>,
    declarations: Vec<environment::Record>,
}

impl Loaded {
    fn empty() -> Self {
        Self {
            version: OWNER_VERSION,
            original: None,
            tasks: vec![],
            sessions: vec![],
            rules: vec![],
            checks: vec![],
            declarations: vec![],
        }
    }

    // A manual task or owner-reported action can contain arbitrary names.
    // Only policy, approvals and executor records carry managed semantics.
    fn uses_managed(&self, selected: fn(Capability) -> bool) -> bool {
        self.rules.iter().any(|r| selected(r.capability))
            || self.tasks.iter().any(|t| {
                t.authority
                    .approval
                    .as_ref()
                    .is_some_and(|a| selected(a.capability))
                    || t.actions.iter().any(|a| {
                        a.execution.is_some()
                            && Capability::lookup(&a.intent.capability).is_ok_and(selected)
                    })
            })
    }

    fn needs_critical(&self) -> bool {
        self.checks.iter().any(CheckGroup::critical)
            || self.uses_managed(|cap| cap == Capability::CriticalServices)
    }

    fn observations(&self) -> impl Iterator<Item = &Facts> {
        self.tasks
            .iter()
            .flat_map(|t| &t.actions)
            .filter_map(|a| a.execution.as_ref()?.facts.as_ref())
    }

    fn append_task(&mut self, owner: u32, request: Request, context: TaskContext) -> Result<u64> {
        let id = self.tasks.len() as u64 + 1;
        let mut task = Task::create(id, owner, request)?;
        task.context = context;
        self.tasks.push(task);
        Ok(id)
    }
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
    #[serde(skip_serializing_if = "Option::is_none")]
    checks: Option<Vec<checks::CheckRecord>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    declarations: Option<Vec<environment::Record>>,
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
    // Mark the task independently so a missing declaration cannot turn
    // an interrupted owner write into a manually reportable action.
    #[serde(skip_serializing_if = "Option::is_none")]
    declaration_trial: Option<u64>,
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
            authority: (version >= POLICY_VERSION).then(|| AuthorityRecord::encode(t)),
            declaration_trial: None,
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
            (OWNER_VERSION..=PROGRAM_ORIGIN_VERSION, Some(progress)) => {
                progress.restore(&mut task, &self.status)?
            }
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
            self.authority.is_some() == (version >= POLICY_VERSION),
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
        self.guarded_at(identity, id, None, edit)
    }
}

impl Store {
    // An interactive review may supply the path about to be shown.
    // Approval and reservation still recheck what they actually record.
    pub(crate) fn guarded_at<R>(
        &self,
        identity: (u64, u64),
        id: u64,
        proposed: Option<&str>,
        edit: impl FnOnce(&mut Task, &[Preference]) -> Result<R>,
    ) -> Result<R> {
        let dir = self.lock_existing()?.context("missing task store")?;
        let meta = dir.metadata()?;
        ensure!((meta.dev(), meta.ino()) == identity, "different task store");
        let mut state = self.load(&dir)?;
        let group = CheckGroup::active_for(&state.checks, id)?;
        if let Some(g) = group {
            // This check precedes the callback: dispatch itself may occur
            // there without any mutation of the in-memory task.
            g.check_system(&state.tasks, proposed)?;
        }
        let task = state
            .tasks
            .iter_mut()
            .find(|t| t.id == id)
            .context("task not found")?;
        let original = task.clone();
        let result = edit(task, &state.rules)?;
        if task != &original {
            // A queued resume may race a takeover using another action ID.
            // Check this under the reservation lock, before dispatch.
            if !original.actions.is_empty() && task.actions.len() > original.actions.len() {
                ensure!(
                    group.is_none(),
                    "a saved check cannot dispatch a second operation"
                );
            }
            task.validate_history()?;
            if let Some(g) = group.filter(|g| g.tracking.is_some()) {
                let changed = task.authority.approval != original.authority.approval;
                let approved = state.tasks[id as usize - 1]
                    .authority
                    .approval
                    .as_ref()
                    .filter(|_| changed)
                    .map(|approval| approval.baseline.as_str());
                g.check_system(&state.tasks, approved)?;
            }
            self.save(&dir, &state)?;
        }
        Ok(result)
    }
}
pub(crate) struct PlanningSnapshot {
    pub identity: (u64, u64),
    pub tasks: Vec<Task>,
    pub rules: Vec<Preference>,
    pub checks: Vec<CheckGroup>,
    declarations: Vec<environment::Record>,
}

impl Store {
    pub(crate) fn planning_snapshot(&self) -> Result<PlanningSnapshot> {
        let dir = self
            .shared_directory()?
            .context("no saved tasks or checks; inspect pikanix status")?;
        self.snapshot_at(&dir)
    }

    // Only after a confirmed first check. A competing writer that created
    // the directory during the prompt must win, even if no tasks exist yet.
    pub(crate) fn first_check_snapshot(&self) -> Result<PlanningSnapshot> {
        let parent = self.dir.parent().context("missing state parent")?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        DirBuilder::new()
            .mode(0o700)
            .create(&self.dir)
            .context("could not initialize state after review; inspect pikanix plan history")?;
        let snapshot = self.planning_snapshot()?;
        ensure!(
            snapshot.checks.is_empty(),
            "check history changed during confirmation; review plan history and retry"
        );
        Ok(snapshot)
    }

    // A first look must not initialize an owner directory. Only a missing
    // directory counts as empty. Existing files use normal validation.
    pub(crate) fn existing_snapshot(&self) -> Result<Option<PlanningSnapshot>> {
        let Some(dir) = self.existing_directory()? else {
            return Ok(None);
        };
        dir.try_lock_shared()
            .context("local state busy or unavailable, retry the read")?;
        self.snapshot_at(&dir).map(Some)
    }

    fn snapshot_at(&self, dir: &File) -> Result<PlanningSnapshot> {
        let meta = dir.metadata()?;
        let state = self.load(dir)?;
        Ok(PlanningSnapshot {
            identity: (meta.dev(), meta.ino()),
            tasks: state.tasks,
            rules: state.rules,
            checks: state.checks,
            declarations: state.declarations,
        })
    }

    pub(crate) fn rules(&self) -> Result<Vec<Preference>> {
        Ok(self.read_state()?.rules)
    }

    pub(crate) fn set_rule(
        &self,
        capability: Capability,
        agent: Option<Agent>,
        decision: Option<Decision>,
    ) -> Result<()> {
        let dir = if let Some(decision) = decision {
            decision.check_for(capability)?;
            self.lock()?
        } else if let Some(dir) = self.lock_existing()? {
            dir
        } else {
            return Ok(());
        };
        let mut state = self.load(&dir)?;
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
            // Completed trials can still be reviewed as the source of a new
            // declaration. Fence a deny -> remove during that review as well.
            let source =
                matches!(capability, Capability::Trial(_)) && t.status() == Status::Completed;
            if (t.closure.is_none() || source)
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
        let meta = self
            .shared_directory()?
            .context("missing task store")?
            .metadata()?;
        Ok((meta.dev(), meta.ino()))
    }

    pub(crate) fn initialize(&self) -> Result<(u64, u64)> {
        let meta = self.lock()?.metadata()?;
        Ok((meta.dev(), meta.ino()))
    }

    // Lock the directory inode, which remains stable across tasks.json replacement.
    fn lock(&self) -> Result<File> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        self.lock_existing()?.context("state directory disappeared")
    }

    fn lock_existing(&self) -> Result<Option<File>> {
        let Some(dir) = self.existing_directory()? else {
            return Ok(None);
        };
        dir.lock()?;
        Ok(Some(dir))
    }

    fn shared_directory(&self) -> Result<Option<File>> {
        let Some(dir) = self.existing_directory()? else {
            return Ok(None);
        };
        dir.lock_shared()?;
        Ok(Some(dir))
    }

    fn read_state(&self) -> Result<Loaded> {
        match self.shared_directory()? {
            Some(dir) => self.load(&dir),
            None => Ok(Loaded::empty()),
        }
    }

    fn existing_directory(&self) -> Result<Option<File>> {
        let dir = match self.open_directory() {
            Ok(dir) => dir,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        self.validate_directory(&dir)?;
        Ok(Some(dir))
    }

    fn open_directory(&self) -> std::io::Result<File> {
        File::options()
            .read(true)
            .custom_flags((OFlags::NOFOLLOW | OFlags::DIRECTORY).bits() as i32)
            .open(&self.dir)
    }

    fn validate_directory(&self, dir: &File) -> Result<()> {
        let meta = dir.metadata()?;
        ensure!(
            meta.uid() == self.owner && meta.mode() & 0o077 == 0,
            "expected private state directory owned by current user: {}",
            self.dir.display()
        );
        Ok(())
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
                    && self.read_private(dir, V4_BACKUP)?.is_none()
                    && self.read_private(dir, V5_BACKUP)?.is_none()
                    && self.read_private(dir, V6_BACKUP)?.is_none()
                    && self.read_private(dir, V7_BACKUP)?.is_none()
                    && self.read_private(dir, V8_BACKUP)?.is_none()
                    && self.read_private(dir, V9_BACKUP)?.is_none()
                    && self.read_private(dir, V10_BACKUP)?.is_none()
                    && self.read_private(dir, V11_BACKUP)?.is_none()
                    && self.read_private(dir, V12_BACKUP)?.is_none(),
                "{STATE} missing but a backup exists; inspect snapshots before continuing"
            );
            return Ok(Loaded::empty());
        };
        let data: Snapshot = serde_json::from_slice(&original).context("invalid tasks.json")?;
        ensure!(
            (1..=PROGRAM_ORIGIN_VERSION).contains(&data.version),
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
            data.policy.is_some() == (data.version >= POLICY_VERSION),
            "policy does not match storage version"
        );
        ensure!(
            data.checks.is_some() == (data.version >= CHECK_VERSION),
            "checks do not match storage version"
        );
        ensure!(
            data.declarations.is_some() == (data.version >= ENVIRONMENT_VERSION),
            "declarations do not match storage version"
        );
        let links = data
            .tasks
            .iter()
            .filter_map(|t| t.declaration_trial.map(|trial| (t.id, trial)));
        ensure!(
            links.eq(data
                .declarations
                .iter()
                .flatten()
                .map(|d| (d.task, d.trial))),
            "declaration links do not match task records"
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
        let mut state = Loaded {
            version: data.version,
            original: Some(original),
            rules,
            sessions,
            tasks,
            declarations: data.declarations.unwrap_or_default(),
            checks: vec![],
        };
        for record in data.checks.unwrap_or_default() {
            state.push_check(record.decode()?)?;
        }
        ensure!(
            state.version >= TRACK_VERSION || state.checks.iter().all(|g| g.tracking.is_none()),
            "tracking does not match storage version"
        );
        state.validate_tracking()?;
        ensure!(
            state.version >= ENVIRONMENT_VERSION || !state.needs_environment(),
            "environment authority requires v8"
        );
        ensure!(
            state.version >= CRITICAL_VERSION || !state.needs_critical(),
            "critical service checks and authority require v9"
        );
        ensure!(
            state.version >= YQ_VERSION || !state.needs_yq(),
            "yq-go trial and declarations require v10"
        );
        ensure!(
            state.version >= SERVICE_METRICS_VERSION
                || !state.observations().any(Facts::has_service_metrics),
            "failed service metrics require v11"
        );
        ensure!(
            state.version >= GC_ROOTS_VERSION
                || !state.observations().any(Facts::has_gc_root_count),
            "GC root counts require v12"
        );
        ensure!(
            state.version >= PROGRAM_ORIGIN_VERSION
                || !state.uses_managed(|c| c == Capability::ProgramOrigin),
            "program origin checks and authority require v13"
        );
        state.validate_declarations()?;
        Ok(state)
    }

    fn save(&self, dir: &File, state: &Loaded) -> Result<()> {
        // A matching source-version backup means migration was interrupted.
        // Finish it on the next edit, even if that edit needs no new fields.
        state.validate_tracking()?;
        state.validate_declarations()?;
        let version = if state.version == PROGRAM_ORIGIN_VERSION
            || state.uses_managed(|c| c == Capability::ProgramOrigin)
            || (state.version == GC_ROOTS_VERSION && self.read_private(dir, V12_BACKUP)?.is_some())
        {
            PROGRAM_ORIGIN_VERSION
        } else if state.version == GC_ROOTS_VERSION
            || state.observations().any(Facts::has_gc_root_count)
            || (state.version == SERVICE_METRICS_VERSION
                && self.read_private(dir, V11_BACKUP)?.is_some())
        {
            GC_ROOTS_VERSION
        } else if state.version == SERVICE_METRICS_VERSION
            || state.observations().any(Facts::has_service_metrics)
            || (state.version == YQ_VERSION && self.read_private(dir, V10_BACKUP)?.is_some())
        {
            SERVICE_METRICS_VERSION
        } else if state.version == YQ_VERSION
            || state.needs_yq()
            || (state.version == CRITICAL_VERSION && self.read_private(dir, V9_BACKUP)?.is_some())
        {
            YQ_VERSION
        } else if state.version == CRITICAL_VERSION
            || state.needs_critical()
            || (state.version == ENVIRONMENT_VERSION
                && self.read_private(dir, V8_BACKUP)?.is_some())
        {
            CRITICAL_VERSION
        } else if state.version == ENVIRONMENT_VERSION
            || state.needs_environment()
            || (state.version == TRACK_VERSION && self.read_private(dir, V7_BACKUP)?.is_some())
        {
            ENVIRONMENT_VERSION
        } else if state.version == TRACK_VERSION
            || state.checks.iter().any(|g| g.tracking.is_some())
            || (state.version == CHECK_VERSION && self.read_private(dir, V6_BACKUP)?.is_some())
        {
            TRACK_VERSION
        } else if state.version == CHECK_VERSION
            || !state.checks.is_empty()
            || (state.version == POLICY_VERSION && self.read_private(dir, V5_BACKUP)?.is_some())
        {
            CHECK_VERSION
        } else if state.version == POLICY_VERSION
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
                POLICY_VERSION => V5_BACKUP,
                CHECK_VERSION => V6_BACKUP,
                TRACK_VERSION => V7_BACKUP,
                ENVIRONMENT_VERSION => V8_BACKUP,
                CRITICAL_VERSION => V9_BACKUP,
                YQ_VERSION => V10_BACKUP,
                SERVICE_METRICS_VERSION => V11_BACKUP,
                GC_ROOTS_VERSION => V12_BACKUP,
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
        let mut data = Snapshot {
            version,
            declarations: (version >= ENVIRONMENT_VERSION).then(|| state.declarations.clone()),
            checks: (version >= CHECK_VERSION)
                .then(|| state.checks.iter().map(Into::into).collect()),
            policy: (version >= POLICY_VERSION)
                .then(|| PolicyRecord::encode(self.owner, &state.rules)),
            sessions: (version >= CONTEXT_VERSION).then(|| Sessions::encode(&state.sessions)),
            tasks: state
                .tasks
                .iter()
                .map(|t| Record::from_task(t, version))
                .collect(),
        };
        for d in &state.declarations {
            // validate_declarations checked the one-based task numbers.
            data.tasks[usize::try_from(d.task - 1)?].declaration_trial = Some(d.trial);
        }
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
        let dir = if context.session.is_some() {
            self.lock_existing()?.context("session not found")?
        } else {
            self.lock()?
        };
        self.insert_locked(&dir, requests, context)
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
            state.append_task(self.owner, request, context)?;
        }
        self.save(dir, &state)?;
        Ok(state.tasks.split_off(start))
    }
}

impl Store {
    pub(crate) fn update_task(
        &self,
        id: u64,
        change: Change,
        identity: Option<(u64, u64)>,
    ) -> Result<Task> {
        let dir = self
            .lock_existing()?
            .with_context(|| format!("task {id} not found"))?;
        if let Some(identity) = identity {
            let meta = dir.metadata()?;
            ensure!((meta.dev(), meta.ino()) == identity, "different task store");
        }
        let mut state = self.load(&dir)?;
        let task = state
            .tasks
            .iter_mut()
            .find(|t| t.id == id)
            .with_context(|| format!("task {id} not found"))?;
        if state.declarations.iter().any(|record| record.task == id) {
            ensure!(
                matches!(
                    change,
                    Change::Complete { .. } | Change::Cancel | Change::Control { .. }
                ),
                "inspect the original declaration with env reconcile {id}"
            );
        }
        let mut updated = task.clone();
        updated.apply(change)?;
        if &updated != task {
            updated.validate_history()?;
            *task = updated.clone();
            self.save(&dir, &state)?;
        }
        Ok(updated)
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
        self.update_task(id, change, None)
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
        let dir = self.lock_existing()?.context("session not found")?;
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
        let state = self.read_state()?;
        Ok((state.sessions, state.tasks))
    }
    fn list(&self) -> Result<Vec<Task>> {
        Ok(self.read_state()?.tasks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::fs;
    #[test]
    fn a_missing_reviewed_directory_is_never_recreated_to_dispatch_or_save_a_group() {
        let store = temporary_store();
        let initial = store.planning_snapshot().unwrap();
        fs::remove_dir(&store.dir).unwrap();
        assert!(
            store
                .guarded_at(initial.identity, 1, None, |_, _| Ok(()))
                .is_err()
        );
        assert!(
            store
                .insert_check(&[Capability::Space], Some(&initial))
                .is_err()
        );
        assert!(!store.dir.exists());
    }

    #[test]
    fn first_check_rejects_storage_initialized_while_awaiting_confirmation() {
        let parent = temporary_store();
        let store = Store {
            dir: parent.dir.join("owner"),
            owner: parent.owner,
        };
        assert!(store.existing_snapshot().unwrap().is_none());
        store.insert_check(&[Capability::Space], None).unwrap();
        let saved = fs::read(store.dir.join(STATE)).unwrap();
        assert!(store.first_check_snapshot().is_err());
        assert_eq!(fs::read(store.dir.join(STATE)).unwrap(), saved);
        fs::remove_dir_all(parent.dir).unwrap();
    }

    pub(super) fn temporary_store() -> Store {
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

    const V5_DIAGNOSTIC: &str = include_str!("../../tests/fixtures/tasks-v5-diagnostic.json");

    fn install_legacy(store: &Store, sample: &str) -> Vec<u8> {
        let bytes = sample
            .replace("1000", &store.owner.to_string())
            .into_bytes();
        store
            .replace(&store.lock().unwrap(), &bytes, None, STATE)
            .unwrap();
        bytes
    }

    #[test]
    fn ordinary_edit_finishes_interrupted_v5_upgrade_only_with_exact_backup() {
        let store = temporary_store();
        let path = store.dir.join(STATE);
        let backup = store.dir.join("tasks.v5.json.bak");
        let original = install_legacy(&store, V5_DIAGNOSTIC);
        let old: Value = serde_json::from_slice(&original).unwrap();
        fs::copy(&path, &backup).unwrap();
        fs::write(&backup, b"other").unwrap();

        assert!(store.create_session().is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read(&backup).unwrap(), b"other");
        fs::write(&backup, &original).unwrap();
        store.create_session().unwrap();
        let data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(data["version"], 6);
        assert_eq!(data["checks"], json!([]));
        assert_eq!(data["tasks"], old["tasks"]);
        assert_eq!(data["policy"], old["policy"]);
        assert_eq!(fs::read(&backup).unwrap(), original);
        fs::remove_file(&path).unwrap();
        assert!(store.create_session().is_err());
        assert!(!path.exists());
        fs::remove_dir_all(store.dir).unwrap();
    }

    #[test]
    fn workflow_revision_changed_before_confirmation_cannot_redirect_a_check() {
        use crate::application::workflow::Workflow;
        use Capability::{CurrentSystem, Space};
        let store = temporary_store();
        let revision = "morning@1";
        let approved = [Space, CurrentSystem];
        store
            .register_workflow(Workflow::new(revision.into(), &approved).unwrap())
            .unwrap();
        let review = store.planning_snapshot().unwrap();
        let catalog = store.dir.join("workflows.json");
        let initial = fs::read(&catalog).unwrap();
        let mut edited: Value = serde_json::from_slice(&initial).unwrap();
        edited["workflows"][0]["steps"]
            .as_array_mut()
            .unwrap()
            .reverse();
        fs::write(&catalog, serde_json::to_vec(&edited).unwrap()).unwrap();
        assert!(
            store
                .insert_workflow_check(revision, &approved, &review)
                .is_err()
        );
        assert!(!store.dir.join(STATE).exists());
        fs::write(&catalog, initial).unwrap();
        let (group, tasks) = store
            .insert_workflow_check(revision, &approved, &review)
            .unwrap();
        assert_eq!((group, tasks.len()), (1, 2));
        assert!(tasks[0].request.goal.contains("morning@1 [1/2]"));
        let saved = fs::read(store.dir.join(STATE)).unwrap();
        assert!(
            store
                .insert_workflow_check(revision, &approved, &review)
                .is_err()
        );
        assert_eq!(saved, fs::read(store.dir.join(STATE)).unwrap());
        fs::remove_dir_all(store.dir).unwrap();
    }

    #[test]
    fn v6_backup_recovers_without_fabricating_new_checks() {
        let store = temporary_store();
        store
            .insert_check(&[Capability::Generations], None)
            .unwrap();
        let path = store.dir.join(STATE);
        let backup = store.dir.join("tasks.v6.json.bak");
        let original = fs::read(&path).unwrap();
        fs::copy(&path, &backup).unwrap();
        fs::write(&backup, b"other state").unwrap();
        assert!(store.create_session().is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        fs::write(&backup, &original).unwrap();
        store.create_session().unwrap();
        let before: Value = serde_json::from_slice(&original).unwrap();
        let after: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(before["version"], 6);
        assert_eq!(after["version"], 7);
        assert_eq!(before["tasks"], after["tasks"]);
        assert_eq!(before["checks"], after["checks"]);
        assert_eq!(fs::read(&backup).unwrap(), original);
        fs::remove_file(path).unwrap();
        assert!(store.create_session().is_err());
        fs::remove_dir_all(store.dir).unwrap();
    }

    #[test]
    fn historical_boot_is_readable_but_cannot_be_filled_by_another_executor() {
        use crate::application::execution::ExecutionStore;
        let store = temporary_store();
        let caps = [Capability::Generations, Capability::FailedServices];
        store.insert_check(&caps, None).unwrap();
        let path = store.dir.join(STATE);
        let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        saved["version"] = json!(7);
        saved["checks"][0]["tracking"] = json!({
            "boot":"aaaaaaaa-bbbb-4444-9999-123456789abc",
            "phase":{"before":"/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-nixos-system-other"}
        });
        let bytes = serde_json::to_vec(&saved).unwrap();
        fs::write(&path, &bytes).unwrap();
        let snapshot = store.planning_snapshot().unwrap();
        for id in [1, 2] {
            let result: Result<()> = store.guarded(snapshot.identity, id, |_, _| {
                panic!("must reject stale executor before dispatch")
            });
            assert!(result.unwrap_err().to_string().contains("different boot"));
        }
        assert_eq!(fs::read(&path).unwrap(), bytes);
        fs::remove_dir_all(store.dir).unwrap();
    }

    #[test]
    fn check_created_while_confirming_prevents_duplicate_group() {
        let store = temporary_store();
        let caps = [Capability::Space];
        let before = store.planning_snapshot().unwrap();
        store.insert_check(&caps, None).unwrap();
        let path = store.dir.join(STATE);
        let saved = fs::read(&path).unwrap();
        assert!(store.insert_check(&caps, Some(&before)).is_err());
        assert_eq!(saved, fs::read(path).unwrap());
        fs::remove_dir_all(store.dir).unwrap();
    }

    #[test]
    fn check_references_must_be_ordered_unique_and_pinned_to_read_only_tasks() {
        use Capability::{Generations, Space};
        let store = temporary_store();
        let path = store.dir.join(STATE);
        store.insert_check(&[Generations, Space], None).unwrap();
        store.insert_check(&[Space], None).unwrap();
        assert_eq!(store.planning_snapshot().unwrap().checks.len(), 2);
        let valid: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let mut reversed = valid["checks"][0]["steps"].clone();
        reversed.as_array_mut().unwrap().reverse();
        for (field, invalid) in [
            ("/version", json!(5)),
            ("/checks", Value::Null),
            ("/checks/0/id", json!(2)),
            ("/checks/0/steps", json!([])),
            ("/checks/0/steps", reversed),
            ("/checks/1/steps/0/task", json!(2)),
            ("/checks/0/steps/0/task", json!(0)),
            ("/checks/0/steps/0/task", json!(u64::MAX)),
            ("/checks/0/steps/0/version", json!("2")),
            ("/checks/0/steps/0/capability", json!("unknown")),
            ("/checks/0/steps/0/capability", json!("nix.store-space")),
            ("/tasks/0/authority", Value::Null),
            ("/policy", Value::Null),
        ] {
            let mut bad = valid.clone();
            if invalid.is_null() {
                let (object, key) = field.rsplit_once('/').unwrap();
                bad.pointer_mut(object)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .remove(key)
                    .unwrap();
            } else {
                *bad.pointer_mut(field).unwrap() = invalid;
            }
            let bytes = serde_json::to_vec(&bad).unwrap();
            fs::write(&path, &bytes).unwrap();
            assert!(store.create_session().is_err(), "{field}");
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        let mut write = valid;
        write["checks"][1]["steps"][0]["capability"] = json!("nix.build-probe");
        write["tasks"][2]["scope"] = json!("nix:probe");
        fs::write(&path, serde_json::to_vec(&write).unwrap()).unwrap();
        assert!(store.list().is_err());
        fs::remove_dir_all(store.dir).unwrap();
    }

    #[test]
    fn invalid_check_publishes_no_tasks_or_backups() {
        use Capability::{BuildProbe, Space};
        let store = temporary_store();
        let path = store.dir.join(STATE);
        let backup = store.dir.join("tasks.v5.json.bak");
        let original = install_legacy(&store, V5_DIAGNOSTIC);
        for invalid in [&[][..], &[Space, Space], &[Space, BuildProbe]] {
            assert!(store.insert_check(invalid, None).is_err());
            assert_eq!(fs::read(&path).unwrap(), original);
            assert!(!backup.exists());
        }
        fs::remove_dir_all(store.dir).unwrap();
    }

    #[test]
    fn first_check_preserves_legacy_tasks_without_guessing_groups() {
        use Capability::{Generations, Space};
        for (version, sample) in [
            (1, include_str!("../../tests/fixtures/tasks-v1.json")),
            (2, include_str!("../../tests/fixtures/tasks-v2.json")),
            (3, include_str!("../../tests/fixtures/tasks-v3.json")),
            (4, include_str!("../../tests/fixtures/tasks-v4.json")),
            (5, V5_DIAGNOSTIC),
        ] {
            let store = temporary_store();
            let original = install_legacy(&store, sample);
            let before = store.planning_snapshot().unwrap();
            assert!(before.checks.is_empty());
            let (id, tasks) = store.insert_check(&[Space, Generations], None).unwrap();
            assert_eq!(id, 1);
            assert_eq!(tasks.len(), 2);
            assert!(
                tasks
                    .iter()
                    .all(|t| t.context == TaskContext::default() && t.authority.approval.is_none())
            );
            let snapshot = store.planning_snapshot().unwrap();
            assert_eq!(snapshot.checks.len(), 1);
            assert_eq!(snapshot.checks[0].steps, [(2, Space), (3, Generations)]);
            assert_eq!(before.tasks, snapshot.tasks[..1]);
            assert_eq!(tasks, snapshot.tasks[1..]);
            let backup = store.dir.join(format!("tasks.v{version}.json.bak"));
            assert_eq!(fs::read(backup).unwrap(), original);
            fs::remove_dir_all(store.dir).unwrap();
        }
    }
}
