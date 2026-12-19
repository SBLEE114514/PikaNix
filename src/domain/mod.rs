pub mod action;
pub mod artifact;
pub mod capability;
pub mod task;

fn text(key: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !value.trim().is_empty() && !value.chars().any(char::is_control),
        "{key} must be nonblank text without control characters"
    );
    Ok(())
}
