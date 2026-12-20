//! A proposal names resources. Only the current task history determines
//! whether there is new work, a job to inspect, or a result to review.
use crate::domain::{
    agent::Agent,
    capability::{Capability, REGISTRY},
    task::{Status, Task},
};
use anyhow::{Context, Result, ensure};

pub(crate) fn propose(task: &Task) -> Result<Capability> {
    ensure!(
        task.context.agent == Some(Agent::Pika),
        "task {} is not assigned to Pika",
        task.id
    );
    let mut candidates = REGISTRY
        .into_iter()
        .filter(|c| c.resource() == task.request.scope);
    let cap = candidates.next().with_context(|| {
        format!(
            "task {} has no registered capability for its scope",
            task.id
        )
    })?;
    ensure!(candidates.next().is_none(), "ambiguous task scope");
    Ok(cap)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Next<'a> {
    Run,
    Inspect(&'a str),
    Reconcile(&'a str),
    Review(&'a str),
    Manual,
    Stopped,
}

pub(crate) fn next(task: &Task) -> Next<'_> {
    match task.status() {
        Status::Created => Next::Run,
        Status::Completed | Status::Cancelled | Status::Paused => Next::Stopped,
        status => {
            let Some(action) = task.actions.last().filter(|a| a.execution.is_some()) else {
                return Next::Manual;
            };
            let id = &action.intent.id;
            match status {
                Status::ReadyForAcceptance => Next::Review(id),
                Status::NeedsReview if task.executor.is_none() => Next::Reconcile(id),
                _ => Next::Inspect(id),
            }
        }
    }
}
