use super::string;
use crate::domain::agent::{Agent, BUILTINS, DEFAULT};
use anyhow::Result;
use clap::{Arg, ArgMatches, Command};
use std::io::{self, Write};

pub fn command() -> Command {
    Command::new("agent")
        .about("Inspect built-in planning identities")
        .subcommand_required(true)
        .subcommand(Command::new("list"))
        .subcommand(Command::new("show").arg(Arg::new("agent").required(true)))
}

pub fn run(args: &ArgMatches) -> Result<()> {
    let mut out = io::stdout().lock();
    match args.subcommand() {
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
