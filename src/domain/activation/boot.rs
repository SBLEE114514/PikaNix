//! A boot change first registers a system generation, then asks that
//! generation to update the loader. Neither step switches the live system.
use super::{Activation, Observation, Phase, Request, Source, system_output};
use anyhow::{Context, Result, ensure};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BootPlan {
    pub entry: String,
    pub fingerprint: String,
    pub booted: String,
    pub selected: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BootReading {
    pub profile: String,
    pub generation: u64,
    pub system: String,
    pub plan: BootPlan,
}

impl BootPlan {
    fn validate(&self) -> Result<()> {
        let digest = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        };
        let id = |s: &str| {
            s.strip_prefix("nixos-")
                .and_then(|s| s.strip_suffix(".conf"))
                .is_some_and(digest)
        };
        ensure!(
            id(&self.entry) && id(&self.selected) && digest(&self.fingerprint),
            "invalid systemd-boot evidence"
        );
        system_output(&self.booted)
    }
}

impl BootReading {
    fn validate(&self) -> Result<()> {
        system_output(&self.profile)?;
        system_output(&self.system)?;
        ensure!(self.generation > 0, "invalid observed generation");
        self.plan.validate()
    }
}

impl Request {
    pub(super) fn validate_boot_plan(&self) -> Result<()> {
        let Some(plan) = &self.boot_plan else {
            ensure!(
                self.baseline != self.candidate,
                "candidate is already running"
            );
            return Ok(());
        };
        plan.validate()?;
        ensure!(
            self.generation.is_some() && self.profile != self.candidate,
            "need a distinct candidate and a numbered system generation"
        );
        ensure!(
            self.baseline == self.profile || self.baseline == self.candidate,
            "unrelated runtime change, review the current system first"
        );
        if matches!(self.source, Source::Build(_)) {
            ensure!(
                plan.booted == self.profile && plan.entry == plan.selected,
                "booted system, profile and selected entry must agree before a new boot change"
            );
        }
        Ok(())
    }

    pub(super) fn reverses(&self, previous: &Activation) -> bool {
        let old = &previous.request;
        match (&self.boot_plan, &old.boot_plan) {
            (None, None) => self.candidate == old.baseline && self.baseline == old.candidate,
            (Some(plan), Some(before)) => {
                let Some(applied) = previous.verified_target() else {
                    return false;
                };
                self.candidate == old.profile
                    && self.profile == old.candidate
                    && self.generation == previous.registered_generation
                    && plan.entry == applied.plan.entry
                    && plan.fingerprint == applied.plan.fingerprint
                    && ((plan.booted == before.booted && plan.selected == before.selected)
                        || (plan.booted == old.candidate && plan.selected == applied.plan.entry))
            }
            _ => false,
        }
    }
}

impl Phase {
    pub(crate) fn missing_exit(self) -> bool {
        matches!(self, Self::SettingProfile | Self::Dispatched)
    }
}

impl Activation {
    pub(super) fn validate_profile(&self) -> Result<()> {
        use Phase::*;
        let boot = self.request.boot_plan.is_some();
        ensure!(
            boot || !matches!(self.phase, SettingProfile | ProfileFailed | ProfileOnly),
            "profile phase without a boot request"
        );
        if let Some(generation) = self.registered_generation {
            ensure!(
                boot && generation > 0
                    && Some(generation) != self.request.generation
                    && matches!(self.phase, ProfileOnly | Dispatched | Succeeded | Failed),
                "unexpected generation receipt"
            );
        } else {
            ensure!(
                !boot || !matches!(self.phase, Dispatched | Succeeded | Failed),
                "missing profile registration before boot loader dispatch"
            );
        }
        for observation in &self.observations {
            if let Some(target) = &observation.target {
                ensure!(boot, "boot observation on a runtime change");
                target.validate()?;
            }
        }
        Ok(())
    }

    fn await_profile(&self, instance: &str) -> Result<()> {
        self.check_instance(instance)?;
        ensure!(
            self.phase == Phase::SettingProfile && self.observations.is_empty(),
            "no outstanding profile registration"
        );
        Ok(())
    }

    pub(crate) fn stop_after_profile(&mut self, instance: &str, success: bool) -> Result<()> {
        self.await_profile(instance)?;
        self.phase = if success {
            Phase::ProfileOnly
        } else {
            Phase::ProfileFailed
        };
        Ok(())
    }

    // One durable transition records the successful profile registration
    // and consumes the right to run the boot loader command once.
    pub(crate) fn dispatch_loader(&mut self, instance: &str, generation: u64) -> Result<()> {
        self.await_profile(instance)?;
        ensure!(
            generation != 0 && Some(generation) != self.request.generation,
            "profile generation unchanged"
        );
        self.registered_generation = Some(generation);
        self.phase = Phase::Dispatched;
        Ok(())
    }

    pub(crate) fn boot_receipt(
        &mut self,
        instance: &str,
        success: bool,
        running: Option<String>,
        target: Option<BootReading>,
    ) -> Result<()> {
        self.request
            .boot_plan
            .as_ref()
            .context("expected a boot change")?;
        if let Some(reading) = &target {
            reading.validate()?;
        }
        self.finish(instance, success, running, target)
    }

    pub(crate) fn observe_boot(
        &mut self,
        instance: &str,
        running: String,
        boot: &str,
        target: Option<BootReading>,
    ) -> Result<()> {
        self.request
            .boot_plan
            .as_ref()
            .context("expected a boot change")?;
        if let Some(reading) = &target {
            reading.validate()?;
        }
        self.record_observation(instance, running, boot, target)
    }

    pub(super) fn verified_target(&self) -> Option<&BootReading> {
        let r = &self.request;
        let before = r.boot_plan.as_ref()?;
        let Observation {
            boot,
            running,
            target,
        } = self.observations.last()?;
        let target = target.as_ref()?;
        (self.phase == Phase::Succeeded
            && boot == &r.boot
            && running == &r.baseline
            && target.plan.booted == before.booted
            && target.plan.selected == before.selected
            && target.profile == r.candidate
            && Some(target.generation) == self.registered_generation
            && target.system == r.candidate
            && target.plan.entry != before.entry
            && target.plan.fingerprint != before.fingerprint)
            .then_some(target)
    }
}
