//! Groups link tasks. Optional tracking pins a comparison target and boot,
//! but never supplies authority, progress or evidence.
use super::{Loaded, PlanningSnapshot, Store, Task};
use crate::{
    application::plan::{
        self,
        tracking::{self, Phase, Tracking},
    },
    domain::{
        capability::Capability,
        evidence::{Facts, system_output},
    },
    nixos::boot_id,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, os::unix::fs::MetadataExt};

#[derive(PartialEq, Eq)]
pub(crate) struct CheckGroup {
    pub id: u64,
    pub steps: Vec<(u64, Capability)>,
    pub tracking: Option<Tracking>,
}

impl CheckGroup {
    // Both the read-only policy view and the executor use the same group
    // membership and boot boundary. Historical reports do not use this gate.
    pub(crate) fn active_for(groups: &[Self], task: u64) -> Result<Option<&Self>> {
        let group = groups.iter().find(|g| g.steps.iter().any(|s| s.0 == task));
        if let Some(tracking) = group.and_then(|g| g.tracking.as_ref()) {
            tracking.check_boot(&boot_id()?)?;
        }
        Ok(group)
    }

    pub(crate) fn critical(&self) -> bool {
        self.steps
            .iter()
            .any(|s| s.1 == Capability::CriticalServices)
    }

    pub(crate) fn same_steps(&self, other: &Self) -> bool {
        self.steps
            .iter()
            .map(|s| s.1)
            .eq(other.steps.iter().map(|s| s.1))
    }

    fn require_same_steps(&self, previous: &Self) -> Result<()> {
        ensure!(
            self.same_steps(previous),
            "tracked check steps differ from baseline"
        );
        Ok(())
    }

    // A boot can contain several runtime activations. Pin the group to
    // the first managed intent, including one whose receipt is missing.
    // An approval alone is revocable and does not establish a baseline.
    pub(crate) fn check_system(&self, tasks: &[Task], proposed: Option<&str>) -> Result<()> {
        if self.tracking.is_none() {
            return Ok(());
        }
        let mut systems = self.steps.iter().filter_map(|&(id, cap)| {
            let task = &tasks[id as usize - 1];
            plan::check_action(task, cap).map(|action| action.intent.baseline.as_str())
        });
        if let Some(first) = systems.next() {
            ensure!(
                systems.all(|path| path == first) && proposed.is_none_or(|path| path == first),
                "check #{} belongs to a different running system; inspect pikanix plan report --check {}",
                self.id,
                self.id
            );
        }
        Ok(())
    }

    pub(crate) fn task<'a>(&self, tasks: &'a [Task], cap: Capability) -> Option<&'a Task> {
        let &(id, _) = self.steps.iter().find(|s| s.1 == cap)?;
        tasks.get(id as usize - 1)
    }

    pub(crate) fn observed<'a>(
        &self,
        tasks: &'a [Task],
        cap: Capability,
    ) -> Option<(&'a str, &'a Facts)> {
        let (running, facts) = tracking::observation(self.task(tasks, cap)?, cap)?;
        Some((running, facts?))
    }

    pub(crate) fn complete(&self, tasks: &[Task]) -> bool {
        self.steps
            .iter()
            .all(|&(_, cap)| self.observed(tasks, cap).is_some())
    }

    // Do not backfill an outstanding query with evidence from the
    // following phase on the same boot.
    pub(crate) fn require_complete(&self, tasks: &[Task]) -> Result<()> {
        let stage = if self
            .tracking
            .as_ref()
            .is_some_and(|t| matches!(t.phase, Phase::Before(_)))
        {
            "baseline"
        } else {
            "verification"
        };
        ensure!(
            self.complete(tasks),
            "incomplete {stage} #{}; inspect pikanix plan report --check {}",
            self.id,
            self.id
        );
        Ok(())
    }
}

impl Store {
    pub(crate) fn insert_check(
        &self,
        caps: &[Capability],
        reviewed: Option<&PlanningSnapshot>,
    ) -> Result<(u64, Vec<Task>)> {
        self.new_group(caps, reviewed, None, None)
    }

    pub(crate) fn insert_workflow_check(
        &self,
        id: &str,
        caps: &[Capability],
        reviewed: &PlanningSnapshot,
    ) -> Result<(u64, Vec<Task>)> {
        self.new_group(caps, Some(reviewed), None, Some(id))
    }

    pub(crate) fn insert_tracked(
        &self,
        reviewed: &PlanningSnapshot,
        tracked: Tracking,
        critical: bool,
    ) -> Result<(u64, Vec<Task>)> {
        self.new_group(
            tracking::steps(critical),
            Some(reviewed),
            Some(tracked),
            None,
        )
    }

