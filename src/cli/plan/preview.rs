//! Local comparison only. No evaluation, Nix invocation or task mutation.
use crate::nixos::{closure::Closure, config::Config};
use anyhow::{Context, Result};
use std::{io::Write, path::Path};

pub(super) fn run(out: &mut impl Write, before: &Path, after: &Path, all: bool) -> Result<()> {
    let current = Closure::read(before).context("cannot read the baseline closure")?;
    let candidate = Closure::read(after).context("cannot read the candidate closure")?;
    let added = candidate.unique_to(&current)?;
    let removed = current.unique_to(&candidate)?;
    writeln!(
        out,
        "Unverified NixOS export comparison (no build or activation)"
    )?;
    writeln!(
        out,
        "Baseline:  {}\nCandidate: {}",
        current.root, candidate.root
    )?;
    writeln!(
        out,
        "Closure NAR bytes: {} -> {}",
        current.nar_bytes(),
        candidate.nar_bytes()
    )?;
    writeln!(
        out,
        "Service and boot effects: Unknown. NAR sizes do not predict free disk space."
    )?;
    for (label, entries) in [("Added", added), ("Removed", removed)] {
        writeln!(out, "{label} Store paths: {}", entries.len())?;
        let limit = if all { entries.len() } else { 5 };
        for (size, path) in entries.iter().take(limit) {
            writeln!(out, "  {size} B  {path}")?;
        }
        if entries.len() > limit {
            writeln!(out, "  {} more (use --all)", entries.len() - limit)?;
        }
    }
    Ok(())
}

pub(super) fn declarations(before: &Path, after: &Path) -> Result<[Config; 2]> {
    let a = Config::read(before).context("cannot read baseline declarations")?;
    let b = Config::read(after).context("cannot read candidate declarations")?;
    anyhow::ensure!(
        a.system != b.system || a == b,
        "inconsistent declarations for one system path"
    );
    Ok([a, b])
}

// Limit diagnosis to the requested unit. Other names, target lists and
// Store paths are available separately through the full preview.
pub(super) fn service_change([a, b]: &[Config; 2], name: &str) -> String {
    match (a.services.get(name), b.services.get(name)) {
        (None, Some(_)) => "added".into(),
        (Some(_), None) => "removed".into(),
        (None, None) => "absent from both exports".into(),
        (Some(x), Some(y)) if x == y => "unchanged".into(),
        (Some(x), Some(y)) => {
            let fields: Vec<_> = [
                (x.unit != y.unit, "unit"),
                (x.wanted_by != y.wanted_by, "wantedBy"),
                (x.required_by != y.required_by, "requiredBy"),
            ]
            .into_iter()
            .filter_map(|(changed, field)| changed.then_some(field))
            .collect();
            format!("changed {}", fields.join(", "))
        }
    }
}

pub(super) fn configuration(
    out: &mut impl Write,
    before: &Path,
    after: &Path,
    all: bool,
) -> Result<()> {
    let targets = |names: &std::collections::BTreeSet<String>| {
        if names.is_empty() {
            "none".to_owned()
        } else {
            names
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    let [a, b] = declarations(before, after)?;
    writeln!(
        out,
        "Unverified NixOS declarations (no evaluation, build or activation)"
    )?;
    writeln!(out, "Baseline:  {}\nCandidate: {}", a.system, b.system)?;
    for (name, left, right) in [
        ("Loader", a.boot.loader.as_str(), b.boot.loader.as_str()),
        ("Kernel", &a.boot.kernel, &b.boot.kernel),
        (
            "Initrd",
            a.boot.initrd.as_deref().unwrap_or("disabled"),
            b.boot.initrd.as_deref().unwrap_or("disabled"),
        ),
    ] {
        if left != right {
            writeln!(out, "{name}: {left} -> {right}")?;
        }
    }
    writeln!(
        out,
        "Next boot: unknown. Service declarations do not predict runtime state."
    )?;
    let limit = if all { usize::MAX } else { 5 };
    for (label, side, other) in [("Added", &b, &a), ("Removed", &a, &b)] {
        let packages = side
            .packages
            .difference(&other.packages)
            .collect::<Vec<_>>();
        writeln!(out, "{label} system packages: {}", packages.len())?;
        for path in packages.iter().take(limit) {
            writeln!(out, "  {path}")?;
        }
        omitted(out, packages.len(), limit)?;
        let services = side
            .services
            .iter()
            .filter(|(name, _)| !other.services.contains_key(*name))
            .collect::<Vec<_>>();
        writeln!(out, "{label} services: {}", services.len())?;
        for (name, unit) in services.iter().take(limit) {
            writeln!(out, "{label} service: {name}")?;
            if all {
                writeln!(
                    out,
                    "  Unit: {}\n  Wanted by: {}\n  Required by: {}",
                    unit.unit,
                    targets(&unit.wanted_by),
                    targets(&unit.required_by)
                )?;
            }
        }
        omitted(out, services.len(), limit)?;
    }
    let changed = a
        .services
        .iter()
        .filter_map(|(name, old)| {
            let new = b.services.get(name)?;
            (old != new).then_some((name, old, new))
        })
        .collect::<Vec<_>>();
    writeln!(out, "Changed services: {}", changed.len())?;
    for (name, old, new) in changed.iter().take(limit) {
        writeln!(out, "Changed service: {name}")?;
        if old.unit != new.unit {
            writeln!(out, "  Unit: {} -> {}", old.unit, new.unit)?;
        }
        for (label, from, to) in [
            ("Wanted by", &old.wanted_by, &new.wanted_by),
            ("Required by", &old.required_by, &new.required_by),
        ] {
            if from != to {
                writeln!(out, "  {label}: {} -> {}", targets(from), targets(to))?;
            }
        }
    }
    omitted(out, changed.len(), limit)
}

fn omitted(out: &mut impl Write, count: usize, limit: usize) -> Result<()> {
    if count > limit {
        writeln!(out, "  {} more (use --all)", count - limit)?;
    }
    Ok(())
}
