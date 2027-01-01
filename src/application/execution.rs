//! Authorization lives only in this process. The persisted stamps are audit
//! metadata, never reusable tickets.
use crate::domain::{
    action::{Action, Attempt, Execution, Intent, Observation, Outcome, Stamp, Step, managed_id},
    artifact::Artifact,
    capability::Capability,
    evidence::Facts,
    policy::{Approval, Decision, Preference, check_scope, decide},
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
        edit: impl FnOnce(&mut Task, &[Preference]) -> Result<R>,
    ) -> Result<R>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Probe {
    pub system: String,
    pub derivation: String,
    pub output: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Trial {
    pub output: String,
    pub sandbox: String,
    pub closure: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rule {
    pub capability: Capability,
    pub version: String,
    pub users: Vec<u32>,
    pub ttl: u64,
    pub probe: Option<Probe>,
    pub trial: Option<Trial>,
    pub unit: Option<String>,
    pub critical: Vec<String>,
    pub programs: Vec<String>,
    pub declarations_sha256: Option<String>,
}

impl Rule {
    pub(crate) fn permits(&self, peer: u32, capability: Capability) -> bool {
        self.capability == capability
            && self.version == capability.version()
            && self.users.contains(&peer)
            && (1..=120).contains(&self.ttl)
    }
}

pub(crate) enum Report {
    Path {
        receipt: &'static str,
        reference: String,
    },
    Facts(Facts),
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

pub(super) fn instance_id() -> Result<String> {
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
    fn check(&self, t: &Task, rules: &[Preference], host: &impl Host) -> Result<()> {
        ensure!(
            t == &self.reserved
                && t.executor.as_ref() == Some(&self.stamp.instance)
                && t.handoff == self.stamp.handoff
                && !t.paused
                && t.closure.is_none(),
            "task changed or executor fenced"
        );
        ensure!(
            system_rule(host, t.owner, self.rule.capability)? == self.rule,
            "policy changed"
        );
        ensure!(
            host.baseline(&self.rule)? == self.intent.baseline,
            "input baseline changed"
        );
        authorize(t, rules, self.rule.capability, &self.intent.baseline)?;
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
        let cap = self.rule.capability;
        let unresolved = self.mode == Mode::Reconcile && cap.requires_receipt();
        let (receipt, reference) = match report {
            Report::Path { receipt, reference } => {
                ensure!(
                    matches!(cap, Capability::CurrentSystem | Capability::BuildProbe),
                    "unexpected path report"
                );
                (receipt, reference)
            }
            Report::Facts(facts) => {
                ensure!(
                    facts.matches(cap, &self.intent.baseline, unresolved),
                    "invalid observation"
                );
                if let Facts::CriticalServices { units } = &facts {
                    ensure!(
                        units.iter().map(|(name, _)| name).eq(&self.rule.critical),
                        "critical service results differ from the reviewed selection"
                    );
                }
                let reference = facts.reference(task.id, &self.intent);
                execution.facts = Some(facts);
                ("local observation recorded", reference)
            }
        };
        execution.checked = Some(self.stamp.clone());
        if unresolved {
            // Current state cannot prove a restart or a successful trial.
            current.attempts[0].receipt = Some(Observation {
                outcome: Outcome::Unknown,
                evidence: reference,
            });
            task.executor = None;
            return Ok(());
        }
        current.attempts[0] = Attempt {
            receipt: Some(Observation {
                outcome: match self.mode {
                    Mode::Run => Outcome::Succeeded,
                    Mode::Reconcile => Outcome::Unknown,
                },
                evidence: match self.mode {
                    Mode::Run => receipt.into(),
                    Mode::Reconcile => {
                        "original outcome unknown; current state checked after handoff".into()
                    }
                },
            }),
            verification: Some(Observation {
                outcome: Outcome::Succeeded,
                evidence: reference.clone(),
            }),
        };
        task.artifacts.push(Artifact {
            id: format!("result.{}", self.intent.id),
            action: self.intent.id.clone(),
            attempt: 1,
            version: self.intent.capability_version.clone(),
            reference,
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
            .guarded(self.identity, self.grant.reserved.id, |task, rules| {
                self.grant.check(task, rules, self.host)?;
                step()
            })
    }
}

pub(crate) fn system_rule(host: &impl Host, peer: u32, capability: Capability) -> Result<Rule> {
    let rule = host.rule(capability)?;
    ensure!(
        rule.permits(peer, capability),
        "system policy denies request"
    );
    Ok(rule)
}

#[derive(Debug)]
pub(crate) struct ApprovalRequired;

impl std::fmt::Display for ApprovalRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("task approval required")
    }
}
impl std::error::Error for ApprovalRequired {}

// Called only through the local owner interface, never via the agent gateway.
pub(crate) fn approve(
    t: &mut Task,
    rules: &[Preference],
    handoff: u64,
    cap: Capability,
    host: &impl Host,
    unit: Option<&str>,
    reviewed_baseline: Option<&str>,
) -> Result<()> {
    ensure!(
        cap != Capability::CriticalServices || reviewed_baseline.is_some(),
        "expected --baseline from policy explain for the reviewed service list"
    );
    ensure!(
        cap != Capability::ProgramOrigin || reviewed_baseline.is_some(),
        "expected --baseline from policy explain for the reviewed program list"
    );
    ensure!(t.handoff == handoff, "stale handoff sequence");
    check_scope(t, cap)?;
    ensure!(
        decide(rules, t, cap) == Decision::Ask,
        "approval requires an ask decision"
    );
    let rule = system_rule(host, t.owner, cap)?;
    ensure!(
        unit == rule.unit.as_deref() && unit.is_some() == (cap == Capability::Restart),
        "expected --unit matching the exact configured user service for restart only"
    );
    let baseline = host.baseline(&rule)?;
    ensure!(
        reviewed_baseline.is_none_or(|expected| expected == baseline),
        "baseline changed during review"
    );
    check_target(t, cap, &baseline, t.actions.last())?;
    if !t.authority.approved(cap, &baseline) {
        t.authority.invalidate()?;
        t.authority.approval = Some(Approval {
            capability: cap,
            baseline,
        });
    }
    Ok(())
}

fn check_target(
    t: &Task,
    cap: Capability,
    baseline: &str,
    selected: Option<&Action>,
) -> Result<()> {
    // Restarts and trials have only one target. For other tasks only
    // an unresolved managed action still needs its original baseline.
    let target = if cap.requires_receipt() {
        t.actions.first()
    } else {
        selected.filter(|action| {
            action
                .execution
                .as_ref()
                .is_some_and(|exec| exec.checked.is_none())
        })
    };
    if let Some(original) = target {
        ensure!(
            original.execution.is_some() && original.intent.baseline == baseline,
            "target or baseline changed; inspect the original action before continuing"
        );
    }
    Ok(())
}

pub(crate) fn authorize(
    t: &Task,
    rules: &[Preference],
    cap: Capability,
    baseline: &str,
) -> Result<()> {
    authorize_action(t, rules, cap, baseline, t.actions.last())
}

fn authorize_action(
    t: &Task,
    rules: &[Preference],
    cap: Capability,
    baseline: &str,
    selected: Option<&Action>,
) -> Result<()> {
    check_target(t, cap, baseline, selected)?;
    let decision = decide(rules, t, cap);
    decision.check_for(cap)?;
    match decision {
        Decision::Deny => anyhow::bail!("user policy denies request"),
        Decision::Ask if !t.authority.approved(cap, baseline) => Err(ApprovalRequired.into()),
        Decision::Ask | Decision::Allow => Ok(()),
    }
}

fn reserve(
    t: &mut Task,
    rules: &[Preference],
    peer: u32,
    call: &Call,
    host: &impl Host,
) -> Result<Option<Grant>> {
    call.validate()?;
    call.check_age(boot_ms()?)?;
    ensure!(
        t.owner == peer && t.id == call.task && t.handoff == call.handoff,
        "owner, task or handoff mismatch"
    );
    check_scope(t, call.capability)?;
    let rule = system_rule(host, peer, call.capability)?;
    let baseline = host.baseline(&rule)?;
    let existing = t.actions.iter().find(|a| a.intent.id == call.action);
    // A request for a verified receipt can predate a different incomplete
    // operation on this task. Check its own target and the current policy.
    authorize_action(t, rules, call.capability, &baseline, existing)?;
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
            execution.checked.is_none()
                && call.mode == Mode::Reconcile
                && call.handoff > execution.started.handoff,
            "unresolved action requires handoff and reconciliation"
        );
    } else {
        ensure!(
            !call.capability.requires_receipt() || t.actions.is_empty(),
            "only one restart or trial per task"
        );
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
        baseline,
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
                facts: None,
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
    policy_revision: u64,
    call: &Call,
    host: &impl Host,
) -> Result<&'static str> {
    let Some(grant) = store.guarded(identity, call.task, |t, rules| {
        // A caller can only narrow eligibility. Always re-evaluate the live
        // policy below, even when the submitted revision matches.
        ensure!(
            policy_revision == t.authority.revision,
            "policy changed in queue"
        );
        reserve(t, rules, peer, call, host)
    })?
    else {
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
    store.guarded(identity, call.task, |t, rules| {
        grant.check(t, rules, host)?;
        grant.record(t, report)
    })?;
    Ok(match call.mode {
        Mode::Run => "Verified",
        Mode::Reconcile if call.capability.requires_receipt() => "NeedsReview",
        Mode::Reconcile => "Reconciled",
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod trial_tests;
