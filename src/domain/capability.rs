//! Registration describes a local operation. It confers no authority.
use anyhow::{Context, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Jq,
    Ripgrep,
    YqGo,
}

impl Tool {
    pub const ALL: [Self; 3] = [Self::Jq, Self::Ripgrep, Self::YqGo];

    pub fn parse(name: &str) -> Result<Self> {
        match name {
            "jq" => Ok(Self::Jq),
            "ripgrep" => Ok(Self::Ripgrep),
            "yq-go" => Ok(Self::YqGo),
            _ => anyhow::bail!("expected jq, ripgrep or yq-go"),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Jq => "jq",
            Self::Ripgrep => "ripgrep",
            Self::YqGo => "yq-go",
        }
    }

    pub fn binary(self) -> &'static str {
        match self {
            Self::Jq => "jq",
            Self::Ripgrep => "rg",
            Self::YqGo => "yq",
        }
    }

    pub(crate) fn expected_sample(self) -> &'static str {
        match self {
            Self::Jq => "pika",
            Self::Ripgrep => "2:ready: pika",
            Self::YqGo => "8080",
        }
    }

    pub(crate) fn valid_output(self, path: &str) -> bool {
        super::evidence::store_name(path).is_ok_and(|name| {
            name.strip_prefix(self.name())
                .and_then(|version| version.strip_prefix('-'))
                .is_some_and(|version| {
                    version.starts_with(|c: char| c.is_ascii_digit()) && !version.ends_with(".drv")
                })
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    CurrentSystem,
    ProgramOrigin,
    BuildProbe,
    Generations,
    FailedServices,
    CriticalServices,
    Space,
    Restart,
    Trial(Tool),
}

pub const REGISTRY: [Capability; 11] = [
    Capability::CurrentSystem,
    Capability::BuildProbe,
    Capability::Generations,
    Capability::FailedServices,
    Capability::Space,
    Capability::Restart,
    Capability::Trial(Tool::Jq),
    Capability::Trial(Tool::Ripgrep),
    Capability::Trial(Tool::YqGo),
    Capability::CriticalServices,
    Capability::ProgramOrigin,
];

/// The v1 probe pins its system, recipe, and expected output together.
pub(crate) fn probe_baseline(system: &str, derivation: &str, output: &str) -> String {
    format!("{system} | {derivation} -> {output}")
}

impl Capability {
    pub(crate) fn requires_baseline(self) -> bool {
        matches!(self, Self::CriticalServices | Self::ProgramOrigin)
    }

    // A later state check cannot attest to an earlier process invocation.
    pub(crate) fn requires_receipt(self) -> bool {
        matches!(self, Self::Restart | Self::Trial(_))
    }

    pub(crate) fn read_only(self) -> bool {
        matches!(
            self,
            Self::CurrentSystem
                | Self::ProgramOrigin
                | Self::Generations
                | Self::FailedServices
                | Self::CriticalServices
                | Self::Space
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
            Self::Trial(_) | Self::CriticalServices | Self::ProgramOrigin => false,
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
            Self::CriticalServices => "systemd.critical-services",
            Self::Space => "nix.store-space",
            Self::Restart => "systemd.restart-user-service",
            Self::CurrentSystem => "nixos.current-system",
            Self::ProgramOrigin => "nixos.program-origin",
            Self::BuildProbe => "nix.build-probe",
            Self::Trial(Tool::Jq) => "nix.try-jq",
            Self::Trial(Tool::Ripgrep) => "nix.try-ripgrep",
            Self::Trial(Tool::YqGo) => "nix.try-yq-go",
        }
    }

    pub fn version(self) -> &'static str {
        match self {
            Self::CurrentSystem
            | Self::ProgramOrigin
            | Self::BuildProbe
            | Self::Generations
            | Self::FailedServices
            | Self::CriticalServices
            | Self::Space
            | Self::Restart
            | Self::Trial(_) => "1",
        }
    }

    pub fn resource(self) -> &'static str {
        match self {
            Self::Generations => "nixos:system-generations",
            Self::FailedServices => "systemd:failed-services",
            Self::CriticalServices => "systemd:critical-services",
            Self::Space => "nix:store-space",
            Self::Restart => "systemd:restart-user-service",
            Self::CurrentSystem => "nixos:current-system",
            Self::ProgramOrigin => "nixos:program-origin",
            Self::BuildProbe => "nix:probe",
            Self::Trial(Tool::Jq) => "nix:try-jq",
            Self::Trial(Tool::Ripgrep) => "nix:try-ripgrep",
            Self::Trial(Tool::YqGo) => "nix:try-yq-go",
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
            Self::CriticalServices => {
                "Check the states of up to eight system services selected by the running NixOS configuration, without reading logs"
            }
            Self::Space => {
                "Check disk space, estimate Store usage and count GC roots without cleanup"
            }
            Self::Restart => {
                "Restart the pinned user service once, interrupting its work, and check its new invocation"
            }
            Self::CurrentSystem => "Inspect the running NixOS system store path",
            Self::ProgramOrigin => {
                "Check Store outputs of configured system programs against the published package list without running them"
            }
            Self::BuildProbe => "Realise and verify the module's fixed offline probe",
            Self::Trial(Tool::Jq) => {
                "Filter built-in JSON with pinned jq in a temporary offline sandbox"
            }
            Self::Trial(Tool::Ripgrep) => {
                "Search built-in text with pinned ripgrep in a temporary offline sandbox"
            }
            Self::Trial(Tool::YqGo) => {
                "Extract a built-in YAML value with pinned yq-go in a temporary offline sandbox"
            }
        }
    }
}
