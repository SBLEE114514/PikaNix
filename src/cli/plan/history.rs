//! A check ID selects a set of tasks. Progress always comes from a single
//! validated snapshot, and the selected tasks stay fixed during confirmation.
use super::check;
use crate::{
    application::plan,
    application::plan::tracking::Phase,
    cli::{prose, report::Finding},
    domain::{
        action::Step,
        capability::Capability,
        evidence::system_output,
        task::{Status, Task},
    },
    storage::json::{CheckGroup, PlanningSnapshot, Store},
};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::io::Write;

enum Progress<'a> {
    Verified(&'a str),
    Pending,
    Blocked,
    ClosedWithoutVerification,
}

impl<'a> Progress<'a> {
    fn name(&self) -> &'static str {
        match self {
            Self::Verified(_) => "verified",
            Self::Pending => "pending",
            Self::Blocked => "blocked",
            Self::ClosedWithoutVerification => "closed_without_verification",
        }
    }

    fn read(task: &'a Task, cap: Capability) -> Self {
        if let Some(action) = plan::check_action(task, cap)
            && action.latest() == Step::Verified
        {
            return Self::Verified(&action.intent.id);
        }
        match task.status() {
            Status::Created if task.context.agent.is_none() => Self::Pending,
            Status::Cancelled | Status::Completed => Self::ClosedWithoutVerification,
            _ => Self::Blocked,
        }
    }

    fn command(&self, group: u64, task: &Task, cap: Capability) -> String {
        use plan::Next;
        let id = task.id;
        match self {
            Self::Verified(action) => format!("pikanix action show {id} {action}"),
            Self::Pending => format!("pikanix plan resume {group}"),
            Self::ClosedWithoutVerification => format!("pikanix task show {id}"),
            Self::Blocked => match plan::next(task) {
                Next::Inspect(action) | Next::Review(action) => {
                    format!("pikanix action show {id} {action}")
                }
                Next::Reconcile(_) => format!(
                    "pikanix policy explain {id} {} --version {}",
                    cap.name(),
                    cap.version()
                ),
                Next::Stopped if task.paused => {
                    format!("pikanix task resume {id} --after {}", task.handoff)
                }
                Next::Run | Next::Manual | Next::Stopped => format!("pikanix task show {id}"),
            },
        }
    }
}

fn direction(out: &mut impl Write, group: u64, task: &Task, cap: Capability) -> Result<()> {
    let command = Progress::read(task, cap).command(group, task, cap);
    let label = format!("  Next for task #{}", task.id);
    let separator = if label.len() + 3 + command.len() > 80 {
        "\n"
    } else {
        "   "
    };
    writeln!(out, "{label}{separator}{command}")?;
    Ok(())
}

