//! Shared terminal review for independent checks and the explicit tool trial. No plan file, model,
//! policy edits or implicit approval from a non-interactive input stream.
use super::{run_step, selection};
use crate::{
    application::{
        execution::{ExecutionStore, Host, approve, system_rule},
        plan,
        workflow::Workflow,
    },
    domain::{
        capability::Capability,
        policy::{Decision, decide},
        task::Task,
    },
    nixos::NixOS,
    storage::json::Store,
};
use anyhow::{Context, Result, ensure};
use clap::ArgMatches;
use std::io::{self, BufRead, IsTerminal, Write};

pub(super) fn run(out: &mut impl Write, args: &ArgMatches) -> Result<()> {
    if args.get_flag("pick") {
        let Some(cap) = pick_one(out)? else {
            return Ok(());
        };
        let store = Store::local()?;
        return review_checks(out, &store, vec![cap]);
    }
    let caps = match args.get_many::<String>("pin") {
        None => plan::HEALTH.to_vec(),
        Some(pins) => selection(pins, &plan::OPTIONS)?,
    };
    let store = Store::local()?;
    let reuse = args.get_flag("reuse");
    if args.get_flag("preview") {
        require_read_only(&caps)?;
        super::history::preview_check(out, &store, &caps, reuse)?;
        if args.get_many::<String>("pin").is_none() && !reuse {
            if crate::gateway::socket_present() {
                writeln!(
                    out,
                    "To choose one check instead, run pikanix plan check --pick in an interactive terminal. It needs the local executor, and access and approval are checked after you select and confirm."
                )?;
            } else {
                writeln!(
                    out,
                    "To choose one check instead, pikanix plan check --pick needs an interactive terminal and the local executor. Check the executor with pikanix status --all."
                )?;
            }
        }
        return Ok(());
    }
    start(out, &store, caps, reuse, None)
}

pub(super) fn review_checks(
    out: &mut impl Write,
    store: &Store,
    caps: Vec<Capability>,
) -> Result<()> {
    start(out, store, caps, true, None)
}

fn pick_one(out: &mut impl Write) -> Result<Option<Capability>> {
    require_terminal()?;
    writeln!(out, "Choose one read-only check:")?;
    for (index, &cap) in plan::HEALTH.iter().enumerate() {
        writeln!(
            out,
            "{}. {}@{}  {}\n   {}",
            index + 1,
            cap.name(),
            cap.version(),
            cap.resource(),
            cap.description()
        )?;
    }
    writeln!(
        out,
        "Read-only. Choosing one only starts review; tasks and results are saved after you confirm."
    )?;
    write!(
        out,
        "Enter one number [1-{}], or press Enter to exit: ",
        plan::HEALTH.len()
    )?;
    out.flush()?;
    let mut answer = String::new();
    if io::stdin()
        .lock()
        .read_line(&mut answer)
        .context("selection input failed")?
        == 0
        || answer.trim().is_empty()
    {
        return Ok(None);
    }
    let choice: usize = answer
        .trim()
        .parse()
        .context("enter one number from the list")?;
    ensure!(
        (1..=plan::HEALTH.len()).contains(&choice),
        "enter one number from the list"
    );
    Ok(Some(plan::HEALTH[choice - 1]))
}

pub(in crate::cli) fn workflow(
    out: &mut impl Write,
    store: &Store,
    revision: &Workflow,
) -> Result<()> {
    start(out, store, revision.resolve()?, true, Some(&revision.id))
}

fn require_read_only(caps: &[Capability]) -> Result<()> {
    ensure!(
        caps.iter().copied().all(plan::group_check),
        "plan check accepts read-only capabilities only"
    );
    Ok(())
}

fn start(
    out: &mut impl Write,
    store: &Store,
    caps: Vec<Capability>,
    reuse: bool,
    workflow: Option<&str>,
) -> Result<()> {
    require_read_only(&caps)?;
    require_terminal()?;
    if let Some(id) = workflow {
        writeln!(
            out,
            "Workflow {id} selects read-only steps. Matching checks keep their original tasks and approvals."
        )?;
    }
    let reviewed = if reuse {
        let snapshot = store.existing_snapshot()?;
        ensure!(
            workflow.is_none() || snapshot.is_some(),
            "workflow store disappeared"
        );
        if let Some(saved) = &snapshot
            && let Some(check) = super::history::matching(saved, &caps)?
        {
            return super::history::resume_saved(out, store, saved, check);
        }
        require_executor()?;
        writeln!(
            out,
            "No matching unfinished check. New tasks and results will be saved locally."
        )?;
        super::preview(out, &caps)?;
        write!(
            out,
            "Create a new check as owner? Type yes to continue [no] "
        )?;
        if !confirm(out)? {
            return Ok(writeln!(out, "No tasks created.")?);
        }
        require_executor()?;
        Some(match snapshot {
            Some(saved) => saved,
            None => store.first_check_snapshot()?,
        })
    } else {
        require_executor()?;
        None
    };
    let identity = match &reviewed {
        Some(snapshot) => snapshot.identity,
        None => store.initialize()?,
    };
    writeln!(
        out,
        "Read-only system check. Saving local tasks and results. No repair or cleanup."
    )?;
    let (id, tasks) = match workflow {
        Some(id) => store.insert_workflow_check(
            id,
            &caps,
            reviewed.as_ref().context("workflow review required")?,
        )?,
        None => store.insert_check(&caps, reviewed.as_ref())?,
    };
    writeln!(
        out,
        "Check #{id} saved. View: pikanix plan report --check {id}   Continue: pikanix plan resume {id}"
    )?;
    let rows: Vec<_> = tasks.iter().zip(caps).collect();
    let result = execute(out, store, identity, rows.iter().copied());
    super::history::show_result(out, store, identity, id, &rows)?;
    result
}

