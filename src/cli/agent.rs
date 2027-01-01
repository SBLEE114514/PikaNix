use super::string;
use crate::domain::agent::{Agent, BUILTINS, DEFAULT};
use anyhow::Result;
use clap::{Arg, ArgMatches, Command};
use std::io::{self, Write};

pub fn command() -> Command {
    let local_model = Arg::new("local-model")
        .long("local-model")
        .value_name("GGUF")
        .value_parser(clap::value_parser!(std::path::PathBuf));
    Command::new("agent")
        .about("Inspect planning identities and propose local steps")
        .subcommand_required(true)
        .subcommand(Command::new("list"))
        .subcommand(
            Command::new("ask")
                .about("Interpret stdin with a local model. To preview checks without a model, use pikanix plan check --preview")
                .arg(
                    local_model
                        .clone()
                        .help("Suggest read-only operations using a local GGUF"),
                ),
        )
        .subcommand(
            Command::new("plan")
                .about("Resolve exact read-only scopes assigned to Pika, optionally order with a model (JSON)")
                .arg(
                    local_model.help(
                        "Order 2 to 16 tasks with a local GGUF and one instruction from stdin",
                    ),
                )
                .arg(super::positive("task").num_args(1..=super::plan::MAX_TASKS)),
        )
        .subcommand(Command::new("show").arg(Arg::new("agent").required(true)))
}

pub fn run(args: &ArgMatches) -> Result<()> {
    let mut out = io::stdout().lock();
    match args.subcommand() {
        Some(("ask", m)) => super::plan::ask(&mut out, m)?,
        Some(("plan", m)) => super::plan::agent_plan(&mut out, m)?,
        Some(("list", _)) => {
            for agent in BUILTINS {
                writeln!(
                    out,
                    "{}\t{}\t{}",
                    agent.id(),
                    agent.name(),
                    if *agent == DEFAULT {
                        "default"
                    } else {
                        "available"
                    }
                )?;
            }
        }
        Some(("show", m)) => {
            let agent = Agent::lookup(&string(m, "agent"))?;
            writeln!(
                out,
                "ID: {}\nName: {}\nDefault: {}\nBackend: none\nPermissions: none",
                agent.id(),
                agent.name(),
                agent == DEFAULT
            )?;
        }
        _ => unreachable!(),
    }
    Ok(())
}
