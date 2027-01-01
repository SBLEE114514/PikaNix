mod action;
mod activation;
mod agent;
mod artifact;
mod capability;
mod env;
mod plan;
mod policy;
mod proposal;
mod report;
mod session;
mod status;
mod task;
mod workflow;
use crate::{application::task::Tasks, storage::json::Store};
use anyhow::Context;
use clap::{Arg, ArgMatches, Command, value_parser};
pub use proposal::ProposalRejected;
use std::io::{self, Write};

// Wrap descriptive text only. Commands keep their original bytes for copying.
pub(super) fn prose(out: &mut impl Write, mut text: &str) -> io::Result<()> {
    const WIDTH: usize = 80;
    let mut prefix = "";
    while prefix.len() + text.len() > WIDTH {
        // A UTF-8 byte budget also fits wide glyphs, without slicing a character.
        let mut end = WIDTH - prefix.len();
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        if let Some(space) = text[..end].rfind(' ').filter(|&i| i >= WIDTH / 3) {
            end = space;
        }
        writeln!(out, "{prefix}{}", &text[..end])?;
        prefix = "  | ";
        text = text[end..].strip_prefix(' ').unwrap_or(&text[end..]);
    }
    writeln!(out, "{prefix}{text}")
}

fn read_only() -> Arg {
    Arg::new("read-only")
        .long("read-only")
        .action(clap::ArgAction::SetTrue)
        .help("Require an exact read-only capability scope, including with standing rules")
}

fn request_details(out: &mut impl Write, t: &crate::domain::task::Task) -> io::Result<()> {
    let request = &t.request;
    let limit = if crate::domain::capability::Capability::read_only_scope(&request.scope) {
        "read-only"
    } else {
        "exact resource"
    };
    writeln!(
        out,
        "Goal: {}\nConstraints (for review, free text is not enforced): {}\nAcceptance: {}\nEnforced scope: {limit} ({})",
        request.goal,
        request.constraints.join(" / "),
        request.acceptance,
        request.scope
    )
}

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
        .about("Record tasks and request policy-controlled NixOS capabilities.")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("executor")
                .about("Local policy enforcement")
                .subcommand_required(true)
                .subcommand(
                    Command::new("serve")
                        .about("Run the foreground executor using the installed NixOS policy"),
                ),
        )
        .subcommand(plan::workbench::command())
        .subcommand(status::command())
        .subcommand(agent::command())
        .subcommand(activation::command())
        .subcommand(session::command())
        .subcommand(capability::command())
        .subcommand(env::command())
        .subcommand(plan::command())
        .subcommand(workflow::command())
        .subcommand(proposal::command())
        .subcommand(policy::command())
        .subcommand(task::command())
        .subcommand(action::command())
        .subcommand(artifact::command())
        .try_get_matches()
        .unwrap_or_else(|error| {
            // No ArgMatches exist on a syntax error. Clap would echo excess --only values.
            let mut args = std::env::args_os().skip(1);
            if error.use_stderr()
                && args.by_ref().take(2).eq(["proposal", "review"])
                && args.any(|arg| arg == "--json" || arg.as_encoded_bytes().starts_with(b"--json="))
            {
                clap::Error::raw(
                    error.kind(),
                    "invalid arguments for proposal review --json\n",
                )
                .exit();
            }
            error.exit()
        });
    if let Some(args) = args.subcommand_matches("tui") {
        return plan::workbench::run(&mut io::stdout().lock(), args);
    }
    if let Some(args) = args.subcommand_matches("status") {
        return status::run(&mut io::stdout().lock(), args);
    }
    if let Some(args) = args.subcommand_matches("activation") {
        return activation::run(args);
    }
    if let Some(args) = args.subcommand_matches("env") {
        return env::run(args);
    }
    if let Some(args) = args.subcommand_matches("agent") {
        return agent::run(args);
    }
    if let Some(args) = args.subcommand_matches("session") {
        return session::run(args, Store::local()?);
    }
    if let Some(args) = args.subcommand_matches("proposal") {
        return proposal::run(args);
    }
    if let Some(args) = args.subcommand_matches("workflow") {
        return workflow::run(args, Store::local()?);
    }
    if let Some(args) = args.subcommand_matches("plan") {
        return plan::run(args);
    }
    if let Some(args) = args.subcommand_matches("policy") {
        return policy::run(args, Store::local()?);
    }
    if let Some(args) = args.subcommand_matches("capability") {
        return capability::run(args);
    }
    if args.subcommand_matches("executor").is_some() {
        return crate::gateway::serve(&Store::local()?, &crate::nixos::NixOS);
    }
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
