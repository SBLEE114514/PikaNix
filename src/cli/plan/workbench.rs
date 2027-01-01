use super::{change, check, history, verify};
use crate::{
    application::plan::tracking::Phase,
    domain::task::{Change, Control, Status, Task},
    storage::json::{PlanningSnapshot, Store},
};
use anyhow::Result;
use std::io::{self, BufRead, Write};

pub(in crate::cli) fn run(out: &mut impl Write) -> Result<()> {
    check::require_terminal()?;
    let store = Store::local()?;
    loop {
        writeln!(out, "\nPikaAgent workbench · saved tasks and changes")?;
        let Some(snapshot) = store.existing_snapshot()? else {
            writeln!(
                out,
                "No saved tasks or checks. Start one with pikanix plan check."
            )?;
            return Ok(());
        };
        let entries = entries(out, &snapshot)?;
        if entries.is_empty() {
            writeln!(
                out,
                "No saved tasks or checks. Start one with pikanix plan check."
            )?;
            return Ok(());
        }
        let answer = prompt(out, "Choose a number, or press Enter to quit: ")?;
        if answer.is_empty() {
            return Ok(());
        }
        let Some(entry) = answer
            .parse::<usize>()
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| entries.get(i))
        else {
            writeln!(out, "Choose a number from the list.")?;
            continue;
        };
        if let Err(error) = open(out, &store, snapshot.identity, *entry) {
            // Errors sometimes carry operator-supplied text or paths.
            writeln!(out, "Could not continue: {:?}", error.to_string())?;
        }
    }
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
        history::Check::read(snapshot, group)?.summary(out)?;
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
            "{}. Task #{}   {:?}   {:?}",
            result.len() + 1,
            task.id,
            task.status(),
            task.request.goal
        )?;
        result.push(Entry::Task(task));
    }
    Ok(result)
}

fn open(out: &mut impl Write, store: &Store, identity: (u64, u64), entry: Entry<'_>) -> Result<()> {
    match entry {
        Entry::Task(task) => {
            writeln!(
                out,
                "Task #{}   {:?}\nGoal: {:?}\nScope: {:?}\nAcceptance: {:?}",
                task.id,
                task.status(),
                task.request.goal,
                task.request.scope,
                task.request.acceptance,
            )?;
            if task.closure.is_none()
                && task.status() != Status::Paused
                && prompt(out, "p: pause task, Enter: back: ")? == "p"
            {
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
                        Some(identity),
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
