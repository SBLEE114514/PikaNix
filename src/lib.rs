mod domain;
mod application {
    pub(crate) mod compare;
    pub(crate) mod execution;
    pub(crate) mod plan;
    pub mod task;
    pub(crate) mod workflow;
}
mod storage {
    mod context;
    mod evidence;
    pub mod json;
    mod policy;
    mod progress;
}
pub mod cli;
mod gateway;
mod nixos;
