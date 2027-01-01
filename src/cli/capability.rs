use super::{field, number, positive, string};
use crate::domain::capability::Capability;
pub(super) use crate::domain::capability::REGISTRY;
use crate::{
    application::execution::{Call, Mode, boot_ms},
    gateway,
    storage::json::Store,
};
use anyhow::{Context, Result};
use clap::{Arg, ArgMatches, Command};
use std::io::{self, Write};

pub(super) fn permission(access: Option<&[Capability]>, cap: Capability) -> &'static str {
    match access {
        None => "unknown",
        Some(caps) if caps.contains(&cap) => "yes",
        Some(_) => "no",
    }
}

pub fn command() -> Command {
    let invoke = |op: &'static str, help: &'static str| {
        Command::new(op)
            .about(help)
            .arg(positive("task"))
            .arg(
                Arg::new("action")
                    .required(true)
                    .help("Stable operation ID, e.g. inspect-1"),
            )
            .arg(Arg::new("name").required(true))
            .arg(field("version").help("Exact capability version"))
            .arg(
                field("handoff")
                    .value_parser(clap::value_parser!(u64))
                    .help("Current handoff sequence from task show"),
            )
    };
    Command::new("capability")
        .subcommand(invoke("run", "Submit one operation to the local executor"))
        .subcommand(invoke(
            "reconcile",
            "Check an unresolved action after handoff without re-running it",
        ))
        .about("Discover local operations and their exact task scopes")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(Command::new("list").about("List name, version, scope and effect"))
        .subcommand(
            Command::new("show")
                .about("Inspect one capability")
                .arg(Arg::new("name").required(true)),
        )
}

pub fn run(args: &ArgMatches) -> Result<()> {
    let mut out = io::stdout().lock();
    match args.subcommand() {
        Some(("list", _)) => {
            for c in REGISTRY {
                writeln!(
                    out,
                    "{}\t{}\t{}\t{}",
                    c.name(),
                    c.version(),
                    c.resource(),
                    c.description()
                )?;
            }
        }
        Some(("show", m)) => {
            let c = Capability::lookup(&string(m, "name"))?;
            writeln!(
                out,
                "Name: {}\nVersion: {}\nScope: {}\nEffect: {}\nData: local-only\nAuthorization: required",
                c.name(),
                c.version(),
                c.resource(),
                c.description()
            )?;
        }
        Some((op @ ("run" | "reconcile"), m)) => {
            let store = Store::local()?;
            let call = Call {
                submitted_ms: boot_ms()?,
                task: number(m, "task"),
                action: string(m, "action"),
                capability: Capability::lookup(&string(m, "name"))?,
                version: string(m, "version"),
                handoff: number(m, "handoff"),
                mode: if op == "run" {
                    Mode::Run
                } else {
                    Mode::Reconcile
                },
            };
            let reply = gateway::submit(&store, &call)?;
            writeln!(
                out,
                "{}\t{}\t{}\nResult: {}",
                call.task,
                call.action,
                reply.status,
                super::report::result(&reply)
            )
            .with_context(|| {
                format!(
                    "result saved; inspect pikanix action show {} {}",
                    call.task, call.action
                )
            })?;
        }
        _ => unreachable!(),
    }
    Ok(())
}
