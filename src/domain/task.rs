use super::{
    action::{Action, Attempt, Intent, Observation, Step},
    agent::Agent,
    artifact::Artifact,
    policy::Authority,
    text,
};
use anyhow::{Context, Result, ensure};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub goal: String,
    pub scope: String,
    pub constraints: Vec<String>,
    pub acceptance: String,
}

impl Request {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.constraints.is_empty(),
            "at least one constraint is required"
        );
        for (key, value) in [
            ("goal", &self.goal),
            ("scope", &self.scope),
            ("acceptance", &self.acceptance),
        ]
        .into_iter()
        .chain(self.constraints.iter().map(|c| ("constraint", c)))
        {
            text(key, value)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Created,
    Paused,
    InProgress,
    NeedsReview,
    Retryable,
    Failed,
    ReadyForAcceptance,
    Completed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Closure {
    Completed(String),
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Revoke,
    Resume,
    Handoff(Option<Agent>),
}

/// Owner edits can fence a worker, never create a grant or supply an identity.
pub enum Change {
    Control {
        operation: Control,
        after: u64,
    },
    Begin(Intent),
    Retry {
        action: String,
        after: u64,
    },
    Receipt {
        action: String,
        attempt: u64,
        value: Observation,
    },
    Verify {
        action: String,
        attempt: u64,
        value: Observation,
    },
    Attach(Artifact),
    Complete {
        through: String,
        evidence: String,
    },
    Cancel,
}

/// Planning metadata only. The executor and its short-lived grant stay separate.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TaskContext {
    pub agent: Option<Agent>,
    pub session: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub context: TaskContext,
    pub authority: Authority,
    pub id: u64,
    pub owner: u32,
    pub request: Request,
    pub actions: Vec<Action>,
    pub artifacts: Vec<Artifact>,
    pub closure: Option<Closure>,
    pub parent: Option<u64>,
    pub executor: Option<String>,
    pub handoff: u64,
    pub paused: bool,
}

impl Task {
    pub fn create(id: u64, owner: u32, request: Request) -> Result<Self> {
        ensure!(id > 0, "invalid task ID");
        request.validate()?;
        Ok(Self {
            context: TaskContext::default(),
            authority: Authority::default(),
            id,
            owner,
            request,
            actions: vec![],
            artifacts: vec![],
            closure: None,
            parent: None,
            executor: None,
            handoff: 0,
            paused: false,
        })
    }

    pub fn status(&self) -> Status {
        match &self.closure {
            Some(Closure::Completed(_)) => Status::Completed,
            Some(Closure::Cancelled) => Status::Cancelled,
            None if self.paused => Status::Paused,
            None => match self.actions.last().map(Action::latest) {
                None => Status::Created,
                Some(Step::AwaitingReceipt)
                    if self.actions.last().is_some_and(|a| a.execution.is_some()) =>
                {
                    Status::NeedsReview
                }
                Some(Step::AwaitingReceipt) => Status::InProgress,
                Some(Step::NeedsReview) => Status::NeedsReview,
                Some(Step::Verified) => Status::ReadyForAcceptance,
                Some(Step::NotRun) => Status::Retryable,
                Some(Step::Failed) => Status::Failed,
            },
        }
    }

    pub fn action(&self, id: &str) -> Result<&Action> {
        self.actions
            .iter()
            .find(|a| a.intent.id == id)
            .context("action not found")
    }

    pub fn artifact(&self, id: &str) -> Result<&Artifact> {
        self.artifacts
            .iter()
            .find(|a| a.id == id)
            .context("artifact not found")
    }

    fn open(&self) -> Result<()> {
        ensure!(self.closure.is_none(), "task is closed");
        Ok(())
    }

