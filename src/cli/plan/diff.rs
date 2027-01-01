//! Compare saved observations in the requested order. The tasks in one
//! group may have finished at different times.
use super::preview;
use crate::{
    application::{
        compare::{Difference, Presence, difference},
        plan,
        plan::tracking::{Phase, observation},
    },
    cli::report::{service_result, source_name},
    domain::{
        capability::Capability,
        evidence::{CriticalState, Facts, system_output},
        task::Task,
    },
    nixos::{
        closure::Closure,
        config::{Config, Installed},
    },
    storage::json::{CheckGroup, PlanningSnapshot, Store},
};
use anyhow::{Context, Result, ensure};
use std::{fmt::Display, io::Write, path::Path};

pub(super) enum Declarations<'a> {
    Exports(&'a Path, &'a Path),
    Store,
}

pub(super) enum Selection {
    Pair(u64, u64),
    Last,
    Previous(Option<u64>),
}

pub(super) fn run(
    out: &mut impl Write,
    selection: Selection,
    candidate: Option<&Path>,
    declarations: Option<Declarations<'_>>,
) -> Result<()> {
    let snapshot = Store::local()?.planning_snapshot()?;
    let (before, after) = match selection {
        Selection::Pair(before, after) => (before, after),
        Selection::Last => match snapshot.checks.as_slice() {
            [.., first, second] => (first.id, second.id),
            _ => anyhow::bail!("need two saved checks; inspect pikanix plan history"),
        },
        Selection::Previous(anchor) => {
            let anchor = match anchor {
                Some(id) => snapshot
                    .checks
                    .iter()
                    .find(|g| g.id == id)
                    .with_context(|| {
                        format!("unknown check #{id}; inspect pikanix plan history")
                    })?,
                None => snapshot
                    .checks
                    .last()
                    .context("need two saved checks; inspect pikanix plan history")?,
            };
            ensure!(
                anchor.tracking.is_none(),
                "check #{} records a tracked change; inspect pikanix plan report --check {}",
                anchor.id,
                anchor.id
            );
            let previous = previous_ordinary(&snapshot.checks, anchor).with_context(|| {
                format!(
                    "no earlier ordinary check matches check #{}; inspect pikanix plan history",
                    anchor.id
                )
            })?;
            (previous, anchor.id)
        }
    };
    ensure!(before != after, "choose two different checks");
    let group = |id| {
        snapshot
            .checks
            .iter()
            .find(|g| g.id == id)
            .with_context(|| format!("unknown check #{id}; inspect pikanix plan history"))
    };
    let (first, second) = (group(before)?, group(after)?);
    // Complete both reads before printing any association. The local
    // Store path is taken exclusively from a verified generation record.
    let groups = [first, second];
    let mut installed = None;
    let related = match declarations {
        Some(Declarations::Exports(left, right)) => {
            let exports = preview::declarations(left, right)?;
            Some(related_services(
                &snapshot.tasks,
                groups,
                exports.each_ref(),
                true,
            )?)
        }
        Some(Declarations::Store) => {
            let (pair, related) = store_declarations(&snapshot.tasks, groups)?;
            installed = Some(pair);
            Some(related)
        }
        None => None,
    };
    let supplied = candidate.map(Closure::read).transpose()?.map(|c| c.root);
    let expected = match (&first.tracking, &second.tracking) {
        (Some(a), Some(b)) if b.phase.follows(before) => {
            let Phase::Before(root) = &a.phase else {
                anyhow::bail!("invalid tracked baseline");
            };
            ensure!(
                supplied.as_ref().is_none_or(|other| other == root),
                "candidate differs from the tracked path"
            );
            Some(root)
        }
        _ => supplied.as_ref(),
    };
    if let Some(pair) = &installed {
        writeln!(
            out,
            "Check #{before} -> Check #{after} (saved observations and local system declarations)"
        )?;
        preview::sources(out, pair)?;
    } else {
        writeln!(
            out,
            "Check #{before} -> Check #{after} (saved observations, no live queries)"
        )?;
    }
    if let (Some(a), Some(b)) = (&first.tracking, &second.tracking) {
        writeln!(
            out,
            "{}",
            if a.boot == b.boot {
                "Same boot"
            } else {
                "Different boots"
            }
        )?;
    }
    for cap in plan::OPTIONS {
        let [old, new] = [first, second].map(|g| g.task(&snapshot.tasks, cap));
        if cap == Capability::Generations
            && let Some(root) = expected
        {
            writeln!(out, "\nUnverified candidate path: {root}")?;
            compare_candidate(out, after, new, root)?;
        }
        if old.is_none() && new.is_none() {
            continue;
        }
        writeln!(out, "\n{}@{}", cap.name(), cap.version())?;
        compare_check(out, &snapshot.tasks, first, second, cap)?;
        for (id, task) in [(before, old), (after, new)] {
            if let Some(t) = task {
                write!(out, "Check #{id} evidence: pikanix ")?;
                match plan::check_action(t, cap) {
                    Some(a) => writeln!(out, "action show {} {}", t.id, a.intent.id)?,
                    None => writeln!(out, "task show {}", t.id)?,
                }
            }
        }
    }
    if let Some(related) = related {
        show_related(out, related, installed.as_ref())?;
    }
    Ok(())
}

