pub mod action;
pub(crate) mod activation;
pub mod agent;
pub mod artifact;
pub mod capability;
pub(crate) mod evidence;
pub mod policy;
pub mod session;
pub mod task;

pub(crate) fn text(key: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !value.trim().is_empty() && !value.chars().any(char::is_control),
        "{key} must be nonblank text without control characters"
    );
    Ok(())
}
