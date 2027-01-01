//! Inspect local state without creating any records. Only an explicit
//! --ping contacts the executor, without sending task or policy data.
use crate::{
    application::{environment::TrialEvidence, plan::HEALTH},
    domain::{
        capability::{Capability, REGISTRY, Tool},
        policy::{Decision, preference_for},
        task::Status,
    },
    gateway, nixos,
    storage::json::Store,
};
use anyhow::{Result, ensure};
use clap::{Arg, ArgAction, ArgMatches, Command};
use std::io::Write;

pub(super) fn command() -> Command {
    Command::new("status")
        .about("Inspect saved checks and local access without dispatching tasks")
        .arg(
            Arg::new("next")
                .long("next")
                .action(ArgAction::SetTrue)
                .conflicts_with_all(["all", "ping"])
                .help("Print only the next task command, prioritizing missing receipts and reviews"),
        )
        .arg(Arg::new("ping")
            .long("ping")
            .action(ArgAction::SetTrue)
            .help("Ask the same-user executor to reply within one second, without sending task data"))
        .arg(
            Arg::new("all")
                .long("all")
                .action(ArgAction::SetTrue)
                .help("Show each registered version, system permission and manual preference"),
        )
}

fn option(cap: Capability) -> &'static str {
    match cap {
        Capability::CurrentSystem => "readers",
        Capability::BuildProbe => "builders",
        Capability::Generations => "generationReaders",
        Capability::FailedServices => "serviceReaders",
        Capability::CriticalServices => "criticalServiceReaders + criticalServices",
        Capability::ProgramOrigin => "programOriginReaders + originPrograms",
        Capability::Space => "spaceReaders",
        Capability::Restart => "restartUsers + restartUnit",
        Capability::Trial(Tool::Jq) => "tryJqUsers",
        Capability::Trial(Tool::Ripgrep) => "tryRipgrepUsers",
        Capability::Trial(Tool::YqGo) => "tryYqGoUsers",
    }
}

