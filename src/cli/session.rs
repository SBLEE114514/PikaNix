use super::{number, positive};
use crate::application::task::Repository;
use anyhow::{Context, Result};
use clap::{ArgMatches, Command};
use std::io::{self, Write};

pub fn command() -> Command {
    let by_id = |name: &'static str| Command::new(name).arg(positive("id"));
    Command::new("session")
        .about("Manage local sessions without changing task authority")
        .subcommand_required(true)
        .subcommand(Command::new("create"))
        .subcommand(Command::new("list"))
        .subcommand(by_id("show"))
        .subcommand(by_id("close"))
        .subcommand(by_id("reopen"))
}

fn status(closed: bool) -> &'static str {
    if closed { "Closed" } else { "Open" }
}

pub fn run(args: &ArgMatches, store: impl Repository) -> Result<()> {
    let mut out = io::stdout().lock();
    match args.subcommand() {
        Some(("create", _)) => {
            let session = store.create_session()?;
            writeln!(out, "{}", session.id).with_context(|| {
                format!(
                    "session {} saved but output failed; check session list",
                    session.id
                )
            })?;
        }
        Some((op @ ("close" | "reopen"), m)) => {
            let session = store.set_closed(number(m, "id"), op == "close")?;
            writeln!(out, "{}", status(session.closed)).with_context(|| {
                format!(
                    "session {} saved but output failed; check session list",
                    session.id
                )
            })?;
        }
        Some(("list", _)) => {
            for session in store.sessions()?.0 {
                writeln!(out, "{}\t{}", session.id, status(session.closed))?;
            }
        }
        Some(("show", m)) => {
            let id = number(m, "id");
            let (sessions, tasks) = store.sessions()?;
            let session = sessions
                .into_iter()
                .find(|s| s.id == id)
                .context("session not found")?;
            let ids = tasks
                .iter()
                .filter(|t| t.context.session == Some(id))
                .map(|t| t.id.to_string())
                .collect::<Vec<_>>();
            writeln!(
                out,
                "ID: {id}\nOwner: {}\nStatus: {}\nTasks: {}",
                session.owner,
                status(session.closed),
                if ids.is_empty() {
                    "none".into()
                } else {
                    ids.join(", ")
                }
            )?;
        }
        _ => unreachable!(),
    }
    Ok(())
}