fn store_declarations(
    tasks: &[Task],
    groups: [&CheckGroup; 2],
) -> Result<([Installed; 2], RelatedServices)> {
    let [first, second] = groups;
    let path = |group: &CheckGroup| {
        group
            .observed(tasks, Capability::Generations)
            .map(|(system, _)| Path::new(system))
            .context("need verified system generations from both checks")
    };
    let paths = [path(first)?, path(second)?];
    let pair = [Installed::read(paths[0])?, Installed::read(paths[1])?];
    let related = related_services(tasks, groups, pair.each_ref().map(|s| &s.config), false)?;
    Ok((pair, related))
}

pub(super) fn compare_store(
    out: &mut impl Write,
    tasks: &[Task],
    groups: [&CheckGroup; 2],
) -> Result<()> {
    let (pair, related) = store_declarations(tasks, groups)?;
    preview::sources(out, &pair)?;
    show_related(out, related, Some(&pair))
}

fn show_related(
    out: &mut impl Write,
    related: RelatedServices,
    installed: Option<&[Installed; 2]>,
) -> Result<()> {
    let label = if installed.is_some() {
        "System declarations"
    } else {
        "Unverified declarations"
    };
    writeln!(out, "\n{label} for newly failed services")?;
    if let Some(changes) = related.failed {
        if changes.is_empty() {
            writeln!(out, "  No newly failed services to compare.")?;
        }
        for change in changes {
            writeln!(out, "  {change}")?;
        }
    } else {
        writeln!(out, "  Unknown (need two complete failed service lists).")?;
    }
    if !related.critical.is_empty() {
        writeln!(out, "{label} for changed critical services")?;
        for change in related.critical {
            writeln!(out, "  {change}")?;
        }
    }
    if let Some([a, b]) = installed {
        writeln!(
            out,
            "Cause unverified. Inspect the full changes with pikanix plan preview --from-store '{}' '{}' --all",
            a.config.system, b.config.system
        )?;
    } else {
        writeln!(
            out,
            "Cause unverified. Inspect the full changes with pikanix plan preview --config BEFORE.json AFTER.json --all"
        )?;
    }
    Ok(())
}

struct RelatedServices {
    failed: Option<Vec<String>>,
    critical: Vec<String>,
}

// Only associate declarations with observations at the same path. A
// declaration cannot fill a missing runtime fact.
fn related_services(
    tasks: &[Task],
    groups: [&CheckGroup; 2],
    exports: [&Config; 2],
    require_failures: bool,
) -> Result<RelatedServices> {
    for (group, export) in groups.into_iter().zip(exports) {
        let (generation, _) = group
            .observed(tasks, Capability::Generations)
            .context("need verified generations from both checks")?;
        ensure!(
            generation == export.system,
            "declarations must match both observed running paths in check #{}",
            group.id
        );
    }
    let declaration = |name: &str| format!("{name}: {}", preview::service_change(exports, name));
    // Only the observations used by this comparison must match the two
    // roots. An unrelated unpaired read stays visible as missing evidence.
    let pair = |cap| -> Result<Option<[&Facts; 2]>> {
        let [Some((old, a)), Some((new, b))] = groups.map(|g| g.observed(tasks, cap)) else {
            return Ok(None);
        };
        ensure!(
            old == exports[0].system && new == exports[1].system,
            "declarations must match both observed running paths for {}",
            cap.name()
        );
        Ok(Some([a, b]))
    };
    let failed = if let Some([a, b]) = pair(Capability::FailedServices)?
        && let Difference::Services {
            omitted: [0, 0],
            units,
            ..
        } = difference(a, b)?
    {
        Some(
            units
                .into_iter()
                .filter(|(_, presence)| matches!(presence, Presence::New(_)))
                .map(|(name, _)| declaration(name))
                .collect(),
        )
    } else {
        ensure!(
            !require_failures,
            "need complete failed service lists to compare declarations"
        );
        None
    };
    let mut critical = Vec::new();
    if let Some([left, right]) = pair(Capability::CriticalServices)?
        && let Difference::Critical(units) = difference(left, right)?
    {
        for (name, states) in units {
            // A selection change cannot establish a change of state.
            if let [Some(a), Some(b)] = states
                && a != b
                && ![a, b].contains(&CriticalState::Unknown)
            {
                critical.push(declaration(name));
            }
        }
    }
    Ok(RelatedServices { failed, critical })
}

