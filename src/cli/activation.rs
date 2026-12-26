use super::{field, number, positive, string};
use crate::{
    application::activation::{self, Key},
    domain::activation::{Activation, Phase, Source},
};
use anyhow::{Context, Result, ensure};
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use std::io::{self, Write};

pub(super) fn command() -> Command {
    let owner = || field("owner").value_parser(value_parser!(u32).range(1..u32::MAX as i64));
    let instance = || Arg::new("instance").required(true);
    let all = || Arg::new("all").long("all").action(ArgAction::SetTrue);
    Command::new("activation")
        .about("Administrator only. Build, review and approve one pinned NixOS runtime change")
        .subcommand_required(true)
        .subcommand(Command::new("build").arg(owner())
            .about("Realise the administrator's pinned recipe and retain its output without activation"))
        .subcommand(Command::new("prepare")
            .about("Record a host task, review actual Store changes and request runtime activation")
            .arg(owner()).arg(positive("task").long("task")).arg(field("action"))
            .arg(field("handoff").value_parser(value_parser!(u64))).arg(all().help("Show all changed paths")))
        .subcommand(Command::new("prepare-rollback")
            .about("Review restoring the retained runtime baseline of a previous test")
            .arg(instance()).arg(field("action")).arg(all()))
        .subcommand(Command::new("rollback")
            .about("Approve a separately prepared runtime rollback. Does not restore application data")
            .arg(instance()).arg(field("candidate")))
        .subcommand(Command::new("acknowledge")
            .about("Release a previously inspected unresolved change. Missing exits require a different boot")
            .arg(instance()).arg(field("running")))
        .subcommand(Command::new("show").about("View the host journal without dispatch")
            .arg(all().help("Include earlier records")))
        .subcommand(Command::new("test")
            .about("Approve ONCE and change the running system and services now. Activation scripts may write data")
            .arg(instance()).arg(field("candidate").help("Exact approved NixOS system output")))
        .subcommand(Command::new("review").about("Recheck a pending instance and show all actual Store changes").arg(instance()))
        .subcommand(Command::new("revoke").about("Withdraw a pending request").arg(instance()))
        .subcommand(Command::new("reconcile")
            .about("Record the current running system without re-running activation").arg(instance()))
}

