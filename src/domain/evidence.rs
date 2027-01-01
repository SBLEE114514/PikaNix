//! Facts from a managed check. Human descriptions and recommendations are
//! deliberately absent. Storage gives this vocabulary its own version.
pub(crate) const MAX_FAILED_UNITS: usize = 10;
pub(crate) const MAX_CRITICAL_UNITS: usize = 8;
pub(crate) const MAX_GC_ROOTS: usize = 4096;

use super::{action::Intent, capability::Capability};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Facts {
    ProgramOrigin {
        programs: Vec<ProgramOrigin>,
    },
    Trial {
        output: String,
        sample: Option<String>,
    },
    Generations {
        booted: Option<String>,
        profile: Option<String>,
        generation: Option<u64>,
        candidate: Option<(BootSource, String)>,
    },
    CriticalServices {
        units: Vec<(String, CriticalState)>,
    },
    FailedServices {
        total: usize,
        units: Vec<(String, Failure)>,
    },
    Space {
        root: Option<Capacity>,
        store: Option<Capacity>,
        allocated: Option<u128>,
        gc_roots: Option<usize>,
    },
    Restart {
        unit: String,
        before: Snapshot,
        after: Snapshot,
    },
    Observed {
        unit: String,
        current: Snapshot,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProgramOrigin {
    pub name: String,
    pub output: Option<String>,
    pub listed: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BootSource {
    OneShot,
    Default,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CriticalState {
    Running,
    Exited,
    Inactive,
    Failed,
    Missing,
    Masked,
    Changing,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    pub result: ServiceResult,
    pub n_restarts: Option<u32>,
    pub exec_main_exit_unix_s: Option<std::num::NonZeroU64>,
}

impl Failure {
    pub(crate) fn has_metrics(self) -> bool {
        self.n_restarts.is_some() || self.exec_main_exit_unix_s.is_some()
    }
}

impl From<ServiceResult> for Failure {
    fn from(result: ServiceResult) -> Self {
        Self {
            result,
            n_restarts: None,
            exec_main_exit_unix_s: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServiceResult {
    Inactive,
    Active,
    Changed,
    Unknown,
    Resources,
    Protocol,
    Timeout,
    ExitCode,
    Signal,
    CoreDump,
    Watchdog,
    StartLimitHit,
    OomKill,
    ExecCondition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServiceState {
    Running,
    Exited,
    Inactive,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub state: ServiceState,
    pub invocation: Option<String>,
}

impl Snapshot {
    pub(crate) fn active(&self) -> bool {
        matches!(self.state, ServiceState::Running | ServiceState::Exited)
    }

    pub(crate) fn valid(&self) -> bool {
        match &self.invocation {
            None => !self.active(),
            Some(id) => {
                id.len() == 32
                    && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                    && id.bytes().any(|b| b != b'0')
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Capacity {
    pub total: u128,
    pub available: u128,
}

impl Capacity {
    pub(crate) fn low(&self) -> bool {
        self.available < self.total.div_ceil(10)
    }
}

impl Facts {
    pub(crate) fn has_gc_root_count(&self) -> bool {
        matches!(
            self,
            Self::Space {
                gc_roots: Some(_),
                ..
            }
        )
    }

    pub(crate) fn has_service_metrics(&self) -> bool {
        matches!(self, Self::FailedServices { units, .. } if units.iter().any(|(_, f)| f.has_metrics()))
    }

    pub(crate) fn reference(&self, task: u64, intent: &Intent) -> String {
        let mut reference = format!(
            "pikanix:report:v1:{task}/{} | {}",
            intent.id, intent.baseline
        );
        // Critical service baselines predate explicit lists in the baseline.
        if let Self::CriticalServices { units } = self {
            reference.push_str(" | units=");
            reference.push_str(
                &units
                    .iter()
                    .map(|(unit, _)| unit.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
        reference
    }

    pub(crate) fn matches(&self, cap: Capability, baseline: &str, unresolved: bool) -> bool {
        // Only a verified invocation can produce a sample. A later
        // observation of the binary cannot attest to an earlier result.
        if let (Capability::Trial(tool), Self::Trial { output, sample }) = (cap, self) {
            return sample.as_deref() == (!unresolved).then(|| tool.expected_sample())
                && tool.valid_output(output)
                && baseline
                    .split_once(" | trial=")
                    .is_some_and(|(system, pinned)| {
                        system_output(system).is_ok() && pinned == output
                    });
        }
        if unresolved != matches!(self, Self::Observed { .. }) {
            return false;
        }
        let named = |unit: &str| {
            valid_service(unit)
                && unit != "pikanix-executor.service"
                && baseline
                    .split_once(" | unit=")
                    .is_some_and(|(system, target)| !system.is_empty() && target == unit)
        };
        match (cap, self) {
            (Capability::ProgramOrigin, Self::ProgramOrigin { programs }) => {
                program_selection(baseline).is_ok_and(|(_, names)| {
                    // One manifest supplies every known output, including aliases.
                    let published = programs.iter().any(|p| p.listed.is_some());
                    names
                        .split(',')
                        .eq(programs.iter().map(|p| p.name.as_str()))
                        && programs.iter().all(|p| match &p.output {
                            Some(output) => {
                                valid_program_output(output)
                                    && p.listed.is_some() == published
                                    && programs
                                        .iter()
                                        .all(|q| q.output != p.output || q.listed == p.listed)
                            }
                            None => p.listed.is_none(),
                        })
                })
            }
            (
                Capability::Generations,
                Self::Generations {
                    booted,
                    profile,
                    generation,
                    candidate,
                },
            ) => {
                generation.is_none_or(|n| n > 0 && profile.is_some())
                    && booted
                        .iter()
                        .chain(profile)
                        .chain(candidate.iter().map(|(_, path)| path))
                        .all(|path| system_path(path).is_ok())
            }
            (Capability::CriticalServices, Self::CriticalServices { units }) => {
                system_output(baseline).is_ok()
                    && valid_critical_units(units.iter().map(|(name, _)| name.as_str()))
            }
            (Capability::FailedServices, Self::FailedServices { total, units }) => {
                // Legacy pairs can contain duplicate names. Never attach two
                // sets of metrics to the same unit in a new observation.
                let detailed = self.has_service_metrics();
                let mut seen = std::collections::BTreeSet::new();
                units.len() <= MAX_FAILED_UNITS
                    && units.len() <= *total
                    && units.iter().all(|(unit, failure)| {
                        valid_service(unit)
                            && (!detailed || seen.insert(unit))
                            && (!failure.has_metrics()
                                || !matches!(
                                    failure.result,
                                    ServiceResult::Inactive
                                        | ServiceResult::Active
                                        | ServiceResult::Changed
                                ))
                    })
            }
            (
                Capability::Space,
                Self::Space {
                    root,
                    store,
                    gc_roots,
                    ..
                },
            ) => {
                gc_roots.is_none_or(|n| n <= MAX_GC_ROOTS)
                    && root
                        .iter()
                        .chain(store)
                        .all(|c| c.total > 0 && c.available <= c.total)
            }
            (
                Capability::Restart,
                Self::Restart {
                    unit,
                    before,
                    after,
                },
            ) => {
                named(unit)
                    && before.valid()
                    && before.state != ServiceState::Inactive
                    && after.valid()
                    && after.active()
                    && after.invocation != before.invocation
            }
            (Capability::Restart, Self::Observed { unit, current }) => {
                named(unit) && current.valid()
            }
            _ => false,
        }
    }
}

pub(crate) fn store_name(path: &str) -> Result<&str> {
    let (hash, name) = path
        .strip_prefix("/nix/store/")
        .and_then(|s| s.split_once('-'))
        .context("expected Nix store path")?;
    ensure!(
        hash.len() == 32
            && hash
                .bytes()
                .all(|c| b"0123456789abcdfghijklmnpqrsvwxyz".contains(&c))
            && (1..=211).contains(&name.len())
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"+-._?=".contains(&c)),
        "invalid store path"
    );
    Ok(name)
}

pub(crate) fn valid_program_output(path: &str) -> bool {
    store_name(path).is_ok_and(|name| !name.ends_with(".drv"))
}

pub(crate) fn valid_program_name(binary: &str) -> bool {
    let bytes = binary.as_bytes();
    (1..=255).contains(&bytes.len())
        && (bytes[0].is_ascii_alphanumeric() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b"_+-.".contains(c))
}

pub(crate) fn valid_programs<'a>(names: impl Iterator<Item = &'a str>) -> bool {
    let mut previous = None;
    for (index, name) in names.enumerate() {
        if index >= 8 || !valid_program_name(name) || previous.is_some_and(|p| p >= name) {
            return false;
        }
        previous = Some(name);
    }
    previous.is_some()
}

// Neither the system output nor a program name can contain the separators.
pub(crate) fn program_selection(baseline: &str) -> Result<(&str, &str)> {
    let (system, names) = baseline
        .split_once(" | programs=")
        .context("missing program list")?;
    system_output(system)?;
    ensure!(valid_programs(names.split(',')), "invalid program list");
    Ok((system, names))
}

pub(crate) fn validate_boot(id: &str) -> Result<()> {
    ensure!(
        id.len() == 36
            && id != "00000000-0000-0000-0000-000000000000"
            && id.bytes().enumerate().all(|(i, c)| match i {
                8 | 13 | 18 | 23 => c == b'-',
                _ => c.is_ascii_digit() || (b'a'..=b'f').contains(&c),
            }),
        "invalid boot ID"
    );
    Ok(())
}

pub(crate) fn system_path(path: &str) -> Result<()> {
    ensure!(
        store_name(path)?.starts_with("nixos-system-"),
        "expected running NixOS system"
    );
    Ok(())
}

// New exports and tracking records name a built system, never its recipe.
// Keep system_path's historical evidence checks backwards compatible.
pub(crate) fn system_output(path: &str) -> Result<()> {
    ensure!(
        store_name(path)?
            .strip_prefix("nixos-system-")
            .is_some_and(|name| !name.is_empty() && !name.ends_with(".drv")),
        "expected a NixOS system output"
    );
    Ok(())
}

// Canonical ordering makes policy membership and saved evidence unambiguous.
pub(crate) fn valid_critical_units<'a>(names: impl ExactSizeIterator<Item = &'a str>) -> bool {
    if !(1..=MAX_CRITICAL_UNITS).contains(&names.len()) {
        return false;
    }
    let mut previous = None;
    for name in names {
        if !valid_service(name) || previous.is_some_and(|p| p >= name) {
            return false;
        }
        previous = Some(name);
    }
    true
}

pub(crate) fn valid_service(unit: &str) -> bool {
    let Some(name) = unit.strip_suffix(".service") else {
        return false;
    };
    unit.len() <= 255
        && name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.:@-".contains(&c))
        && !name.ends_with('@')
        && name.matches('@').count() <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_percent_threshold_does_not_round_down_or_overflow() {
        for (total, available, low) in [
            (100, 9, true),
            (100, 10, false),
            (101, 10, true),
            (u128::MAX, u128::MAX, false),
        ] {
            assert_eq!(Capacity { total, available }.low(), low);
        }
        let invalid = Capacity {
            total: 1,
            available: 2,
        };
        assert!(
            !Facts::Space {
                root: Some(invalid),
                store: None,
                allocated: None,
                gc_roots: None,
            }
            .matches(Capability::Space, "system", false)
        );
    }

    #[test]
    fn checked_restart_binds_the_unit_and_a_different_active_invocation() {
        let active = |c: &str| Snapshot {
            state: ServiceState::Running,
            invocation: Some(c.repeat(32)),
        };
        let report = |after| Facts::Restart {
            unit: "demo.service".into(),
            before: active("a"),
            after,
        };
        let baseline = "system | unit=demo.service";
        assert!(report(active("b")).matches(Capability::Restart, baseline, false));
        assert!(!report(active("a")).matches(Capability::Restart, baseline, false));
        assert!(!report(active("0")).matches(Capability::Restart, baseline, false));
        assert!(!report(active("b")).matches(
            Capability::Restart,
            "system | unit=other.service",
            false
        ));
        let status = Facts::Observed {
            unit: "demo.service".into(),
            current: active("b"),
        };
        assert!(status.matches(Capability::Restart, baseline, true));
        assert!(!status.matches(Capability::Restart, baseline, false));
    }
}