// The interactive result keeps the evidence links and long path-to-path
// comparisons in plan diff. Never infer a successor from adjacent task IDs.
pub(super) fn verification(
    out: &mut impl Write,
    snapshot: &PlanningSnapshot,
    first: &CheckGroup,
    second: &CheckGroup,
    root: &str,
) -> Result<()> {
    let (before, after) = (first.id, second.id);
    let tasks = &snapshot.tasks;
    let cap = Capability::Generations;
    writeln!(
        out,
        "Check #{before} -> Check #{after} (saved observations)"
    )?;
    compare_candidate(out, after, second.task(tasks, cap), root)?;
    let original = first.observed(tasks, cap);
    let current = second.observed(tasks, cap);
    writeln!(
        out,
        "Running vs baseline: {}",
        path_match(original.map(|o| o.0), current.map(|o| o.0))
    )?;
    if let Some((
        _,
        Facts::Generations {
            generation: Some(n),
            ..
        },
    )) = original
    {
        writeln!(
            out,
            "Baseline profile generation: {n} (availability unverified)"
        )?;
    }
    writeln!(out, "Configuration source and application data: unverified")?;
    let services = Capability::FailedServices;
    // A missing reference or a partial list prevents set comparison,
    // but the executor's count for this observation still stands.
    if let Some((_, Facts::FailedServices { total, units })) = second.observed(tasks, services) {
        write!(out, "Check #{after} failed services: {total}")?;
        let omitted = total - units.len();
        if omitted != 0 {
            let noun = if omitted == 1 { "name" } else { "names" };
            write!(out, " ({omitted} {noun} omitted)")?;
        }
        if *total > 0
            && let Some(task) = second.task(tasks, services)
            && let Some(action) = plan::check_action(task, services)
        {
            write!(
                out,
                "   Evidence: pikanix action show {} {}",
                task.id, action.intent.id
            )?;
        }
        writeln!(out)?;
    }
    writeln!(out, "Service changes since baseline #{before}")?;
    compare_services(out, tasks, first, second)?;
    if let Some(previous) = previous(snapshot, before, after) {
        writeln!(out, "Service changes since check #{}", previous.id)?;
        compare_services(out, tasks, previous, second)?;
        writeln!(
            out,
            "Previous comparison: pikanix plan diff {} {after}",
            previous.id
        )?;
    }
    writeln!(
        out,
        "Baseline comparison: pikanix plan diff {before} {after}"
    )?;
    Ok(())
}

pub(super) fn previous(
    snapshot: &PlanningSnapshot,
    before: u64,
    after: u64,
) -> Option<&CheckGroup> {
    snapshot
        .checks
        .iter()
        .rev()
        .find(|g| g.id < after && g.tracking.as_ref().is_some_and(|t| t.phase.follows(before)))
}

// Find the newest earlier ordinary check with the same ordered steps.
// A tracked check pins its own baseline and boot, so it never supplies an
// ordinary comparison point. The caller rejects a tracked anchor first.
pub(super) fn previous_ordinary(groups: &[CheckGroup], anchor: &CheckGroup) -> Option<u64> {
    groups
        .iter()
        .rev()
        .filter(|g| g.id < anchor.id && g.tracking.is_none())
        .find(|g| g.same_steps(anchor))
        .map(|g| g.id)
}

fn compare_services(
    out: &mut impl Write,
    tasks: &[Task],
    first: &CheckGroup,
    second: &CheckGroup,
) -> Result<()> {
    compare_check(out, tasks, first, second, Capability::FailedServices)?;
    if second.critical() {
        compare_check(out, tasks, first, second, Capability::CriticalServices)?;
    }
    Ok(())
}

