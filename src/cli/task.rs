use super::{field, number, positive, saved, string};
use crate::{
    application::task::{Repository, Tasks},
    domain::task::{Change, Closure, Request, Status},
};
use anyhow::Result;
use clap::{Arg, ArgAction, ArgMatches, Command};
use std::io::{self, Write};

pub fn command() -> Command {
    Command::new("task")
        .about("Record and inspect local tasks without executing them")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("create")
                .about("Save a task and print its ID")
                .arg(Arg::new("goal").long("goal").required(true))
                .arg(Arg::new("scope").long("scope").required(true))
                .arg(
                    Arg::new("constraint")
                        .long("constraint")
                        .required(true)
                        .action(ArgAction::Append),
                )
                .arg(Arg::new("acceptance").long("acceptance").required(true)),
        )
        .subcommand(Command::new("list").about("List IDs, states and goals"))
        .subcommand(
            Command::new("show")
                .about("Inspect a task")
                .arg(positive("id")),
        )
        .subcommand(
            Command::new("complete")
                .about("Record acceptance after all actions are verified")
                .arg(positive("id"))
                .arg(field("through").help("Last action ID reviewed for acceptance"))
                .arg(field("evidence")),
        )
        .subcommand(
            Command::new("cancel")
                .about("Close the record without undoing external effects")
                .arg(positive("id")),
        )
}
pub fn run(args: &ArgMatches, tasks: Tasks<impl Repository>) -> Result<()> {
    match args.subcommand() {
        Some(("create", m)) => {
            let task = tasks.create(Request {
                goal: string(m, "goal"),
                scope: string(m, "scope"),
                constraints: m
                    .get_many::<String>("constraint")
                    .unwrap()
                    .cloned()
                    .collect(),
                acceptance: string(m, "acceptance"),
            })?;
            saved(task.id, task.id)?;
        }
        Some(("list", _)) => {
            let mut out = io::stdout().lock();
            for t in tasks.list()? {
                writeln!(out, "{}\t{:?}\t{}", t.id, t.status(), t.request.goal)?;
            }
        }
        Some(("show", m)) => {
            let t = tasks.show(number(m, "id"))?;
            let mut out = io::stdout().lock();
            let r = &t.request;
            writeln!(
                out,
                "ID: {}\nOwner: {}\nStatus: {:?}\nGoal: {}\nScope: {}",
                t.id,
                t.owner,
                t.status(),
                r.goal,
                r.scope
            )?;
            for c in &r.constraints {
                writeln!(out, "Constraint: {c}")?;
            }
            writeln!(
                out,
                "Acceptance: {}\nParent: {}\nExecutor: {}\nHandoff: {}\nPermissions: none",
                r.acceptance,
                t.parent.map_or_else(|| "none".into(), |id| id.to_string()),
                t.executor.as_deref().unwrap_or("none"),
                t.handoff
            )?;
            if !t.actions.is_empty() {
                writeln!(out, "Progress source: local owner")?;
                for action in &t.actions {
                    writeln!(
                        out,
                        "Action: {}  Attempt {}  {:?}",
                        action.intent.id,
                        action.attempts.len(),
                        action.latest()
                    )?;
                }
                for artifact in &t.artifacts {
                    writeln!(
                        out,
                        "Artifact: {}  Action: {}  Attempt {}",
                        artifact.id, artifact.action, artifact.attempt
                    )?;
                }
            }
            match t.status() {
                Status::InProgress => writeln!(
                    out,
                    "Next: check the original job before repeating anything. Use action receipt to record its outcome or unknown."
                )?,
                Status::NeedsReview => writeln!(
                    out,
                    "Next: check the original job and use action verify to record the result."
                )?,
                Status::Retryable => writeln!(
                    out,
                    "Next: use action retry with --after to record another attempt if needed."
                )?,
                Status::ReadyForAcceptance => writeln!(
                    out,
                    "Next: review the acceptance criteria before task complete, or record another action."
                )?,
                Status::Failed => writeln!(
                    out,
                    "Next: inspect action show for any effects before cancelling. Automatic retry is disabled."
                )?,
                Status::Cancelled => {
                    writeln!(out, "Closed. Cancellation does not undo external effects.")?
                }
                Status::Created | Status::Completed => {}
            }
            if let Some(Closure::Completed(note)) = t.closure {
                writeln!(out, "Acceptance evidence: {note}")?;
            }
        }
        Some((op @ ("complete" | "cancel"), m)) => {
            let change = if op == "cancel" {
                Change::Cancel
            } else {
                Change::Complete {
                    through: string(m, "through"),
                    evidence: string(m, "evidence"),
                }
            };
            let t = tasks.update(number(m, "id"), change)?;
            saved(t.id, format_args!("{:?}", t.status()))?;
        }
        _ => unreachable!(),
    }
    Ok(())
}
