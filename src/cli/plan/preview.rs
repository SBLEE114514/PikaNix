//! Local comparison only. No evaluation, Nix invocation or task mutation.
use crate::nixos::{
    closure::Closure,
    config::{Config, Installed},
    environment::{Located, locate},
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

pub(super) fn why(out: &mut impl Write, export: &Path, target: &str) -> Result<()> {
    let closure = Closure::read(export).context("cannot read the export closure")?;
    // Build the whole chain before printing anything, so a missing target or a
    // broken export never leaves a partial explanation on stdout.
    let chain = closure.reference_chain(target)?;
    let edges = chain.len() - 1;
    writeln!(out, "Unverified NixOS export (no build or activation)")?;
    writeln!(out, "Only reference edges inside this export are shown.")?;
    writeln!(out, "Reference edges: {edges}")?;
    writeln!(out, "Root to target reference chain:")?;
    for path in chain {
        writeln!(out, "{path}")?;
    }
    Ok(())
}

pub(super) fn why_program(out: &mut impl Write, export: &Path, program: &str) -> Result<()> {
    why_program_at(out, export, program, &locate(program)?)
}

fn why_program_at(
    out: &mut impl Write,
    export: &Path,
    program: &str,
    located: &Located,
) -> Result<()> {
    let root = located.store_entry().map_err(|reason| {
        anyhow::anyhow!(
            "first executable {:?} resolves to {:?}, {reason}; no Store entry to trace and later PATH entries are not searched",
            located.path, located.resolved
        )
    })?;
    let target = root
        .to_str()
        .context("Store entry path is not valid UTF-8")?;
    // Render the shared export evidence first: an export or chain failure must
    // keep stdout empty, including the local observation printed above it.
    let mut evidence = Vec::new();
    why(&mut evidence, export, target)
        .with_context(|| format!("cannot trace located Store entry {root:?}"))?;
    writeln!(
        out,
        "Local observation for program {program:?} on this process's PATH (target not run):"
    )?;
    writeln!(out, "First executable: {:?}", located.path)?;
    writeln!(out, "Resolved path: {:?}", located.resolved)?;
    writeln!(out, "Store entry: {root:?}\n")?;
    out.write_all(&evidence)?;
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

#[test]
fn matching_declarations_do_not_verify_effective_build_inputs() {
    let outputs = ["first", "second"].map(|name| Installed {
        config: serde_json::from_value(serde_json::json!({
            "schema": 1,
            "system": format!("/nix/store/11111111111111111111111111111111-nixos-system-{name}"),
            "packages": [], "services": {},
            "boot": {"kernel": "/nix/store/22222222222222222222222222222222-kernel",
                     "initrd": null, "loader": "other"}
        }))
        .unwrap(),
        revision: Some("a".repeat(40)),
        lock: Some("1".repeat(64)),
    });
    let mut out = Vec::new();
    sources(&mut out, &outputs).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Revision: match. Lock digest: match."));
    assert!(text.contains("Current checkout and effective build inputs: unverified."));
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::OsStr,
        fs,
        os::unix::ffi::OsStrExt,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    const ROOT: &str = "/nix/store/11111111111111111111111111111111-nixos-system-why-test";
    const RG: &str = "/nix/store/99999999999999999999999999999999-ripgrep-15";

    fn export_file(contents: serde_json::Value) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "pikanix-why-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("export.json");
        fs::write(&path, contents.to_string()).unwrap();
        (dir, path)
    }

    #[test]
    fn program_observation_precedes_shared_export_evidence() {
        let (dir, export) = export_file(serde_json::json!({
            ROOT: {"narSize": 100, "references": [ROOT, RG]},
            RG: {"narSize": 20, "references": []},
        }));
        let located = Located {
            path: PathBuf::from("/tmp/first/rg"),
            resolved: PathBuf::from(format!("{RG}/bin/rg")),
        };
        let mut out = Vec::new();
        why_program_at(&mut out, &export, "rg", &located).unwrap();
        let text = String::from_utf8(out).unwrap();
        for part in [
            "Local observation for program \"rg\" on this process's PATH (target not run):",
            "First executable: \"/tmp/first/rg\"",
            &format!("Resolved path: \"{RG}/bin/rg\""),
            &format!("Store entry: \"{RG}\""),
            "Unverified NixOS export (no build or activation)",
            "Reference edges: 1",
        ] {
            assert!(text.contains(part), "{text}");
        }
        assert!(
            text.find("Local observation").unwrap() < text.find("Unverified NixOS export").unwrap()
        );
        assert_eq!(
            text.lines()
                .map(str::trim)
                .filter(|line| line.starts_with("/nix/store/"))
                .collect::<Vec<_>>(),
            [ROOT, RG]
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn program_query_failure_keeps_output_empty() {
        let (dir, export) = export_file(serde_json::json!({
            ROOT: {"narSize": 100, "references": [ROOT]},
        }));
        let located = Located {
            path: PathBuf::from("/tmp/first/rg"),
            resolved: PathBuf::from(format!("{RG}/bin/rg")),
        };
        let mut out = Vec::new();
        let error = why_program_at(&mut out, &export, "rg", &located).unwrap_err();
        assert!(out.is_empty());
        let message = format!("{error:#}");
        assert!(
            message.contains("not in this export") && message.contains(RG),
            "{message}"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn program_inside_store_without_entry_reports_that_reason_without_output() {
        let (dir, export) = export_file(serde_json::json!({
            ROOT: {"narSize": 100, "references": [ROOT, RG]},
            RG: {"narSize": 20, "references": []},
        }));
        for resolved in ["/nix/store/.links/bin/rg", "/nix/store/test-dir/bin/rg"] {
            let located = Located {
                path: PathBuf::from(resolved),
                resolved: PathBuf::from(resolved),
            };
            let mut out = Vec::new();
            let error = why_program_at(&mut out, &export, "rg", &located).unwrap_err();
            assert!(out.is_empty());
            let message = format!("{error:#}");
            assert!(
                message.contains("inside /nix/store without a recognizable Store entry"),
                "{message}"
            );
            assert!(!message.contains("outside /nix/store"), "{message}");
            assert!(!message.contains("Reference edges"), "{message}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn program_observation_escapes_control_and_non_utf8_paths() {
        let (dir, export) = export_file(serde_json::json!({
            ROOT: {"narSize": 100, "references": [ROOT, RG]},
            RG: {"narSize": 20, "references": []},
        }));
        let mut resolved = format!("{RG}/bin/rg").into_bytes();
        resolved.extend(b"\n\x1b\xff");
        let located = Located {
            path: PathBuf::from(OsStr::from_bytes(b"/tmp/odd\n\x1b[31m\xff/rg")),
            resolved: PathBuf::from(OsStr::from_bytes(&resolved)),
        };
        let mut out = Vec::new();
        why_program_at(&mut out, &export, "rg", &located).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("\\n") && text.contains("\\u{1b}") && text.contains("\\xFF"),
            "{text}"
        );
        assert!(!text.contains('\x1b'), "{text}");
        assert!(!text.contains("odd\n"), "{text}");
        fs::remove_dir_all(dir).unwrap();
    }
}