fn compare_check(
    out: &mut impl Write,
    tasks: &[Task],
    first: &CheckGroup,
    second: &CheckGroup,
    cap: Capability,
) -> Result<()> {
    let [old, new] = [first, second].map(|g| g.task(tasks, cap));
    let mut mixed = false;
    if matches!(
        cap,
        Capability::FailedServices | Capability::CriticalServices
    ) {
        for group in [first, second] {
            let reason = match mixed_systems(group, tasks, cap) {
                Ok(false) => continue,
                Ok(true) => "observed different running systems for generations and services",
                Err(_) => "has an invalid running system path",
            };
            writeln!(out, "Unknown (Check #{} {reason})", group.id)?;
            mixed = true;
        }
    }
    match (
        old.and_then(|t| observation(t, cap)),
        new.and_then(|t| observation(t, cap)),
    ) {
        _ if mixed => {}
        (Some((left, Some(x))), Some((right, Some(y)))) => {
            if cap == Capability::Generations {
                running(out, left, right)?;
            }
            compare(out, x, y)?;
        }
        (Some((left, None)), Some((right, None))) if cap == Capability::CurrentSystem => {
            running(out, left, right)?;
        }
        _ => {
            if cap == Capability::CriticalServices {
                writeln!(out, "Critical system services")?;
                for group in [first, second] {
                    if let Some((path, facts)) = group.observed(tasks, cap) {
                        writeln!(
                            out,
                            "Check #{}: {}",
                            group.id,
                            crate::cli::report::summary(path, facts)
                        )?;
                    } else {
                        writeln!(out, "Check #{}: unknown (no verified selection)", group.id)?;
                    }
                }
            }
            writeln!(
                out,
                "Unknown (need matching verified data from both checks)"
            )?;
        }
    }
    Ok(())
}

pub(super) fn path_match(expected: Option<&str>, observed: Option<&str>) -> &'static str {
    relation(
        expected
            .zip(observed)
            .and_then(|(a, b)| crate::cli::report::matches_running(a, b)),
    )
}

fn relation(same: Option<bool>) -> &'static str {
    match same {
        Some(true) => "match",
        Some(false) => "different",
        None => "Unknown",
    }
}

fn compare_candidate(
    out: &mut impl Write,
    after: u64,
    task: Option<&Task>,
    root: &str,
) -> Result<()> {
    write!(out, "Check #{after} against candidate: ")?;
    let Some(paths) = candidate_paths(task, root) else {
        return Ok(writeln!(out, "Unknown (need verified system generations)")?);
    };
    writeln!(out, "saved paths only")?;
    for (label, result) in ["Booted", "Running", "System profile", "Boot entry"]
        .into_iter()
        .zip(paths)
    {
        writeln!(out, "  {label}: {result}")?;
    }
    writeln!(out, "  Next boot: unknown")?;
    Ok(())
}

pub(super) fn candidate_paths(task: Option<&Task>, root: &str) -> Option<[&'static str; 4]> {
    candidate_matches(task, root).map(|paths| paths.map(relation))
}

pub(super) fn candidate_matches(task: Option<&Task>, root: &str) -> Option<[Option<bool>; 4]> {
    let (
        running,
        Some(Facts::Generations {
            booted,
            profile,
            candidate,
            ..
        }),
    ) = observation(task?, Capability::Generations)?
    else {
        return None;
    };
    Some(
        [
            booted.as_deref(),
            Some(running),
            profile.as_deref(),
            candidate.as_ref().map(|(_, path)| path.as_str()),
        ]
        .map(|path| crate::cli::report::matches_running(root, path?)),
    )
}

pub(super) fn mixed_systems(group: &CheckGroup, tasks: &[Task], cap: Capability) -> Result<bool> {
    let running = |cap| {
        let (path, _) = observation(group.task(tasks, cap)?, cap)?;
        Some(path)
    };
    let (Some(a), Some(b)) = (running(Capability::Generations), running(cap)) else {
        return Ok(false);
    };
    system_output(a)?;
    system_output(b)?;
    Ok(a != b)
}

fn running(out: &mut impl Write, before: &str, after: &str) -> Result<()> {
    field(
        out,
        "Running",
        system_output(before).ok().map(|_| before),
        system_output(after).ok().map(|_| after),
    )
}

fn field<T: Display>(
    out: &mut impl Write,
    label: &str,
    before: Option<T>,
    after: Option<T>,
) -> Result<()> {
    match (before, after) {
        (Some(a), Some(b)) => writeln!(out, "{label}: {a} -> {b}")?,
        _ => writeln!(out, "{label}: Unknown")?,
    }
    Ok(())
}

