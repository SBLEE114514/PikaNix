//! Policy schema v1. Never infer a capability upgrade or resource change.
use crate::domain::{
    agent::Agent,
    capability::Capability,
    policy::{Approval, Authority, Decision, Preference, decide},
    task::Task,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PolicyRecord {
    version: u32,
    owner: u32,
    rules: Vec<RuleRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleRecord {
    capability: String,
    version: String,
    resource: String,
    agent: Option<String>,
    decision: String,
}

fn pinned(name: &str, version: &str, resource: &str) -> Result<Capability> {
    let cap = Capability::lookup(name)?;
    ensure!(
        cap.version() == version && cap.resource() == resource,
        "unsupported capability pin"
    );
    Ok(cap)
}

impl PolicyRecord {
    pub fn encode(owner: u32, rules: &[Preference]) -> Self {
        Self {
            owner,
            version: 1,
            rules: rules
                .iter()
                .map(|r| RuleRecord {
                    capability: r.capability.name().into(),
                    version: r.capability.version().into(),
                    resource: r.capability.resource().into(),
                    agent: r.agent.map(|a| a.id().into()),
                    decision: r.decision.name().into(),
                })
                .collect(),
        }
    }

    pub fn decode(self, owner: u32) -> Result<Vec<Preference>> {
        ensure!(
            self.version == 1 && self.owner == owner,
            "unsupported user policy or owner"
        );
        let mut rules = Vec::new();
        for r in self.rules {
            let capability = pinned(&r.capability, &r.version, &r.resource)?;
            let agent = r.agent.as_deref().map(Agent::lookup).transpose()?;
            ensure!(
                !rules
                    .iter()
                    .any(|p: &Preference| p.capability == capability && p.agent == agent),
                "duplicate user rule"
            );
            let decision = Decision::parse(&r.decision)?;
            decision.check_for(capability)?;
            rules.push(Preference {
                capability,
                agent,
                decision,
            });
        }
        Ok(rules)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AuthorityRecord {
    revision: u64,
    approval: Option<ApprovalRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalRecord {
    task: u64,
    handoff: u64,
    agent: Option<String>,
    capability: String,
    version: String,
    resource: String,
    baseline: String,
}

impl AuthorityRecord {
    pub fn encode(t: &Task) -> Self {
        Self {
            revision: t.authority.revision,
            approval: t.authority.approval.as_ref().map(|a| ApprovalRecord {
                task: t.id,
                handoff: t.handoff,
                agent: t.context.agent.map(|a| a.id().into()),
                capability: a.capability.name().into(),
                version: a.capability.version().into(),
                resource: a.capability.resource().into(),
                baseline: a.baseline.clone(),
            }),
        }
    }

    pub fn decode(self, t: &Task, rules: &[Preference]) -> Result<Authority> {
        let approval = if let Some(a) = self.approval {
            let capability = pinned(&a.capability, &a.version, &a.resource)?;
            ensure!(
                a.task == t.id
                    && a.handoff == t.handoff
                    && a.agent.as_deref() == t.context.agent.map(Agent::id)
                    && a.resource == t.request.scope
                    && !t.paused
                    && t.closure.is_none()
                    && decide(rules, t, capability) == Decision::Ask,
                "inconsistent task approval"
            );
            crate::domain::text("approval baseline", &a.baseline)?;
            if capability == Capability::ProgramOrigin {
                ensure!(
                    t.context.agent.is_none(),
                    "program origin requires a manual task"
                );
                crate::domain::evidence::program_selection(&a.baseline)?;
            }
            Some(Approval {
                capability,
                baseline: a.baseline,
            })
        } else {
            None
        };
        Ok(Authority {
            revision: self.revision,
            approval,
        })
    }
}
