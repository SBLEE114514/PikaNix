//! Authorization lives only in this process. The persisted stamps are audit
//! metadata, never reusable tickets.
use crate::domain::{
    action::{Action, Attempt, Execution, Intent, Observation, Outcome, Stamp, Step, managed_id},
    artifact::Artifact,
    capability::Capability,
    task::{Status, Task},
};
use anyhow::{Context, Result, ensure};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Run,
    Reconcile,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub submitted_ms: u64,
    pub task: u64,
    pub action: String,
    pub capability: Capability,
    pub version: String,
    pub handoff: u64,
    pub mode: Mode,
}

/// Linux boot time is shared between the local client and executor and
/// includes suspend time. This input can only shorten the dispatch window.
pub(crate) fn boot_ms() -> Result<u64> {
    use rustix::time::{ClockId, clock_gettime};
    let elapsed = Duration::try_from(clock_gettime(ClockId::Boottime))?;
    Ok(elapsed.as_millis().try_into()?)
}

impl Call {
    pub(crate) fn check_age(&self, now: u64) -> Result<()> {
        ensure!(
            now.checked_sub(self.submitted_ms)
                .is_some_and(|ms| ms < 5_000),
            "request expired before dispatch"
        );
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.task > 0 && self.version == self.capability.version(),
            "invalid task or capability version"
        );
        managed_id(&self.action)
    }
}

pub(crate) trait ExecutionStore {
    fn guarded<R>(
        &self,
        identity: (u64, u64),
        id: u64,
        edit: impl FnOnce(&mut Task) -> Result<R>,
    ) -> Result<R>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Probe {
    pub system: String,
    pub derivation: String,
    pub output: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rule {
    pub capability: Capability,
    pub version: String,
    pub users: Vec<u32>,
    pub ttl: u64,
    pub probe: Option<Probe>,
}

pub(crate) struct Report {
    pub receipt: String,
    pub reference: String,
}

/// Submit a single bounded operation while the task is locked. Waiting for
/// a spawned process must take place *outside* this callback.
pub(crate) trait Dispatch {
    fn submit<T>(&self, step: impl FnOnce() -> Result<T>) -> Result<T>;
}

/// Only the trusted adapter determines inputs, checks and evidence.
pub(crate) trait Host {
    type Job;
    fn now(&self) -> Result<u64>;
    fn rule(&self, capability: Capability) -> Result<Rule>;
    fn baseline(&self, rule: &Rule) -> Result<String>;
    fn start(
        &self,
        rule: &Rule,
        mode: Mode,
        baseline: &str,
        deadline: Instant,
    ) -> Result<Self::Job>;
    fn finish(
        &self,
        job: Self::Job,
        rule: &Rule,
        baseline: &str,
        deadline: Instant,
        dispatch: &impl Dispatch,
    ) -> Result<Report>;
}

fn instance_id() -> Result<String> {
    use rustix::rand::{GetRandomFlags, getrandom};
    let mut buf = [0u8; 16];
    ensure!(
        getrandom(&mut buf[..], GetRandomFlags::empty())? == buf.len(),
        "short random read"
    );
    Ok(format!("{:032x}", u128::from_le_bytes(buf)))
}

/// A grant binds one invocation and its input snapshot. Never deserialize one.
struct Grant {
    reserved: Task,
    stamp: Stamp,
    rule: Rule,
    intent: Intent,
    mode: Mode,
    issued: u64,
    deadline: Instant,
}

impl Grant {
    fn check(&self, t: &Task, host: &impl Host) -> Result<()> {
        ensure!(
            t == &self.reserved
                && t.executor.as_ref() == Some(&self.stamp.instance)
                && t.handoff == self.stamp.handoff
                && !t.paused
                && t.closure.is_none(),
            "task changed or executor fenced"
        );
        ensure!(
            host.rule(self.rule.capability)? == self.rule,
            "policy changed"
        );
        ensure!(
            host.baseline(&self.rule)? == self.intent.baseline,
            "input baseline changed"
        );
        let now = host.now()?;
        ensure!(
            (self.issued..self.stamp.expires).contains(&now) && Instant::now() < self.deadline,
            "grant expired"
        );
        Ok(())
    }

    fn record(&self, task: &mut Task, report: Report) -> Result<()> {
        let current = task.actions.last_mut().context("missing action")?;
        ensure!(
            current.intent == self.intent && current.latest() == Step::AwaitingReceipt,
            "action changed"
        );
        let execution = current
            .execution
            .as_mut()
            .context("expected managed action")?;
        execution.checked = Some(self.stamp.clone());
        current.attempts[0] = Attempt {
            receipt: Some(Observation {
                outcome: match self.mode {
                    Mode::Run => Outcome::Succeeded,
                    Mode::Reconcile => Outcome::Unknown,
                },
                evidence: match self.mode {
                    Mode::Run => report.receipt,
                    Mode::Reconcile => {
                        "original outcome unknown; current state checked after handoff".into()
                    }
                },
            }),
            verification: Some(Observation {
                outcome: Outcome::Succeeded,
                evidence: report.reference.clone(),
            }),
        };
        task.artifacts.push(Artifact {
            id: format!("result.{}", self.intent.id),
            action: self.intent.id.clone(),
            attempt: 1,
            version: self.intent.capability_version.clone(),
            reference: report.reference,
            retain_until: self
                .issued
                .checked_add(86400)
                .context("invalid retention time")?,
        });
        task.executor = None;
        Ok(())
    }
}

struct Authorized<'a, S, H> {
    store: &'a S,
    identity: (u64, u64),
    grant: &'a Grant,
    host: &'a H,
}

impl<S: ExecutionStore, H: Host> Dispatch for Authorized<'_, S, H> {
    fn submit<T>(&self, step: impl FnOnce() -> Result<T>) -> Result<T> {
        self.store
            .guarded(self.identity, self.grant.reserved.id, |task| {
                self.grant.check(task, self.host)?;
                step()
            })
    }
}

