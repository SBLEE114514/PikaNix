mod domain;
mod application {
    pub(crate) mod activation;
    pub(crate) mod compare;
    pub(crate) mod environment;
    pub(crate) mod execution;
    pub(crate) mod plan;
    pub mod task;
    pub(crate) mod workflow;
}
mod storage {
    pub(crate) mod activation;
    mod context;
    mod evidence;
    #[cfg(test)]
    mod interruption;
    pub mod json;
    mod policy;
    mod progress;
}
pub mod cli;
mod gateway;
mod nixos;
