//! A check stores only ordered references. Tasks retain their own authority,
//! handoff, progress and evidence.
use super::{Loaded, PlanningSnapshot, Store, Task};
use crate::{application::plan, domain::capability::Capability};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::os::unix::fs::MetadataExt;

#[derive(PartialEq, Eq)]
pub(crate) struct CheckGroup {
    pub id: u64,
    pub steps: Vec<(u64, Capability)>,
}

impl Store {
    pub(crate) fn insert_check(
        &self,
        caps: &[Capability],
        reviewed: Option<&PlanningSnapshot>,
    ) -> Result<(u64, Vec<Task>)> {
        let dir = self.lock()?;
        let mut state = self.load(&dir)?;
        // A second terminal may have created a matching group while the
        // first was waiting for confirmation. Never silently switch groups.
        if let Some(snapshot) = reviewed {
            let meta = dir.metadata()?;
            ensure!(
                snapshot.identity == (meta.dev(), meta.ino()) && snapshot.checks == state.checks,
                "check history changed during confirmation; review plan history and retry"
            );
        }
        let id = state.checks.len() as u64 + 1;
        let start = state.tasks.len();
        let mut steps = Vec::new();
        for &cap in caps {
            let task = state.append_task(self.owner, plan::request(cap), Default::default())?;
            steps.push((task, cap));
        }
        state.push_check(CheckGroup { id, steps })?;
        self.save(&dir, &state)?;
        Ok((id, state.tasks.split_off(start)))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CheckRecord {
    id: u64,
    steps: Vec<StepRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StepRecord {
    task: u64,
    capability: String,
    version: String,
}

impl From<&CheckGroup> for CheckRecord {
    fn from(group: &CheckGroup) -> Self {
        Self {
            id: group.id,
            steps: group
                .steps
                .iter()
                .map(|&(task, cap)| StepRecord {
                    task,
                    capability: cap.name().into(),
                    version: cap.version().into(),
                })
                .collect(),
        }
    }
}

impl CheckRecord {
    pub(super) fn decode(self) -> Result<CheckGroup> {
        let mut steps = Vec::new();
        for step in self.steps {
            let cap = Capability::lookup(&step.capability)?;
            ensure!(
                cap.version() == step.version,
                "unsupported check capability version"
            );
            steps.push((step.task, cap));
        }
        Ok(CheckGroup { id: self.id, steps })
    }
}

impl Loaded {
    pub(super) fn push_check(&mut self, group: CheckGroup) -> Result<()> {
        ensure!(
            group.id == self.checks.len() as u64 + 1,
            "invalid check ID sequence"
        );
        ensure!(!group.steps.is_empty(), "empty check");
        // All tasks in a check are allocated together. Ordinary tasks may
        // appear between groups, never inside one.
        let mut previous = self
            .checks
            .last()
            .and_then(|g| g.steps.last())
            .map_or(0, |s| s.0);
        for (i, &(id, cap)) in group.steps.iter().enumerate() {
            ensure!(
                id > previous && id <= self.tasks.len() as u64 && (i == 0 || id == previous + 1),
                "invalid check task sequence"
            );
            ensure!(
                cap.read_only() && self.tasks[id as usize - 1].request.scope == cap.resource(),
                "expected a read-only check matching task scope"
            );
            ensure!(
                !group.steps[..i].iter().any(|s| s.1 == cap),
                "duplicate check capability"
            );
            previous = id;
        }
        self.checks.push(group);
        Ok(())
    }
}