    pub fn apply(&mut self, change: Change) -> Result<()> {
        if self.paused {
            ensure!(
                matches!(change, Change::Control { .. } | Change::Cancel),
                "task is paused"
            );
        }
        let target = match &change {
            Change::Begin(intent) => Some(&intent.id),
            Change::Retry { action, .. }
            | Change::Verify { action, .. }
            | Change::Receipt { action, .. } => Some(action),
            Change::Attach(a) => Some(&a.action),
            _ => None,
        };
        if let Some(id) = target {
            ensure!(
                !self
                    .actions
                    .iter()
                    .any(|a| &a.intent.id == id && a.execution.is_some()),
                "managed actions can only be updated by the executor"
            );
        }
        match change {
            Change::Control { operation, after } => {
                self.open()?;
                ensure!(self.handoff == after, "stale handoff sequence");
                ensure!(
                    self.paused == (operation == Control::Resume),
                    "invalid control for current task state"
                );
                self.handoff = after.checked_add(1).context("handoff sequence exhausted")?;
                if let Control::Handoff(target) = operation {
                    self.context.agent = target;
                }
                self.paused = operation == Control::Revoke;
                self.executor = None;
                self.authority.approval = None;
                Ok(())
            }
            Change::Begin(intent) => self.begin(intent),
            Change::Retry { action, after } => self.retry(&action, after),
            Change::Receipt {
                action,
                attempt,
                value,
            } => self.observe(&action, attempt, value, |t| &mut t.receipt),
            Change::Verify {
                action,
                attempt,
                value,
            } => self.observe(&action, attempt, value, |t| &mut t.verification),
            Change::Attach(artifact) => self.attach(artifact),
            Change::Complete { through, evidence } => {
                ensure!(
                    self.actions.last().is_some_and(|a| a.intent.id == through),
                    "last action does not match --through; review task show before accepting"
                );
                self.close(Closure::Completed(evidence))
            }
            Change::Cancel => self.close(Closure::Cancelled),
        }
    }

    fn begin(&mut self, intent: Intent) -> Result<()> {
        if let Ok(old) = self.action(&intent.id) {
            ensure!(
                old.intent == intent,
                "action ID already has a different intent"
            );
            return Ok(());
        }
        ensure!(
            matches!(self.status(), Status::Created | Status::ReadyForAcceptance),
            "cannot begin another action until previous work is verified"
        );
        intent.validate()?;
        self.actions.push(Action {
            intent,
            execution: None,
            attempts: vec![Attempt::default()],
        });
        Ok(())
    }

    fn retry(&mut self, id: &str, after: u64) -> Result<()> {
        let action = self.action(id)?;
        ensure!(
            action.attempt(after)?.step() == Step::NotRun,
            "retry requires verified non-execution of the previous attempt"
        );
        if after < action.attempts.len() as u64 {
            return Ok(());
        }
        self.open()?;
        let current = self.actions.last_mut().context("missing action")?;
        ensure!(current.intent.id == id, "stale action");
        current.attempts.push(Attempt::default());
        Ok(())
    }

    fn observe(
        &mut self,
        id: &str,
        number: u64,
        value: Observation,
        field: impl FnOnce(&mut Attempt) -> &mut Option<Observation>,
    ) -> Result<()> {
        let mut next = self.action(id)?.attempt(number)?.clone();
        let slot = field(&mut next);
        if let Some(old) = slot {
            ensure!(*old == value, "conflicting observation for this attempt");
            return Ok(());
        }
        self.open()?;
        *slot = Some(value);
        next.validate()?;
        // Only the current attempt can have an empty receipt or verification.
        let current = self.actions.last_mut().context("missing action")?;
        ensure!(
            current.intent.id == id && current.attempts.len() as u64 == number,
            "stale attempt"
        );
        *current.attempts.last_mut().context("missing attempt")? = next;
        Ok(())
    }

    fn attach(&mut self, artifact: Artifact) -> Result<()> {
        if let Ok(old) = self.artifact(&artifact.id) {
            ensure!(
                old == &artifact,
                "artifact ID already has different metadata"
            );
            return Ok(());
        }
        self.open()?;
        artifact.validate()?;
        self.action(&artifact.action)?.attempt(artifact.attempt)?;
        self.artifacts.push(artifact);
        Ok(())
    }

    fn close(&mut self, closure: Closure) -> Result<()> {
        if self.closure.as_ref() == Some(&closure) {
            return Ok(());
        }
        self.open()?;
        if let Closure::Completed(evidence) = &closure {
            text("acceptance evidence", evidence)?;
            ensure!(
                self.status() == Status::ReadyForAcceptance,
                "all actions must be verified before completion"
            );
        }
        self.executor = None;
        self.authority.approval = None;
        self.paused = false;
        self.closure = Some(closure);
        Ok(())
    }

