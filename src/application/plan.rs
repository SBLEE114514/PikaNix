//! A proposal names resources. Only the current task history determines
//! whether there is new work, a job to inspect, or a result to review.
pub(crate) mod tracking;
use crate::domain::{
    action::Action,
    capability::Capability,
    task::{Request, Status, Task},
};
use anyhow::{Context, Result, ensure};

// Resolve only a stored resource. The caller checks eligibility for the
// requested entry point, including planner assignment and read-only scope.
pub(crate) fn resolve_scope(task: &Task) -> Result<Capability> {
    let mut candidates = OPTIONS
        .into_iter()
        .filter(|c| c.resource() == task.request.scope);
    let cap = candidates.next().with_context(|| {
        format!(
            "task {} has no operation available in plans for its scope",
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

pub(crate) fn action_id(cap: Capability) -> &'static str {
    match cap {
        Capability::Generations => "generations",
        Capability::FailedServices => "services",
        Capability::CriticalServices => "critical",
        Capability::Space => "space",
        Capability::Restart => "restart",
        Capability::CurrentSystem => "inspect",
        Capability::ProgramOrigin => "origin",
        Capability::BuildProbe => "probe",
        Capability::Trial(_) => "try",
    }
}

// A grouped check owns one managed observation. Later manual work and
// lifecycle changes can prevent dispatch, but cannot erase its evidence.
pub(crate) fn check_action(task: &Task, cap: Capability) -> Option<&Action> {
    let mut managed = task.actions.iter().filter(|a| a.execution.is_some());
    let action = managed.next()?;
    (managed.next().is_none()
        && action.intent.capability == cap.name()
        && action.intent.capability_version == cap.version()
        && action.execution.as_ref()?.resource == cap.resource())
    .then_some(action)
}

// Only verified managed evidence for this exact operation can advance a
// plan. Even a completed manual task needs the owner's review.
pub(crate) fn pending(task: &Task, cap: Capability) -> Result<bool> {
    if task.status() == Status::Created {
        return Ok(true);
    }
    ensure!(
        matches!(
            task.status(),
            Status::ReadyForAcceptance | Status::Completed
        ) && task
            .actions
            .last()
            .is_some_and(|a| a.intent.capability == cap.name()
                && a.intent.capability_version == cap.version()
                && a.execution
                    .as_ref()
                    .is_some_and(|e| e.resource == cap.resource())),
        "task {} is {:?}; inspect plan show before continuing",
        task.id,
        task.status()
    );
    Ok(false)
}

// The backend sees temporary positions and public capability descriptions.
// It has no task repository, user identity, policy or dispatch interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Inference {
    Order,
    Suggest,
}

pub(crate) trait Backend {
    fn infer(
        &self,
        mode: Inference,
        instruction: &str,
        options: &[Capability],
    ) -> Result<Vec<usize>>;
}

pub(crate) fn inference_options(selected: &[(&Task, Capability)]) -> Result<Vec<Capability>> {
    let mut options = Vec::new();
    for &(task, cap) in selected {
        ensure!(
            !task.paused && task.closure.is_none(),
            "task {} is paused or closed",
            task.id
        );
        options.push(cap);
    }
    check_model_options(Inference::Order, &options)?;
    Ok(options)
}

fn check_model_options(mode: Inference, options: &[Capability]) -> Result<()> {
    if mode == Inference::Order {
        ensure!(
            (2..=16).contains(&options.len()),
            "local ordering needs 2 to 16 tasks"
        );
    }
    ensure!(
        options
            .iter()
            .all(|cap| cap.read_only() && MODEL_OPTIONS.contains(cap)),
        "operation unavailable for model inference"
    );
    Ok(())
}

pub(crate) fn rank(
    backend: &impl Backend,
    instruction: &str,
    options: &[Capability],
) -> Result<Vec<usize>> {
    check_instruction(instruction)?;
    check_model_options(Inference::Order, options)?;
    let slots = backend.infer(Inference::Order, instruction, options)?;
    ensure!(
        slots.len() == options.len(),
        "incomplete or extra model output"
    );
    positions(slots, options)
}

fn check_instruction(instruction: &str) -> Result<()> {
    ensure!(instruction.len() <= 1024, "instruction exceeds 1024 bytes");
    crate::domain::text("instruction", instruction)
}

fn positions(mut slots: Vec<usize>, options: &[Capability]) -> Result<Vec<usize>> {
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

// Manual plans and recovery can include a pinned build probe.
pub(crate) const OPTIONS: [Capability; 6] = [
    Capability::CurrentSystem,
    Capability::BuildProbe,
    Capability::Generations,
    Capability::FailedServices,
    Capability::Space,
    Capability::CriticalServices,
];
pub(crate) fn group_check(cap: Capability) -> bool {
    cap.read_only() && OPTIONS.contains(&cap)
}

pub(crate) const HEALTH: [Capability; 3] = [
    Capability::Generations,
    Capability::FailedServices,
    Capability::Space,
];
// Stable, one-based positions for suggestions. Registration and manual
// plan support do not expose a capability to the model.
const MODEL_OPTIONS: [Capability; 4] = [
    Capability::CurrentSystem,
    Capability::Generations,
    Capability::FailedServices,
    Capability::Space,
];

pub(crate) fn ask(instruction: &str, backend: &dyn Backend) -> Result<Vec<Capability>> {
    check_instruction(instruction)?;
    check_model_options(Inference::Suggest, &MODEL_OPTIONS)?;
    let slots = backend.infer(Inference::Suggest, instruction, &MODEL_OPTIONS)?;
    Ok(positions(slots, &MODEL_OPTIONS)?
        .into_iter()
        .map(|i| MODEL_OPTIONS[i])
        .collect())
}

pub(crate) fn request(cap: Capability) -> Request {
    let acceptance = match cap {
        Capability::Generations => "Report comparisons and unknown boot selection explicitly",
        Capability::FailedServices => "Report failures, available reasons and missing details",
        Capability::CriticalServices => {
            "Report every selected service state, including missing or unknown units"
        }
        Capability::Space => "Report filesystem capacity separately from Store estimates",
        Capability::Trial(_) => "Verify the fixed sample result against the pinned tool output",
        Capability::Restart => "Check the new active invocation of the selected user service",
        Capability::CurrentSystem => "Running system store path verified against the baseline",
        Capability::ProgramOrigin => {
            "Report each output and direct listing, marking unknowns explicitly"
        }
        Capability::BuildProbe => "Fixed probe derivation, output path and content verified",
    };
    Request {
        goal: cap.description().into(),
        scope: cap.resource().into(),
        constraints: vec!["Local only, no activation".into()],
        acceptance: acceptance.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Capability::{BuildProbe, CurrentSystem, FailedServices, Generations, Restart, Space};

    #[test]
    fn scope_resolution_is_independent_of_planner_and_free_text() {
        let mut task = Task::create(1, 1000, request(BuildProbe)).unwrap();
        task.request.goal = "inspect disk space".into();
        assert_eq!(resolve_scope(&task).unwrap(), BuildProbe);
        task.request.scope = "nix:store-space".into();
        assert_eq!(resolve_scope(&task).unwrap(), Space);
        task.request.scope = "systemd:restart-user-service".into();
        assert!(resolve_scope(&task).is_err());
    }

    struct Fake(Inference, Vec<usize>);
    impl Backend for Fake {
        fn infer(
            &self,
            mode: Inference,
            instruction: &str,
            options: &[Capability],
        ) -> Result<Vec<usize>> {
            assert_eq!(mode, self.0);
            assert_eq!(instruction, "space first");
            let expected: &[Capability] = match mode {
                Inference::Order => &[CurrentSystem, Space],
                Inference::Suggest => &[CurrentSystem, Generations, FailedServices, Space],
            };
            assert_eq!(options, expected);
            Ok(self.1.clone())
        }
    }

    #[test]
    fn ordering_filters_writes_before_inference() {
        let first = Task::create(1, 1000, request(CurrentSystem)).unwrap();
        for cap in [Generations, FailedServices, Space, BuildProbe, Restart] {
            let second = Task::create(2, 1000, request(cap)).unwrap();
            let allowed = inference_options(&[(&first, CurrentSystem), (&second, cap)]);
            if matches!(cap, BuildProbe | Restart) {
                assert!(allowed.is_err());
                assert!(
                    rank(
                        &Fake(Inference::Order, vec![2, 1]),
                        "space first",
                        &[CurrentSystem, cap],
                    )
                    .is_err()
                );
            } else {
                assert_eq!(allowed.unwrap(), [CurrentSystem, cap]);
            }
        }
    }

    #[test]
    fn ordering_rejects_invalid_batch_sizes_before_inference() {
        for count in [0, 1, 17] {
            let options = vec![CurrentSystem; count];
            let backend = Fake(Inference::Order, vec![]);
            assert!(rank(&backend, "space first", &options).is_err());
        }
    }

    #[test]
    fn replaceable_backends_can_only_permute_the_selected_slots() {
        let order = |ids| {
            rank(
                &Fake(Inference::Order, ids),
                "space first",
                &[CurrentSystem, Space],
            )
        };
        assert_eq!(order(vec![1, 2]).unwrap(), vec![0, 1]);
        assert_eq!(order(vec![2, 1]).unwrap(), vec![1, 0]);
        for bad in [
            vec![],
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

    #[test]
    fn a_model_can_suggest_a_subset_or_abstain_but_never_add_slots() {
        let suggest = |slots| ask("space first", &Fake(Inference::Suggest, slots));
        assert!(suggest(vec![]).unwrap().is_empty());
        assert_eq!(suggest(vec![4]).unwrap(), [Space]);
        assert_eq!(suggest(vec![4, 2]).unwrap(), [Space, Generations]);
        assert_eq!(
            suggest(vec![4, 2, 3, 1]).unwrap(),
            [Space, Generations, FailedServices, CurrentSystem]
        );
        for bad in [
            vec![0],
            vec![1, 1],
            vec![5],
            vec![usize::MAX],
            vec![1, 2, 3, 4, 1],
        ] {
            assert!(suggest(bad).is_err());
        }
    }
}
