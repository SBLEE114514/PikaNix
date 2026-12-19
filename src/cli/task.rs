use super::{field, number, positive, string};
use crate::{
    application::task::{Repository, Tasks},
    domain::task::{Change, Closure, Request, Status},
};
use anyhow::Result;
use clap::{Arg, ArgAction, ArgMatches, Command};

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
            println!("{}", task.id);
        }
        Some(("list", _)) => {
            for t in tasks.list()? {
                println!("{}\t{:?}\t{}", t.id, t.status(), t.request.goal);
            }
        }
        Some(("show", m)) => {
            let t = tasks.show(number(m, "id"))?;
            let r = &t.request;
            println!(
                "ID: {}\nOwner: {}\nStatus: {:?}\nGoal: {}\nScope: {}",
                t.id,
                t.owner,
                t.status(),
                r.goal,
                r.scope
            );
            for c in &r.constraints {
                println!("Constraint: {c}");
            }
            println!(
                "Acceptance: {}\nParent: {}\nExecutor: {}\nHandoff: {}\nPermissions: none",
                r.acceptance,
                t.parent.map_or_else(|| "none".into(), |id| id.to_string()),
                t.executor.as_deref().unwrap_or("none"),
                t.handoff
            );
            if !t.actions.is_empty() {
                println!("Progress source: local owner");
                for action in &t.actions {
                    println!(
                        "Action: {}  Attempt {}  {:?}",
                        action.intent.id,
                        action.attempts.len(),
                        action.latest()
                    );
                }
                for artifact in &t.artifacts {
                    println!(
                        "Artifact: {}  Action: {}  Attempt {}",
                        artifact.id, artifact.action, artifact.attempt
                    );
                }
            }
            match t.status() {
                Status::InProgress => println!(
                    "Next: check the original job before repeating anything. Use action receipt to record its outcome or unknown."
                ),
                Status::NeedsReview => println!(
                    "Next: check the original job and use action verify to record the result."
                ),
                Status::Retryable => println!(
                    "Next: use action retry with --after to record another attempt if needed."
                ),
                Status::ReadyForAcceptance => println!(
                    "Next: review the acceptance criteria before task complete, or record another action."
                ),
                Status::Failed => println!(
                    "Next: inspect action show for any effects before cancelling. Automatic retry is disabled."
                ),
                Status::Cancelled => {
                    println!("Closed. Cancellation does not undo external effects.")
                }
                Status::Created | Status::Completed => {}
            }
            if let Some(Closure::Completed(note)) = t.closure {
                println!("Acceptance evidence: {note}");
            }
        }
        Some((op @ ("complete" | "cancel"), m)) => {
            let end = if op == "cancel" {
                Closure::Cancelled
            } else {
                Closure::Completed(string(m, "evidence"))
            };
            let t = tasks.update(number(m, "id"), Change::Close(end))?;
            println!("{:?}", t.status());
        }
        _ => unreachable!(),
    }
    Ok(())
}
