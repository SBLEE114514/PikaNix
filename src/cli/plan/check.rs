//! One terminal interaction for independent reads. No plan file, model,
//! policy edits or implicit approval from a non-interactive input stream.
use super::{run_step, selection};
use crate::{
    application::{
        execution::{ExecutionStore, Host, approve, system_rule},
        plan,
    },
    domain::{
        capability::Capability,
        policy::{Decision, decide},
        task::{Task, TaskContext},
    },
    nixos::NixOS,
    storage::json::Store,
};
use anyhow::{Context, Result, ensure};
use clap::ArgMatches;
use std::io::{self, BufRead, IsTerminal, Write};

pub(super) fn run(out: &mut impl Write, args: &ArgMatches) -> Result<()> {
    let caps = match args.get_many::<String>("pin") {
        None => plan::HEALTH.to_vec(),
        Some(pins) => selection(pins, &plan::OPTIONS)?,
    };
    ensure!(
        caps.iter().all(|cap| cap.read_only()),
        "plan check accepts read-only capabilities only"
    );
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "interactive terminal required; use plan create --read-only for scripts"
    );
    ensure!(
        crate::gateway::socket_present(),
        "executor socket unavailable; check systemctl --user status pikanix-executor.service"
    );
    let store = Store::local()?;
    let identity = store.identity()?;
    writeln!(
        out,
        "Read-only system check. Saving local tasks and results. No repair or cleanup."
    )?;
    let tasks = store.insert_many(
        caps.iter().copied().map(plan::request).collect(),
        TaskContext::default(),
    )?;
    let ids = tasks
        .iter()
        .map(|t| t.id.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    writeln!(out, "Reopen these checks: pikanix plan report {ids}")?;
    let mut incomplete = false;
    for (t, cap) in tasks.iter().zip(caps) {
        writeln!(
            out,
            "\nTask {}   {}@{}   {}\n{}",
            t.id,
            cap.name(),
            cap.version(),
            cap.resource(),
            cap.description()
        )?;
        let result = review(out, &store, identity, t, cap).and_then(|reviewed| {
            let snapshot = store.planning_snapshot()?;
            ensure!(
                snapshot.identity == identity && super::task(&snapshot.tasks, t.id)? == &reviewed,
                "task changed after review"
            );
            run_step(&store, identity, &reviewed, cap, &snapshot.rules)
        });
        match result {
            Err(e) => {
                incomplete = true;
                writeln!(out, "Unknown ({e:#}). Inspect pikanix task show {}.", t.id)?;
            }
            Ok(reply) => {
                writeln!(
                    out,
                    "Result: {}\nEvidence: pikanix action show {} {}",
                    reply.facts.as_ref().map_or_else(
                        || reply.evidence.clone(),
                        |facts| crate::cli::report::summary(&reply.baseline, facts)
                    ),
                    t.id,
                    plan::action_id(cap)
                )?;
            }
        }
    }
    ensure!(!incomplete, "some checks were not completed");
    Ok(())
}

fn review(
    out: &mut impl Write,
    store: &Store,
    identity: (u64, u64),
    t: &Task,
    cap: Capability,
) -> Result<Task> {
    let baseline = NixOS.baseline(&system_rule(&NixOS, t.owner, cap)?)?;
    let decision = store.guarded(identity, t.id, |current, rules| {
        ensure!(current == t, "task changed");
        Ok(decide(rules, t, cap))
    })?;
    match decision {
        Decision::Deny => anyhow::bail!("user policy denies request"),
        Decision::Allow => {
            writeln!(out, "Standing rule allows this check.")?;
            Ok(t.clone())
        }
        Decision::Ask => {
            write!(
                out,
                "Approve this task on {baseline}? Type yes to approve [no] "
            )?;
            out.flush()?;
            let mut answer = String::new();
            io::stdin()
                .lock()
                .read_line(&mut answer)
                .context("approval input failed")?;
            ensure!(answer.trim() == "yes", "approval skipped");
            store.guarded(identity, t.id, |current, rules| {
                ensure!(current == t, "task changed during review");
                approve(current, rules, t.handoff, cap, &NixOS, None)?;
                ensure!(
                    current.authority.approved(cap, &baseline),
                    "baseline changed during review"
                );
                Ok(current.clone())
            })
        }
    }
}

// Read a single local snapshot. A manually reported result cannot stand
// in for a verified executor observation, even if the task is complete.
pub(super) fn report(out: &mut impl Write, args: &ArgMatches) -> Result<()> {
    let snapshot = Store::local()?.planning_snapshot()?;
    let mut seen = std::collections::HashSet::new();
    let mut rows = Vec::new();
    for &id in args.get_many::<u64>("task").context("missing task")? {
        ensure!(seen.insert(id), "duplicate task {id}");
        let task = super::task(&snapshot.tasks, id)?;
        let cap = plan::resolve_scope(task)?;
        ensure!(cap.read_only(), "only read-only checks have reports");
        rows.push((task, cap));
    }
    writeln!(out, "Saved system checks (local history, no live queries)")?;
    for (task, cap) in rows {
        writeln!(
            out,
            "Task {}   {}   {:?}",
            task.id,
            cap.name(),
            task.status()
        )?;
        let mut found = false;
        for action in &task.actions {
            let Some(exec) = &action.execution else {
                continue;
            };
            let Some(check) = &action.attempts[0].verification else {
                continue;
            };
            found = true;
            let summary = match &exec.facts {
                Some(facts) => crate::cli::report::summary(&action.intent.baseline, facts),
                None if cap == Capability::CurrentSystem => check.evidence.clone(),
                None => format!("Legacy report: {}", check.evidence),
            };
            writeln!(
                out,
                "Result: {summary}\nEvidence: pikanix action show {} {}",
                task.id, action.intent.id
            )?;
        }
        if !found {
            writeln!(
                out,
                "Unknown (no verified executor result). Inspect pikanix task show {}.",
                task.id
            )?;
        }
    }
    Ok(())
}