    // Recheck the entire history at the storage boundary, without dispatching work.
    pub fn validate_history(&self) -> Result<()> {
        ensure!(
            !self.paused || (self.closure.is_none() && self.handoff > 0 && self.executor.is_none()),
            "invalid pause state"
        );
        let mut actions = HashSet::new();
        let mut previous_handoff = 0;
        for (i, action) in self.actions.iter().enumerate() {
            action.validate()?;
            if let Some(execution) = &action.execution {
                let cap = super::capability::Capability::lookup(&action.intent.capability)?;
                ensure!(
                    execution.resource == self.request.scope
                        && cap.resource() == execution.resource
                        && cap.version() == action.intent.capability_version,
                    "managed action scope or version mismatch"
                );
                ensure!(
                    (previous_handoff..=self.handoff).contains(&execution.started.handoff)
                        && execution
                            .checked
                            .as_ref()
                            .is_none_or(|check| check.handoff <= self.handoff),
                    "out-of-order execution generation"
                );
                previous_handoff = execution
                    .checked
                    .as_ref()
                    .unwrap_or(&execution.started)
                    .handoff;
                if cap == super::capability::Capability::ProgramOrigin {
                    ensure!(
                        previous_handoff < self.handoff || self.context.agent.is_none(),
                        "program origin requires a manual task"
                    );
                    if execution.checked.is_none() {
                        super::evidence::program_selection(&action.intent.baseline)?;
                    }
                }
                let results = self
                    .artifacts
                    .iter()
                    .filter(|a| a.action == action.intent.id)
                    .collect::<Vec<_>>();
                let matches_reference = |reference: &str, unresolved: bool| {
                    let baseline = &action.intent.baseline;
                    match &execution.facts {
                        None => cap.matches_untyped(baseline, reference, unresolved),
                        Some(facts) => {
                            facts.matches(cap, baseline, unresolved)
                                && reference == facts.reference(self.id, &action.intent)
                        }
                    }
                };
                if let Some(check) = &action.attempts[0].verification {
                    ensure!(
                        results.len() == 1
                            && matches_reference(&check.evidence, false)
                            && results[0].reference == check.evidence
                            && results[0].id == format!("result.{}", action.intent.id)
                            && results[0].version == action.intent.capability_version,
                        "managed artifact mismatch"
                    );
                } else {
                    if let Some(observation) = &action.attempts[0].receipt {
                        ensure!(
                            matches_reference(&observation.evidence, true),
                            "unexpected unresolved observation"
                        );
                    }
                    ensure!(
                        results.is_empty()
                            && self
                                .artifact(&format!("result.{}", action.intent.id))
                                .is_err(),
                        "pending executor result ID is reserved"
                    );
                    ensure!(
                        self.executor.is_some()
                            || execution.started.handoff < self.handoff
                            || self.closure == Some(Closure::Cancelled),
                        "pending managed action lost its executor without a handoff"
                    );
                }
            }
            ensure!(actions.insert(&action.intent.id), "duplicate action ID");
            if i + 1 < self.actions.len() || matches!(self.closure, Some(Closure::Completed(_))) {
                ensure!(
                    action.latest() == Step::Verified,
                    "unfinished earlier action"
                );
            }
        }
        if let Some(instance) = &self.executor {
            let exec = self
                .actions
                .last()
                .and_then(|a| a.execution.as_ref())
                .context("missing managed execution")?;
            ensure!(
                self.closure.is_none()
                    && !self.paused
                    && exec.checked.is_none()
                    && instance.len() == 32
                    && instance.bytes().all(|c| c.is_ascii_hexdigit())
                    && ((exec.started.handoff == self.handoff)
                        == (&exec.started.instance == instance)),
                "invalid active executor"
            );
        }
        if let Some(Closure::Completed(evidence)) = &self.closure {
            ensure!(!self.actions.is_empty(), "completion without actions");
            text("acceptance evidence", evidence)?;
        }
        let mut artifacts = HashSet::new();
        for artifact in &self.artifacts {
            artifact.validate()?;
            ensure!(artifacts.insert(&artifact.id), "duplicate artifact ID");
            self.action(&artifact.action)?.attempt(artifact.attempt)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_stored_requests() {
        let mut req = Request {
            goal: "build".into(),
            scope: ".".into(),
            constraints: vec![],
            acceptance: "success".into(),
        };
        assert!(req.validate().is_err());
        req.constraints.push("local only".into());
        assert!(Task::create(0, 42, req.clone()).is_err());
        req.goal.push('\n');
        assert!(req.validate().is_err());
    }
}
