//! Local comparison only. No evaluation, Nix invocation or task mutation.
use crate::nixos::{
    closure::Closure,
    config::{Config, Installed},
};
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
pub(super) fn service_change([a, b]: [&Config; 2], name: &str) -> String {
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
    let [a, b] = declarations(before, after)?;
    writeln!(
        out,
        "Unverified NixOS declarations (no evaluation, build or activation)"
    )?;
    changes(out, &a, &b, all)
}

pub(super) fn source(out: &mut impl Write, label: &str, system: &Installed) -> Result<()> {
    writeln!(
        out,
        "{label} declared configuration revision: {}\n{label} declared flake.lock SHA-256: {}",
        system.revision.as_deref().unwrap_or("unknown"),
        system.lock.as_deref().unwrap_or("unknown")
    )?;
    Ok(())
}

fn identifier_match(a: Option<&str>, b: Option<&str>) -> &'static str {
    match (a, b) {
        (Some(a), Some(b)) if a == b => "match",
        (Some(_), Some(_)) => "different",
        _ => "unknown",
    }
}

#[test]
fn missing_declarations_are_unknown_even_on_both_sides() {
    let a = Some("a");
    let b = Some("b");
    for pair in [(a, None), (None, b), (None, None)] {
        assert_eq!(identifier_match(pair.0, pair.1), "unknown");
    }
    assert_eq!(identifier_match(a, a), "match");
    assert_eq!(identifier_match(a, b), "different");
}

pub(super) fn sources(out: &mut impl Write, [first, second]: &[Installed; 2]) -> Result<()> {
    writeln!(
        out,
        "Declarations read from local NixOS outputs. Revision: {}. Lock digest: {}.",
        identifier_match(first.revision.as_deref(), second.revision.as_deref()),
        identifier_match(first.lock.as_deref(), second.lock.as_deref())
    )?;
    source(out, "Before", first)?;
    source(out, "After", second)?;
    writeln!(
        out,
        "Current checkout and effective build inputs: unverified. Publisher and bootability not checked."
    )?;
    Ok(())
}

pub(super) fn installed(
    out: &mut impl Write,
    before: &Path,
    after: &Path,
    all: bool,
) -> Result<()> {
    let [a, b] = read_installed(out, before, after)?;
    changes(out, &a.config, &b.config, all)
}

fn read_installed(out: &mut impl Write, before: &Path, after: &Path) -> Result<[Installed; 2]> {
    let outputs = [Installed::read(before)?, Installed::read(after)?];
    sources(out, &outputs)?;
    Ok(outputs)
}

// An activation already shows the runtime baseline, comparison base and
// candidate. Do not label a different boot profile as another baseline.
pub(in crate::cli) fn installed_changes(
    out: &mut impl Write,
    before: &Path,
    after: &Path,
    all: bool,
) -> Result<()> {
    let [a, b] = read_installed(out, before, after)?;
    effects(out, &a.config, &b.config, all)
}

fn changes(out: &mut impl Write, a: &Config, b: &Config, all: bool) -> Result<()> {
    writeln!(out, "Baseline:  {}\nCandidate: {}", a.system, b.system)?;
    effects(out, a, b, all)
}

fn effects(out: &mut impl Write, a: &Config, b: &Config, all: bool) -> Result<()> {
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
    for (label, side, other) in [("Added", b, a), ("Removed", a, b)] {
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
