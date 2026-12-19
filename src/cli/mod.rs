mod task;
use crate::{application::task::Tasks, storage::json::Store};
use clap::Command;

pub fn run() -> anyhow::Result<()> {
    let args = Command::new("pikanix")
        .version(env!("CARGO_PKG_VERSION"))
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(task::command())
        .get_matches();
    task::run(
        args.subcommand_matches("task").unwrap(),
        Tasks(Store::local()?),
    )
}
