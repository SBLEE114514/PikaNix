//! Compare saved observations in the requested order. The tasks in one
//! group may have finished at different times.
use crate::{
    application::{
        compare::{Difference, Presence, difference},
        plan,
    },
    cli::report::source_name,
    domain::{
        action::Step,
        capability::Capability,
        evidence::{Facts, system_path},
        task::Task,
    },
    nixos::closure::Closure,
    storage::json::{CheckGroup, Store},
};
use anyhow::{Context, Result, ensure};
use std::{fmt::Display, io::Write, path::Path};

pub(super) fn run(
    out: &mut impl Write,
    pair: Option<(u64, u64)>,
    candidate: Option<&Path>,
) -> Result<()> {
    let snapshot = Store::local()?.planning_snapshot()?;
    let (before, after) = match (pair, snapshot.checks.as_slice()) {
        (Some(ids), _) => ids,
        (None, [.., first, second]) => (first.id, second.id),
        _ => anyhow::bail!("need two saved checks; inspect pikanix plan history"),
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
    let expected = candidate.map(Closure::read).transpose()?.map(|c| c.root);
    writeln!(
        out,
        "Check #{before} -> Check #{after} (saved observations, no live queries)"
    )?;
    for cap in plan::OPTIONS {
        let lookup = |group: &CheckGroup| {
            let &(id, _) = group.steps.iter().find(|s| s.1 == cap)?;
            snapshot.tasks.get(id as usize - 1)
        };
        let (old, new) = (lookup(first), lookup(second));
        if cap == Capability::Generations
            && let Some(root) = &expected
        {
            compare_candidate(out, after, new, root)?;
        }
        if old.is_none() && new.is_none() {
            continue;
        }
        writeln!(out, "\n{}@{}", cap.name(), cap.version())?;
        match (observation(old, cap), observation(new, cap)) {
            (Some((left, Some(x))), Some((right, Some(y)))) => {
                if cap == Capability::Generations {
                    running(out, left, right)?;
                }
                compare(out, x, y)?;
            }
            (Some((left, None)), Some((right, None))) if cap == Capability::CurrentSystem => {
                running(out, left, right)?;
            }
            _ => writeln!(
                out,
                "Unknown (need matching verified data from both checks)"
            )?,
        }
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
    Ok(())
}

fn compare_candidate(
    out: &mut impl Write,
    after: u64,
    task: Option<&Task>,
    root: &str,
) -> Result<()> {
    writeln!(out, "\nUnverified export root: {root}")?;
    write!(out, "Check #{after} against candidate: ")?;
    let Some((
        baseline,
        Some(Facts::Generations {
            booted,
            profile,
            candidate,
            ..
        }),
    )) = observation(task, Capability::Generations)
    else {
        return Ok(writeln!(out, "Unknown (need verified system generations)")?);
    };
    writeln!(out, "saved paths only")?;
    for (label, path) in [
        ("Booted", booted.as_deref()),
        ("Running", Some(baseline)),
        ("System profile", profile.as_deref()),
        ("Boot entry", candidate.as_ref().map(|(_, p)| p.as_str())),
    ] {
        let result = match path {
            Some(p) if p == root => "match",
            Some(p) if system_path(p).is_ok() => "different",
            _ => "Unknown",
        };
        writeln!(out, "  {label}: {result}")?;
    }
    writeln!(out, "  Next boot: unknown")?;
    Ok(())
}

fn observation(task: Option<&Task>, cap: Capability) -> Option<(&str, Option<&Facts>)> {
    let action = plan::check_action(task?, cap).filter(|a| a.latest() == Step::Verified)?;
    Some((
        action.intent.baseline.as_str(),
        action.execution.as_ref()?.facts.as_ref(),
    ))
}

fn running(out: &mut impl Write, before: &str, after: &str) -> Result<()> {
    field(
        out,
        "Running",
        system_path(before).ok().map(|_| before),
        system_path(after).ok().map(|_| after),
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
        Ok(Difference::Services {
            omitted: [0, 0],
            units,
            ..
        }) => {
            let mut added = Vec::new();
            let mut removed = Vec::new();
            for (name, presence) in units {
                match presence {
                    Presence::New(_) => added.push(name),
                    Presence::Gone(_) => removed.push(name),
                    _ => {}
                }
            }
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
                .map(|s| (s.to_string(), ServiceResult::Unknown))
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
        };
        let text = render(&space(u128::MAX, Some(10)), &space(0, None));
        assert!(text.contains("340282366920938463463374607431768211455 -> 0"));
        assert!(text.contains("Store allocated estimate (B): Unknown"));
    }
}
