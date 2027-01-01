//! A declaration is a new, owner-authored file. The original managed
//! trial is immutable evidence and never supplies authority for the write.
use super::{Loaded, PlanningSnapshot, Store};
use crate::{
    application::{
        environment::{Declaration, Scope, VerifiedTrial},
        execution::Host,
    },
    domain::{
        action::{Observation, Outcome, Step},
        capability::{Capability, Tool},
        task::{Change, Task, TaskContext},
    },
};
use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{AtFlags, CWD, Mode, OFlags, linkat, openat, statat},
    io::Errno,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Write},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::Path,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub task: u64,
    pub(super) trial: u64,
    action: String,
    handoff: u64,
    scope: String,
    tool: String,
    output: String,
    directory: String,
    device: u64,
    inode: u64,
}

impl Record {
    fn encode(task: u64, d: &Declaration) -> Self {
        Self {
            task,
            trial: d.source.task,
            action: d.source.action.clone(),
            handoff: d.source.handoff,
            scope: d.scope.name().into(),
            tool: d.source.tool.name().into(),
            output: d.source.output.clone(),
            directory: d.directory.clone(),
            device: d.device,
            inode: d.inode,
        }
    }

    fn decode(&self) -> Result<Declaration> {
        ensure!(
            Path::new(&self.directory).is_absolute(),
            "invalid declaration directory"
        );
        crate::domain::text("directory", &self.directory)?;
        Ok(Declaration {
            source: VerifiedTrial {
                task: self.trial,
                action: self.action.clone(),
                handoff: self.handoff,
                tool: Tool::parse(&self.tool)?,
                output: self.output.clone(),
            },
            scope: Scope::parse(&self.scope)?,
            directory: self.directory.clone(),
            device: self.device,
            inode: self.inode,
        })
    }
}

fn receipt() -> Observation {
    Observation {
        outcome: Outcome::Succeeded,
        evidence: "Published new declaration without replacement".into(),
    }
}

fn verification() -> Observation {
    Observation {
        outcome: Outcome::Succeeded,
        evidence: "Exact trial output and scope verified in the new file".into(),
    }
}

impl Loaded {
    pub(super) fn needs_environment(&self) -> bool {
        !self.declarations.is_empty()
            || self.uses_managed(|cap| matches!(cap, Capability::Trial(_)))
    }

    pub(super) fn needs_yq(&self) -> bool {
        self.uses_managed(|cap| matches!(cap, Capability::Trial(Tool::YqGo)))
            || self
                .declarations
                .iter()
                .any(|r| r.tool == Tool::YqGo.name())
    }

    fn by_id(&self, id: u64) -> Result<&Task> {
        let index = usize::try_from(id)?
            .checked_sub(1)
            .context("invalid task number")?;
        self.tasks
            .get(index)
            .with_context(|| format!("unknown task {id}"))
    }

    pub(super) fn validate_declarations(&self) -> Result<()> {
        let mut previous = 0;
        let mut seen = std::collections::HashSet::new();
        for r in &self.declarations {
            let d = r.decode()?;
            ensure!(
                previous < r.task
                    && r.trial < r.task
                    && seen.insert((r.trial, r.device, r.inode, &r.scope)),
                "invalid declaration sequence"
            );
            previous = r.task;
            let t = self.by_id(r.task)?;
            ensure!(
                VerifiedTrial::history(self.by_id(r.trial)?)? == d.source
                    && t.request.scope == d.request().scope
                    && t.actions.len() == 1,
                "declaration does not match the trial or task"
            );
            let a = &t.actions[0];
            ensure!(
                a.intent == d.intent() && a.execution.is_none() && a.attempts.len() == 1,
                "invalid declaration intent"
            );
            let attempt = &a.attempts[0];
            ensure!(
                (attempt.receipt.is_none() && attempt.verification.is_none())
                    || (attempt
                        .receipt
                        .as_ref()
                        .is_some_and(|r| r.outcome == Outcome::Succeeded)
                        && attempt
                            .verification
                            .as_ref()
                            .is_some_and(|v| v.outcome == Outcome::Succeeded)),
                "inconsistent declaration receipt"
            );
        }
        Ok(())
    }
}

// This wire format is consumed as data, never imported as Nix code.
pub(crate) fn contents(d: &Declaration) -> String {
    let json = serde_json::json!({
        "output": d.source.output,
        "schema": 1,
        "scope": d.scope.name(),
        "tool": d.source.tool.name(),
    });
    format!("{json}\n")
}

pub(crate) struct Review {
    pub declaration: Declaration,
    store: (u64, u64),
    source: Task,
    dir: File,
}

fn location(dir: &File, owner: u32) -> Result<(String, u64, u64)> {
    let metadata = dir.metadata()?;
    let path = std::fs::read_link(format!("/proc/self/fd/{}", dir.as_raw_fd()))?
        .into_os_string()
        .into_string()
        .map_err(|_| anyhow::anyhow!("declaration directory must be UTF-8"))?;
    crate::domain::text("directory", &path)?;
    ensure!(
        metadata.uid() == owner && metadata.mode() & 0o022 == 0 && metadata.is_dir(),
        "use a directory you own without group or public write access"
    );
    Ok((path, metadata.dev(), metadata.ino()))
}

