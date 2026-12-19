//! On-disk v2 records. Attempt numbers are one-based; order is significant.
use crate::domain::{
    action::{Action, Attempt, Intent, Observation, Outcome},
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

impl From<&Observation> for ObservationRecord {
    fn from(o: &Observation) -> Self {
        Self {
            source: "local-owner".into(),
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
    fn decode(self) -> Result<Observation> {
        ensure!(
            self.source == "local-owner",
            "unsupported observation source"
        );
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
                            receipt: t.receipt.as_ref().map(Into::into),
                            verification: t.verification.as_ref().map(Into::into),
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
            let mut attempts = Vec::new();
            for item in a.attempts {
                ensure!(
                    item.number == attempts.len() as u64 + 1,
                    "invalid attempt sequence"
                );
                attempts.push(Attempt {
                    receipt: item.receipt.map(ObservationRecord::decode).transpose()?,
                    verification: item
                        .verification
                        .map(ObservationRecord::decode)
                        .transpose()?,
                });
            }
            task.actions.push(Action {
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
