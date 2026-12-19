use crate::domain::{
    session::Session,
    task::{Change, Request, Task, TaskContext},
};
use anyhow::{Context, Result};

pub trait Repository {
    // Allocation and insertion must happen under the same lock.
    fn insert(&self, request: Request, context: TaskContext) -> Result<Task>;
    // Load, validate the transition and replace the snapshot under the same lock.
    fn update(&self, id: u64, change: Change) -> Result<Task>;
    fn list(&self) -> Result<Vec<Task>>;
    fn create_session(&self) -> Result<Session>;
    fn set_closed(&self, id: u64, closed: bool) -> Result<Session>;
    // Resolve links from the same snapshot as the session state.
    fn sessions(&self) -> Result<(Vec<Session>, Vec<Task>)>;
}

pub struct Tasks<R>(pub R);
impl<R: Repository> Tasks<R> {
    pub fn create(&self, request: Request, context: TaskContext) -> Result<Task> {
        request.validate()?;
        self.0.insert(request, context)
    }
    pub fn update(&self, id: u64, change: Change) -> Result<Task> {
        self.0.update(id, change)
    }
    pub fn list(&self) -> Result<Vec<Task>> {
        self.0.list()
    }
    pub fn show(&self, id: u64) -> Result<Task> {
        self.list()?
            .into_iter()
            .find(|t| t.id == id)
            .with_context(|| format!("task {id} not found"))
    }
}
