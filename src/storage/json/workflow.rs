//! Per-user workflow definitions. Task snapshots and executor grants are
//! never part of this file. Missing capabilities remain readable on downgrade.
use super::Store;
use crate::{
    application::workflow::{Dependency, Workflow},
    domain::{
        capability::Capability,
        task::{Task, TaskContext},
    },
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs::File};

const FILE: &str = "workflows.json";
const SCHEMA: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema: u32,
    owner: u32,
    workflows: Vec<WorkflowRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkflowRecord {
    id: String,
    steps: Vec<StoredStep>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredStep {
    capability: String,
    version: String,
    resource: String,
}

impl From<WorkflowRecord> for Workflow {
    fn from(record: WorkflowRecord) -> Self {
        Self {
            id: record.id,
            steps: record
                .steps
                .into_iter()
                .map(|s| Dependency {
                    capability: s.capability,
                    version: s.version,
                    resource: s.resource,
                })
                .collect(),
        }
    }
}

impl From<Workflow> for WorkflowRecord {
    fn from(workflow: Workflow) -> Self {
        Self {
            id: workflow.id,
            steps: workflow
                .steps
                .into_iter()
                .map(|s| StoredStep {
                    capability: s.capability,
                    version: s.version,
                    resource: s.resource,
                })
                .collect(),
        }
    }
}

impl Store {
    fn catalog(&self, dir: &File) -> Result<(Vec<Workflow>, Option<Vec<u8>>)> {
        let Some(bytes) = self.read_private(dir, FILE)? else {
            return Ok((vec![], None));
        };
        let catalog: Catalog = serde_json::from_slice(&bytes).context("invalid workflows.json")?;
        ensure!(
            catalog.schema == SCHEMA && catalog.owner == self.owner,
            "unsupported workflow schema or owner"
        );
        ensure!(
            serde_json::from_slice::<serde_json::Value>(&bytes)? == serde_json::to_value(&catalog)?,
            "invalid workflow record shape"
        );
        let records: Vec<Workflow> = catalog.workflows.into_iter().map(Workflow::from).collect();
        let mut ids = HashSet::new();
        for w in &records {
            w.validate()?;
            ensure!(ids.insert(&w.id), "duplicate workflow revision");
        }
        Ok((records, Some(bytes)))
    }

    pub(crate) fn workflows(&self) -> Result<Vec<Workflow>> {
        let Some(dir) = self.shared_directory()? else {
            return Ok(vec![]);
        };
        Ok(self.catalog(&dir)?.0)
    }

    pub(crate) fn register_workflow(&self, record: Workflow) -> Result<()> {
        self.register_at(&self.lock()?, record)
    }

    pub(crate) fn register_from_check(&self, id: String, group: u64) -> Result<()> {
        const UNKNOWN: &str = "unknown check; inspect pikanix plan history";
        let dir = self.lock_existing()?.context(UNKNOWN)?;
        let state = self.load(&dir)?;
        let selected = state
            .checks
            .iter()
            .find(|g| g.id == group)
            .context(UNKNOWN)?;
        ensure!(
            selected.tracking.is_none(),
            "use an ordinary check; tracked changes must retain their baseline and boot"
        );
        let caps = selected.steps.iter().map(|step| step.1).collect::<Vec<_>>();
        self.register_at(&dir, Workflow::new(id, &caps)?)
    }

    fn register_at(&self, dir: &File, record: Workflow) -> Result<()> {
        record.validate()?;
        let (mut catalog, original) = self.catalog(dir)?;
        if let Some(old) = catalog.iter().find(|w| w.id == record.id) {
            ensure!(
                old == &record,
                "workflow revision already exists; choose a new revision"
            );
            return Ok(());
        }
        catalog.push(record);
        let catalog = Catalog {
            schema: SCHEMA,
            owner: self.owner,
            workflows: catalog.into_iter().map(WorkflowRecord::from).collect(),
        };
        self.replace(
            dir,
            &serde_json::to_vec_pretty(&catalog)?,
            original.as_deref(),
            FILE,
        )
    }

    pub(super) fn workflow_at(&self, dir: &File, id: &str) -> Result<Workflow> {
        self.catalog(dir)?
            .0
            .into_iter()
            .find(|w| w.id == id)
            .context("workflow revision not found")
    }

    // Read the exact revision, resolve all pins and allocate its tasks
    // under one directory lock. No task can be saved for a partial match.
    pub(crate) fn start_workflow(
        &self,
        id: &str,
        context: TaskContext,
    ) -> Result<(Vec<Task>, Vec<Capability>)> {
        let dir = self
            .lock_existing()?
            .context("workflow revision not found")?;
        let workflow = self.workflow_at(&dir, id)?;
        let (caps, requests) = workflow.expand()?;
        let tasks = self.insert_locked(&dir, requests, context)?;
        Ok((tasks, caps))
    }
}