fn same_directory(d: &Declaration, dir: &File, owner: u32) -> Result<String> {
    let (path, device, inode) = location(dir, owner)?;
    ensure!(
        device == d.device && inode == d.inode,
        "expected the original directory recorded as {}",
        d.directory.escape_debug()
    );
    Ok(path)
}

fn check_directory(d: &Declaration, dir: &File, owner: u32) -> Result<()> {
    ensure!(
        same_directory(d, dir, owner)? == d.directory,
        "declaration directory moved during review"
    );
    Ok(())
}

fn absent(dir: &File, name: &str) -> Result<()> {
    match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => Ok(()),
        Ok(_) => anyhow::bail!("{name} already exists, refusing to overwrite"),
        Err(error) => Err(error.into()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileState {
    Matches,
    Missing,
    Changed,
    Unverified,
}

fn file_state(dir: &File, d: &Declaration, owner: u32) -> Result<FileState> {
    let flags =
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY;
    let file = match openat(dir, d.name(), flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(FileState::Missing),
        Err(e) => return Err(e.into()),
    };
    let m = file.metadata()?;
    let expected = contents(d);
    ensure!(
        m.uid() == owner && m.is_file() && m.nlink() == 1 && m.mode() & 0o022 == 0,
        "unexpected declaration file"
    );
    let mut bytes = Vec::new();
    file.take(expected.len() as u64 + 1)
        .read_to_end(&mut bytes)?;
    let installed = statat(dir, d.name(), AtFlags::SYMLINK_NOFOLLOW)?;
    ensure!(
        installed.st_dev == m.dev() && installed.st_ino == m.ino(),
        "declaration missing or changed"
    );
    if m.len() == expected.len() as u64 && bytes == expected.as_bytes() {
        Ok(FileState::Matches)
    } else {
        Ok(FileState::Changed)
    }
}

impl Review {
    pub(crate) fn check_source(&self, store: (u64, u64), source: &Task) -> Result<()> {
        ensure!(
            self.store == store && &self.source == source,
            "trial changed while choosing a scope"
        );
        Ok(())
    }

    // The unnamed file remains private until linkat publishes it. Never
    // truncate, follow, or replace a destination, including a dangling link.
    fn stage(&self) -> Result<File> {
        let mut tmp = File::from(
            openat(
                &self.dir,
                ".",
                OFlags::TMPFILE | OFlags::WRONLY | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )
            .context("filesystem must support anonymous temporary files")?,
        );
        tmp.write_all(contents(&self.declaration).as_bytes())?;
        tmp.sync_all()?;
        Ok(tmp)
    }

    fn publish(&self, tmp: &File) -> Result<()> {
        let d = &self.declaration;
        check_directory(d, &self.dir, self.source.owner)?;
        linkat(
            CWD,
            format!("/proc/self/fd/{}", tmp.as_raw_fd()),
            &self.dir,
            d.name(),
            AtFlags::SYMLINK_FOLLOW,
        )?;
        self.dir.sync_all()?;
        ensure!(
            file_state(&self.dir, d, self.source.owner)? == FileState::Matches,
            "published declaration missing or changed"
        );
        check_directory(d, &self.dir, self.source.owner)
    }
}

// The declaration action and its trial link were checked together at load.
// Closing or pausing either task does not change the original receipt.
pub(crate) struct SavedDeclaration<'a> {
    pub task: &'a Task,
    pub declaration: Declaration,
}

impl SavedDeclaration<'_> {
    pub fn recorded(&self) -> bool {
        self.task.actions[0].latest() == Step::Verified
    }

    pub fn pending(&self) -> bool {
        self.task.closure.is_none() && !self.recorded()
    }

    fn inspect(self, dir: &File, directory: String, owner: u32) -> Inspection {
        // A later edit does not change the original receipt. Never return
        // untrusted file contents, even when they are a near match.
        Inspection {
            recorded: self.recorded(),
            file: file_state(dir, &self.declaration, owner).unwrap_or(FileState::Unverified),
            declaration: self.declaration,
            directory,
        }
    }
}

impl PlanningSnapshot {
    pub(crate) fn declaration_history(&self) -> Result<Vec<SavedDeclaration<'_>>> {
        self.declarations
            .iter()
            .map(|r| {
                Ok(SavedDeclaration {
                    task: &self.tasks[usize::try_from(r.task - 1)?],
                    declaration: r.decode()?,
                })
            })
            .collect()
    }
}

pub(crate) struct Inspection {
    pub declaration: Declaration,
    pub directory: String,
    pub recorded: bool,
    pub file: FileState,
}

pub(crate) enum DirectoryMatch {
    One(u64, Inspection),
    Multiple(String, Vec<u64>),
}

impl Store {
    pub(crate) fn task_details(&self, id: u64) -> Result<(Task, Option<Declaration>)> {
        let state = self.existing_snapshot()?.context("no saved tasks")?;
        let d = state
            .declarations
            .iter()
            .find(|r| r.task == id)
            .map(Record::decode)
            .transpose()?;
        let task = state
            .tasks
            .into_iter()
            .find(|task| task.id == id)
            .with_context(|| format!("unknown task {id}"))?;
        Ok((task, d))
    }

