//! Local views of validated observations. The summary and the full
//! report both use the original fields, including unavailable observations.
mod finding;
use crate::domain::evidence::{
    BootSource, Capacity, CriticalState, Facts, ServiceResult, ServiceState, Snapshot,
    system_output,
};
pub(super) use finding::Finding;

pub(super) fn detail(baseline: &str, facts: &Facts) -> String {
    format!("running={baseline} | {}", body(baseline, facts))
}

pub(super) fn summary(baseline: &str, facts: &Facts) -> String {
    match facts {
        Facts::Generations {
            booted,
            profile,
            candidate,
            ..
        } => {
            let links = [booted, profile]
                .map(|link| link.as_ref().and_then(|p| matches_running(baseline, p)));
            let links_differ = links.contains(&Some(false));
            let candidate_differs = candidate
                .as_ref()
                .is_some_and(|(_, path)| matches_running(baseline, path) == Some(false));
            let missing = links.contains(&None);
            let links = match (links_differ || candidate_differs, missing) {
                (true, true) => {
                    "System versions differ. Incomplete system links. Review targets before reboot."
                }
                (true, false) if !links_differ => {
                    "System versions differ. Review the boot candidate before reboot."
                }
                (true, false) => {
                    "System versions differ. Review booted and profile targets before reboot."
                }
                (false, true) => "Incomplete system links. Inspect the booted system and profile.",
                (false, false) => "Booted system and profile match the running system.",
            };
            format!(
                "{links} Next boot: {}",
                next_boot(baseline, candidate.as_ref())
            )
        }
        Facts::FailedServices { total, .. } if *total > 0 => {
            format!("{}. Check affected units locally.", body(baseline, facts))
        }
        Facts::Space { root, store, .. } if root.iter().chain(store).any(Capacity::low) => {
            format!(
                "Less than 10% available. Review usage before cleanup. {}",
                body(baseline, facts)
            )
        }
        _ => body(baseline, facts),
    }
}

// Stable keys of the saved_check v1 format, also displayed verbatim.
fn state_code(state: CriticalState) -> &'static str {
    match state {
        CriticalState::Running => "running",
        CriticalState::Exited => "exited",
        CriticalState::Failed => "failed",
        CriticalState::Inactive => "inactive",
        CriticalState::Masked => "masked",
        CriticalState::Missing => "missing",
        CriticalState::Changing => "changing",
        CriticalState::Unknown => "unknown",
    }
}

pub(super) fn critical_changes(
    out: &mut impl std::io::Write,
    units: crate::application::compare::UnitPairs<'_, CriticalState>,
) -> std::io::Result<()> {
    writeln!(
        out,
        "Critical system services (systemd state only, application health unverified)"
    )?;
    for (name, pair) in units {
        let [from, to] = pair.map(|s| s.map_or("outside selection", state_code));
        writeln!(out, "  {name}: {from} -> {to}")?;
    }
    Ok(())
}

