//! Registration describes a local operation. It confers no authority.
use anyhow::{Context, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    CurrentSystem,
    BuildProbe,
}

pub const REGISTRY: [Capability; 2] = [Capability::CurrentSystem, Capability::BuildProbe];

impl Capability {
    pub fn lookup(name: &str) -> Result<Self> {
        REGISTRY
            .into_iter()
            .find(|c| c.name() == name)
            .context("unknown capability")
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::CurrentSystem => "nixos.current-system",
            Self::BuildProbe => "nix.build-probe",
        }
    }

    pub fn version(self) -> &'static str {
        match self {
            Self::CurrentSystem | Self::BuildProbe => "1",
        }
    }

    pub fn resource(self) -> &'static str {
        match self {
            Self::CurrentSystem => "nixos:current-system",
            Self::BuildProbe => "nix:probe",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::CurrentSystem => "Inspect the running NixOS system store path",
            Self::BuildProbe => "Realise and verify the module's fixed offline probe",
        }
    }
}
