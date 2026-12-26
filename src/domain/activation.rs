mod boot;
use super::{
    action::{Stamp, managed_id},
    evidence::{store_name, system_output, validate_boot},
};
use anyhow::{Context, Result, ensure};
pub(crate) use boot::{BootPlan, BootReading};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    Runtime,
    Boot,
}

impl Request {
    pub(crate) fn target(&self) -> Target {
        if self.boot_plan.is_some() {
            Target::Boot
        } else {
            Target::Runtime
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    Build(String),
    Restore(String),
}

impl Source {
    pub(crate) fn restores(&self) -> Option<&str> {
        match self {
            Self::Build(_) => None,
            Self::Restore(instance) => Some(instance),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Request {
    pub uid: u32,
    pub task: u64,
    pub action: String,
    pub handoff: u64,
    pub instance: String,
    pub baseline: String,
    pub candidate: String,
    pub source: Source,
    pub boot: String,
    pub profile: String,
    pub generation: Option<u64>,
    pub boot_plan: Option<BootPlan>,
    pub issued: u64,
    pub expires: u64,
}

// Dispatched includes crashes immediately before spawn and before receipt.
// Succeeded and Failed describe the command exit, independently of observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Pending,
    Revoked,
    SettingProfile,
    ProfileOnly,
    ProfileFailed,
    Dispatched,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Observation {
    pub boot: String,
    pub running: String,
    pub target: Option<BootReading>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Activation {
    pub request: Request,
    pub phase: Phase,
    pub registered_generation: Option<u64>,
    // Preserve the first observed effect across a later boot. Bound
    // reconciliation storage to the first and most recent readings.
    pub observations: Vec<Observation>,
    // Explicit administrator acceptance of an unresolved effect. Never an exit code.
    pub acknowledged_on: Option<String>,
}

impl Activation {
    // A runtime trial does not consume the ability to reverse the last
    // boot change. An outstanding request of either kind still blocks the
    // shared queue. Runtime rollback retains its original ordering rule.
    pub(crate) fn rollback_source(records: &[Self], target: Target) -> Result<(&Self, u64)> {
        let prior = records
            .iter()
            .rev()
            .find(|a| {
                a.phase != Phase::Revoked
                    && (target == Target::Runtime || a.request.target() == Target::Boot)
            })
            .context("no activation to restore")?;
        let old = &prior.request;
        ensure!(old.target() == target, "wrong rollback operation");
        // Withdrawing an approval never undoes a handoff. The replacement
        // administrator decision must use the latest recorded sequence.
        let handoff = records
            .iter()
            .rev()
            .map(|a| &a.request)
            .find(|r| r.uid == old.uid && r.task == old.task)
            .context("missing activation task")?
            .handoff;
        Ok((prior, handoff))
    }

    pub(crate) fn prepare(previous: &[Activation], request: Request) -> Result<Self> {
        for prior in previous {
            ensure!(
                !prior.blocks(),
                "review, revoke or reconcile the outstanding host activation first"
            );
            let old = &prior.request;
            ensure!(
                request.instance != old.instance,
                "duplicate activation instance"
            );
            if request.uid == old.uid && request.task == old.task {
                ensure!(request.handoff >= old.handoff, "stale handoff");
                ensure!(
                    request.action != old.action || prior.phase == Phase::Revoked,
                    "activation action already dispatched"
                );
            }
        }
        if let Source::Restore(instance) = &request.source {
            let (prior, handoff) = Self::rollback_source(previous, request.target())?;
            let old = &prior.request;
            ensure!(
                matches!(old.source, Source::Build(_))
                    && old.instance == *instance
                    && request.uid == old.uid
                    && request.task == old.task
                    && request.handoff == handoff
                    && request.reverses(prior),
                "rollback must reverse the selected change on its original task and current handoff"
            );
        }
        let pending = Self {
            request,
            phase: Phase::Pending,
            registered_generation: None,
            observations: Vec::new(),
            acknowledged_on: None,
        };
        pending.validate()?;
        Ok(pending)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        let r = &self.request;
        ensure!(
            r.uid > 0 && r.uid < u32::MAX && r.task > 0,
            "invalid activation owner or task"
        );
        managed_id(&r.action)?;
        Stamp {
            instance: r.instance.clone(),
            handoff: r.handoff,
            expires: r.expires,
        }
        .validate()?;
        ensure!(
            (1..=120).contains(&r.expires.saturating_sub(r.issued)),
            "invalid activation window"
        );
        validate_boot(&r.boot)?;
        system_output(&r.profile)?;
        ensure!(r.generation != Some(0), "invalid system generation");
        system_output(&r.baseline)?;
        system_output(&r.candidate)?;
        r.validate_boot_plan()?;
        self.validate_profile()?;
        // Names catch mismatched records. The host still has to verify the
        // exact output path of its independently pinned derivation.
        match &r.source {
            Source::Build(drv) => ensure!(
                store_name(drv)?.strip_suffix(".drv") == Some(store_name(&r.candidate)?),
                "expected a matching NixOS derivation"
            ),
            Source::Restore(id) => ensure!(
                id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()) && id != &r.instance,
                "invalid rollback reference"
            ),
        }
        if let Some(boot) = &self.acknowledged_on {
            validate_boot(boot)?;
            ensure!(
                self.can_acknowledge_on(boot)
                    && self.unresolved()
                    && (!self.phase.missing_exit() || boot != &r.boot),
                "invalid resolution of uncertain activation"
            );
        }
        ensure!(
            self.observations.len() <= 2,
            "too many activation observations"
        );
        for observation in &self.observations {
            ensure!(
                !matches!(self.phase, Phase::Pending | Phase::Revoked),
                "unexpected observation before dispatch"
            );
            system_output(&observation.running)?;
            validate_boot(&observation.boot)?;
        }
        Ok(())
    }

    pub(crate) fn running(&self) -> Option<&str> {
        self.observations.last().map(|o| o.running.as_str())
    }

    fn check_instance(&self, instance: &str) -> Result<()> {
        self.validate()?;
        ensure!(
            instance == self.request.instance,
            "different activation instance"
        );
        Ok(())
    }

    pub(crate) fn revoke(&mut self, instance: &str) -> Result<()> {
        self.check_instance(instance)?;
        ensure!(self.phase == Phase::Pending, "activation is not pending");
        self.phase = Phase::Revoked;
        Ok(())
    }

    // The administrator approves and consumes the request in one transition.
    // Persist it under the host lock before starting the first command.
    pub(crate) fn check_pending(&self, live: &Request, now: u64) -> Result<()> {
        ensure!(self.phase == Phase::Pending, "activation is not pending");
        ensure!(
            &self.request == live,
            "activation request or host inputs changed"
        );
        ensure!(
            (live.issued..live.expires).contains(&now),
            "activation outside approval window"
        );
        Ok(())
    }

    pub(crate) fn dispatch(
        &mut self,
        instance: &str,
        candidate: &str,
        live: &Request,
        now: u64,
    ) -> Result<()> {
        self.check_instance(instance)?;
        ensure!(
            candidate == self.request.candidate,
            "different activation candidate"
        );
        self.check_pending(live, now)?;
        self.phase = if live.boot_plan.is_some() {
            Phase::SettingProfile
        } else {
            Phase::Dispatched
        };
        Ok(())
    }

    pub(crate) fn withdraw_before_start(&mut self, instance: &str) -> Result<()> {
        self.check_instance(instance)?;
        ensure!(
            self.phase.missing_exit() && self.observations.is_empty(),
            "cannot withdraw an observed or finished activation"
        );
        self.phase = if self.registered_generation.is_some() {
            Phase::ProfileOnly
        } else {
            Phase::Revoked
        };
        Ok(())
    }

    pub(crate) fn receipt(
        &mut self,
        instance: &str,
        success: bool,
        current: Option<String>,
    ) -> Result<()> {
        ensure!(
            self.request.boot_plan.is_none(),
            "expected a runtime change"
        );
        self.finish(instance, success, current, None)
    }

    fn finish(
        &mut self,
        instance: &str,
        success: bool,
        current: Option<String>,
        target: Option<BootReading>,
    ) -> Result<()> {
        self.check_instance(instance)?;
        // Only the original invocation can report an exit. A recovery
        // observation never permits filling in a missing receipt.
        ensure!(
            self.phase == Phase::Dispatched && self.observations.is_empty(),
            "no outstanding activation receipt"
        );
        if let Some(path) = &current {
            system_output(path)?;
        }
        self.phase = if success {
            Phase::Succeeded
        } else {
            Phase::Failed
        };
        if let Some(running) = current {
            self.observations.push(Observation {
                boot: self.request.boot.clone(),
                running,
                target,
            });
        }
        Ok(())
    }

    pub(crate) fn observe(&mut self, instance: &str, current: String, boot: &str) -> Result<()> {
        ensure!(
            self.request.boot_plan.is_none(),
            "expected a runtime change"
        );
        self.record_observation(instance, current, boot, None)
    }

    fn record_observation(
        &mut self,
        instance: &str,
        current: String,
        boot: &str,
        target: Option<BootReading>,
    ) -> Result<()> {
        self.check_instance(instance)?;
        ensure!(
            self.phase != Phase::Pending && self.blocks(),
            "no unresolved activation"
        );
        system_output(&current)?;
        validate_boot(boot)?;
        let observation = Observation {
            boot: boot.into(),
            running: current,
            target,
        };
        self.observations.truncate(1);
        if self.observations.first() != Some(&observation) {
            self.observations.push(observation);
        }
        Ok(())
    }

    fn can_acknowledge_on(&self, boot: &str) -> bool {
        self.observations.last().is_some_and(|o| {
            o.boot == boot && (self.request.target() == Target::Runtime || o.target.is_some())
        })
    }

    pub(crate) fn acknowledge(&mut self, instance: &str, observed: &str, boot: &str) -> Result<()> {
        self.check_instance(instance)?;
        validate_boot(boot)?;
        ensure!(
            self.blocks() && self.running() == Some(observed) && self.can_acknowledge_on(boot),
            "reconcile and review the exact running system first"
        );
        ensure!(
            !self.phase.missing_exit() || boot != self.request.boot,
            "missing exit status, the original process could still be running on this boot"
        );
        self.acknowledged_on = Some(boot.to_owned());
        Ok(())
    }

    pub(crate) fn blocks(&self) -> bool {
        self.acknowledged_on.is_none() && self.unresolved()
    }

    fn unresolved(&self) -> bool {
        match self.phase {
            Phase::Revoked => false,
            Phase::Succeeded if self.request.boot_plan.is_some() => {
                self.verified_target().is_none()
            }
            Phase::Succeeded => self
                .observations
                .last()
                .is_none_or(|o| o.boot != self.request.boot || o.running != self.request.candidate),
            Phase::Pending
            | Phase::Dispatched
            | Phase::Failed
            | Phase::SettingProfile
            | Phase::ProfileOnly
            | Phase::ProfileFailed => true,
        }
    }
}

#[cfg(test)]
mod tests {
    mod boot;
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef";
    const NEXT: &str = "0123456789abcdef0123456789abcdee";
    const OLD: &str = "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-nixos-system-old";
    const NEW: &str = "/nix/store/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-nixos-system-new";
    const DRV: &str = "/nix/store/cccccccccccccccccccccccccccccccc-nixos-system-new.drv";

    fn request() -> Request {
        Request {
            uid: 1000,
            task: 1,
            action: "activate".into(),
            handoff: 0,
            instance: ID.into(),
            baseline: OLD.into(),
            candidate: NEW.into(),
            source: Source::Build(DRV.into()),
            boot: "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into(),
            profile: OLD.into(),
            generation: Some(42),
            boot_plan: None,
            issued: 100,
            expires: 200,
        }
    }

    fn pending() -> Activation {
        Activation::prepare(&[], request()).unwrap()
    }

    fn dispatched() -> Activation {
        let mut a = pending();
        a.dispatch(ID, NEW, &request(), 100).unwrap();
        a
    }

    #[test]
    fn dispatch_rechecks_all_live_fields() {
        let changes: &[fn(&mut Request)] = &[
            |r| r.uid += 1,
            |r| r.task += 1,
            |r| r.action.push('2'),
            |r| r.handoff += 1,
            |r| r.instance = NEXT.into(),
            |r| r.baseline.push('2'),
            |r| r.candidate.push('2'),
            |r| r.source = Source::Build(DRV.replace("-new", "-other")),
            |r| r.issued -= 1,
            |r| r.expires += 1,
        ];
        for change in changes {
            let mut a = pending();
            let mut live = request();
            change(&mut live);
            assert!(a.dispatch(ID, NEW, &live, 101).is_err(), "{live:?}");
            assert_eq!(a, pending());
        }
    }

    #[test]
    fn invalid_host_records_cannot_be_prepared_or_loaded() {
        let corruptions: &[fn(&mut Request)] = &[
            |r| r.uid = 0,
            |r| r.task = 0,
            |r| r.action = "../action".into(),
            |r| r.instance = "not-a-host-instance".into(),
            |r| r.baseline = "/run/current-system".into(),
            |r| r.candidate = OLD.into(),
            |r| r.candidate = DRV.into(),
            |r| r.source = Source::Build(NEW.into()),
            |r| r.source = Source::Build(DRV.replace("-new", "-different")),
            |r| r.source = Source::Build("/tmp/fake.drv".into()),
            |r| r.expires = r.issued,
        ];
        for corrupt in corruptions {
            let mut a = pending();
            corrupt(&mut a.request);
            assert!(a.validate().is_err(), "{a:?}");
            assert!(Activation::prepare(&[], a.request).is_err());
        }
        let mut a = pending();
        a.observations.push(Observation {
            boot: request().boot,
            running: NEW.into(),
            target: None,
        });
        assert!(a.validate().is_err());
        a.phase = Phase::Revoked;
        assert!(a.validate().is_err());
        a.phase = Phase::Succeeded;
        a.observations[0].running = "/tmp/symlink".into();
        assert!(a.validate().is_err());
    }

    #[test]
    fn approval_consumes_exactly_one_reviewed_request() {
        let mut a = pending();
        assert!(a.dispatch(NEXT, NEW, &request(), 100).is_err());
        assert!(a.dispatch(ID, OLD, &request(), 100).is_err());
        assert!(a.dispatch(ID, NEW, &request(), 99).is_err());
        assert!(a.dispatch(ID, NEW, &request(), 200).is_err());
        assert_eq!(a, pending());
        a.dispatch(ID, NEW, &request(), 100).unwrap();
        assert_eq!(a.phase, Phase::Dispatched);
        assert!(a.dispatch(ID, NEW, &request(), 101).is_err());
        assert!(a.revoke(ID).is_err());
    }

    #[test]
    fn revocation_before_dispatch_is_final_and_records_no_effect() {
        let mut a = pending();
        assert!(a.check_pending(&request(), 99).is_err());
        assert!(a.check_pending(&request(), 100).is_ok());
        assert!(a.check_pending(&request(), 199).is_ok());
        assert!(a.check_pending(&request(), 200).is_err());
        assert!(a.revoke(NEXT).is_err());
        assert!(a.receipt(ID, true, Some(NEW.into())).is_err());
        assert!(a.observe(ID, NEW.into(), &request().boot).is_err());
        a.revoke(ID).unwrap();
        assert!(a.check_pending(&request(), 101).is_err());
        assert_eq!(a.phase, Phase::Revoked);
        assert!(a.dispatch(ID, NEW, &request(), 101).is_err());
        assert!(a.receipt(ID, true, None).is_err());
        assert!(a.observe(ID, NEW.into(), &request().boot).is_err());
        assert!(!a.blocks());
    }

    #[test]
    fn losing_receipt_before_or_after_switch_blocks_even_another_owner() {
        let mut persisted = pending();
        persisted.dispatch(ID, NEW, &request(), 100).unwrap();
        for current in [OLD, NEW] {
            let mut recovered = persisted.clone();
            recovered
                .observe(ID, current.into(), &request().boot)
                .unwrap();
            assert_eq!(recovered.running(), Some(current));
            assert_eq!(recovered.phase, Phase::Dispatched);
            assert!(recovered.blocks());
            assert!(recovered.receipt(ID, true, Some(NEW.into())).is_err());
            assert!(recovered.dispatch(ID, NEW, &request(), 101).is_err());
            let mut next = request();
            next.instance = NEXT.into();
            next.uid = 1001;
            next.task = 2;
            assert!(Activation::prepare(&[recovered], next).is_err());
        }
    }

    #[test]
    fn later_host_changes_cannot_rewrite_completed_evidence() {
        let mut a = dispatched();
        a.receipt(ID, true, Some(NEW.into())).unwrap();
        assert!(a.observe(ID, OLD.into(), &request().boot).is_err());
        assert_eq!(a.running(), Some(NEW));
        assert!(!a.blocks());
    }

    #[test]
    fn only_a_successful_exit_and_matching_running_system_release_the_host() {
        for (success, current, blocked) in [
            (true, None, true),
            (true, Some(OLD), true),
            (true, Some(NEW), false),
            (false, Some(NEW), true),
        ] {
            let mut a = dispatched();
            assert!(a.receipt(NEXT, true, Some(NEW.into())).is_err());
            assert!(a.receipt(ID, true, Some("/tmp/new".into())).is_err());
            a.receipt(ID, success, current.map(String::from)).unwrap();
            assert_eq!(a.blocks(), blocked);
            assert_eq!(a.running(), current);
            assert!(a.receipt(ID, true, Some(NEW.into())).is_err());
            assert!(a.observe(NEXT, NEW.into(), &request().boot).is_err());
            assert!(a.observe(ID, "/tmp/new".into(), &request().boot).is_err());
            if blocked {
                a.observe(ID, NEW.into(), &request().boot).unwrap();
                assert_eq!(a.blocks(), !success);
            }
        }
    }

    #[test]
    fn new_instance_cannot_replay_a_dispatched_action_or_undo_a_handoff() {
        let mut first = dispatched();
        first.receipt(ID, true, Some(NEW.into())).unwrap();
        let history = [first];
        let mut next = request();
        next.instance = NEXT.into();
        next.handoff = 2;
        assert!(Activation::prepare(&history, next.clone()).is_err());
        next.action = "check-again".into();
        let mut second = Activation::prepare(&history, next.clone()).unwrap();
        next.action = "another".into();
        next.instance = "abcdef0123456789abcdef0123456789".into();
        assert!(Activation::prepare(&[second.clone()], next.clone()).is_err());
        second.revoke(NEXT).unwrap();
        let history = [history[0].clone(), second];
        next.handoff = 1;
        assert!(Activation::prepare(&history, next.clone()).is_err());
        next.handoff = 2;
        Activation::prepare(&history, next.clone()).unwrap();
        next.instance = ID.into();
        assert!(Activation::prepare(&history, next).is_err());
    }

    #[test]
    fn trial_approval_cannot_survive_a_boot_or_profile_change() {
        let mut a = pending();
        let mut r = request();
        r.boot = "11111111-1111-1111-1111-111111111111".into();
        assert!(a.dispatch(ID, NEW, &r, 100).is_err());
        r = request();
        r.generation = Some(43);
        assert!(a.dispatch(ID, NEW, &r, 100).is_err());
        r = request();
        r.profile = NEW.to_owned();
        assert!(a.dispatch(ID, NEW, &r, 100).is_err());
        assert_eq!(a.phase, Phase::Pending);
    }

    #[test]
    fn rollback_needs_a_new_decision_on_the_exact_recorded_baseline() {
        let mut trial = dispatched();
        trial.receipt(ID, true, Some(NEW.to_owned())).unwrap();
        let mut r = request();
        r.source = Source::Restore(ID.into());
        r.baseline = NEW.to_owned();
        r.candidate = OLD.to_owned();
        r.instance = NEXT.into();
        r.action = "restore".into();
        assert!(Activation::prepare(&[], r.clone()).is_err());
        let history = [trial];
        let mut wrong = r.clone();
        wrong.candidate = OLD.replace("old", "other");
        assert!(Activation::prepare(&history, wrong).is_err());
        for change in [
            |r: &mut Request| r.task += 1,
            |r: &mut Request| r.uid += 1,
            |r: &mut Request| r.handoff += 1,
        ] {
            let mut wrong = r.clone();
            change(&mut wrong);
            assert!(Activation::prepare(&history, wrong).is_err());
        }
        let mut rollback = Activation::prepare(&history, r.clone()).unwrap();
        assert!(rollback.dispatch(ID, OLD, &r, 101).is_err());
        rollback.dispatch(NEXT, OLD, &r, 101).unwrap();
        rollback.receipt(NEXT, true, Some(OLD.to_owned())).unwrap();
        assert!(!rollback.blocks());
        assert_eq!(history[0].running(), Some(NEW));
    }

    #[test]
    fn missing_exit_needs_reboot_and_explicit_acknowledgement_to_release() {
        let mut interrupted = dispatched();
        let reboot = "11111111-1111-1111-1111-111111111111";
        assert!(interrupted.acknowledge(ID, OLD, reboot).is_err());
        interrupted
            .observe(ID, OLD.into(), &request().boot)
            .unwrap();
        assert!(interrupted.acknowledge(ID, OLD, &request().boot).is_err());
        assert!(interrupted.acknowledge(ID, NEW, reboot).is_err());
        // Even when the path is unchanged an old boot cannot attest to this boot.
        assert!(interrupted.acknowledge(ID, OLD, reboot).is_err());
        interrupted.observe(ID, OLD.into(), reboot).unwrap();
        interrupted.acknowledge(ID, OLD, reboot).unwrap();
        assert!(!interrupted.blocks());
        assert_eq!(interrupted.phase, Phase::Dispatched);
        assert!(interrupted.receipt(ID, true, Some(NEW.into())).is_err());
        assert!(
            interrupted
                .observe(ID, NEW.into(), &request().boot)
                .is_err()
        );
        let mut r = request();
        r.instance = NEXT.into();
        assert!(Activation::prepare(std::slice::from_ref(&interrupted), r.clone()).is_err());
        r.task += 1;
        assert!(Activation::prepare(&[interrupted], r).is_ok());
    }

    #[test]
    fn reconciliation_retains_the_first_effect_and_the_latest_boot() {
        let mut interrupted = dispatched();
        let reboot = "11111111-1111-1111-1111-111111111111";
        interrupted
            .observe(ID, NEW.into(), &request().boot)
            .unwrap();
        interrupted.observe(ID, OLD.into(), reboot).unwrap();
        interrupted.observe(ID, OLD.into(), reboot).unwrap();
        let first = interrupted.observations.first().unwrap();
        assert_eq!(first.running, NEW);
        assert_eq!(first.boot, request().boot);
        assert_eq!(interrupted.observations.len(), 2);
        assert_eq!(interrupted.running(), Some(OLD));
        assert!(interrupted.blocks());
    }

    #[test]
    fn a_later_boot_cannot_verify_an_earlier_runtime_switch() {
        let mut a = dispatched();
        a.receipt(ID, true, None).unwrap();
        a.observe(ID, NEW.into(), "11111111-1111-1111-1111-111111111111")
            .unwrap();
        assert!(a.blocks());
    }
}
