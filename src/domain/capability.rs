//! Registration describes a local operation. It confers no authority.
use anyhow::{Context, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    CurrentSystem,
    BuildProbe,
    Generations,
    FailedServices,
    Space,
    Restart,
}

pub const REGISTRY: [Capability; 6] = [
    Capability::CurrentSystem,
    Capability::BuildProbe,
    Capability::Generations,
    Capability::FailedServices,
    Capability::Space,
    Capability::Restart,
];

/// The v1 probe pins its system, recipe, and expected output together.
pub(crate) fn probe_baseline(system: &str, derivation: &str, output: &str) -> String {
    format!("{system} | {derivation} -> {output}")
}

impl Capability {
    pub(crate) fn read_only(self) -> bool {
        matches!(
            self,
            Self::CurrentSystem | Self::Generations | Self::FailedServices | Self::Space
        )
    }

    // An exact, immutable resource is the persisted scope. No new task
    // format or free-text interpretation is needed to enforce this limit.
    pub(crate) fn read_only_scope(scope: &str) -> bool {
        REGISTRY
            .into_iter()
            .any(|c| c.resource() == scope && c.read_only())
    }

    // dev.10 diagnostic strings are accepted only when validating old records.
    // Never interpret these strings to produce summaries or plan new work.
    pub(crate) fn matches_untyped(self, baseline: &str, reference: &str, unresolved: bool) -> bool {
        if unresolved {
            return self == Self::Restart
                && reference.starts_with(&format!("running={baseline} | "))
                && reference.ends_with(" (current state only, restart outcome unknown)");
        }
        match self {
            Self::Generations | Self::FailedServices | Self::Space | Self::Restart => {
                let Some(details) = reference.strip_prefix(&format!("running={baseline} | "))
                else {
                    return false;
                };
                if baseline.is_empty() || reference.len() > 8192 {
                    return false;
                }
                match self {
                    Self::Generations => {
                        details.starts_with("booted: ") && details.contains(" | next boot: ")
                    }
                    Self::FailedServices => {
                        details == "No failed system services"
                            || details.starts_with("Failed system services at initial check: ")
                    }
                    Self::Space => {
                        details.starts_with("Filesystem / ")
                            && details.contains(" | Filesystem /nix/store ")
                    }
                    Self::Restart => baseline.split_once(" | unit=").is_some_and(|(_, unit)| {
                        !unit.is_empty()
                            && details.starts_with(&format!("{unit}: "))
                            && details.contains(" -> active/")
                    }),
                    _ => unreachable!(),
                }
            }
            Self::CurrentSystem => baseline == reference,
            Self::BuildProbe => {
                let Some((system, recipe)) = baseline.split_once(" | ") else {
                    return false;
                };
                !system.is_empty()
                    && recipe
                        .split_once(" -> ")
                        .is_some_and(|(drv, output)| !drv.is_empty() && output == reference)
            }
        }
    }

    pub fn lookup(name: &str) -> Result<Self> {
        REGISTRY
            .into_iter()
            .find(|c| c.name() == name)
            .context("unknown capability")
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Generations => "nixos.system-generations",
            Self::FailedServices => "systemd.failed-services",
            Self::Space => "nix.store-space",
            Self::Restart => "systemd.restart-user-service",
            Self::CurrentSystem => "nixos.current-system",
            Self::BuildProbe => "nix.build-probe",
        }
    }

    pub fn version(self) -> &'static str {
        match self {
            Self::CurrentSystem
            | Self::BuildProbe
            | Self::Generations
            | Self::FailedServices
            | Self::Space
            | Self::Restart => "1",
        }
    }

    pub fn resource(self) -> &'static str {
        match self {
            Self::Generations => "nixos:system-generations",
            Self::FailedServices => "systemd:failed-services",
            Self::Space => "nix:store-space",
            Self::Restart => "systemd:restart-user-service",
            Self::CurrentSystem => "nixos:current-system",
            Self::BuildProbe => "nix:probe",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Generations => {
                "Compare the booted system, running system, system profile and next boot evidence"
            }
            Self::FailedServices => {
                "List failed system services and bounded status codes without journal contents"
            }
            Self::Space => "Check disk space and estimate Store usage without removing anything",
            Self::Restart => {
                "Restart the pinned user service once, interrupting its work, and check its new invocation"
            }
            Self::CurrentSystem => "Inspect the running NixOS system store path",
            Self::BuildProbe => "Realise and verify the module's fixed offline probe",
        }
    }
}
