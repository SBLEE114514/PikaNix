mod compare;
use super::{field, number, positive, saved, string};
use crate::{
    application::task::{Repository, Tasks},
    domain::{
        action::{Intent, Observation, Outcome},
        task::{Change, Task},
    },
};
use anyhow::Result;
use clap::{Arg, ArgMatches, Command};
use std::io::{self, Write};

fn sub(name: &'static str, help: &'static str) -> Command {
    Command::new(name).about(help).arg(positive("task")).arg(
        Arg::new("action")
            .required(true)
            .help("Stable action ID within this task"),
    )
}

fn observation(name: &'static str, help: &'static str) -> Command {
    let mut outcomes = vec!["succeeded", "failed", "not-run"];
    if name == "receipt" {
        outcomes.push("unknown");
    }
    sub(name, help)
        .arg(positive("attempt").long("attempt"))
        .arg(field("outcome").value_parser(outcomes))
        .arg(field("evidence").help("Local receipt or check reference, without secrets"))
}

pub fn command() -> Command {
    Command::new("action")
        .about("Record intent, inspect evidence and compare saved checks offline")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            sub("begin", "Record the first attempt before work starts")
                .arg(field("capability"))
                .arg(field("capability-version"))
                .arg(field("baseline")),
        )
        .subcommand(observation(
            "receipt",
            "Record a result, or unknown if the receipt was lost",
        ))
        .subcommand(observation(
            "verify",
            "Record a separate check that resolves the outcome",
        ))
        .subcommand(
            sub("retry", "Record a new attempt after verified non-execution").arg(
                positive("after")
                    .long("after")
                    .help("Previous attempt number"),
            ),
        )
        .subcommand(sub("show", "Inspect all attempts and their artifacts"))
        .subcommand(compare::command())
}

fn show(task: &Task, id: &str) -> Result<()> {
    let a = task.action(id)?;
    let mut out = io::stdout().lock();
    writeln!(out, "Task status: {:?}", task.status())?;
    writeln!(
        out,
        "Task: {}\nAction: {}\nCapability: {}\nCapability version: {}\nBaseline: {}\nSource: {}",
        task.id,
        id,
        a.intent.capability,
        a.intent.capability_version,
        a.intent.baseline,
        a.source().replace('-', " ")
    )?;
    if let Some(exec) = &a.execution {
        writeln!(out, "Resource: {}", exec.resource)?;
        if let Some(facts) = &exec.facts {
            writeln!(
                out,
                "Result: {}",
                super::report::detail(&a.intent.baseline, facts)
            )?;
        }
        for (label, stamp) in [
            ("Started", Some(&exec.started)),
            ("Checked", exec.checked.as_ref()),
        ] {
            if let Some(s) = stamp {
                writeln!(
                    out,
                    "{label} by: {}  Handoff: {}  Grant expiry (Unix seconds): {}",
                    s.instance, s.handoff, s.expires
                )?;
            }
        }
    }
    for (index, t) in a.attempts.iter().enumerate() {
        let attempt = index as u64 + 1;
        writeln!(out, "Attempt {attempt}: {:?}", t.step())?;
        for (label, obs) in [("Receipt", &t.receipt), ("Verification", &t.verification)] {
            if let Some(o) = obs {
                writeln!(out, "  {label}: {:?}  Evidence: {}", o.outcome, o.evidence)?;
            } else {
                writeln!(out, "  {label}: none")?;
            }
        }
        for artifact in task
            .artifacts
            .iter()
            .filter(|item| item.action == id && item.attempt == attempt)
        {
            writeln!(
                out,
                "  Artifact: {}  Version: {}",
                artifact.id, artifact.version
            )?;
        }
    }
    Ok(())
}

pub fn run(args: &ArgMatches, tasks: Tasks<impl Repository>) -> Result<()> {
    let (op, m) = args.subcommand().unwrap();
    if op == "compare" {
        return compare::run(m, &tasks.list()?);
    }
    let task = number(m, "task");
    let id = string(m, "action");
    if op == "show" {
        return show(&tasks.show(task)?, &id);
    }
    let (change, attempt_number) = match op {
        "begin" => (
            Change::Begin(Intent {
                id: id.clone(),
                capability: string(m, "capability"),
                capability_version: string(m, "capability-version"),
                baseline: string(m, "baseline"),
            }),
            1,
        ),
        "retry" => {
            let after = number(m, "after");
            let next = after
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("invalid previous attempt"))?;
            (
                Change::Retry {
                    action: id.clone(),
                    after,
                },
                next,
            )
        }
        "receipt" | "verify" => {
            let outcome = match string(m, "outcome").as_str() {
                "succeeded" => Outcome::Succeeded,
                "failed" => Outcome::Failed,
                "not-run" => Outcome::NotRun,
                "unknown" => Outcome::Unknown,
                _ => unreachable!(),
            };
            let attempt = number(m, "attempt");
            let action = id.clone();
            let value = Observation {
                outcome,
                evidence: string(m, "evidence"),
            };
            let change = if op == "receipt" {
                Change::Receipt {
                    action,
                    attempt,
                    value,
                }
            } else {
                Change::Verify {
                    action,
                    attempt,
                    value,
                }
            };
            (change, attempt)
        }
        _ => unreachable!(),
    };
    let t = tasks.update(task, change)?;
    let attempt = t.action(&id)?.attempt(attempt_number)?;
    let summary = format!("{id}\t{attempt_number}\t{:?}", attempt.step());
    if t.closure.is_some() {
        saved(t.id, format_args!("{summary}\t{:?}", t.status()))?;
    } else {
        saved(t.id, summary)?;
    }
    Ok(())
}
