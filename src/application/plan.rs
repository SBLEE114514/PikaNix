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

// The backend sees temporary positions and public capability descriptions.
// It has no task repository, user identity, policy or dispatch interface.
pub(crate) trait Backend {
    fn order(&self, instruction: &str, options: &[Capability]) -> Result<Vec<usize>>;
}

pub(crate) fn inference_options(selected: &[(&Task, Capability)]) -> Result<Vec<Capability>> {
    ensure!(
        (2..=16).contains(&selected.len()),
        "local ordering needs 2 to 16 tasks"
    );
    selected
        .iter()
        .map(|&(task, cap)| {
            ensure!(
                !task.paused && task.closure.is_none(),
                "task {} is paused or closed",
                task.id
            );
            Ok(cap)
        })
        .collect()
}

pub(crate) fn rank(
    backend: &impl Backend,
    instruction: &str,
    options: &[Capability],
) -> Result<Vec<usize>> {
    ensure!(instruction.len() <= 1024, "instruction exceeds 1024 bytes");
    crate::domain::text("instruction", instruction)?;
    let mut slots = backend.order(instruction, options)?;
    ensure!(
        slots.len() == options.len(),
        "incomplete or extra model output"
    );
    let mut seen = vec![false; options.len()];
    for slot in &mut slots {
        ensure!(
            (1..=options.len()).contains(slot),
            "unknown model selection"
        );
        *slot -= 1;
        ensure!(!seen[*slot], "duplicate model selection");
        seen[*slot] = true;
    }
    Ok(slots)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fake(Vec<usize>);
    impl Backend for Fake {
        fn order(&self, instruction: &str, options: &[Capability]) -> Result<Vec<usize>> {
            assert_eq!(instruction, "build first");
            assert_eq!(
                options,
                &[Capability::CurrentSystem, Capability::BuildProbe]
            );
            Ok(self.0.clone())
        }
    }

    #[test]
    fn replaceable_backends_can_only_permute_the_selected_slots() {
        let order = |ids| {
            rank(
                &Fake(ids),
                "build first",
                &[Capability::CurrentSystem, Capability::BuildProbe],
            )
        };
        assert_eq!(order(vec![1, 2]).unwrap(), vec![0, 1]);
        assert_eq!(order(vec![2, 1]).unwrap(), vec![1, 0]);
        for bad in [
            vec![2, 2],
            vec![2],
            vec![1, 2, 3],
            vec![3, 1],
            vec![0, 1],
            vec![usize::MAX, 1],
        ] {
            assert!(order(bad).is_err());
        }
    }
}
