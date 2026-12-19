use crate::domain::task::{Request, Task};
use anyhow::{Context, Result};

pub trait Repository {
    // Allocation and insertion must happen under the same lock.
    fn insert(&self, request: Request) -> Result<Task>;
    fn list(&self) -> Result<Vec<Task>>;
}

pub struct Tasks<R>(pub R);
impl<R: Repository> Tasks<R> {
    pub fn create(&self, request: Request) -> Result<Task> {
        request.validate()?;
        self.0.insert(request)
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
