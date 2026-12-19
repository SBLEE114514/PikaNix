mod domain;
mod application {
    pub(crate) mod execution;
    pub mod task;
}
mod storage {
    pub mod json;
    mod progress;
}
pub mod cli;
mod gateway;
mod nixos;
