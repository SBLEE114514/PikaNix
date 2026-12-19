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

/// A local owner's statement. Neither field represents an execution grant.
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
    pub attempts: Vec<Attempt>,
}

impl Action {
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