    pub(crate) fn review_declaration(
        &self,
        dir: File,
        id: u64,
        scope: Scope,
        host: &impl Host,
    ) -> Result<Review> {
        let state_dir = self.lock_existing()?.context("no saved trials")?;
        let m = state_dir.metadata()?;
        let state = self.load(&state_dir)?;
        let task = state.by_id(id)?;
        let source = VerifiedTrial::current(task, &state.rules, host)?;
        let (directory, device, inode) = location(&dir, self.owner)?;
        let store = (m.dev(), m.ino());
        ensure!(
            store != (device, inode),
            "choose a configuration directory outside the task store"
        );
        let declaration = Declaration {
            source,
            scope,
            directory,
            device,
            inode,
        };
        if let Some(saved) = state.declarations.iter().find(|r| {
            r.trial == id && r.scope == scope.name() && device == r.device && inode == r.inode
        }) {
            anyhow::bail!(
                "already recorded, inspect pikanix env reconcile {}",
                saved.task
            );
        }
        absent(&dir, &declaration.name())?;
        Ok(Review {
            declaration,
            source: task.clone(),
            dir,
            store,
        })
    }

    pub(crate) fn keep(&self, review: &Review, host: &impl Host) -> Result<u64> {
        let dir = self.lock_existing()?.context("missing trial store")?;
        let m = dir.metadata()?;
        ensure!(review.store == (m.dev(), m.ino()), "changed task store");
        let d = &review.declaration;
        let mut state = self.load(&dir)?;
        let recheck = |state: &Loaded| -> Result<()> {
            let t = state.by_id(d.source.task)?;
            ensure!(
                *t == review.source && VerifiedTrial::current(t, &state.rules, host)? == d.source,
                "trial changed during review"
            );
            check_directory(d, &review.dir, self.owner)?;
            absent(&review.dir, &d.name())
        };
        recheck(&state)?;
        let tmp = review.stage()?;
        let id = state.append_task(self.owner, d.request(), TaskContext::default())?;
        let task = state.tasks.last_mut().context("missing declaration task")?;
        task.apply(Change::Begin(d.intent()))?;
        task.validate_history()?;
        state.declarations.push(Record::encode(id, d));
        self.save(&dir, &state)?;
        // A durable, unique intent precedes the first visible file. Reload
        // instead of ever treating an existing file as proof of execution.
        let commit = || -> Result<()> {
            let mut current = self.load(&dir)?;
            ensure!(
                current.by_id(id)? == state.by_id(id)?
                    && current.declarations.last().is_some_and(|r| r.task == id),
                "declaration task changed"
            );
            recheck(&current)?;
            review.publish(&tmp)?;
            let task = current
                .tasks
                .last_mut()
                .context("missing declaration task")?;
            ensure!(task.id == id, "task ordering changed");
            task.apply(Change::Receipt {
                action: "declare".into(),
                attempt: 1,
                value: receipt(),
            })?;
            task.apply(Change::Verify {
                action: "declare".into(),
                attempt: 1,
                value: verification(),
            })?;
            task.validate_history()?;
            self.save(&dir, &current)
        };
        commit().with_context(|| {
            format!("inspect pikanix env reconcile {id} before any further work")
        })?;
        Ok(id)
    }

    pub(crate) fn reconcile_declaration(&self, dir: &File, id: u64) -> Result<Inspection> {
        let (task, declaration) = self.task_details(id)?;
        let d = declaration.context("expected a declaration task, inspect task list")?;
        let directory = same_directory(&d, dir, self.owner)
            .context("cannot verify declaration in this directory, no changes made")?;
        Ok(SavedDeclaration {
            task: &task,
            declaration: d,
        }
        .inspect(dir, directory, self.owner))
    }

    pub(crate) fn reconcile_here(&self, dir: &File) -> Result<Vec<DirectoryMatch>> {
        let Some(snapshot) = self.existing_snapshot()? else {
            return Ok(Vec::new());
        };
        let (directory, device, inode) = location(dir, self.owner)?;
        // Use only names recorded for this directory. Never discover inputs
        // by scanning the project or select a winner by task age or closure.
        let mut files = BTreeMap::new();
        for saved in snapshot.declaration_history()? {
            let d = &saved.declaration;
            if (d.device, d.inode) == (device, inode) {
                files.entry(d.name()).or_insert_with(Vec::new).push(saved);
            }
        }
        let mut matches = Vec::new();
        for (name, mut entries) in files {
            if entries.len() == 1 {
                let saved = entries.pop().context("missing declaration")?;
                matches.push(DirectoryMatch::One(
                    saved.task.id,
                    saved.inspect(dir, directory.clone(), self.owner),
                ));
            } else {
                matches.push(DirectoryMatch::Multiple(
                    name,
                    entries.iter().map(|s| s.task.id).collect(),
                ));
            }
        }
        Ok(matches)
    }
}
