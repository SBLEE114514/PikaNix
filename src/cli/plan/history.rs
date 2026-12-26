//! A check ID selects a set of tasks. Progress always comes from a single
//! validated snapshot, and the selected tasks stay fixed during confirmation.
use super::check;
use crate::{
    application::plan,
    application::plan::tracking::{Phase, Tracking},
    domain::{
        action::Step,
        capability::Capability,
        task::{Status, Task},
    },
    storage::json::{CheckGroup, PlanningSnapshot, Store},
};
use anyhow::{Context, Result, ensure};
use std::io::Write;

struct Check<'a> {
    id: u64,
    tracking: Option<&'a Tracking>,
    rows: Vec<(&'a Task, Capability)>,
    pending: Vec<(&'a Task, Capability)>,
    verified: usize,
    blocked: usize,
    closed: usize,
}

impl<'a> Check<'a> {
    fn read(snapshot: &'a PlanningSnapshot, group: &'a CheckGroup) -> Result<Self> {
        let mut check = Self {
            id: group.id,
            tracking: group.tracking.as_ref(),
            rows: Vec::new(),
            pending: Vec::new(),
            verified: 0,
            blocked: 0,
            closed: 0,
        };
        for &(id, cap) in &group.steps {
            // The store validates consecutive task IDs starting at one.
            let task = snapshot
                .tasks
                .get(id as usize - 1)
                .context("missing check task")?;
            check.rows.push((task, cap));
            if plan::check_action(task, cap).is_some_and(|action| action.latest() == Step::Verified)
            {
                check.verified += 1;
            } else {
                match task.status() {
                    Status::Created if task.context.agent.is_none() => {
                        check.pending.push((task, cap))
                    }
                    Status::Cancelled | Status::Completed => check.closed += 1,
                    _ => check.blocked += 1,
                }
            }
        }
        Ok(check)
    }

    fn progress(&self, out: &mut impl Write) -> Result<()> {
        write!(
            out,
            "Check #{}   {}/{} verified   {} pending   {} blocked",
            self.id,
            self.verified,
            self.rows.len(),
            self.pending.len(),
            self.blocked,
        )?;
        if self.closed != 0 {
            write!(out, "   {} closed without verification", self.closed)?;
        }
        writeln!(out)?;
        Ok(())
    }

    fn summary(&self, out: &mut impl Write) -> Result<()> {
        self.progress(out)?;
        if let Some(tracking) = self.tracking {
            match &tracking.phase {
                Phase::Before(root) => writeln!(out, "  Baseline for unverified candidate {root}")?,
                Phase::Live(before) => writeln!(
                    out,
                    "  Same boot as baseline check #{before} (live verification)"
                )?,
                Phase::After(before) => {
                    writeln!(out, "  Verification of baseline check #{before}")?
                }
                Phase::Recovery(before) => writeln!(
                    out,
                    "  Recovery check for baseline #{before} (observation only)"
                )?,
            }
        }
        Ok(())
    }

    fn unfinished(&self) -> bool {
        !self.pending.is_empty() || self.blocked > 0
    }

    fn report(&self, out: &mut impl Write) -> Result<()> {
        self.summary(out)?;
        self.findings(out)?;
        check::show_saved(out, &self.rows)
    }

    fn findings(&self, out: &mut impl Write) -> Result<()> {
        writeln!(
            out,
            "Saved findings for check #{} (observations may be from different times)",
            self.id
        )?;
        let mut running = None;
        let mut mixed = false;
        for &(task, cap) in &self.rows {
            let observed = plan::tracking::observation(task, cap);
            if let Some((system, _)) = observed {
                mixed |= running
                    .replace(system)
                    .is_some_and(|previous| previous != system);
            }
            writeln!(out, "  {}", crate::cli::report::finding(cap, observed))?;
        }
        if mixed {
            writeln!(
                out,
                "  Different running systems across observations. Inspect individual baselines."
            )?;
        }
        Ok(())
    }
}

// On interruption a reply can be missing even though a receipt is saved.
// Read the exact ordinary group again, including steps from earlier runs.
pub(super) fn show_result(
    out: &mut impl Write,
    store: &Store,
    identity: (u64, u64),
    id: u64,
    rows: &[(&Task, Capability)],
) -> Result<()> {
    let snapshot = store
        .existing_snapshot()?
        .context("saved check unavailable")?;
    let check = select(&snapshot, Some(id), false)?;
    ensure!(
        snapshot.identity == identity
            && check.tracking.is_none()
            && check
                .rows
                .iter()
                .map(|(t, c)| (t.id, c))
                .eq(rows.iter().map(|(t, c)| (t.id, c))),
        "check history changed; inspect pikanix plan history"
    );
    check.findings(out)?;
    writeln!(out, "Details: pikanix plan report --check {id}")?;
    Ok(())
}

// Report at most the latest check and one older interruption. The hint
// is a way back to the review, never a claim that dispatch is permitted.
pub(in crate::cli) fn overview(
    out: &mut impl Write,
    snapshot: Option<&PlanningSnapshot>,
) -> Result<bool> {
    let Some(snapshot) = snapshot.filter(|s| !s.checks.is_empty()) else {
        writeln!(out, "No saved checks.")?;
        return Ok(false);
    };
    writeln!(out, "Saved progress (historical observations)")?;
    let boot = std::cell::LazyCell::new(|| crate::nixos::boot_id().ok());
    for (index, group) in snapshot.checks.iter().rev().enumerate() {
        let saved = Check::read(snapshot, group)?;
        // A later check can observe the current boot. It can never fill
        // the holes in an older boot's baseline or verification.
        let older = saved
            .tracking
            .is_some_and(|t| boot.as_ref().is_some_and(|now| now != &t.boot));
        if index > 0 && (older || !saved.unfinished()) {
            continue;
        }
        saved.progress(out)?;
        if index == 0 {
            saved.findings(out)?;
        }
        writeln!(out, "  View with pikanix plan report --check {}", saved.id)?;
        if let Some(t) = saved.tracking {
            if older && saved.unfinished() {
                writeln!(out, "  Earlier boot. Missing observations remain unknown.")?;
            }
            let baseline = match t.phase {
                Phase::Before(_) => saved.id,
                Phase::Live(id) | Phase::After(id) | Phase::Recovery(id) => id,
            };
            writeln!(
                out,
                "  Saved change: pikanix plan report --change {baseline}"
            )?;
            writeln!(
                out,
                "  Review verification on this boot with pikanix plan verify {baseline}"
            )?;
        } else if !saved.pending.is_empty() {
            writeln!(
                out,
                "  Review pending steps with pikanix plan resume {}",
                saved.id
            )?;
        }
        if !older && saved.unfinished() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn list(out: &mut impl Write) -> Result<()> {
    let snapshot = Store::local()?.planning_snapshot()?;
    if snapshot.checks.is_empty() {
        writeln!(out, "No saved checks. Start one with pikanix plan check.")?;
        return Ok(());
    }
    for group in snapshot.checks.iter().rev() {
        let check = Check::read(&snapshot, group)?;
        check.summary(out)?;
        for (task, cap) in check.rows {
            writeln!(
                out,
                "  {}@{}   {}",
                cap.name(),
                cap.version(),
                check::status(task)
            )?;
        }
    }
    writeln!(
        out,
        "View: pikanix plan report --check GROUP   Continue: pikanix plan resume [GROUP]"
    )?;
    Ok(())
}

fn select(snapshot: &PlanningSnapshot, id: Option<u64>, unfinished: bool) -> Result<Check<'_>> {
    for group in snapshot.checks.iter().rev() {
        if id.is_some_and(|id| id != group.id) {
            continue;
        }
        let check = Check::read(snapshot, group)?;
        if id.is_some() || !unfinished || check.unfinished() {
            return Ok(check);
        }
    }
    match id {
        Some(id) => anyhow::bail!("unknown check #{id}; inspect pikanix plan history"),
        None if unfinished => anyhow::bail!("no unfinished checks; inspect pikanix plan history"),
        None => anyhow::bail!("no saved checks; start one with pikanix plan check"),
    }
}

pub(super) fn report(out: &mut impl Write, id: Option<u64>) -> Result<()> {
    let snapshot = Store::local()?.planning_snapshot()?;
    select(&snapshot, id, false)?.report(out)
}

pub(super) fn resume(out: &mut impl Write, id: Option<u64>) -> Result<()> {
    check::require_terminal()?;
    let store = Store::local()?;
    let snapshot = store.planning_snapshot()?;
    let saved = select(&snapshot, id, true)?;
    resume_saved(out, &store, &snapshot, saved)
}

pub(super) fn resume_group(
    out: &mut impl Write,
    store: &Store,
    snapshot: &PlanningSnapshot,
    group: &CheckGroup,
) -> Result<()> {
    resume_saved(out, store, snapshot, Check::read(snapshot, group)?)
}

// Only false means no match. A declined or blocked resume never falls back
// to creating a replacement check.
pub(super) fn resume_matching(
    out: &mut impl Write,
    store: &Store,
    snapshot: &PlanningSnapshot,
    caps: &[Capability],
) -> Result<bool> {
    for group in snapshot.checks.iter().rev() {
        // An ordinary suggestion must not select a baseline or a
        // verification just because the two capabilities happen to match.
        if group.tracking.is_none()
            && group
                .steps
                .iter()
                .map(|step| step.1)
                .eq(caps.iter().copied())
        {
            let saved = Check::read(snapshot, group)?;
            if saved.unfinished() {
                resume_saved(out, store, snapshot, saved)?;
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn resume_saved(
    out: &mut impl Write,
    store: &Store,
    snapshot: &PlanningSnapshot,
    saved: Check<'_>,
) -> Result<()> {
    saved.report(out)?;
    if let Some(t) = saved.tracking {
        let baseline = match t.phase {
            Phase::Before(_) => saved.id,
            Phase::Live(id) | Phase::After(id) | Phase::Recovery(id) => id,
        };
        t.check_boot(&crate::nixos::boot_id()?)
            .with_context(|| format!("continue with pikanix plan verify {baseline}"))?;
    }
    if saved.pending.is_empty() {
        ensure!(
            saved.blocked == 0,
            "no pending checks can run; inspect blocked tasks first"
        );
        writeln!(out, "Nothing to resume.")?;
        return Ok(());
    }
    check::require_executor()?;
    writeln!(
        out,
        "Only these pending read-only checks will run. Results are saved locally."
    )?;
    for (task, cap) in &saved.pending {
        writeln!(
            out,
            "  {}@{}   handoff {}   {}",
            cap.name(),
            cap.version(),
            task.handoff,
            cap.description()
        )?;
    }
    write!(
        out,
        "Resume check #{}? Type yes to continue [no] ",
        saved.id
    )?;
    if !check::confirm(out)? {
        writeln!(out, "Check unchanged.")?;
        return Ok(());
    }
    writeln!(out, "Resuming check #{}", saved.id)?;
    let result = check::execute(out, store, snapshot.identity, saved.pending.into_iter());
    if saved.tracking.is_none() {
        show_result(out, store, snapshot.identity, saved.id, &saved.rows)?;
    }
    result?;
    ensure!(
        saved.blocked == 0,
        "some checks remain blocked; inspect pikanix plan history"
    );
    Ok(())
}
