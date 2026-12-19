//! Stable planning identities. Neither an executor ID nor a model selection.
use anyhow::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Pika,
    #[cfg(test)]
    StandIn,
}

pub const DEFAULT: Agent = Agent::Pika;
pub const BUILTINS: &[Agent] = &[DEFAULT];

impl Agent {
    pub fn id(self) -> &'static str {
        match self {
            Self::Pika => "pika",
            #[cfg(test)]
            Self::StandIn => "stand-in",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pika => "Pika Agent",
            #[cfg(test)]
            Self::StandIn => "Test agent",
        }
    }

    pub fn lookup(id: &str) -> Result<Self> {
        #[cfg(test)]
        if id == Self::StandIn.id() {
            return Ok(Self::StandIn);
        }
        BUILTINS
            .iter()
            .copied()
            .find(|a| a.id() == id)
            .ok_or_else(|| anyhow::anyhow!("unknown agent"))
    }
}
