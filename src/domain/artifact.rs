use super::text;
use anyhow::{Result, ensure};

/// Metadata only. The source task is the containing task, and its owner is
/// the sole viewer. A reference is never resolved to a file by this module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    pub id: String,
    pub action: String,
    pub attempt: u64,
    pub version: String,
    pub reference: String,
    pub retain_until: u64,
}

impl Artifact {
    pub fn validate(&self) -> Result<()> {
        text("artifact ID", &self.id)?;
        text("artifact version", &self.version)?;
        text("artifact reference", &self.reference)?;
        ensure!(
            self.retain_until > 0,
            "retain-until must be a positive Unix timestamp"
        );
        Ok(())
    }
}
