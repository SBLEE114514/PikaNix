mod action;
mod artifact;
mod task;
use crate::{application::task::Tasks, storage::json::Store};
use anyhow::Context;
use clap::{Arg, ArgMatches, Command, value_parser};
use std::io::{self, Write};

fn positive(key: &'static str) -> Arg {
    Arg::new(key)
        .required(true)
        .value_parser(value_parser!(u64).range(1..))
}

fn field(key: &'static str) -> Arg {
    Arg::new(key).long(key).required(true)
}

fn number(args: &ArgMatches, key: &str) -> u64 {
    *args.get_one::<u64>(key).expect("required numeric argument")
}
fn string(args: &ArgMatches, key: &str) -> String {
    args.get_one::<String>(key)
        .expect("required string argument")
        .clone()
}

pub fn run() -> anyhow::Result<()> {
    let args = Command::new("pikanix")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Record local tasks and owner-reported progress. No commands are executed.")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(task::command())
        .subcommand(action::command())
        .subcommand(artifact::command())
        .get_matches();
    let tasks = Tasks(Store::local()?);
    match args.subcommand() {
        Some(("task", args)) => task::run(args, tasks),
        Some(("action", args)) => action::run(args, tasks),
        Some(("artifact", args)) => artifact::run(args, tasks),
        _ => unreachable!(),
    }
}

// A broken pipe must not make an already committed operation look uncommitted.
fn saved(id: u64, message: impl std::fmt::Display) -> anyhow::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{message}")
        .and_then(|_| out.flush())
        .with_context(|| {
            format!(
                "task {id} saved but output failed; check pikanix task show {id} before retrying"
            )
        })
}
