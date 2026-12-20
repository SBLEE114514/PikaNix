//! A proposal names resources. Only the current task history determines
//! whether there is new work, a job to inspect, or a result to review.
use crate::domain::{
    agent::Agent,
    capability::Capability,
    task::{Request, Status, Task},
};
use anyhow::{Context, Result, ensure};

pub(crate) fn propose(task: &Task) -> Result<Capability> {
    ensure!(
        task.context.agent == Some(Agent::Pika),
        "task {} is not assigned to Pika",
        task.id
    );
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
        Capability::Space => "space",
        Capability::Restart => "restart",
        Capability::CurrentSystem => "inspect",
        Capability::BuildProbe => "probe",
    }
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
            ensure!(
                MODEL_OPTIONS.contains(&cap),
                "operation unavailable for model ordering"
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
    check_instruction(instruction)?;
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

// Explicit opt-in list. Registering a new capability must not implicitly
// expose it to model suggestions or to the task templates below.
pub(crate) const OPTIONS: [Capability; 5] = [
    Capability::CurrentSystem,
    Capability::BuildProbe,
    Capability::Generations,
    Capability::FailedServices,
    Capability::Space,
];
pub(crate) const HEALTH: [Capability; 3] = [
    Capability::Generations,
    Capability::FailedServices,
    Capability::Space,
];
const MODEL_OPTIONS: [Capability; 2] = [Capability::CurrentSystem, Capability::BuildProbe];

pub(crate) fn ask(instruction: &str, backend: Option<&dyn Backend>) -> Result<Vec<Capability>> {
    check_instruction(instruction)?;
    if let Some(model) = backend {
        let slots = model.infer(Inference::Suggest, instruction, &MODEL_OPTIONS)?;
        return Ok(positions(slots, &MODEL_OPTIONS)?
            .into_iter()
            .map(|i| MODEL_OPTIONS[i])
            .collect());
    }

    // Match whole clauses. Never extract a positive action from a negation,
    // condition, or a request that contains unsupported work.
    let text = instruction.to_ascii_lowercase().replace(' ', "");
    let text = text.strip_suffix(['。', '.']).unwrap_or(&text);
    let text = text.strip_prefix('请').unwrap_or(text);
    let text = text.strip_prefix("帮我").unwrap_or(text);
    let text = text.strip_prefix('先').unwrap_or(text);
    if matches!(
        text,
        "检查系统是否需要关注" | "检查系统健康" | "checksystemhealth"
    ) {
        return Ok(HEALTH.to_vec());
    }
    let mut result = vec![];
    let clauses = text
        .replace('，', ",")
        .replace("然后", "再")
        .replace("并且", "并")
        .replace(",再", "再")
        .replace(",并", "并");
    for clause in clauses.split(['再', '并', ',']) {
        let cap = match clause {
            "检查系统代际" | "检查启动目标" | "checkgenerations" => {
                Capability::Generations
            }
            "检查失败服务" | "查看失败服务" | "检查失败的服务" | "checkfailedservices" => {
                Capability::FailedServices
            }
            "检查磁盘空间" | "检查nixstore占用" | "checkdiskspace" => Capability::Space,
            "看一下当前系统"
            | "检查当前系统"
            | "查看当前系统"
            | "检查当前nixos系统"
            | "查看当前nixos系统"
            | "检查当前运行的系统"
            | "检查当前运行的nixos系统"
            | "查看当前运行的系统"
            | "checkcurrentsystem" => Capability::CurrentSystem,
            "核验构建探针"
            | "运行构建探针"
            | "验证构建能力"
            | "验证构建探针"
            | "检查构建能力"
            | "验证nix构建能力"
            | "验证本机的nix构建能力"
            | "runbuildprobe" => Capability::BuildProbe,
            _ => anyhow::bail!(
                "unsupported request; try 检查系统是否需要关注 or inspect pikanix capability list"
            ),
        };
        ensure!(!result.contains(&cap), "duplicate operation");
        result.push(cap);
    }
    Ok(result)
}

pub(crate) fn request(cap: Capability) -> Request {
    let acceptance = match cap {
        Capability::Generations => "Report comparisons and unknown boot selection explicitly",
        Capability::FailedServices => "Report failures, available reasons and missing details",
        Capability::Space => "Report filesystem capacity separately from Store estimates",
        Capability::Restart => "Check the new active invocation of the selected user service",
        Capability::CurrentSystem => "Running system store path verified against the baseline",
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
    struct Fake(Inference, Vec<usize>);
    impl Backend for Fake {
        fn infer(
            &self,
            mode: Inference,
            instruction: &str,
            options: &[Capability],
        ) -> Result<Vec<usize>> {
            assert_eq!(mode, self.0);
            assert_eq!(instruction, "build first");
            assert_eq!(
                options,
                &[Capability::CurrentSystem, Capability::BuildProbe]
            );
            Ok(self.1.clone())
        }
    }

    #[test]
    fn replaceable_backends_can_only_permute_the_selected_slots() {
        let order = |ids| {
            rank(
                &Fake(Inference::Order, ids),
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

    #[test]
    fn a_model_can_suggest_a_subset_or_abstain_but_never_add_slots() {
        let suggest = |slots| ask("build first", Some(&Fake(Inference::Suggest, slots)));
        assert!(suggest(vec![]).unwrap().is_empty());
        assert_eq!(suggest(vec![2]).unwrap(), [Capability::BuildProbe]);
        assert_eq!(
            suggest(vec![2, 1]).unwrap(),
            [Capability::BuildProbe, Capability::CurrentSystem]
        );
        for bad in [vec![0], vec![1, 1], vec![3], vec![1, 2, 3]] {
            assert!(suggest(bad).is_err());
        }
    }
}