pub(super) fn require_terminal() -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "interactive terminal required; use plan create --read-only for scripts"
    );
    Ok(())
}

pub(in crate::cli) fn require_executor() -> Result<()> {
    ensure!(
        crate::gateway::socket_present(),
        "executor socket unavailable; check systemctl --user status pikanix-executor.service"
    );
    Ok(())
}

pub(in crate::cli) fn confirm(out: &mut impl Write) -> Result<bool> {
    out.flush()?;
    let mut answer = String::new();
    io::stdin()
        .lock()
        .read_line(&mut answer)
        .context("confirmation input failed")?;
    Ok(answer.trim() == "yes")
}

pub(super) fn execute<'a>(
    out: &mut impl Write,
    store: &Store,
    identity: (u64, u64),
    steps: impl Iterator<Item = (&'a Task, Capability)>,
) -> Result<()> {
    let mut incomplete = false;
    for (t, cap) in steps {
        writeln!(
            out,
            "\nTask {}   {}@{}   {}\n{}",
            t.id,
            cap.name(),
            cap.version(),
            cap.resource(),
            cap.description()
        )?;
        let result = run_reviewed(out, store, identity, t, cap);
        match result {
            Err(e) => {
                incomplete = true;
                writeln!(out, "Unknown ({e:#}). Inspect pikanix task show {}.", t.id)?;
            }
            Ok(reply) => {
                if reply.status == "Recorded" {
                    writeln!(
                        out,
                        "Recorded earlier. Reusing saved evidence without another query."
                    )?;
                }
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

pub(in crate::cli) fn run_reviewed(
    out: &mut impl Write,
    store: &Store,
    identity: (u64, u64),
    t: &Task,
    cap: Capability,
) -> Result<crate::gateway::Verified> {
    let reviewed = review(out, store, identity, t, cap)?;
    let snapshot = store.planning_snapshot()?;
    ensure!(
        snapshot.identity == identity && super::task(&snapshot.tasks, t.id)? == &reviewed,
        "task changed after review"
    );
    run_step(store, identity, &reviewed, cap, &snapshot.rules)
}

fn review(
    out: &mut impl Write,
    store: &Store,
    identity: (u64, u64),
    t: &Task,
    cap: Capability,
) -> Result<Task> {
    let rule = system_rule(&NixOS, t.owner, cap)?;
    let baseline = NixOS.baseline(&rule)?;
    let decision = store.guarded_at(identity, t.id, Some(&baseline), |current, rules| {
        ensure!(current == t, "task changed");
        Ok(decide(rules, t, cap))
    })?;
    if cap == Capability::CriticalServices && decision != Decision::Deny {
        writeln!(
            out,
            "Configured system services: {}",
            rule.critical.join(", ")
        )?;
    }
    match decision {
        Decision::Deny => anyhow::bail!("user policy denies request"),
        Decision::Allow => {
            writeln!(out, "Standing rule allows this check.")?;
            Ok(t.clone())
        }
        Decision::Ask if t.authority.approved(cap, &baseline) => {
            writeln!(out, "Task already approved for this baseline.")?;
            Ok(t.clone())
        }
        Decision::Ask => {
            write!(
                out,
                "Approve this task on {baseline}? Type yes to approve [no] "
            )?;
            ensure!(confirm(out)?, "approval skipped");
            store.guarded(identity, t.id, |current, rules| {
                ensure!(current == t, "task changed during review");
                approve(
                    current,
                    rules,
                    t.handoff,
                    cap,
                    &NixOS,
                    None,
                    Some(&baseline),
                )?;
                Ok(current.clone())
            })
        }
    }
}

pub(super) fn status(task: &Task) -> String {
    match task.context.agent {
        Some(agent) => format!("{:?}   agent {}", task.status(), agent.id()),
        None => format!("{:?}", task.status()),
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
    show_saved(out, &rows)
}

pub(super) fn show_saved(out: &mut impl Write, rows: &[(&Task, Capability)]) -> Result<()> {
    writeln!(out, "Saved system checks (local history, no live queries)")?;
    for &(task, cap) in rows {
        writeln!(out, "Task {}   {}   {}", task.id, cap.name(), status(task))?;
        let mut found = false;
        for action in &task.actions {
            let Some(exec) = &action.execution else {
                continue;
            };
            let Some(check) = &action.attempts[0].verification else {
                writeln!(
                    out,
                    "Unresolved: pikanix action show {} {} (inspect before retrying)",
                    task.id, action.intent.id
                )?;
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
            writeln!(out, "{}", unverified_hint(task))?;
            if task.status() == crate::domain::task::Status::NeedsReview {
                crate::cli::task::review_hint(out, task)?;
            }
        }
    }
    Ok(())
}

pub(super) fn unverified_hint(task: &Task) -> String {
    format!(
        "Unknown (no verified executor result). Inspect pikanix task show {}.",
        task.id
    )
}
