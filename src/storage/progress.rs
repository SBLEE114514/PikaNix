//! On-disk progress shared by v2 through v5. Attempt numbers are one-based; order is significant.
use super::evidence::RecordedFacts;
use crate::domain::{
    action::{Action, Attempt, Execution, Intent, Observation, Outcome, Stamp},
    artifact::Artifact,
    task::{Closure, Task},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProgressRecord {
    actions: Vec<ActionRecord>,
    artifacts: Vec<ArtifactRecord>,
    completion_evidence: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionRecord {
    id: String,
    capability: String,
    capability_version: String,
    baseline: String,
    attempts: Vec<AttemptRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    execution: Option<ExecutionRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecutionRecord {
    resource: String,
    started: StampRecord,
    checked: Option<StampRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    facts: Option<RecordedFacts>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StampRecord {
    instance: String,
    handoff: u64,
    expires: u64,
}

impl From<&Stamp> for StampRecord {
    fn from(t: &Stamp) -> Self {
        Self {
            instance: t.instance.clone(),
            handoff: t.handoff,
            expires: t.expires,
        }
    }
}

impl From<StampRecord> for Stamp {
    fn from(t: StampRecord) -> Self {
        Self {
            instance: t.instance,
            handoff: t.handoff,
            expires: t.expires,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AttemptRecord {
    number: u64,
    receipt: Option<ObservationRecord>,
    verification: Option<ObservationRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ObservationRecord {
    source: String,
    outcome: String,
    evidence: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactRecord {
    id: String,
    action: String,
    attempt: u64,
    version: String,
    reference: String,
    visibility: String,
    retain_until: u64,
}

impl ObservationRecord {
    fn encode(o: &Observation, source: &str) -> Self {
        Self {
            source: source.into(),
            outcome: match o.outcome {
                Outcome::Succeeded => "succeeded",
                Outcome::Failed => "failed",
                Outcome::Unknown => "unknown",
                Outcome::NotRun => "not-run",
            }
            .into(),
            evidence: o.evidence.clone(),
        }
    }
}

impl ObservationRecord {
    fn decode(self, source: &str) -> Result<Observation> {
        ensure!(self.source == source, "unsupported observation source");
        let outcome = match self.outcome.as_str() {
            "succeeded" => Outcome::Succeeded,
            "failed" => Outcome::Failed,
            "unknown" => Outcome::Unknown,
            "not-run" => Outcome::NotRun,
            _ => bail!("unknown observation outcome"),
        };
        Ok(Observation {
            outcome,
            evidence: self.evidence,
        })
    }
}

impl From<&Task> for ProgressRecord {
    fn from(task: &Task) -> Self {
        Self {
            actions: task
                .actions
                .iter()
                .map(|a| ActionRecord {
                    execution: a.execution.as_ref().map(|m| ExecutionRecord {
                        resource: m.resource.clone(),
                        started: (&m.started).into(),
                        facts: m.facts.clone().map(RecordedFacts::from),
                        checked: m.checked.as_ref().map(Into::into),
                    }),
                    id: a.intent.id.clone(),
                    capability: a.intent.capability.clone(),
                    capability_version: a.intent.capability_version.clone(),
                    baseline: a.intent.baseline.clone(),
                    attempts: a
                        .attempts
                        .iter()
                        .enumerate()
                        .map(|(index, t)| AttemptRecord {
                            number: index as u64 + 1,
                            receipt: t
                                .receipt
                                .as_ref()
                                .map(|o| ObservationRecord::encode(o, a.source())),
                            verification: t
                                .verification
                                .as_ref()
                                .map(|o| ObservationRecord::encode(o, a.source())),
                        })
                        .collect(),
                })
                .collect(),
            artifacts: task
                .artifacts
                .iter()
                .map(|a| ArtifactRecord {
                    id: a.id.clone(),
                    action: a.action.clone(),
                    attempt: a.attempt,
                    version: a.version.clone(),
                    reference: a.reference.clone(),
                    visibility: "owner-only".into(),
                    retain_until: a.retain_until,
                })
                .collect(),
            completion_evidence: match &task.closure {
                Some(Closure::Completed(note)) => Some(note.clone()),
                _ => None,
            },
        }
    }
}

impl ProgressRecord {
    pub(super) fn restore(self, task: &mut Task, status: &str) -> Result<()> {
        for a in self.actions {
            let source = if a.execution.is_some() {
                "local-executor"
            } else {
                "local-owner"
            };
            let mut attempts = Vec::new();
            for item in a.attempts {
                ensure!(
                    item.number == attempts.len() as u64 + 1,
                    "invalid attempt sequence"
                );
                attempts.push(Attempt {
                    receipt: item.receipt.map(|r| r.decode(source)).transpose()?,
                    verification: item.verification.map(|r| r.decode(source)).transpose()?,
                });
            }
            task.actions.push(Action {
                execution: a
                    .execution
                    .map(|m| -> Result<_> {
                        Ok(Execution {
                            resource: m.resource,
                            started: m.started.into(),
                            facts: m.facts.map(RecordedFacts::decode).transpose()?,
                            checked: m.checked.map(Into::into),
                        })
                    })
                    .transpose()?,
                intent: Intent {
                    id: a.id,
                    capability: a.capability,
                    capability_version: a.capability_version,
                    baseline: a.baseline,
                },
                attempts,
            });
        }
        for a in self.artifacts {
            ensure!(
                a.visibility == "owner-only",
                "unsupported artifact visibility"
            );
            task.artifacts.push(Artifact {
                id: a.id,
                action: a.action,
                attempt: a.attempt,
                version: a.version,
                reference: a.reference,
                retain_until: a.retain_until,
            });
        }
        task.closure = match (status, self.completion_evidence) {
            ("Cancelled", None) => Some(Closure::Cancelled),
            ("Completed", Some(note)) => Some(Closure::Completed(note)),
            (_, None) => None,
            _ => bail!("unexpected completion evidence"),
        };
        task.validate_history()
    }
}