fn body(baseline: &str, facts: &Facts) -> String {
    match facts {
        Facts::ProgramOrigin { programs } => programs
            .iter()
            .map(|p| {
                let output = p.output.as_deref().unwrap_or("unknown");
                let listed = match p.listed {
                    Some(true) => "yes",
                    Some(false) => "no",
                    None => "unknown",
                };
                format!("{}: output={output} listed={listed}", p.name)
            })
            .collect::<Vec<_>>()
            .join(" | "),
        Facts::Generations {
            booted,
            profile,
            generation,
            candidate,
        } => {
            let booted = booted
                .as_ref()
                .map_or_else(|| "unknown".into(), |path| comparison(baseline, path));
            let profile = profile.as_ref().map_or_else(
                || "unknown".into(),
                |path| {
                    let number = generation.map_or_else(|| "unknown".into(), |n| n.to_string());
                    format!("generation {number}, {}", comparison(baseline, path))
                },
            );
            format!(
                "booted: {booted} | system profile: {profile} | next boot: {}",
                next_boot(baseline, candidate.as_ref())
            )
        }
        Facts::CriticalServices { units } => {
            let names = units
                .iter()
                .map(|(name, state)| format!("{name}: {}", state_code(*state)))
                .collect::<Vec<_>>();
            format!(
                "Critical system services: {}. Application health unverified.",
                names.join(", ")
            )
        }
        Facts::FailedServices { total, units } => {
            if *total == 0 {
                return "No failed system services".into();
            }
            let mut text = format!("Failed system services at initial check: {total}");
            for (unit, failure) in units {
                let count = failure
                    .n_restarts
                    .map_or_else(|| "unknown".into(), |n| n.to_string());
                let exit = failure
                    .exec_main_exit_unix_s
                    .map_or_else(|| "unknown".into(), |t| format!("@{t}"));
                text.push_str(&format!(
                    " | {unit}: {} NRestarts={count} ExecMainExitTimestamp={exit}",
                    service_result(&failure.result)
                ));
            }
            if units.len() < *total {
                text.push_str(&format!(
                    " | {} omitted (limit or unsupported name)",
                    total - units.len()
                ));
            }
            text
        }
        Facts::Space {
            root,
            store,
            allocated,
            gc_roots,
        } => {
            let root = capacity(root.as_ref());
            let store = capacity(store.as_ref());
            let estimate = allocated.map_or_else(|| "unknown".into(), |n| format!("{n} B"));
            let roots = gc_roots.map_or_else(|| "unknown".into(), |n| n.to_string());
            format!(
                "Filesystem / {root} | Filesystem /nix/store {store} | Store allocated estimate={estimate} | gc_roots={roots} | reclaimable=unknown"
            )
        }
        Facts::Trial { output, sample } => match sample {
            Some(result) => format!("Sample result: {result} | Package: {output}"),
            None => format!("Package present: {output} | Trial outcome unknown"),
        },
        Facts::Restart {
            unit,
            before,
            after,
        } => format!("{unit}: {} -> {}", snapshot(before), snapshot(after)),
        Facts::Observed { unit, current } => format!(
            "{unit}: {} (current state only, restart outcome unknown)",
            snapshot(current)
        ),
    }
}

// Old records may use arbitrary baseline labels. Preserve those records
// without treating their labels as evidence for a system comparison.
pub(super) fn matches_running(baseline: &str, path: &str) -> Option<bool> {
    system_output(baseline).ok()?;
    system_output(path).ok()?;
    Some(baseline == path)
}

fn comparison(baseline: &str, path: &str) -> String {
    let relation = match matches_running(baseline, path) {
        Some(true) => "matches running",
        Some(false) => "differs from running",
        None => "relationship unknown",
    };
    format!("{path} ({relation})")
}

pub(super) fn source_name(source: &BootSource) -> &'static str {
    match source {
        BootSource::OneShot => "EFI one-shot",
        BootSource::Default => "loader.conf default",
    }
}

fn next_boot(baseline: &str, candidate: Option<&(BootSource, String)>) -> String {
    let Some((source, path)) = candidate else {
        return "unknown (boot loader selection unverified)".into();
    };
    let source = source_name(source);
    format!(
        "unknown | {source} candidate: {}",
        comparison(baseline, path)
    )
}

fn capacity(value: Option<&Capacity>) -> String {
    let Some(value) = value else {
        return "unknown".into();
    };
    let low = if value.low() { "yes" } else { "no" };
    format!(
        "total={} B available={} B low-space={low}",
        value.total, value.available
    )
}

pub(super) fn service_result(result: &ServiceResult) -> &'static str {
    match result {
        ServiceResult::Inactive => "now inactive",
        ServiceResult::Active => "now active",
        ServiceResult::Changed => "state changed",
        ServiceResult::Unknown => "unknown",
        ServiceResult::Resources => "resources",
        ServiceResult::Protocol => "protocol",
        ServiceResult::Timeout => "timeout",
        ServiceResult::ExitCode => "exit-code",
        ServiceResult::Signal => "signal",
        ServiceResult::CoreDump => "core-dump",
        ServiceResult::Watchdog => "watchdog",
        ServiceResult::StartLimitHit => "start-limit-hit",
        ServiceResult::OomKill => "oom-kill",
        ServiceResult::ExecCondition => "exec-condition",
    }
}

fn snapshot(value: &Snapshot) -> String {
    let state = match value.state {
        ServiceState::Running => "active/running",
        ServiceState::Exited => "active/exited",
        ServiceState::Inactive => "inactive/dead",
        ServiceState::Failed => "failed/failed",
    };
    format!(
        "{state} invocation={}",
        value.invocation.as_deref().unwrap_or("none")
    )
}

