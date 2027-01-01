//! Local owner preferences. Only the executor can issue a live grant.
use super::{agent::Agent, capability::Capability, task::Task};
use anyhow::{Context, Result, ensure};

// Ordered from least to most restrictive. The fallback applies only if
// there were no matches, otherwise it would suppress explicit allow rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Decision {
    Allow,
    Ask,
    Deny,
}

impl Decision {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "allow" => Ok(Self::Allow),
            "ask" => Ok(Self::Ask),
            "deny" => Ok(Self::Deny),
            _ => anyhow::bail!("unknown policy decision"),
        }
    }

    pub(crate) fn check_for(self, cap: Capability) -> Result<()> {
        ensure!(
            cap != Capability::Restart || self != Self::Allow,
            "service restart always requires task approval"
        );
        ensure!(
            cap != Capability::ProgramOrigin || self != Self::Allow,
            "program origin always requires task approval"
        );
        Ok(())
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Deny => "deny",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preference {
    pub capability: Capability,
    pub agent: Option<Agent>,
    pub decision: Decision,
}

impl Preference {
    pub fn matches(self, task: &Task, capability: Capability) -> bool {
        self.applies_to(task.context.agent, capability)
    }

    fn applies_to(self, agent: Option<Agent>, capability: Capability) -> bool {
        self.capability == capability && (self.agent.is_none() || self.agent == agent)
    }
}

pub fn decide(rules: &[Preference], task: &Task, capability: Capability) -> Decision {
    preference_for(rules, task.context.agent, capability)
}

pub(crate) fn preference_for(
    rules: &[Preference],
    agent: Option<Agent>,
    capability: Capability,
) -> Decision {
    rules
        .iter()
        .filter(|r| r.applies_to(agent, capability))
        .map(|r| r.decision)
        .max()
        .unwrap_or(Decision::Ask)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    pub capability: Capability,
    pub baseline: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Authority {
    // Included in the reserved task snapshot to fence deny -> allow races.
    pub revision: u64,
    pub approval: Option<Approval>,
}

impl Authority {
    pub fn invalidate(&mut self) -> Result<()> {
        self.revision = self
            .revision
            .checked_add(1)
            .context("policy revision exhausted")?;
        self.approval = None;
        Ok(())
    }

    pub fn approved(&self, capability: Capability, baseline: &str) -> bool {
        self.approval
            .as_ref()
            .is_some_and(|a| a.capability == capability && a.baseline == baseline)
    }
}

pub fn check_scope(task: &Task, capability: Capability) -> Result<()> {
    ensure!(
        !Capability::read_only_scope(&task.request.scope) || capability.read_only(),
        "outside task scope (read-only task)"
    );
    ensure!(
        task.request.scope == capability.resource(),
        "outside task scope"
    );
    ensure!(
        capability != Capability::ProgramOrigin || task.context.agent.is_none(),
        "program origin requires a manual task"
    );
    ensure!(!task.paused && task.closure.is_none(), "task not active");
    ensure!(
        task.executor.is_none(),
        "outstanding operation; inspect before handoff"
    );
    Ok(())
}
