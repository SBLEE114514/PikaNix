//! User revisions retain exact dependencies even when a later installation
//! cannot resolve them. Only a fully resolved revision can produce tasks.
use super::plan;
use crate::domain::{capability::Capability, task::Request};
use anyhow::{Context, Result, ensure};
use std::collections::HashSet;

#[derive(PartialEq, Eq)]
pub(crate) struct Workflow {
    pub id: String,
    pub steps: Vec<Dependency>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct Dependency {
    pub capability: String,
    pub version: String,
    pub resource: String,
}

fn revision(value: &str) -> bool {
    !value.starts_with('0')
        && value.bytes().all(|c| c.is_ascii_digit())
        && value.parse::<u64>().is_ok()
}

impl Workflow {
    pub fn new(id: String, caps: &[Capability]) -> Result<Self> {
        let record = Self {
            id,
            steps: caps
                .iter()
                .map(|cap| Dependency {
                    capability: cap.name().into(),
                    version: cap.version().into(),
                    resource: cap.resource().into(),
                })
                .collect(),
        };
        record.validate()?;
        Ok(record)
    }

    pub fn validate(&self) -> Result<()> {
        let (name, version) = self
            .id
            .split_once('@')
            .context("expected workflow name@revision")?;
        ensure!(
            name.chars().count() <= 48
                && name.starts_with(char::is_alphabetic)
                && name.chars().all(|c| c.is_alphanumeric() || c == '-')
                && revision(version),
            "invalid workflow name or revision"
        );
        ensure!(!self.steps.is_empty(), "empty workflow");
        let mut seen = HashSet::new();
        for step in &self.steps {
            ensure!(
                seen.insert(&step.capability)
                    && [&step.capability, &step.version, &step.resource]
                        .iter()
                        .all(|s| (1..=128).contains(&s.len())
                            && s.bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"-._:".contains(&c))),
                "invalid workflow dependency"
            );
        }
        Ok(())
    }

    pub fn resolve(&self) -> Result<Vec<Capability>> {
        self.steps
            .iter()
            .map(|step| {
                plan::OPTIONS
                    .iter()
                    .copied()
                    .find(|cap| {
                        cap.name() == step.capability
                            && cap.version() == step.version
                            && cap.resource() == step.resource
                    })
                    .with_context(|| {
                        format!(
                            "workflow {} disabled: unavailable dependency {}@{} {}",
                            self.id, step.capability, step.version, step.resource
                        )
                    })
            })
            .collect()
    }

    pub fn expand(&self) -> Result<(Vec<Capability>, Vec<Request>)> {
        let caps = self.resolve()?;
        let requests = caps
            .iter()
            .enumerate()
            .map(|(index, &cap)| {
                let mut task = plan::request(cap);
                task.goal = format!(
                    "{} [{}/{}] {}@{} — {}",
                    self.id,
                    index + 1,
                    caps.len(),
                    cap.name(),
                    cap.version(),
                    task.goal
                );
                task
            })
            .collect();
        Ok((caps, requests))
    }
}
