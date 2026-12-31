//! One saved change, ordered by check creation. Only --from-store opens
//! anything beyond the validated private snapshot.
use super::{diff, history::Check};
use crate::{
    application::plan::{check_action, tracking::Phase},
    cli::report::matches_running,
    domain::{capability::Capability, evidence::Facts, task::Task},
    storage::json::{CheckGroup, PlanningSnapshot, Store},
};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{collections::HashMap, io::Write, path::Path};

fn history() -> Result<PlanningSnapshot> {
    Store::local()?
        .existing_snapshot()?
        .context("no tracked baseline saved")
}

fn baseline(snapshot: &PlanningSnapshot, id: u64) -> Result<(&CheckGroup, &str)> {
    snapshot
        .checks
        .iter()
        .find_map(|group| match &group.tracking.as_ref()?.phase {
            Phase::Before(root) if group.id == id => Some((group, root.as_str())),
            _ => None,
        })
        .with_context(|| {
            format!("expected a tracked baseline for check #{id}, inspect pikanix plan history")
        })
}

pub(super) fn preview(out: &mut impl Write, id: u64, all: bool) -> Result<()> {
    let snapshot = history()?;
    let (first, candidate) = baseline(&snapshot, id)?;
    let (running, _) = first
        .observed(&snapshot.tasks, Capability::Generations)
        .context("preview needs verified system generations in the tracked baseline")?;
    writeln!(
        out,
        "Tracked change #{id}. Comparing the saved running system with the proposed candidate. Current state and activation unverified."
    )?;
    super::preview::installed(out, Path::new(running), Path::new(candidate), all)
}

// Number boots inside this report only. Unrelated groups cannot affect the
// order or supply evidence, even when they refer to the same candidate.
fn linked(
    snapshot: &PlanningSnapshot,
    id: u64,
) -> impl Iterator<Item = (&CheckGroup, &Phase, usize)> {
    let mut boots = HashMap::new();
    snapshot.checks.iter().filter_map(move |group| {
        let tracking = group.tracking.as_ref()?;
        if group.id != id && !tracking.phase.follows(id) {
            return None;
        }
        let next = boots.len() + 1;
        let boot = *boots.entry(&tracking.boot).or_insert(next);
        Some((group, &tracking.phase, boot))
    })
}

pub(super) fn json(out: &mut impl Write, id: u64) -> Result<()> {
    let snapshot = history()?;
    let (first, root) = baseline(&snapshot, id)?;
    let tasks = &snapshot.tasks;
    let generations = Capability::Generations;
    let original = first.observed(tasks, generations).map(|o| o.0);
    let mut previous = None;
    let mut observations = Vec::new();
    for (group, _, boot) in linked(&snapshot, id) {
        let [booted, running, profile, entry] =
            diff::candidate_matches(group.task(tasks, generations), root).unwrap_or([None; 4]);
        let system = group.observed(tasks, generations).map(|o| o.0);
        let same = |path: Option<&str>| matches_running(system?, path?);
        let services = |cap| same(group.observed(tasks, cap).map(|o| o.0));
        observations.push(json!({
            "boot": boot,
            "report": Check::read(&snapshot, group)?.summary_json(),
            "matches_candidate": {
                "booted": booted,
                "running": running,
                "system_profile": profile,
                "boot_entry": entry,
            },
            "running_matches_baseline": if group.id == id { None } else { same(original) },
            "running_matches_previous_follow_up": same(previous),
            "failed_services_on_same_system": services(Capability::FailedServices),
            "critical_services_on_same_system": services(Capability::CriticalServices),
        }));
        if group.id != id {
            // A missing follow-up observation must break the comparison chain.
            previous = system;
        }
    }
    let report =
        json!({"kind":"saved_change", "schema":1, "baseline":id, "observations":observations});
    serde_json::to_writer(&mut *out, &report)?;
    Ok(writeln!(out)?)
}

pub(super) fn report(out: &mut impl Write, id: u64, from_store: bool) -> Result<()> {
    let snapshot = history()?;
    let tasks = &snapshot.tasks;
    let (first, root) = baseline(&snapshot, id)?;

    writeln!(out, "Tracked change #{id} (saved observations only)")?;
    writeln!(out, "Unverified candidate path: {root}")?;
    writeln!(
        out,
        "Paths compared with the candidate. Failed = observed failed services. Boot numbers are local to this report."
    )?;
    let mut latest = None;
    for (group, phase, boot) in linked(&snapshot, id) {
        let phase = match phase {
            Phase::Before(_) => "Baseline",
            Phase::Live(_) => "Live",
            Phase::After(_) => "After reboot",
            Phase::Recovery(_) => "Recovery check",
        };
        let missing: Vec<_> = group
            .steps
            .iter()
            .filter(|(_, cap)| group.observed(tasks, *cap).is_none())
            .map(|(_, cap)| cap.name())
            .collect();
        let verified = Check::read(&snapshot, group)?.verified;
        let structured = group.steps.len() - missing.len();
        writeln!(
            out,
            "Check #{} {phase}   Boot {boot}   {verified}/{} verified",
            group.id,
            group.steps.len()
        )?;
        if verified != structured {
            writeln!(
                out,
                "  {structured}/{} structured observations. Legacy text cannot establish the missing results.",
                group.steps.len()
            )?;
        }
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
        if first.observed(tasks, Capability::Generations).is_some() {
            writeln!(
                out,
                "If both outputs publish declarations, preview the proposal with pikanix plan preview --change {id} --from-store"
            )?;
        }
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
