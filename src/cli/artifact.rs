use super::{field, number, positive, saved, string};
use crate::{
    application::task::{Repository, Tasks},
    domain::{artifact::Artifact, task::Change},
};
use anyhow::Result;
use clap::{Arg, ArgMatches, Command};
use std::io::{self, Write};

fn sub(name: &'static str, help: &'static str) -> Command {
    Command::new(name).about(help).arg(positive("task")).arg(
        Arg::new("artifact")
            .required(true)
            .help("Stable artifact ID within this task"),
    )
}

pub fn command() -> Command {
    Command::new("artifact")
        .about("Record private metadata without opening or transferring files")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            sub("add", "Link an artifact to one attempt")
                .arg(field("action"))
                .arg(positive("attempt").long("attempt"))
                .arg(field("version"))
                .arg(field("reference").help("Opaque local reference"))
                .arg(
                    positive("retain-until")
                        .long("retain-until")
                        .help("Retention metadata in Unix seconds; no automatic deletion"),
                ),
        )
        .subcommand(sub("show", "Inspect provenance and retention metadata"))
}

pub fn run(args: &ArgMatches, tasks: Tasks<impl Repository>) -> Result<()> {
    let (op, m) = args.subcommand().unwrap();
    let task = number(m, "task");
    let id = string(m, "artifact");
    match op {
        "add" => {
            let artifact = Artifact {
                id: id.clone(),
                action: string(m, "action"),
                attempt: number(m, "attempt"),
                version: string(m, "version"),
                reference: string(m, "reference"),
                retain_until: number(m, "retain-until"),
            };
            tasks.update(task, Change::Attach(artifact))?;
            saved(task, id)?;
        }
        "show" => {
            let t = tasks.show(task)?;
            let a = t.artifact(&id)?;
            let mut out = io::stdout().lock();
            writeln!(
                out,
                "Task: {task}\nArtifact: {id}\nAction: {}\nAttempt: {}\nVersion: {}\nReference: {}\nVisibility: OwnerOnly\nRetain until (Unix seconds): {}",
                a.action, a.attempt, a.version, a.reference, a.retain_until
            )?;
            let action = t.action(&a.action)?;
            if a.id == format!("result.{}", action.intent.id)
                && let Some(facts) = action.execution.as_ref().and_then(|e| e.facts.as_ref())
            {
                writeln!(
                    out,
                    "Result: {}",
                    super::report::detail(&action.intent.baseline, facts)
                )?;
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}