    fn new_group(
        &self,
        caps: &[Capability],
        reviewed: Option<&PlanningSnapshot>,
        tracking: Option<Tracking>,
        workflow: Option<&str>,
    ) -> Result<(u64, Vec<Task>)> {
        let dir = if reviewed.is_some() {
            self.lock_existing()?
                .context("reviewed state directory disappeared")?
        } else {
            self.lock()?
        };
        let mut state = self.load(&dir)?;
        // A second terminal may have created a matching group while the
        // first was waiting for confirmation. Never silently switch groups.
        if let Some(snapshot) = reviewed {
            let meta = dir.metadata()?;
            ensure!(
                snapshot.identity == (meta.dev(), meta.ino())
                    && snapshot.checks == state.checks
                    && snapshot
                        .checks
                        .iter()
                        .filter(|g| g.steps.iter().map(|s| s.1).eq(caps.iter().copied()))
                        .flat_map(|g| &g.steps)
                        .all(|&(id, _)| snapshot.tasks[id as usize - 1]
                            == state.tasks[id as usize - 1]),
                "check history changed during confirmation; review plan history and retry"
            );
        }
        if let Some(tracked) = &tracking {
            tracked.check_boot(&boot_id()?)?;
        }
        // Re-resolve under the same lock as allocation. A changed catalog
        // must never redirect an earlier confirmation to different tasks.
        let requests = if let Some(id) = workflow {
            let (current, requests) = self.workflow_at(&dir, id)?.expand()?;
            ensure!(current == caps, "workflow changed during review");
            requests
        } else {
            caps.iter().copied().map(plan::request).collect()
        };
        let id = state.checks.len() as u64 + 1;
        let start = state.tasks.len();
        let mut steps = Vec::new();
        for (&cap, request) in caps.iter().zip(requests) {
            let task = state.append_task(self.owner, request, Default::default())?;
            steps.push((task, cap));
        }
        state.push_check(CheckGroup {
            id,
            steps,
            tracking,
        })?;
        self.save(&dir, &state)?;
        Ok((id, state.tasks.split_off(start)))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CheckRecord {
    id: u64,
    steps: Vec<StepRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tracking: Option<TrackingRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrackingRecord {
    boot: String,
    #[serde(with = "PhaseRecord")]
    phase: Phase,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Phase", rename_all = "lowercase")]
enum PhaseRecord {
    Before(String),
    Live(u64),
    After(u64),
    Recovery(u64),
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
            tracking: group.tracking.as_ref().map(|t| TrackingRecord {
                boot: t.boot.clone(),
                phase: t.phase.clone(),
            }),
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
        Ok(CheckGroup {
            id: self.id,
            steps,
            tracking: self.tracking.map(|t| Tracking {
                boot: t.boot,
                phase: t.phase,
            }),
        })
    }
}

impl Loaded {
    // Validate links against the same snapshot on both read and write.
    // A later boot can add a new group, never backfill an earlier one.
    pub(super) fn validate_tracking(&self) -> Result<()> {
        // A verification permits at most one subsequent recovery check
        // for the same baseline and boot. Other groups never supply it.
        let mut seen = HashMap::new();
        for group in &self.checks {
            let Some(t) = &group.tracking else { continue };
            tracking::validate_boot(&t.boot)?;
            match &t.phase {
                Phase::Before(path) => {
                    system_output(path)?;
                    ensure!(
                        group
                            .steps
                            .iter()
                            .map(|s| s.1)
                            .eq(tracking::steps(group.critical()).iter().copied()),
                        "unexpected tracked check steps"
                    );
                }
                Phase::Live(id) | Phase::After(id) => {
                    ensure!(*id > 0 && *id < group.id, "invalid baseline check ID");
                    let baseline = &self.checks[*id as usize - 1];
                    let live = matches!(t.phase, Phase::Live(_));
                    ensure!(
                        baseline.tracking.as_ref().is_some_and(|base| matches!(
                            base.phase,
                            Phase::Before(_)
                        ) && (t.boot == base.boot)
                            == live),
                        "verification boot does not match its baseline and phase"
                    );
                    group.require_same_steps(baseline)?;
                    if live {
                        baseline.require_complete(&self.tasks)?;
                    }
                    ensure!(
                        seen.insert((*id, &t.boot), Some(group)).is_none(),
                        "duplicate verification for this boot"
                    );
                }
                Phase::Recovery(id) => {
                    let Some(previous) = seen.get_mut(&(*id, &t.boot)).and_then(Option::take)
                    else {
                        anyhow::bail!("recovery check requires a unique verification on this boot");
                    };
                    group.require_same_steps(previous)?;
                    previous.require_complete(&self.tasks)?;
                }
            }
        }
        Ok(())
    }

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
                plan::group_check(cap)
                    && self.tasks[id as usize - 1].request.scope == cap.resource(),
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
