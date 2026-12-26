//! A tracked change links independent read-only checks across boots. A
//! proposed system path is a comparison target, never an execution grant.
pub(crate) use crate::domain::evidence::validate_boot;
use crate::domain::{action::Step, capability::Capability, evidence::Facts, task::Task};
use anyhow::{Result, ensure};

pub(crate) const STEPS: [Capability; 2] = [Capability::Generations, Capability::FailedServices];

pub(crate) fn steps(critical: bool) -> &'static [Capability] {
    if critical {
        &[STEPS[0], STEPS[1], Capability::CriticalServices]
    } else {
        &STEPS
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Phase {
    Before(String),
    Live(u64),
    After(u64),
    Recovery(u64),
}

impl Phase {
    pub fn follows(&self, baseline: u64) -> bool {
        matches!(self, Self::Live(id) | Self::After(id) | Self::Recovery(id) if *id == baseline)
    }
}

pub(crate) fn observation(task: &Task, cap: Capability) -> Option<(&str, Option<&Facts>)> {
    let action = super::check_action(task, cap).filter(|a| a.latest() == Step::Verified)?;
    Some((
        action.intent.baseline.as_str(),
        action.execution.as_ref()?.facts.as_ref(),
    ))
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Tracking {
    pub boot: String,
    pub phase: Phase,
}

impl Tracking {
    pub fn check_boot(&self, current: &str) -> Result<()> {
        ensure!(
            self.boot == current,
            "check belongs to a different boot; use pikanix plan verify for a new observation"
        );
        Ok(())
    }
}