fn reserve(t: &mut Task, peer: u32, call: &Call, host: &impl Host) -> Result<Option<Grant>> {
    call.validate()?;
    call.check_age(boot_ms()?)?;
    ensure!(
        t.owner == peer && t.id == call.task && t.handoff == call.handoff,
        "owner, task or handoff mismatch"
    );
    ensure!(!t.paused && t.closure.is_none(), "task not active");
    ensure!(
        t.request.scope == call.capability.resource(),
        "task scope mismatch"
    );
    let rule = host.rule(call.capability)?;
    ensure!(
        rule.capability == call.capability
            && rule.version == call.version
            && rule.users.contains(&peer)
            && (1..=120).contains(&rule.ttl),
        "policy denies request"
    );
    ensure!(
        t.executor.is_none(),
        "outstanding operation; inspect before handoff"
    );
    let existing = t.actions.iter().find(|a| a.intent.id == call.action);
    if let Some(action) = existing {
        let execution = action
            .execution
            .as_ref()
            .context("manual operation ID already exists")?;
        ensure!(
            action.intent.capability == call.capability.name()
                && action.intent.capability_version == call.version
                && execution.resource == call.capability.resource(),
            "conflicting intent"
        );
        if action.latest() == Step::Verified {
            return Ok(None);
        }
        ensure!(
            call.mode == Mode::Reconcile && call.handoff > execution.started.handoff,
            "unresolved action requires handoff and reconciliation"
        );
    } else {
        ensure!(
            call.mode == Mode::Run
                && matches!(t.status(), Status::Created | Status::ReadyForAcceptance),
            "not eligible to begin work"
        );
    }
    ensure!(
        t.artifact(&format!("result.{}", call.action)).is_err(),
        "result ID in use"
    );
    let issued = host.now()?;
    let deadline = Instant::now() + Duration::from_secs(rule.ttl);
    let stamp = Stamp {
        instance: instance_id()?,
        handoff: call.handoff,
        expires: issued.checked_add(rule.ttl).context("invalid expiry")?,
    };
    let intent = Intent {
        id: call.action.clone(),
        capability: call.capability.name().into(),
        capability_version: call.version.clone(),
        baseline: host.baseline(&rule)?,
    };
    if let Some(old) = existing {
        ensure!(
            old.intent == intent,
            "cannot reconcile a different baseline"
        );
    } else {
        t.actions.push(Action {
            intent: intent.clone(),
            attempts: vec![Attempt::default()],
            execution: Some(Execution {
                resource: call.capability.resource().into(),
                started: stamp.clone(),
                checked: None,
            }),
        });
    }
    t.executor = Some(stamp.instance.clone());
    Ok(Some(Grant {
        reserved: t.clone(),
        stamp,
        rule,
        intent,
        mode: call.mode,
        issued,
        deadline,
    }))
}

pub(crate) fn execute(
    store: &impl ExecutionStore,
    identity: (u64, u64),
    peer: u32,
    call: &Call,
    host: &impl Host,
) -> Result<&'static str> {
    let Some(grant) = store.guarded(identity, call.task, |t| reserve(t, peer, call, host))? else {
        return Ok("Recorded");
    };
    // Intent is durable before submission. The lock excludes control changes
    // at dispatch and final commit, but is never held while a build runs.
    let dispatch = Authorized {
        store,
        identity,
        grant: &grant,
        host,
    };
    let job = dispatch.submit(|| {
        call.check_age(boot_ms()?)?;
        host.start(
            &grant.rule,
            grant.mode,
            &grant.intent.baseline,
            grant.deadline,
        )
    })?;
    let report = host.finish(
        job,
        &grant.rule,
        &grant.intent.baseline,
        grant.deadline,
        &dispatch,
    )?;
    store.guarded(identity, call.task, |t| {
        grant.check(t, host)?;
        grant.record(t, report)
    })?;
    Ok(match call.mode {
        Mode::Run => "Verified",
        Mode::Reconcile => "Reconciled",
    })
}

#[cfg(test)]
mod tests;
