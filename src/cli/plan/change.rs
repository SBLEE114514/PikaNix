//! One saved change, ordered by check creation. Only --from-store opens
//! anything beyond the validated private snapshot.
use super::diff;
use crate::{
    application::plan::{check_action, tracking::Phase},
    domain::{capability::Capability, evidence::Facts, task::Task},
    storage::json::{CheckGroup, Store},
};
use anyhow::{Context, Result, ensure};
use std::{collections::HashMap, io::Write};

pub(super) fn report(out: &mut impl Write, id: u64, from_store: bool) -> Result<()> {
    let snapshot = Store::local()?
        .existing_snapshot()?
        .context("no tracked baseline saved")?;
    let tasks = &snapshot.tasks;
    let (first, root) = snapshot
        .checks
        .iter()
        .find_map(|group| match &group.tracking.as_ref()?.phase {
            Phase::Before(root) if group.id == id => Some((group, root)),
            _ => None,
        })
        .with_context(|| {
            format!("expected a tracked baseline for check #{id}, inspect pikanix plan history")
        })?;

    writeln!(out, "Tracked change #{id} (saved observations only)")?;
    writeln!(out, "Unverified candidate path: {root}")?;
    writeln!(
        out,
        "Paths compared with the candidate. Failed = observed failed services. Boot numbers are local to this report."
    )?;
    let mut boots = HashMap::new();
    let mut latest = None;
    for group in &snapshot.checks {
        let Some(t) = &group.tracking else { continue };
        if group.id != id && !t.phase.follows(id) {
            continue;
        }
        let phase = match t.phase {
            Phase::Before(_) => "Baseline",
            Phase::Live(_) => "Live",
            Phase::After(_) => "After reboot",
            Phase::Recovery(_) => "Recovery check",
        };
        let number = boots.len() + 1;
        let boot = boots.entry(&t.boot).or_insert(number);
        let missing: Vec<_> = group
            .steps
            .iter()
            .filter(|(_, cap)| group.observed(tasks, *cap).is_none())
            .map(|(_, cap)| cap.name())
            .collect();
        let verified = group.steps.len() - missing.len();
        writeln!(
            out,
            "Check #{} {phase}   Boot {boot}   {verified}/{} verified",
            group.id,
            group.steps.len()
        )?;
        if !missing.is_empty() {
            writeln!(out, "  Missing evidence: {}", missing.join(", "))?;
        }
        observation(out, tasks, group, root)?;
        if group.id != id {
            latest = Some(group);
        }
    }

    writeln!(
        out,
        "Activation, rollback and application health: unverified. Next boot: unknown."
    )?;
    writeln!(
        out,
        "Review checks on the current boot separately: pikanix plan verify {id}"
    )?;
    let Some(last) = latest else {
        writeln!(out, "No follow-up check recorded. Change effects: unknown.")?;
        ensure!(
            !from_store,
            "System declarations unknown without a follow-up comparison"
        );
        return Ok(());
    };

    writeln!(out)?;
    let previous = diff::previous(&snapshot, id, last.id);
    if let Some(group) = previous {
        let running = |g: &CheckGroup| g.observed(tasks, Capability::Generations).map(|o| o.0);
        writeln!(
            out,
            "Running vs previous: {}",
            diff::path_match(running(group), running(last))
        )?;
    }
    diff::verification(out, &snapshot, first, last, root)?;

    // A missing local output must not hide saved observations or another
    // independent comparison. Never substitute the tracked candidate.
    if from_store {
        let mut missing = false;
        for reference in [Some(first), previous].into_iter().flatten() {
            writeln!(
                out,
                "\nLocal declarations: check #{} -> check #{}",
                reference.id, last.id
            )?;
            if let Err(error) = diff::compare_store(out, tasks, [reference, last]) {
                writeln!(out, "Unknown ({error})")?;
                missing = true;
            }
        }
        ensure!(
            !missing,
            "System declarations unknown for one or more comparisons. Saved observations are unchanged."
        );
    }
    Ok(())
}

fn observation(out: &mut impl Write, tasks: &[Task], group: &CheckGroup, root: &str) -> Result<()> {
    let generations = group.task(tasks, Capability::Generations);
    let [booted, running, profile, _] =
        diff::candidate_paths(generations, root).unwrap_or(["Unknown"; 4]);
    let failed = match group.observed(tasks, Capability::FailedServices) {
        Some((_, Facts::FailedServices { total, .. })) => total.to_string(),
        _ => "Unknown".into(),
    };
    writeln!(
        out,
        "  Booted: {booted}   Running: {running}   System profile: {profile}   Failed: {failed}"
    )?;
    for cap in [Capability::FailedServices, Capability::CriticalServices] {
        let reason = match diff::mixed_systems(group, tasks, cap) {
            Ok(false) => continue,
            Ok(true) => "observed a different running system",
            Err(_) => "has an invalid running system path",
        };
        writeln!(out, "  {} {reason}. Association unknown.", cap.name())?;
    }
    write!(out, "  View: pikanix plan report --check {}", group.id)?;
    if let Some(task) = generations
        && let Some(action) = check_action(task, Capability::Generations)
    {
        write!(
            out,
            "   Evidence: pikanix action show {} {}",
            task.id, action.intent.id
        )?;
    }
    Ok(writeln!(out)?)
}