fn show(out: &mut impl Write, record: &Activation) -> Result<()> {
    let r = &record.request;
    writeln!(
        out,
        "Host action: NixOS test (runtime activation)\nOwner UID: {}   Task: {}   Action: {}   Handoff: {}",
        r.uid, r.task, r.action, r.handoff
    )?;
    writeln!(
        out,
        "Instance: {}\nPhase: {:?}\nBaseline: {}\nCandidate: {}",
        r.instance, record.phase, r.baseline, r.candidate
    )?;
    match &r.source {
        Source::Build(drv) => writeln!(out, "Derivation: {drv}")?,
        Source::Restore(id) => writeln!(out, "Runtime rollback of: {id}")?,
    }
    writeln!(
        out,
        "Reviewed on boot: {}\nSystem profile: {} (generation {})",
        r.boot,
        r.profile,
        r.generation
            .map_or_else(|| "unknown".to_owned(), |n| n.to_string())
    )?;
    match record.phase {
        Phase::Pending => {
            writeln!(out, "Expires at Unix second: {}", r.expires)?;
            writeln!(
                out,
                "Approval changes the running system, can restart services and run privileged scripts with lasting effects. It does not request a boot target change."
            )?;
            writeln!(
                out,
                "Full changes: pikanix activation review {}",
                r.instance
            )?;
            writeln!(out, "Revoke: pikanix activation revoke {}", r.instance)?;
        }
        Phase::Revoked => writeln!(out, "Withdrawn before dispatch.")?,
        phase => {
            if let [first, _] = record.observations.as_slice() {
                writeln!(
                    out,
                    "First observation: {} (boot {})",
                    first.running, first.boot
                )?;
            }
            writeln!(
                out,
                "Running when checked: {}",
                record.running().unwrap_or("unknown")
            )?;
            if let Some(last) = record.observations.last() {
                writeln!(out, "Observation boot: {}", last.boot)?;
            }
            if phase == Phase::Dispatched {
                writeln!(
                    out,
                    "Exit unknown. An observation cannot establish command success."
                )?;
            }
            if let Some(boot) = &record.acknowledged_on {
                writeln!(
                    out,
                    "Unverified effects acknowledged on boot {boot}. Original exit status unchanged."
                )?;
            } else if record.blocks() {
                writeln!(
                    out,
                    "Host changes blocked. Inspect the job, then use pikanix activation reconcile {}. Do not replay.",
                    r.instance
                )?;
            } else {
                writeln!(
                    out,
                    "Successful exit and running path verified. Service health and next boot remain unverified."
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn run(args: &ArgMatches) -> Result<()> {
    let (op, m) = args.subcommand().context("missing activation operation")?;
    let mut out = io::stdout().lock();
    let owner = || *m.get_one::<u32>("owner").expect("required owner");
    let instance = || string(m, "instance");
    match op {
        "build" => {
            let path = activation::build(owner())?;
            writeln!(out, "Built and retained: {path}\nNo activation requested.")?;
        }
        "prepare" | "prepare-rollback" | "review" => {
            let (record, changes) = if op == "review" {
                activation::inspect(&instance())?
            } else if op == "prepare" {
                let key = Key {
                    uid: owner(),
                    task: number(m, "task"),
                    action: string(m, "action"),
                    handoff: number(m, "handoff"),
                };
                activation::prepare(key)?
            } else {
                activation::prepare_restore(&instance(), string(m, "action"))?
            };
            show(&mut out, &record)?;
            for (label, paths) in [("Added", changes.added), ("Removed", changes.removed)] {
                writeln!(out, "{label} Store paths: {}", paths.len())?;
                let count = if op == "review" || m.get_flag("all") {
                    paths.len()
                } else {
                    paths.len().min(8)
                };
                for path in &paths[..count] {
                    writeln!(out, "  {path}")?;
                }
                if paths.len() > count {
                    writeln!(out, "  ... {} more", paths.len() - count)?;
                }
            }
            writeln!(
                out,
                "Inspect changes before approval. Running a test can modify application data. A system rollback cannot restore that data."
            )?;
            writeln!(
                out,
                "Approve and activate: pikanix activation {} {} --candidate {}",
                if record.request.source.restores().is_some() {
                    "rollback"
                } else {
                    "test"
                },
                record.request.instance,
                record.request.candidate
            )?;
        }
        "show" => {
            let records = activation::history()?;
            ensure!(!records.is_empty(), "no host activation recorded");
            let capacity = crate::storage::activation::MAX_RECORDS;
            writeln!(out, "Host history: {}/{}", records.len(), capacity)?;
            if records.len() + 1 >= capacity {
                writeln!(
                    out,
                    "Host history at capacity for trials. The final entry is for rollback only. Keep a native NixOS recovery path."
                )?;
            }
            for record in records
                .iter()
                .rev()
                .take(if m.get_flag("all") { usize::MAX } else { 1 })
            {
                show(&mut out, record)?;
            }
        }
        "revoke" => show(&mut out, &activation::revoke(&instance())?)?,
        "reconcile" => show(&mut out, &activation::reconcile(&instance())?)?,
        "acknowledge" => show(
            &mut out,
            &activation::acknowledge(&instance(), &string(m, "running"))?,
        )?,
        "test" | "rollback" => {
            let record =
                activation::activate(&instance(), &string(m, "candidate"), op == "rollback")?;
            show(&mut out, &record)?;
            ensure!(!record.blocks(), "host activation not verified");
        }
        _ => unreachable!(),
    }
    Ok(())
}
