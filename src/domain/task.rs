use anyhow::{Result, ensure};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub goal: String,
    pub scope: String,
    pub constraints: Vec<String>,
    pub acceptance: String,
}

impl Request {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.constraints.is_empty(),
            "at least one constraint is required"
        );
        for (key, value) in [
            ("goal", &self.goal),
            ("scope", &self.scope),
            ("acceptance", &self.acceptance),
        ]
        .into_iter()
        .chain(self.constraints.iter().map(|c| ("constraint", c)))
        {
            ensure!(
                !value.trim().is_empty() && !value.chars().any(char::is_control),
                "{key} must be nonblank text without control characters"
            );
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    Created,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Task {
    pub id: u64,
    pub owner: u32,
    pub request: Request,
    pub status: Status,
    pub parent: Option<u64>,
    pub executor: Option<String>,
    pub handoff: u64,
}

impl Task {
    pub fn create(id: u64, owner: u32, request: Request) -> Result<Self> {
        ensure!(id > 0, "invalid task ID");
        request.validate()?;
        Ok(Self {
            id,
            owner,
            request,
            status: Status::Created,
            parent: None,
            executor: None,
            handoff: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_stored_requests() {
        let mut req = Request {
            goal: "build".into(),
            scope: ".".into(),
            constraints: vec![],
            acceptance: "success".into(),
        };
        assert!(req.validate().is_err());
        req.constraints.push("local only".into());
        assert!(Task::create(0, 42, req.clone()).is_err());
        req.goal.push('\n');
        assert!(req.validate().is_err());
    }
}
