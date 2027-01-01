//! Track a proposed Store path across boots. Only the ordinary read-only
//! checks go to the executor. No export is sent to Nix or to a model.
use super::{check, diff, history, preview};
use crate::{
    application::plan::tracking::{Phase, Tracking, steps},
    domain::capability::Capability,
    nixos::{
        boot_id,
        closure::Closure,
        config::{Config, Installed},
    },
    storage::json::{PlanningSnapshot, Store},
};
use anyhow::{Context, Result, ensure};
use clap::ArgMatches;
use std::{io::Write, path::Path};

pub(super) fn track(
    out: &mut impl Write,
    path: &Path,
    config: bool,
    from_store: bool,
    critical: bool,
) -> Result<()> {
    check::require_terminal()?;
    let root = if from_store {
        let installed = Installed::read(path)?;
        writeln!(
            out,
            "Candidate declarations read from the local Store. Publisher and bootability not checked. Only the path is retained."
        )?;
        preview::source(out, "Candidate", &installed)?;
        installed.config.system
    } else if config {
        Config::read(path)?.system
    } else {
        Closure::read(path)?.root
    };
    let store = Store::local()?;
    let snapshot = store.existing_snapshot()?;
    let tracking = Tracking {
        boot: boot_id()?,
        phase: Phase::Before(root),
    };
    start(out, &store, snapshot.as_ref(), tracking, critical)
}

fn start(
    out: &mut impl Write,
    store: &Store,
    snapshot: Option<&PlanningSnapshot>,
    tracking: Tracking,
    critical: bool,
) -> Result<()> {
    let (label, before) = match &tracking.phase {
        Phase::Before(root) => {
            writeln!(out, "Unverified candidate: {root}")?;
            ("baseline", None)
        }
        Phase::Live(id) => ("live", Some(*id)),
        Phase::After(id) => ("verification", Some(*id)),
        Phase::Recovery(id) => ("recovery", Some(*id)),
    };
    writeln!(
        out,
        "Read-only checks. Saving the boot ID, candidate reference, tasks and results locally. No activation, reboot or repair."
    )?;
    let selected = steps(critical);
    preview(out, selected)?;
    check::require_executor()?;
    write!(out, "Create {label} check? Type yes to continue [no] ")?;
    if !check::confirm(out)? {
        return Ok(writeln!(out, "No tasks created.")?);
    }
    check::require_executor()?;
    let first;
    let snapshot = match snapshot {
        Some(saved) => saved,
        None => {
            first = store.first_check_snapshot()?;
            &first
        }
    };
    let (id, tasks) = store.insert_tracked(snapshot, tracking, critical)?;
    writeln!(
        out,
        "Check #{id} saved. Continue: pikanix plan verify {}",
        before.unwrap_or(id)
    )?;
    check::execute(
        out,
        store,
        snapshot.identity,
        tasks.iter().zip(selected.iter().copied()),
    )
}

pub(super) fn resume(out: &mut impl Write, args: &ArgMatches) -> Result<()> {
    continue_baseline(
        out,
        args.get_one::<u64>("before").copied(),
        args.get_flag("live"),
        args.get_flag("recovery"),
    )
}

pub(super) fn continue_baseline(
    out: &mut impl Write,
    id: Option<u64>,
    live: bool,
    recovery: bool,
) -> Result<()> {
    check::require_terminal()?;
    let store = Store::local()?;
    let snapshot = store.planning_snapshot()?;
    let (group, baseline, root) = snapshot
        .checks
        .iter()
        .rev()
        .find_map(|g| {
            if id.is_some_and(|id| g.id != id) {
                return None;
            }
            let baseline = g.tracking.as_ref()?;
            match &baseline.phase {
                Phase::Before(root) => Some((g, baseline, root)),
                Phase::Live(_) | Phase::After(_) | Phase::Recovery(_) => None,
            }
        })
        .context(
            "no tracked baseline selected; inspect pikanix plan history or use pikanix plan track",
        )?;
    let boot = boot_id()?;
    if live {
        baseline.check_boot(&boot)?;
        group.require_complete(&snapshot.tasks)?;
    }
    let same = baseline.boot == boot;
    let find = |phase: &Phase| {
        snapshot.checks.iter().find(|g| {
            g.tracking
                .as_ref()
                .is_some_and(|t| t.boot == boot && &t.phase == phase)
        })
    };
    let verification = if same {
        Phase::Live(group.id)
    } else {
        Phase::After(group.id)
    };
    let repeat = Phase::Recovery(group.id);
    let phase = if recovery || (!live && find(&repeat).is_some()) {
        // An emergency rollback can precede even the first observation.
        // A fresh query now cannot establish what the trial was running.
        let previous = match find(&verification)
            .context("no verification on this boot")
            .and_then(|check| {
                check.require_complete(&snapshot.tasks)?;
                Ok(check)
            }) {
            Ok(check) => check,
            Err(incomplete) => {
                let pins = steps(group.critical())
                    .iter()
                    .map(|cap| format!("{}@{}", cap.name(), cap.version()))
                    .collect::<Vec<_>>()
                    .join(" ");
                writeln!(
                    out,
                    "If already restored, leave missing observations unknown. Run a separate check: pikanix plan check {pins}"
                )?;
                writeln!(
                    out,
                    "Compare with the new check number: pikanix plan diff {} NEW",
                    group.id
                )?;
                return Err(incomplete);
            }
        };
        let original = group
            .observed(&snapshot.tasks, Capability::Generations)
            .map_or("Unknown", |(path, _)| path);
        writeln!(
            out,
            "No rollback. Compare with check #{} and the original running system: {original}",
            previous.id
        )?;
        repeat
    } else {
        verification
    };
    let existing = find(&phase);
    if same && !live && !recovery && existing.is_none() {
        writeln!(
            out,
            "Same boot as baseline #{}. No post-boot check yet.",
            group.id
        )?;
        return history::resume_group(out, &store, &snapshot, group);
    }
    writeln!(
        out,
        "{} baseline #{}. Unverified candidate: {root}",
        if same {
            "Same boot as"
        } else {
            "Different boot from"
        },
        group.id
    )?;
    // A complete check needs neither another call to the executor nor
    // a second snapshot. Keep the long task report behind its own link.
    if let Some(after) = existing
        && after.complete(&snapshot.tasks)
    {
        writeln!(
            out,
            "Nothing to resume. Saved report: pikanix plan report --check {}",
            after.id
        )?;
        return diff::verification(out, &snapshot, group, after, root);
    }
    let tracking = Tracking { boot, phase };
    let result = match existing {
        Some(after) => history::resume_group(out, &store, &snapshot, after),
        None => start(
            out,
            &store,
            Some(&snapshot),
            tracking.clone(),
            group.critical(),
        ),
    };
    // Even when one query was denied, show the evidence we do have. Do
    // not substitute the two newest groups or reload the supplied file.
    let latest = store.planning_snapshot()?;
    ensure!(
        latest.identity == snapshot.identity && latest.checks.starts_with(&snapshot.checks),
        "check history changed; inspect pikanix plan history"
    );
    if let Some(after) = latest
        .checks
        .iter()
        .find(|g| g.tracking.as_ref() == Some(&tracking))
    {
        diff::verification(out, &latest, group, after, root)?;
    }
    result
}