pub(super) fn result(reply: &crate::gateway::Verified) -> String {
    reply.facts.as_ref().map_or_else(
        || reply.evidence.clone(),
        |facts| detail(&reply.baseline, facts),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_evidence_keeps_unknowns_and_conflicts_visible() {
        let a = "/nix/store/11111111111111111111111111111111-nixos-system-a";
        let b = "/nix/store/22222222222222222222222222222222-nixos-system-b";
        let missing = Facts::Generations {
            booted: None,
            profile: None,
            generation: None,
            candidate: None,
        };
        let incomplete = summary(a, &missing);
        assert!(incomplete.contains("Incomplete") && incomplete.contains("Next boot: unknown"));

        let different = Facts::Generations {
            booted: Some(b.into()),
            profile: None,
            generation: None,
            candidate: None,
        };
        let mismatch = summary(a, &different);
        assert!(mismatch.contains("differ") && !mismatch.contains("match"));
        assert!(mismatch.contains("Incomplete"));

        let candidate = Facts::Generations {
            booted: Some(a.into()),
            profile: Some(a.into()),
            generation: Some(42),
            candidate: Some((BootSource::OneShot, b.into())),
        };
        assert_eq!(
            detail(a, &candidate),
            format!(
                "running={a} | booted: {a} (matches running) | system profile: generation 42, {a} (matches running) | next boot: unknown | EFI one-shot candidate: {b} (differs from running)"
            )
        );
        let warning = summary(a, &candidate);
        assert!(
            warning.contains("System versions differ") && warning.contains("Next boot: unknown")
        );
        assert!(warning.contains("Review the boot candidate"));
        assert!(detail("old", &candidate).contains("relationship unknown"));
        assert!(!summary("old", &candidate).contains("differ"));
    }

    #[test]
    fn disk_warning_checks_each_filesystem_and_keeps_unknown_estimates() {
        let boundary = Facts::Space {
            root: Some(Capacity {
                total: 100,
                available: 10,
            }),
            store: None,
            allocated: None,
            gc_roots: None,
        };
        let available = summary("a", &boundary);
        assert!(!available.contains("Less than 10%"));
        assert!(available.contains("estimate=unknown"));
        let root_low = Facts::Space {
            root: Some(Capacity {
                total: 101,
                available: 10,
            }),
            store: None,
            allocated: None,
            gc_roots: None,
        };
        assert!(summary("a", &root_low).contains("Less than 10%"));
        let low = Facts::Space {
            root: None,
            store: Some(Capacity {
                total: 100,
                available: 9,
            }),
            allocated: Some(512),
            gc_roots: Some(0),
        };
        assert_eq!(
            detail("a", &low),
            "running=a | Filesystem / unknown | Filesystem /nix/store total=100 B available=9 B low-space=yes | Store allocated estimate=512 B | gc_roots=0 | reclaimable=unknown"
        );
        let warning = summary("a", &low);
        assert!(warning.contains("Less than 10%") && warning.contains("reclaimable=unknown"));
    }

    #[test]
    fn initial_failures_include_unavailable_and_omitted_units() {
        let facts = Facts::FailedServices {
            total: 3,
            units: vec![
                ("a.service".into(), ServiceResult::ExitCode.into()),
                ("b.service".into(), ServiceResult::Unknown.into()),
            ],
        };
        assert_eq!(
            detail("a", &facts),
            "running=a | Failed system services at initial check: 3 | a.service: exit-code NRestarts=unknown ExecMainExitTimestamp=unknown | b.service: unknown NRestarts=unknown ExecMainExitTimestamp=unknown | 1 omitted (limit or unsupported name)"
        );
        assert!(summary("a", &facts).contains("Check affected units locally."));
        assert_eq!(
            summary(
                "a",
                &Facts::FailedServices {
                    total: 0,
                    units: vec![]
                }
            ),
            "No failed system services"
        );
    }

    #[test]
    fn active_observation_does_not_imply_a_verified_restart() {
        let baseline = "a | unit=demo.service";
        let current = Snapshot {
            state: ServiceState::Running,
            invocation: Some("0123456789abcdef0123456789abcdef".into()),
        };
        let restart = Facts::Restart {
            unit: "demo.service".into(),
            before: Snapshot {
                state: ServiceState::Failed,
                invocation: None,
            },
            after: current.clone(),
        };
        assert_eq!(
            detail(baseline, &restart),
            "running=a | unit=demo.service | demo.service: failed/failed invocation=none -> active/running invocation=0123456789abcdef0123456789abcdef"
        );
        let observed = Facts::Observed {
            unit: "demo.service".into(),
            current,
        };
        assert_eq!(
            detail(baseline, &observed),
            "running=a | unit=demo.service | demo.service: active/running invocation=0123456789abcdef0123456789abcdef (current state only, restart outcome unknown)"
        );
        assert!(summary(baseline, &observed).contains("restart outcome unknown"));
    }
}
