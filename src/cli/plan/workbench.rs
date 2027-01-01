use super::{change, check, history, verify};
use crate::{
    application::plan::{self, Next, tracking::Phase},
    cli::capability::REGISTRY,
    domain::{
        action::Outcome,
        capability::Capability,
        task::{Change, Control, Status, Task},
    },
    storage::json::{PlanningSnapshot, Store},
};
use anyhow::{Context, Result};
use clap::{ArgMatches, Command, arg};
use std::io::{self, BufRead, Write};

pub(in crate::cli) fn command() -> Command {
    Command::new("tui")
        .about("Open the local task and change workbench")
        .arg(arg!(--once "Print the read-only dashboard once and exit"))
        .arg(arg!(--plain "Print one plain-text dashboard without prompting"))
        .arg(arg!(--operations "List operations for preview and exit"))
        .arg(
            arg!(--preview <PIN> "Preview one capability@version and exit")
                .conflicts_with("operations"),
        )
        .arg(
            arg!(--review [TASK] "Show default checks or one saved task without running it")
                .value_parser(clap::value_parser!(u64).range(1..))
                .conflicts_with_all(["preview", "operations"]),
        )
}

pub(in crate::cli) fn run(out: &mut impl Write, args: &ArgMatches) -> Result<()> {
    if args.get_flag("operations") {
        return operations(out);
    }
    let store = Store::local()?;
    if let Some(pin) = args.get_one::<String>("preview") {
        let caps = super::selection([pin], &REGISTRY)?;
        return history::preview_operation(out, &store, caps[0]);
    }
    if let Some(&id) = args.get_one::<u64>("review") {
        let snapshot = history::saved_tasks(&store)?.context("no saved tasks")?;
        review_task(out, &snapshot, super::task(&snapshot.tasks, id)?)?;
        return Ok(());
    }
    if args.contains_id("review") {
        return history::preview_check(out, &store, &plan::HEALTH, true);
    }
    let once = args.get_flag("once") || args.get_flag("plain");
    if !once {
        check::require_terminal()?;
    }
    loop {
        let saved = history::saved_tasks(&store)?;
        writeln!(out, "PikaAgent workbench - saved tasks and changes")?;
        let entries = if let Some(snapshot) = &saved {
            entries(out, snapshot)?
        } else {
            writeln!(
                out,
                "No saved tasks or checks. Preview with pikanix plan check --preview."
            )?;
            vec![]
        };
        if once {
            return Ok(());
        }
        let answer = prompt(
            out,
            "Choose a number, o: operations, r: review system checks, Enter: quit: ",
        )?;
        if answer.is_empty() {
            return Ok(());
        }
        let result = match answer.as_str() {
            "o" => choose_operation(out, &store),
            "r" => check::review_checks(out, &store, plan::HEALTH.to_vec()),
            _ => {
                let Some((snapshot, entry)) = saved.as_ref().zip(selected(&entries, &answer))
                else {
                    writeln!(out, "Choose a number from the list.")?;
                    continue;
                };
                open(out, &store, snapshot, *entry)
            }
        };
        if let Err(error) = result {
            // Errors sometimes carry operator-supplied text or paths.
            writeln!(out, "Could not continue: {:?}", error.to_string())?;
        }
    }
}

fn choose_operation(out: &mut impl Write, store: &Store) -> Result<()> {
    operations(out)?;
    let choice = prompt(out, "Preview a number, Enter: back: ")?;
    if let Some(&cap) = selected(&REGISTRY, &choice) {
        history::preview_operation(out, store, cap)?;
        if cap.read_only() && prompt(out, "r: review this check, Enter: back: ")? == "r" {
            check::review_checks(out, store, vec![cap])?;
        } else if cap == Capability::BuildProbe {
            writeln!(
                out,
                "For a new task: pikanix plan create {}@{}",
                cap.name(),
                cap.version()
            )?;
        }
    } else if !choice.is_empty() {
        writeln!(out, "Choose a number from the list.")?;
    }
    Ok(())
}

fn selected<'a, T>(items: &'a [T], answer: &str) -> Option<&'a T> {
    items.get(answer.parse::<usize>().ok()?.checked_sub(1)?)
}