pub(super) fn run(out: &mut impl Write, args: &ArgMatches) -> Result<()> {
    let snapshot = Store::local()?.existing_snapshot()?;
    if args.get_flag("next") {
        // Choose a task only. The command is the same one shown by task show.
        let task = snapshot.as_ref().and_then(|s| {
            s.tasks.iter().max_by_key(|t| {
                (
                    matches!(t.status(), Status::InProgress | Status::NeedsReview),
                    t.closure.is_none(),
                    t.id,
                )
            })
        });
        match task {
            Some(t) => writeln!(out, "{}", super::task::next_command(t)?)?,
            None => writeln!(out, "pikanix plan check --preview")?,
        }
        return Ok(());
    }
    let rules = snapshot.as_ref().map_or(&[][..], |s| s.rules.as_slice());
    let access = nixos::permitted_capabilities().ok();
    let socket = gateway::socket_present();
    let ping = args.get_flag("ping");
    let confirmed = ping && socket && gateway::ping().is_ok();
    let manual = |cap| preference_for(rules, None, cap);
    let denied = |cap: Capability| {
        access.as_ref().is_some_and(|caps| !caps.contains(&cap)) || manual(cap) == Decision::Deny
    };
    let eligible = |cap: &Capability| access.is_some() && !denied(*cap);

    let defer_new_check = super::plan::overview(out, snapshot.as_ref(), denied)?;
    if let Some(caps) = &access {
        let ask = caps.iter().filter(|&&c| manual(c) == Decision::Ask).count();
        let allow = caps
            .iter()
            .filter(|&&c| manual(c) == Decision::Allow)
            .count();
        writeln!(
            out,
            "NixOS permits {} of {} registered capabilities for this user.",
            caps.len(),
            REGISTRY.len()
        )?;
        writeln!(
            out,
            "Manual preferences within those permissions: {ask} ask, {allow} allow, {} deny.",
            caps.len() - ask - allow
        )?;
    } else {
        writeln!(
            out,
            "NixOS policy unavailable or invalid. Check services.pikanix in the running system."
        )?;
    }
    if confirmed {
        writeln!(
            out,
            "Executor replied. Task authorization is checked separately."
        )?;
    } else if socket && !ping {
        writeln!(
            out,
            "Executor socket present (response untested). Check with pikanix status --ping"
        )?;
    } else {
        if !socket {
            writeln!(out, "Executor socket unavailable.")?;
        }
        writeln!(
            out,
            "Inspect the user service with systemctl --user status pikanix-executor.service"
        )?;
    }
    if args.get_flag("all") {
        writeln!(
            out,
            "{:<33} {:<8} {:<8} services.pikanix",
            "Registered", "NixOS", "Manual"
        )?;
        for cap in REGISTRY {
            let pin = format!("{}@{}", cap.name(), cap.version());
            let system = super::capability::permission(access.as_deref(), cap);
            writeln!(
                out,
                "{pin:<33} {system:<8} {:<8} {}",
                manual(cap).name(),
                option(cap)
            )?;
        }
        writeln!(
            out,
            "For a specific task use pikanix policy explain TASK NAME --version VERSION"
        )?;
    } else {
        writeln!(out, "For individual permissions use pikanix status --all")?;
    }
    ensure!(
        !ping || confirmed,
        "executor response not confirmed (unavailable, busy or incompatible)"
    );
    if socket && !defer_new_check {
        let mut checks: Vec<_> = HEALTH.into_iter().filter(eligible).collect();
        if checks.is_empty() && eligible(&Capability::CurrentSystem) {
            checks.push(Capability::CurrentSystem);
        }
        if !checks.is_empty() {
            write!(
                out,
                "Review a read-only check (results saved locally) with pikanix plan check --reuse"
            )?;
            if checks != HEALTH {
                for cap in checks {
                    write!(out, " {}@{}", cap.name(), cap.version())?;
                }
            }
            writeln!(out)?;
        }
    }
    let declarations = snapshot
        .as_ref()
        .map(|s| s.declaration_history())
        .transpose()?
        .unwrap_or_default();
    for tool in Tool::ALL {
        if let Some(saved) = declarations
            .iter()
            .rev()
            .find(|d| d.pending() && d.declaration.source.tool == tool)
        {
            writeln!(
                out,
                "{} declaration task {} has an unknown write receipt. Do not replay. See pikanix env show {} for the directory, then run pikanix env reconcile {} there.",
                tool.name(),
                saved.task.id,
                saved.declaration.source.task,
                saved.task.id
            )?;
            continue;
        }
        let cap = Capability::Trial(tool);
        let active = snapshot.as_ref().and_then(|s| {
            s.tasks
                .iter()
                .rev()
                .find(|t| t.closure.is_none() && t.request.scope == cap.resource())
        });
        if let Some(task) = active {
            let id = task.id;
            let evidence = TrialEvidence::classify(task);
            match evidence {
                TrialEvidence::Verified => write!(
                    out,
                    "{} trial task {id} ({:?}). ",
                    tool.name(),
                    task.status()
                )?,
                TrialEvidence::Managed => write!(
                    out,
                    "{} trial task {id} ({:?}); result unverified. ",
                    tool.name(),
                    task.status()
                )?,
                TrialEvidence::ScopeOnly => write!(
                    out,
                    "{} same-scope task {id} ({:?}); unverified, no managed trial evidence. ",
                    tool.name(),
                    task.status()
                )?,
            }
            if task.status() == Status::Created && task.context.agent.is_none() {
                if manual(cap) == Decision::Deny
                    || access.as_ref().is_some_and(|caps| !caps.contains(&cap))
                {
                    writeln!(
                        out,
                        "Inspect with pikanix task show {id}. Check services.pikanix.{} and manual preferences with pikanix status --all.",
                        option(cap)
                    )?;
                } else if !socket {
                    writeln!(
                        out,
                        "Inspect with pikanix task show {id} until the executor is available."
                    )?;
                } else {
                    writeln!(
                        out,
                        "With access, pikanix env resume {id} can run immediately if allowed."
                    )?;
                }
            } else if task.status() == Status::ReadyForAcceptance
                && evidence == TrialEvidence::Verified
            {
                writeln!(out, "View with pikanix env show {id}")?;
            } else {
                writeln!(out, "Inspect with pikanix task show {id}")?;
            }
        } else if socket && !defer_new_check && eligible(&cap) {
            writeln!(
                out,
                "Start a new saved trial with pikanix env try {} (runs immediately if allowed).",
                tool.name()
            )?;
        }
    }
    Ok(())
}
