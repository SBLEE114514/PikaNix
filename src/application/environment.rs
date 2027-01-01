//! Trials use the user executor. Keeping one is a new, local owner decision:
//! it authors a declaration only, with no grant to install or activate it.
use super::{
    execution::{Host, system_rule},
    plan,
};
use crate::domain::{
    action::{Intent, Step},
    capability::{Capability, Tool},
    evidence::Facts,
    policy::{Decision, Preference, decide},
    task::{Request, Status, Task},
};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Scope {
    Project,
    User,
    System,
}

impl Scope {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "project" => Ok(Self::Project),
            "user" => Ok(Self::User),
            "system" => Ok(Self::System),
            _ => anyhow::bail!("choose project, user or system"),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::User => "user",
            Self::System => "system",
        }
    }

    pub fn consumer(self) -> &'static str {
        match self {
            Self::Project => "the project dev shell",
            Self::User => "one user's package list",
            Self::System => "system-wide packages for all users",
        }
    }
}

pub(crate) fn tool(task: &Task) -> Result<Tool> {
    Tool::ALL
        .into_iter()
        .find(|&tool| task.request.scope == Capability::Trial(tool).resource())
        .context("expected an environment trial task")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifiedTrial {
    pub task: u64,
    pub action: String,
    pub handoff: u64,
    pub tool: Tool,
    pub output: String,
}

impl VerifiedTrial {
    // A later owner edit or cancellation doesn't erase an earlier effect.
    // Reading history never checks the current host or grants new work.
    pub fn history(t: &Task) -> Result<Self> {
        let tool = tool(t)?;
        let cap = Capability::Trial(tool);
        let a = plan::check_action(t, cap).context("expected exactly one managed trial")?;
        let exec = a.execution.as_ref().context("missing trial execution")?;
        let Some(Facts::Trial {
            output,
            sample: Some(_),
        }) = &exec.facts
        else {
            anyhow::bail!("trial result unavailable, inspect task show {}", t.id)
        };
        ensure!(
            a.latest() == Step::Verified
                && exec.checked.as_ref() == Some(&exec.started)
                && tool.valid_output(output),
            "no verified trial receipt"
        );
        Ok(Self {
            task: t.id,
            action: a.intent.id.clone(),
            handoff: exec.started.handoff,
            tool,
            output: output.clone(),
        })
    }

    pub fn current(t: &Task, rules: &[Preference], host: &impl Host) -> Result<Self> {
        let trial = Self::history(t)?;
        let cap = Capability::Trial(trial.tool);
        ensure!(
            matches!(t.status(), Status::ReadyForAcceptance | Status::Completed)
                && t.handoff == trial.handoff
                && t.context.agent.is_none()
                && t.actions.len() == 1
                && decide(rules, t, cap) != Decision::Deny,
            "trial is paused, revoked, reassigned or changed"
        );
        let rule = system_rule(host, t.owner, cap)?;
        ensure!(
            rule.trial
                .as_ref()
                .is_some_and(|p| p.output == trial.output)
                && host.baseline(&rule)? == t.actions[0].intent.baseline,
            "system or tool changed, review a new trial"
        );
        Ok(trial)
    }
}

/// How much a task proves about a managed trial. A matching scope alone is not
/// evidence: old manual tasks and unapproved `env try` tasks share it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrialEvidence {
    /// A complete verified trial receipt is recorded.
    Verified,
    /// A managed approval or action exists for the trial capability, but no
    /// verified receipt.
    Managed,
    /// The task only has a matching scope; no managed trial record exists.
    ScopeOnly,
}

impl TrialEvidence {
    pub fn classify(task: &Task) -> Self {
        if VerifiedTrial::history(task).is_ok() {
            return Self::Verified;
        }
        let Ok(tool) = tool(task) else {
            return Self::ScopeOnly;
        };
        let cap = Capability::Trial(tool);
        let managed_action = task.actions.iter().any(|action| {
            action.execution.as_ref().is_some_and(|execution| {
                execution.resource == cap.resource()
                    && action.intent.capability == cap.name()
                    && action.intent.capability_version == cap.version()
            })
        });
        let approved = task
            .authority
            .approval
            .as_ref()
            .is_some_and(|approval| approval.capability == cap);
        if managed_action || approved {
            Self::Managed
        } else {
            Self::ScopeOnly
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Declaration {
    pub source: VerifiedTrial,
    pub scope: Scope,
    pub directory: String,
    pub device: u64,
    pub inode: u64,
}

impl Declaration {
    pub fn name(&self) -> String {
        format!(
            "pikanix.{}.{}.json",
            self.scope.name(),
            self.source.tool.name()
        )
    }

    pub fn request(&self) -> Request {
        Request {
            goal: format!(
                "Keep {} for {}",
                self.source.tool.name(),
                self.scope.consumer()
            ),
            scope: format!(
                "declaration:{}:{}",
                self.scope.name(),
                self.source.tool.name()
            ),
            constraints: vec![
                "Create one declaration. No overwrite, installation or activation.".into(),
            ],
            acceptance: format!(
                "Verify the saved declaration against trial task {}",
                self.source.task
            ),
        }
    }

    pub fn intent(&self) -> Intent {
        Intent {
            id: "declare".into(),
            capability: "owner.declare".into(),
            capability_version: "1".into(),
            baseline: format!(
                "absent: {} in {} ({}:{}) | trial={}/{}@{} | {}",
                self.name(),
                self.directory,
                self.device,
                self.inode,
                self.source.task,
                self.source.action,
                self.source.handoff,
                self.source.output
            ),
        }
    }
}