fn operations(out: &mut impl Write) -> Result<()> {
    writeln!(
        out,
        "Preview an operation with pikanix tui --preview NAME@VERSION"
    )?;
    for (index, cap) in REGISTRY.iter().enumerate() {
        writeln!(
            out,
            "{}. {}@{}   {}",
            index + 1,
            cap.name(),
            cap.version(),
            cap.resource()
        )?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Entry<'a> {
    Task(&'a Task),
    Check(u64),
    Baseline(u64),
}

fn entries<'a>(out: &mut impl Write, snapshot: &'a PlanningSnapshot) -> Result<Vec<Entry<'a>>> {
    let mut result = Vec::new();
    for group in snapshot.checks.iter().rev() {
        write!(out, "{}. ", result.len() + 1)?;
        history::Check::read(snapshot, group)?.dashboard(out)?;
        writeln!(out)?;
        let entry = match group.tracking.as_ref().map(|t| &t.phase) {
            Some(Phase::Before(_)) => Entry::Baseline(group.id),
            _ => Entry::Check(group.id),
        };
        result.push(entry);
    }
    for task in snapshot.tasks.iter().rev() {
        writeln!(
            out,
            "{}. Task #{}   {}   {:?}",
            result.len() + 1,
            task.id,
            check::status(task),
            task.request.goal
        )?;
        if task.status() == Status::NeedsReview {
            if task
                .actions
                .last()
                .and_then(|action| action.attempts.last())
                .and_then(|attempt| attempt.receipt.as_ref())
                .is_some_and(|receipt| receipt.outcome == Outcome::Unknown)
            {
                writeln!(out, "  Receipt: Unknown")?;
            }
            crate::cli::task::review_hint(out, task)?;
        }
        result.push(Entry::Task(task));
    }
    Ok(result)
}

fn review_task(
    out: &mut impl Write,
    snapshot: &PlanningSnapshot,
    task: &Task,
) -> Result<Option<Capability>> {
    writeln!(
        out,
        "Task #{}   {:?}\nGoal: {:?}\nScope: {:?}\nAcceptance: {:?}",
        task.id,
        task.status(),
        task.request.goal,
        task.request.scope,
        task.request.acceptance,
    )?;
    if task.status() == Status::NeedsReview {
        crate::cli::task::review_hint(out, task)?;
    } else if let Some(group) = snapshot
        .checks
        .iter()
        .find(|g| g.steps.iter().any(|s| s.0 == task.id))
    {
        // A group must keep its original boot, baseline and review path.
        writeln!(out, "Review with pikanix plan report --check {}", group.id)?;
    } else if matches!(plan::next(task), Next::Run)
        && task.context.agent.is_none()
        && let Ok(cap) = plan::resolve_scope(task)
    {
        crate::cli::policy::explain(out, snapshot, task.id, cap)?;
        return Ok(Some(cap));
    }
    Ok(None)
}

fn open(
    out: &mut impl Write,
    store: &Store,
    snapshot: &PlanningSnapshot,
    entry: Entry<'_>,
) -> Result<()> {
    match entry {
        Entry::Task(task) => {
            let cap = review_task(out, snapshot, task)?;
            if task.closure.is_some() || task.status() == Status::Paused {
                return Ok(());
            }
            let message = if cap.is_some() {
                "r: run after confirmation, p: pause task, Enter: back: "
            } else {
                "p: pause task, Enter: back: "
            };
            let choice = prompt(out, message)?;
            if choice == "r"
                && let Some(cap) = cap
            {
                check::require_executor()?;
                write!(
                    out,
                    "Run task #{} and save its result? Type yes to continue [no] ",
                    task.id
                )?;
                if check::confirm(out)? {
                    check::execute(out, store, snapshot.identity, [(task, cap)].into_iter())?;
                }
            } else if choice == "p" {
                writeln!(
                    out,
                    "Pause task #{} and revoke its current execution eligibility? Enter yes to confirm.",
                    task.id
                )?;
                if check::confirm(out)? {
                    store.update_task(
                        task.id,
                        Change::Control {
                            operation: Control::Revoke,
                            after: task.handoff,
                        },
                        Some(snapshot.identity),
                    )?;
                    writeln!(out, "Task #{} paused.", task.id)?;
                }
            }
        }
        Entry::Check(id) => {
            history::report(out, Some(id), false)?;
            if prompt(out, "c: review continuing this check, Enter: back: ")? == "c" {
                history::resume(out, Some(id))?;
            }
        }
        Entry::Baseline(id) => {
            change::report(out, id, false)?;
            match prompt(
                out,
                "v: review verification, l: review same-boot switch verification, Enter: back: ",
            )?
            .as_str()
            {
                "v" => verify::continue_baseline(out, Some(id), false, false)?,
                "l" => verify::continue_baseline(out, Some(id), true, false)?,
                _ => {}
            }
        }
    }
    Ok(())
}

fn prompt(out: &mut impl Write, message: &str) -> Result<String> {
    write!(out, "{message}")?;
    out.flush()?;
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(answer.trim().to_owned())
}