fn compare(out: &mut impl Write, before: &Facts, after: &Facts) -> Result<()> {
    match difference(before, after) {
        Ok(Difference::Generations {
            booted: [x, y],
            profile: [p, q],
            generation: [g, h],
            candidate,
        }) => {
            field(out, "Booted", x, y)?;
            field(out, "System profile", p, q)?;
            field(out, "Generation", g, h)?;
            let [a, b] = candidate
                .map(|c| c.map(|(source, path)| format!("{} {path}", source_name(source))));
            field(out, "Boot candidate", a, b)?;
            writeln!(out, "Next boot: unknown")?;
        }
        Ok(Difference::Critical(units)) => crate::cli::report::critical_changes(out, units)?,
        Ok(Difference::Services { totals: [0, 0], .. }) => {
            writeln!(out, "No failed services in either list.")?;
        }
        Ok(Difference::Services {
            omitted: [0, 0],
            units,
            ..
        }) => {
            let mut added = Vec::new();
            let mut removed = Vec::new();
            let mut both = Vec::new();
            for (name, presence) in units {
                match presence {
                    Presence::New(result) => {
                        added.push(format!("{name} ({})", service_result(&result)))
                    }
                    Presence::Gone(result) => {
                        removed.push(format!("{name} ({})", service_result(&result)))
                    }
                    Presence::Both(x, y) => both.push(format!(
                        "{name} ({} -> {})",
                        service_result(&x),
                        service_result(&y)
                    )),
                    _ => {}
                }
            }
            let any = !(added.is_empty() && removed.is_empty() && both.is_empty());
            for (label, entries) in [
                ("Newly failed", added),
                ("No longer listed as failed", removed),
            ] {
                let names = entries.join(", ");
                writeln!(
                    out,
                    "{label}: {}",
                    if names.is_empty() { "none" } else { &names }
                )?;
            }
            if !both.is_empty() {
                writeln!(out, "Listed in both: {}", both.join(", "))?;
            }
            if any {
                writeln!(
                    out,
                    "Cause unverified. Details reflect follow-up queries. Leaving the list does not prove recovery."
                )?;
            }
        }
        Ok(Difference::Services { .. }) => {
            writeln!(out, "Unknown (incomplete failed service lists)")?
        }
        Ok(Difference::Space {
            root,
            store,
            allocated: [old_allocated, allocated],
        }) => {
            for (path, [old, new]) in [("/", root), ("/nix/store", store)] {
                field(
                    out,
                    &format!("Filesystem {path} total (B)"),
                    old.map(|c| c.total),
                    new.map(|c| c.total),
                )?;
                field(
                    out,
                    &format!("Filesystem {path} available (B)"),
                    old.map(|c| c.available),
                    new.map(|c| c.available),
                )?;
            }
            field(
                out,
                "Store allocated estimate (B)",
                old_allocated,
                allocated,
            )?;
        }
        _ => writeln!(out, "Unknown")?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::evidence::{Capacity, ServiceResult};

    fn render(before: &Facts, after: &Facts) -> String {
        let mut out = Vec::new();
        compare(&mut out, before, after).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn missing_or_duplicate_service_names_prevent_both_set_differences() {
        let listed = |total, names: &[&str]| Facts::FailedServices {
            total,
            units: names
                .iter()
                .map(|s| (s.to_string(), ServiceResult::Unknown.into()))
                .collect(),
        };
        let full = listed(1, &["a.service"]);
        for partial in [
            listed(2, &["b.service"]),
            listed(2, &["b.service", "b.service"]),
        ] {
            for text in [render(&full, &partial), render(&partial, &full)] {
                assert!(text.contains("Unknown"));
                assert!(!text.contains(".service"));
            }
        }
        let changed = render(&full, &listed(1, &["b.service"]));
        assert!(changed.contains("Newly failed: b.service"));
        assert!(changed.contains("No longer listed as failed: a.service"));
    }

    #[test]
    fn generation_changes_do_not_prove_a_boot_target() {
        let generation = |generation| Facts::Generations {
            booted: None,
            profile: Some("profile".into()),
            generation: Some(generation),
            candidate: Some((
                crate::domain::evidence::BootSource::OneShot,
                "candidate".into(),
            )),
        };
        let text = render(&generation(43), &generation(41));
        assert!(text.contains("Generation: 43 -> 41"));
        assert!(text.contains("Boot candidate: EFI one-shot candidate -> EFI one-shot candidate"));
        assert!(text.contains("Next boot: unknown"));
        assert!(text.contains("Booted: Unknown"));
    }

    #[test]
    fn capacities_keep_full_precision_and_missing_estimates_stay_unknown() {
        let space = |available, allocated| Facts::Space {
            root: Some(Capacity {
                total: u128::MAX,
                available,
            }),
            store: None,
            allocated,
            gc_roots: None,
        };
        let text = render(&space(u128::MAX, Some(10)), &space(0, None));
        assert!(text.contains("340282366920938463463374607431768211455 -> 0"));
        assert!(text.contains("Store allocated estimate (B): Unknown"));
    }
}
