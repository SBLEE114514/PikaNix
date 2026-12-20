//! One terminal interaction for independent reads. No plan file, model,
//! policy edits or implicit approval from a non-interactive input stream.
use super::{run_step, selection};
use crate::{
    application::{
        execution::{ExecutionStore, Host, approve, system_rule},
        plan,
    },
    domain::{
        capability::Capability,
        policy::{Decision, decide},
        task::{Task, TaskContext},
    },
    nixos::NixOS,
    storage::json::Store,
};
use anyhow::{Context, Result, ensure};
use clap::ArgMatches;
use std::io::{self, BufRead, IsTerminal, Write};

pub(super) fn run(out: &mut impl Write, args: &ArgMatches) -> Result<()> {
    let caps = match args.get_many::<String>("pin") {
        None => plan::HEALTH.to_vec(),
        Some(pins) => selection(pins, &plan::OPTIONS)?,
    };
    ensure!(
        caps.iter().all(|cap| cap.read_only()),
        "plan check accepts read-only capabilities only"
    );
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "interactive terminal required; use plan create --read-only for scripts"
    );
    ensure!(
        crate::gateway::socket_present(),
        "executor socket unavailable; check systemctl --user status pikanix-executor.service"
    );
    let store = Store::local()?;
    let identity = store.identity()?;
    writeln!(
        out,
        "Read-only system check. Saving local tasks and results. No repair or cleanup."
    )?;
    let tasks = store.insert_many(
        caps.iter().copied().map(plan::request).collect(),
        TaskContext::default(),
    )?;
    let mut incomplete = false;
    for (t, cap) in tasks.iter().zip(caps) {
        writeln!(
            out,
            "\nTask {}   {}@{}   {}\n{}",
            t.id,
            cap.name(),
            cap.version(),
            cap.resource(),
            cap.description()
        )?;
        let result = review(out, &store, identity, t, cap).and_then(|reviewed| {
            let snapshot = store.planning_snapshot()?;
            ensure!(
                snapshot.identity == identity && super::task(&snapshot.tasks, t.id)? == &reviewed,
                "task changed after review"
            );
            run_step(&store, identity, &reviewed, cap, &snapshot.rules)
        });
        match result {
            Err(e) => {
                incomplete = true;
                writeln!(out, "Unknown ({e:#}). Inspect pikanix task show {}.", t.id)?;
            }
            Ok(reply) => {
                writeln!(
                    out,
                    "Result: {}\nEvidence: pikanix action show {} {}",
                    summary(cap, &reply.evidence),
                    t.id,
                    plan::action_id(cap)
                )?;
            }
        }
    }
    ensure!(!incomplete, "some checks were not completed");
    Ok(())
}

fn review(
    out: &mut impl Write,
    store: &Store,
    identity: (u64, u64),
    t: &Task,
    cap: Capability,
) -> Result<Task> {
    let baseline = NixOS.baseline(&system_rule(&NixOS, t.owner, cap)?)?;
    let decision = store.guarded(identity, t.id, |current, rules| {
        ensure!(current == t, "task changed");
        Ok(decide(rules, t, cap))
    })?;
    match decision {
        Decision::Deny => anyhow::bail!("user policy denies request"),
        Decision::Allow => {
            writeln!(out, "Standing rule allows this check.")?;
            Ok(t.clone())
        }
        Decision::Ask => {
            write!(
                out,
                "Approve this task on {baseline}? Type yes to approve [no] "
            )?;
            out.flush()?;
            let mut answer = String::new();
            io::stdin()
                .lock()
                .read_line(&mut answer)
                .context("approval input failed")?;
            ensure!(answer.trim() == "yes", "approval skipped");
            store.guarded(identity, t.id, |current, rules| {
                ensure!(current == t, "task changed during review");
                approve(current, rules, t.handoff, cap, &NixOS, None)?;
                ensure!(
                    current.authority.approved(cap, &baseline),
                    "baseline changed during review"
                );
                Ok(current.clone())
            })
        }
    }
}

// Only shorten the human display. The complete evidence stays on the
// action, and neither policy nor verification ever uses these hints.
fn summary(cap: Capability, evidence: &str) -> String {
    let detail = evidence.split_once(" | ").map_or(evidence, |(_, s)| s);
    match cap {
        Capability::Generations => {
            let difference = if detail.contains("(differs from running)") {
                "System versions differ. Review booted and profile targets before reboot."
            } else if detail.contains("booted: unknown")
                || detail.contains("system profile: unknown")
            {
                "Incomplete system links. Inspect the booted system and profile."
            } else {
                "Booted system and profile match the running system."
            };
            let next = detail
                .split_once(" | next boot: ")
                .map_or("unknown", |(_, s)| s);
            format!("{difference} Next boot: {next}")
        }
        Capability::FailedServices if detail.starts_with("Failed ") => {
            format!("{detail}. Check affected units locally.")
        }
        Capability::Space if detail.contains("low-space=yes") => {
            format!("Less than 10% available. Review usage before cleanup. {detail}")
        }
        _ => detail.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn display_keeps_uncertainty_and_warns_about_low_space() {
        let missing = summary(
            Capability::Generations,
            "running=a | booted: unknown | system profile: unknown | next boot: unknown",
        );
        assert!(missing.contains("Incomplete") && missing.contains("Next boot: unknown"));
        let mismatch = summary(
            Capability::Generations,
            "running=a | booted: b (differs from running) | system profile: unknown | next boot: unknown",
        );
        assert!(mismatch.contains("differ") && !mismatch.contains("match"));
        let space = summary(
            Capability::Space,
            "running=a | Filesystem / low-space=yes | reclaimable=unknown",
        );
        assert!(space.contains("Less than 10%") && space.contains("reclaimable=unknown"));
    }
}
