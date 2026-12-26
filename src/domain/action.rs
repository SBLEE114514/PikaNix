use super::text;
use anyhow::{Context, Result, ensure};

/// The ID is scoped to one task and stays fixed across attempts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Intent {
    pub id: String,
    pub capability: String,
    pub capability_version: String,
    pub baseline: String,
}

impl Intent {
    pub fn validate(&self) -> Result<()> {
        text("action ID", &self.id)?;
        text("capability", &self.capability)?;
        text("capability version", &self.capability_version)?;
        text("baseline", &self.baseline)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Succeeded,
    Failed,
    NotRun,
    Unknown,
}

/// A statement from an action's recorded source. It confers no authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
    pub outcome: Outcome,
    pub evidence: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    AwaitingReceipt,
    NeedsReview,
    Verified,
    Failed,
    NotRun,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attempt {
    pub receipt: Option<Observation>,
    pub verification: Option<Observation>,
}

impl Attempt {
    pub fn step(&self) -> Step {
        match self.verification.as_ref().map(|v| v.outcome) {
            Some(Outcome::Succeeded) => Step::Verified,
            Some(Outcome::Failed) => Step::Failed,
            Some(Outcome::NotRun) => Step::NotRun,
            None if self.receipt.is_none() => Step::AwaitingReceipt,
            _ => Step::NeedsReview,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(receipt) = &self.receipt {
            text("receipt evidence", &receipt.evidence)?;
        }
        if let Some(check) = &self.verification {
            text("verification evidence", &check.evidence)?;
            let receipt = self.receipt.as_ref().context("missing receipt")?;
            ensure!(
                check.outcome != Outcome::Unknown,
                "verification must resolve the outcome"
            );
            ensure!(
                receipt.outcome == Outcome::Unknown
                    || check.outcome == receipt.outcome
                    || (receipt.outcome == Outcome::Succeeded && check.outcome == Outcome::Failed),
                "verification conflicts with the receipt"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub intent: Intent,
    pub execution: Option<Execution>,
    pub attempts: Vec<Attempt>,
}

pub(crate) fn managed_id(id: &str) -> Result<()> {
    ensure!(
        (1..=64).contains(&id.len())
            && id.as_bytes()[0].is_ascii_alphanumeric()
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_')),
        "invalid managed action ID"
    );
    Ok(())
}

impl Action {
    pub fn source(&self) -> &'static str {
        if self.execution.is_some() {
            "local-executor"
        } else {
            "local-owner"
        }
    }
    pub fn attempt(&self, number: u64) -> Result<&Attempt> {
        let index = usize::try_from(number)?
            .checked_sub(1)
            .context("attempt numbers start at 1")?;
        self.attempts.get(index).context("attempt not found")
    }

    pub fn latest(&self) -> Step {
        self.attempts
            .last()
            .expect("actions start with attempt 1")
            .step()
    }

    pub fn validate(&self) -> Result<()> {
        self.intent.validate()?;
        if let Some(exec) = &self.execution {
            managed_id(&self.intent.id)?;
            exec.started.validate()?;
            ensure!(
                self.attempts.len() == 1,
                "managed action has unexpected attempts"
            );
            let attempt = &self.attempts[0];
            if let Some(check) = &exec.checked {
                check.validate()?;
                ensure!(
                    check.handoff >= exec.started.handoff
                        && ((check == &exec.started)
                            || (check.handoff > exec.started.handoff
                                && check.instance != exec.started.instance)),
                    "invalid execution handoff"
                );
                let expected = if check == &exec.started {
                    Outcome::Succeeded
                } else {
                    // A later observation verifies present state only.
                    Outcome::Unknown
                };
                let required_step = if expected == Outcome::Unknown
                    && super::capability::Capability::lookup(&self.intent.capability)?
                        .requires_receipt()
                {
                    Step::NeedsReview
                } else {
                    Step::Verified
                };
                ensure!(
                    attempt.step() == required_step
                        && attempt
                            .receipt
                            .as_ref()
                            .is_some_and(|o| o.outcome == expected),
                    "invalid managed result"
                );
            } else {
                ensure!(
                    exec.facts.is_none()
                        && attempt.receipt.is_none()
                        && attempt.verification.is_none(),
                    "unverified managed result"
                );
            }
        }
        ensure!(!self.attempts.is_empty(), "missing first attempt");
        for (index, attempt) in self.attempts.iter().enumerate() {
            attempt.validate()?;
            if index + 1 < self.attempts.len() {
                ensure!(attempt.step() == Step::NotRun, "unverified retry");
            }
        }
        Ok(())
    }
}

/// Historical metadata only. This value never authorizes a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub instance: String,
    pub handoff: u64,
    pub expires: u64,
}

impl Stamp {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.expires > 0
                && self.instance.len() == 32
                && self.instance.bytes().all(|c| c.is_ascii_hexdigit()),
            "invalid execution stamp"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Execution {
    pub resource: String,
    pub started: Stamp,
    pub checked: Option<Stamp>,
    pub(crate) facts: Option<super::evidence::Facts>,
}
