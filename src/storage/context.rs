//! Version the session collection separately, but publish it in the same
//! atomic snapshot as task links. No second index or conversation log.
use crate::domain::{agent::Agent, session::Session, task::TaskContext};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

const SESSION_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Sessions {
    version: u32,
    records: Vec<SessionRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionRecord {
    id: u64,
    owner: u32,
    closed: bool,
}

impl Sessions {
    pub fn encode(sessions: &[Session]) -> Self {
        Self {
            version: SESSION_VERSION,
            records: sessions
                .iter()
                .map(|s| SessionRecord {
                    id: s.id,
                    owner: s.owner,
                    closed: s.closed,
                })
                .collect(),
        }
    }

    pub fn decode(self, owner: u32) -> Result<Vec<Session>> {
        ensure!(
            self.version == SESSION_VERSION,
            "unsupported session version"
        );
        self.records
            .into_iter()
            .enumerate()
            .map(|(i, r)| {
                ensure!(
                    r.owner == owner && r.id == i as u64 + 1,
                    "invalid session owner or ID"
                );
                Ok(Session {
                    id: r.id,
                    owner,
                    closed: r.closed,
                })
            })
            .collect()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ContextRecord {
    agent: Option<String>,
    session: Option<u64>,
}

impl From<TaskContext> for ContextRecord {
    fn from(c: TaskContext) -> Self {
        Self {
            agent: c.agent.map(|a| a.id().to_owned()),
            session: c.session,
        }
    }
}

impl ContextRecord {
    pub fn decode(self, session_count: usize) -> Result<TaskContext> {
        if let Some(id) = self.session {
            ensure!((1..=session_count as u64).contains(&id), "unknown session");
        }
        Ok(TaskContext {
            agent: self.agent.as_deref().map(Agent::lookup).transpose()?,
            session: self.session,
        })
    }
}