pub(super) fn group_review(
    out: &mut impl Write,
    snapshot: &PlanningSnapshot,
    task: &Task,
) -> Result<bool> {
    for group in &snapshot.checks {
        if let Some(&(_, cap)) = group.steps.iter().find(|step| step.0 == task.id) {
            direction(out, group.id, task, cap)?;
            writeln!(out, "Review with pikanix plan report --check {}", group.id)?;
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) struct Check<'a> {
    group: &'a CheckGroup,
    rows: Vec<(&'a Task, Capability)>,
    pending: Vec<(&'a Task, Capability)>,
    pub(super) verified: usize,
    blocked: usize,
    closed: usize,
}

impl<'a> Check<'a> {
    pub(super) fn read(snapshot: &'a PlanningSnapshot, group: &'a CheckGroup) -> Result<Self> {
        let mut check = Self {
            group,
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
            match Progress::read(task, cap) {
                Progress::Verified(_) => check.verified += 1,
                Progress::Pending => check.pending.push((task, cap)),
                Progress::ClosedWithoutVerification => check.closed += 1,
                Progress::Blocked => check.blocked += 1,
            }
        }
        Ok(check)
    }

    fn progress(&self, out: &mut impl Write) -> Result<()> {
        write!(
            out,
            "Check #{}   {}/{} verified   {} pending   {} blocked",
            self.group.id,
            self.verified,
            self.rows.len(),
            self.pending.len(),
            self.blocked,
        )?;
        if self.closed != 0 {
            write!(out, "\n  {} closed without verification", self.closed)?;
        }
        writeln!(out)?;
        Ok(())
    }

    pub(super) fn summary(&self, out: &mut impl Write) -> Result<()> {
        self.progress(out)?;
        if let Some(tracking) = self.group.tracking.as_ref() {
            match &tracking.phase {
                Phase::Before(root) => {
                    writeln!(out, "  Baseline for unverified candidate\n{root}")?
                }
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
        check::show_saved(out, &self.rows)?;
        self.directions(out)
    }

    fn directions(&self, out: &mut impl Write) -> Result<()> {
        for &(task, cap) in &self.rows {
            direction(out, self.group.id, task, cap)?;
        }
        Ok(())
    }

    fn observations(&self) -> (Vec<Finding>, Option<bool>) {
        let mut running = None;
        let mut mixed = None;
        let mut findings = Vec::with_capacity(self.rows.len());
        for &(task, cap) in &self.rows {
            let observed = plan::tracking::observation(task, cap);
            if let Some((system, _)) = observed
                && system_output(system).is_ok()
                && let Some(previous) = running.replace(system)
            {
                *mixed.get_or_insert(false) |= previous != system;
            }
            findings.push(Finding::read(cap, observed));
        }
        (findings, mixed)
    }

    fn findings(&self, out: &mut impl Write) -> Result<()> {
        writeln!(
            out,
            "Saved findings for check #{} (observations may be from different times)",
            self.group.id
        )?;
        self.write_observations(out, false)
    }

    pub(super) fn dashboard(&self, out: &mut impl Write) -> Result<()> {
        self.summary(out)?;
        self.write_observations(out, true)?;
        self.directions(out)?;
        let id = self.group.id;
        writeln!(out, "  View with pikanix plan report --check {id}")?;
        Ok(())
    }

    fn write_observations(&self, out: &mut impl Write, show_steps: bool) -> Result<()> {
        let (findings, mixed) = self.observations();
        for (&(task, cap), finding) in self.rows.iter().zip(findings) {
            if show_steps {
                writeln!(
                    out,
                    "  Task #{}   {}@{}   {}",
                    task.id,
                    cap.name(),
                    cap.version(),
                    Progress::read(task, cap).name()
                )?;
                if matches!(finding, Finding::Unverified) {
                    writeln!(out, "    {}", check::unverified_hint(task))?;
                    continue;
                }
            }
            if show_steps {
                prose(out, &format!("  {}", finding.text(cap)))?;
            } else {
                writeln!(out, "  {}", finding.text(cap))?;
            }
        }
        if mixed == Some(true) {
            writeln!(
                out,
                "  Different running systems across observations. Inspect individual baselines."
            )?;
        }
        Ok(())
    }

    // This is a one-way report. No action input, disclosure permission,
    // serialized storage record or task text belongs in the public format.
    pub(super) fn summary_json(&self) -> serde_json::Value {
        let tracking = self.group.tracking.as_ref().map(|t| {
            let (phase, baseline) = match &t.phase {
                Phase::Before(_) => ("baseline", self.group.id),
                Phase::Live(id) => ("live", *id),
                Phase::After(id) => ("after_reboot", *id),
                Phase::Recovery(id) => ("recovery", *id),
            };
            json!({"phase": phase, "baseline": baseline})
        });
        let (findings, mixed) = self.observations();
        let steps = self
            .rows
            .iter()
            .zip(findings)
            .map(|(&(task, cap), finding)| {
                json!({
                    "task": task.id,
                    "capability": cap.name(),
                    "version": cap.version(),
                    "progress": Progress::read(task, cap).name(),
                    "finding": finding,
                })
            })
            .collect::<Vec<_>>();
        json!({
            "kind": "saved_check",
            "schema": 1,
            "check": self.group.id,
            "tracking": tracking,
            "mixed_running_systems": mixed,
            "progress": {
                "verified": self.verified,
                "pending": self.pending.len(),
                "blocked": self.blocked,
                "closed_without_verification": self.closed,
            },
            "steps": steps,
        })
    }

    fn json(&self, out: &mut impl Write) -> Result<()> {
        serde_json::to_writer(&mut *out, &self.summary_json())?;
        Ok(writeln!(out)?)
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
            && check.group.tracking.is_none()
            && check
                .rows
                .iter()
                .map(|(t, c)| (t.id, c))
                .eq(rows.iter().map(|(t, c)| (t.id, c))),
        "check history changed; inspect pikanix plan history"
    );
    check.findings(out)?;
    if let Some(previous) = super::diff::previous_ordinary(&snapshot.checks, check.group) {
        writeln!(
            out,
            "Previous matching check #{previous}: pikanix plan diff --previous {id}"
        )?;
        writeln!(
            out,
            "Resuming this check keeps its saved observations; run a new check to observe again."
        )?;
    }
    writeln!(out, "Details: pikanix plan report --check {id}")?;
    Ok(())
}

// Report at most the latest check and one older interruption. The hint
// is a way back to the review, never a claim that dispatch is permitted.
// Return true to defer proposing another check.
pub(in crate::cli) fn overview(
    out: &mut impl Write,
    snapshot: Option<&PlanningSnapshot>,
    denied: impl Fn(Capability) -> bool,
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
            .group
            .tracking
            .as_ref()
            .is_some_and(|t| boot.as_ref().is_some_and(|now| now != &t.boot));
        if index > 0 && (older || !saved.unfinished()) {
            continue;
        }
        let all_denied = saved.group.tracking.is_none()
            && !saved.pending.is_empty()
            && saved.pending.iter().all(|(_, cap)| denied(*cap));
        if index > 0 && all_denied && saved.blocked == 0 {
            continue;
        }
        saved.progress(out)?;
        if index == 0 {
            saved.findings(out)?;
        }
        writeln!(
            out,
            "  View with pikanix plan report --check {}",
            saved.group.id
        )?;
        if let Some(t) = saved.group.tracking.as_ref() {
            if older && saved.unfinished() {
                writeln!(out, "  Earlier boot. Missing observations remain unknown.")?;
            }
            let baseline = match t.phase {
                Phase::Before(_) => saved.group.id,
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
            // Only owner-managed tasks are pending. Do not change their
            // saved progress when the current policy has changed.
            if let Some((task, cap)) = saved.pending.iter().find(|(_, cap)| denied(*cap)) {
                writeln!(
                    out,
                    "  {} pending steps currently denied. Inspect with pikanix policy explain {} {} --version {}",
                    if all_denied { "All" } else { "Some" },
                    task.id,
                    cap.name(),
                    cap.version()
                )?;
                if all_denied {
                    if saved.blocked > 0 {
                        return Ok(true);
                    }
                    // Look past this group for an earlier interruption.
                    continue;
                }
            }
            writeln!(
                out,
                "  Review pending steps with pikanix plan resume {}",
                saved.group.id
            )?;
        }
        if !older && saved.unfinished() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn saved_tasks(store: &Store) -> Result<Option<PlanningSnapshot>> {
    Ok(store.existing_snapshot()?.filter(|s| !s.tasks.is_empty()))
}

pub(super) fn list(out: &mut impl Write) -> Result<()> {
    let saved = saved_tasks(&Store::local()?)?;
    let Some(snapshot) = saved.filter(|s| !s.checks.is_empty()) else {
        writeln!(out, "No saved checks. Start one with pikanix plan check.")?;
        return Ok(());
    };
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

pub(super) fn report(out: &mut impl Write, id: Option<u64>, as_json: bool) -> Result<()> {
    let snapshot = Store::local()?.planning_snapshot()?;
    let saved = select(&snapshot, id, false)?;
    if as_json {
        saved.json(out)
    } else {
        saved.report(out)
    }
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

// Preview and review must select the same tasks from the same snapshot.
// A declined or blocked resume never falls back to a replacement check.
pub(super) fn matching<'a>(
    snapshot: &'a PlanningSnapshot,
    caps: &[Capability],
) -> Result<Option<Check<'a>>> {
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
                return Ok(Some(saved));
            }
        }
    }
    Ok(None)
}

pub(super) fn preview_operation(
    out: &mut impl Write,
    store: &Store,
    cap: Capability,
) -> Result<()> {
    if cap.read_only() {
        return preview_check(out, store, &[cap], true);
    }
    let saved = store.existing_snapshot()?;
    let access = crate::nixos::permitted_capabilities().ok();
    writeln!(out, "Preview only. No task, approval or operation started.")?;
    super::preview(out, &[cap])?;
    preview_permission(out, saved.as_ref(), access.as_deref(), cap)
}

fn preview_permission(
    out: &mut impl Write,
    saved: Option<&PlanningSnapshot>,
    access: Option<&[Capability]>,
    cap: Capability,
) -> Result<()> {
    let rules = saved.map_or(&[][..], |s| s.rules.as_slice());
    writeln!(
        out,
        "  NixOS: {}   Manual: {}",
        crate::cli::capability::permission(access, cap),
        crate::domain::policy::preference_for(rules, None, cap).name()
    )?;
    Ok(())
}

pub(super) fn preview_check(
    out: &mut impl Write,
    store: &Store,
    caps: &[Capability],
    reuse: bool,
) -> Result<()> {
    let snapshot = store.existing_snapshot()?;
    let saved = match &snapshot {
        Some(history) if reuse => matching(history, caps)?,
        _ => None,
    };
    writeln!(
        out,
        "Preview only. No tasks created, permissions granted or checks run."
    )?;
    if let Some(check) = &saved {
        check.progress(out)?;
        check.directions(out)?;
        writeln!(
            out,
            "Only pending owner steps can run. See pikanix plan report --check {}",
            check.group.id
        )?;
    } else {
        writeln!(
            out,
            "Running this check would create {} new owner task{}.",
            caps.len(),
            if caps.len() == 1 { "" } else { "s" }
        )?;
    }
    writeln!(
        out,
        "Read-only. Results would be saved locally.\nAccess and approval are checked again at execution."
    )?;
    let access = crate::nixos::permitted_capabilities().ok();
    for (index, &cap) in caps.iter().enumerate() {
        writeln!(out, "{}@{}   {}", cap.name(), cap.version(), cap.resource())?;
        prose(out, &format!("  {}", cap.description()))?;
        if let Some(check) = &saved {
            let (task, _) = check.rows[index];
            writeln!(out, "  Task {}   {}", task.id, check::status(task))?;
            if !matches!(Progress::read(task, cap), Progress::Pending) {
                if task.status() == Status::NeedsReview {
                    crate::cli::task::review_hint(out, task)?;
                }
                continue;
            }
        }
        preview_permission(out, snapshot.as_ref(), access.as_deref(), cap)?;
    }
    Ok(())
}

pub(super) fn resume_saved(
    out: &mut impl Write,
    store: &Store,
    snapshot: &PlanningSnapshot,
    saved: Check<'_>,
) -> Result<()> {
    saved.report(out)?;
    if let Some(t) = saved.group.tracking.as_ref() {
        let baseline = match t.phase {
            Phase::Before(_) => saved.group.id,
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
    // Only a managed intent binds the group. A prior approval alone
    // must not prevent starting on this boot's new running system.
    if saved.group.tracking.is_some()
        && saved
            .rows
            .iter()
            .any(|&(task, cap)| plan::check_action(task, cap).is_some())
    {
        let current = crate::nixos::current_system().with_context(|| {
            format!(
                "cannot verify the running system; inspect pikanix plan report --check {}",
                saved.group.id
            )
        })?;
        saved.group.check_system(&snapshot.tasks, Some(&current))?;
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
        saved.group.id
    )?;
    if !check::confirm(out)? {
        writeln!(out, "Check unchanged.")?;
        return Ok(());
    }
    writeln!(out, "Resuming check #{}", saved.group.id)?;
    let result = check::execute(out, store, snapshot.identity, saved.pending.into_iter());
    if saved.group.tracking.is_none() {
        show_result(out, store, snapshot.identity, saved.group.id, &saved.rows)?;
    }
    result?;
    ensure!(
        saved.blocked == 0,
        "some checks remain blocked; inspect pikanix plan history"
    );
    Ok(())
}
