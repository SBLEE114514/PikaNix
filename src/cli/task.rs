use super::{field, number, positive, saved, string};
use crate::{
    application::{
        plan::{self, Next},
        task::Tasks,
    },
    domain::{
        action::Action,
        agent::Agent,
        capability::Capability,
        task::{Change, Closure, Control, Request, Status, Task, TaskContext},
    },
    storage::json::Store,
};
use anyhow::Result;
use clap::{Arg, ArgAction, ArgMatches, Command};
use std::io::{self, Write};

fn agent(m: &ArgMatches, key: &str) -> Result<Option<Agent>> {
    m.get_one::<String>(key)
        .map(|id| Agent::lookup(id))
        .transpose()
}

pub fn command() -> Command {
    let control = |name: &'static str, help: &'static str| {
        Command::new(name).about(help).arg(positive("id")).arg(
            field("after")
                .value_parser(clap::value_parser!(u64))
                .help("Current handoff sequence from task show"),
        )
    };
    Command::new("task")
        .subcommand(control(
            "revoke",
            "Pause work and invalidate the current executor",
        ))
        .subcommand(control(
            "resume",
            "Reopen a paused task without restoring permissions",
        ))
        .subcommand(
            control(
                "handoff",
                "Fence the previous executor and return planning to the owner unless --to is set",
            )
            .arg(Arg::new("to").long("to").value_name("AGENT")),
        )
        .about("Record and inspect local tasks without executing them")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("create")
                .about("Save a task and print its ID")
                .arg(
                    Arg::new("agent")
                        .long("agent")
                        .help("Assign planning only, without granting authority"),
                )
                .arg(
                    positive("session")
                        .required(false)
                        .long("session")
                        .help("Link to an open session"),
                )
                .arg(super::read_only())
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

fn already_checked(action: &Action) -> bool {
    action
        .execution
        .as_ref()
        .is_some_and(|e| e.checked.is_some())
}

fn explain(id: u64, cap: Capability) -> String {
    format!(
        "pikanix policy explain {id} {} --version {}",
        cap.name(),
        cap.version()
    )
}

pub(super) fn next_command(t: &Task) -> Result<String> {
    let id = t.id;
    let inspect = || format!("pikanix task show {id}");
    Ok(match plan::next(t) {
        Next::Run
            if t.context.agent.is_none()
                && t.request.scope == Capability::ProgramOrigin.resource() =>
        {
            explain(id, Capability::ProgramOrigin)
        }
        Next::Run if t.context.agent.is_none() => plan::resolve_scope(t)
            .map(|cap| explain(id, cap))
            .unwrap_or_else(|_| inspect()),
        Next::Inspect(action) | Next::Review(action) => {
            format!("pikanix action show {id} {action}")
        }
        Next::Reconcile(name) => {
            let action = t.action(name)?;
            if already_checked(action) {
                format!("pikanix action show {id} {name}")
            } else {
                explain(id, Capability::lookup(&action.intent.capability)?)
            }
        }
        Next::Stopped if t.paused => format!("pikanix task resume {id} --after {}", t.handoff),
        // Manual identifiers are free text, unsuitable for shell commands.
        Next::Run | Next::Manual | Next::Stopped => inspect(),
    })
}

fn show_next(out: &mut impl Write, t: &Task) -> Result<()> {
    writeln!(out, "Next command: {}", next_command(t)?)?;
    Ok(())
}

pub(super) fn review_hint(out: &mut impl Write, t: &Task) -> Result<()> {
    show_next(out, t)?;
    let action = t.actions.last().expect("review requires an action");
    if action.execution.is_none() {
        writeln!(
            out,
            "Next: check the original job and use action verify to record the result."
        )?;
    } else if already_checked(action) {
        if matches!(
            Capability::lookup(&action.intent.capability)?,
            Capability::Trial(_)
        ) {
            writeln!(
                out,
                "Next: trial outcome unknown. Do not replay.\nInspect action show {} {}.",
                t.id, action.intent.id
            )?;
        } else {
            writeln!(
                out,
                "Next: restart outcome unknown. Do not replay.\nInspect action show {} {} and service state.\nCancel the record if it cannot be resolved.",
                t.id, action.intent.id
            )?;
        }
    } else if t.executor.is_some() {
        writeln!(
            out,
            "Next: inspect the original job.\nIf the executor is gone, fence it before reconciliation with\npikanix task handoff {} --after {}{}",
            t.id,
            t.handoff,
            t.context
                .agent
                .map(|a| format!(" --to {}", a.id()))
                .unwrap_or_default()
        )?;
    } else {
        let intent = &action.intent;
        writeln!(
            out,
            "Next: review current permission and any required approval."
        )?;
        writeln!(
            out,
            "If authorized, inspect without replay using\npikanix capability reconcile {} {} {} --version {} --handoff {}",
            t.id, intent.id, intent.capability, intent.capability_version, t.handoff
        )?;
    }
    Ok(())
}

pub fn run(args: &ArgMatches, tasks: Tasks<Store>) -> Result<()> {
    match args.subcommand() {
        Some(("create", m)) => {
            let scope = string(m, "scope");
            anyhow::ensure!(
                !m.get_flag("read-only")
                    || crate::domain::capability::Capability::read_only_scope(&scope),
                "expected an exact read-only scope"
            );
            let task = tasks.create(
                Request {
                    goal: string(m, "goal"),
                    scope,
                    constraints: m
                        .get_many::<String>("constraint")
                        .unwrap()
                        .cloned()
                        .collect(),
                    acceptance: string(m, "acceptance"),
                },
                TaskContext {
                    agent: agent(m, "agent")?,
                    session: m.get_one::<u64>("session").copied(),
                },
            )?;
            saved(task.id, task.id)?;
        }
        Some(("list", _)) => {
            let mut out = io::stdout().lock();
            for t in tasks.list()? {
                writeln!(out, "{}\t{:?}\t{}", t.id, t.status(), t.request.goal)?;
            }
        }
        Some(("show", m)) => {
            let (t, declaration) = tasks.0.task_details(number(m, "id"))?;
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
            writeln!(
                out,
                "Agent: {}\nSession: {}",
                t.context.agent.map_or("none", Agent::id),
                t.context
                    .session
                    .map_or_else(|| "none".into(), |id| id.to_string())
            )?;
            for c in &r.constraints {
                writeln!(out, "Constraint: {c}")?;
            }
            writeln!(
                out,
                "Acceptance: {}\nParent: {}\nExecutor: {}\nHandoff: {}",
                r.acceptance,
                t.parent.map_or_else(|| "none".into(), |id| id.to_string()),
                t.executor.as_deref().unwrap_or("none"),
                t.handoff
            )?;
            if let Some(a) = &t.authority.approval {
                writeln!(
                    out,
                    "Permissions: approval recorded for {}@{} (check policy explain)",
                    a.capability.name(),
                    a.capability.version()
                )?;
            } else {
                writeln!(out, "Permissions: none")?;
            }
            if !t.actions.is_empty() {
                for action in &t.actions {
                    writeln!(
                        out,
                        "Action: {}  Attempt {}  {:?}  Progress source: {}",
                        action.intent.id,
                        action.attempts.len(),
                        action.latest(),
                        action.source().replace('-', " ")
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
            if let Some(d) = &declaration {
                writeln!(
                    out,
                    "Declaration: {}/{}   Trial task: {}\nInspect in that directory: pikanix env reconcile {}",
                    d.directory,
                    d.name(),
                    d.source.task,
                    t.id
                )?;
            }
            if t.status() != Status::NeedsReview {
                show_next(&mut out, &t)?;
            }
            match t.status() {
                Status::InProgress if declaration.is_some() => writeln!(
                    out,
                    "Original write unknown. Do not replay or infer success from the file."
                )?,
                Status::ReadyForAcceptance if declaration.is_some() => writeln!(
                    out,
                    "Review the declaration before accepting. Installation and activation are separate."
                )?,
                Status::InProgress => writeln!(
                    out,
                    "Next: check the original job before repeating anything. Use action receipt to record its outcome or unknown."
                )?,
                Status::NeedsReview => review_hint(&mut out, &t)?,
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
                Status::Paused => writeln!(
                    out,
                    "Paused. Resume requires the current handoff sequence and fresh authorization."
                )?,
                Status::Created | Status::Completed => {}
            }
            if let Some(Closure::Completed(note)) = t.closure {
                writeln!(out, "Acceptance evidence: {note}")?;
            }
        }
        Some((op @ ("revoke" | "resume" | "handoff"), m)) => {
            let operation = match op {
                "revoke" => Control::Revoke,
                "resume" => Control::Resume,
                _ => Control::Handoff(agent(m, "to")?),
            };
            let t = tasks.update(
                number(m, "id"),
                Change::Control {
                    operation,
                    after: number(m, "after"),
                },
            )?;
            saved(t.id, format_args!("{:?}\t{}", t.status(), t.handoff))?;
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
