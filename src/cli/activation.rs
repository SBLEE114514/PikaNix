use super::{field, number, positive, string};
use crate::{
    application::activation::{self, Key, Preparation},
    domain::activation::{Activation, BootPlan, BootReading, Phase, Request, Source, Target},
};
use anyhow::{Context, Result, ensure};
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use std::io::{self, Write};

pub(super) fn command() -> Command {
    let owner = || field("owner").value_parser(value_parser!(u32).range(1..u32::MAX as i64));
    let instance = || Arg::new("instance").required(true);
    let all = || Arg::new("all").long("all").action(ArgAction::SetTrue);
    let preview =
        || {
            Arg::new("preview").long("preview").action(ArgAction::SetTrue)
        .help("Check the proposed change without saving a request or starting an approval window")
        };
    let declarations = || {
        Arg::new("declarations")
            .long("declarations")
            .action(ArgAction::SetTrue)
            .help("Also compare declarations published by both system outputs")
    };
    let prepare = |name, about: &'static str| {
        Command::new(name)
            .about(about)
            .arg(owner())
            .arg(positive("task").long("task"))
            .arg(field("action"))
            .arg(field("handoff").value_parser(value_parser!(u64)))
            .arg(preview())
            .arg(declarations().requires("preview"))
            .arg(all().help("Show all changed paths"))
    };
    let reverse = |name, about: &'static str| {
        Command::new(name)
            .about(about)
            .arg(instance())
            .arg(field("action"))
            .arg(preview())
            .arg(declarations().requires("preview"))
            .arg(all())
    };
    let approve = |name, about: &'static str| {
        Command::new(name)
            .about(about)
            .arg(instance())
            .arg(field("candidate").help("Exact approved NixOS system output"))
    };
    Command::new("activation")
        .about("Administrator only. Review and approve separate runtime or persistent boot changes")
        .subcommand_required(true)
        .subcommand(Command::new("build").arg(owner())
            .about("Realise the administrator's pinned recipe and retain its output without activation"))
        .subcommand(prepare("prepare", "Review actual Store changes and request runtime activation"))
        .subcommand(prepare("prepare-boot", "Review a persistent system profile and systemd-boot default change"))
        .subcommand(reverse("prepare-rollback", "Review restoring the retained runtime baseline of a previous test"))
        .subcommand(reverse("prepare-boot-rollback", "Review restoring the previous profile and boot default"))
        .subcommand(approve("test", "Approve ONCE and change the running system and services now. Activation scripts may write data"))
        .subcommand(approve("rollback", "Approve a separately prepared runtime rollback. Does not restore application data"))
        .subcommand(approve("boot", "Approve ONCE and change the system profile and boot default. No reboot"))
        .subcommand(approve("boot-rollback", "Approve restoring the previous profile and boot default. No reboot"))
        .subcommand(Command::new("boot-status").about("Read the booted system, running system, profile, selected entry and configured default")
            .arg(Arg::new("verify-images").long("verify-images").action(ArgAction::SetTrue)
                .help("Compare the configured default kernel, initrd and options with the declared local Store files")))
        .subcommand(Command::new("recovery")
            .about("Check runtime and boot rollback options without saving or activating anything"))
        .subcommand(Command::new("acknowledge")
            .about("Release a previously inspected unresolved change. Missing exits require a different boot")
            .arg(instance()).arg(field("running"))
            .arg(Arg::new("profile").long("profile").requires("entry"))
            .arg(Arg::new("entry").long("entry").requires("profile")))
        .subcommand(Command::new("show").about("View the host journal without dispatch")
            .arg(all().help("Include earlier records")))
        .subcommand(Command::new("review").about("Recheck a pending instance and show all actual Store changes").arg(instance()).arg(declarations()))
        .subcommand(Command::new("revoke").about("Withdraw a pending request").arg(instance()))
        .subcommand(Command::new("reconcile").about("Record observations without repeating any command").arg(instance()))
}

fn plan(out: &mut impl Write, boot: &BootPlan) -> Result<()> {
    writeln!(
        out,
        "Booted system: {}\nSelected entry: {}\nConfigured default: {}\nLoader snapshot: {}",
        boot.booted, boot.selected, boot.entry, boot.fingerprint
    )?;
    Ok(())
}

fn reading(out: &mut impl Write, target: &BootReading) -> Result<()> {
    plan(out, &target.plan)?;
    writeln!(
        out,
        "Observed profile: {} (generation {})\nConfigured boot system: {}\nActual next boot and service health: unverified",
        target.profile, target.generation, target.system
    )?;
    Ok(())
}

fn describe(out: &mut impl Write, r: &Request, phase: Option<Phase>) -> Result<()> {
    let operation = match r.target() {
        Target::Boot => "NixOS boot (persistent profile and loader change)",
        Target::Runtime => "NixOS test (runtime activation)",
    };
    writeln!(
        out,
        "Host action: {operation}\nOwner UID: {}   Task: {}   Action: {}   Handoff: {}",
        r.uid, r.task, r.action, r.handoff
    )?;
    if let Some(phase) = phase {
        writeln!(out, "Instance: {}\nPhase: {phase:?}", r.instance)?;
    }
    writeln!(out, "Baseline: {}\nCandidate: {}", r.baseline, r.candidate)?;
    match &r.source {
        Source::Build(drv) => writeln!(out, "Derivation: {drv}")?,
        Source::Restore(id) if r.boot_plan.is_some() => writeln!(out, "Boot rollback of: {id}")?,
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
    if let Some(before) = &r.boot_plan {
        writeln!(out, "At review, before changing the boot default")?;
        plan(out, before)?;
    }
    Ok(())
}

fn impact(out: &mut impl Write, r: &Request) -> Result<()> {
    if r.boot_plan.is_some() {
        writeln!(
            out,
            "Approval changes the persistent system profile first, then updates systemd-boot. A failure can leave only the profile changed. Privileged scripts may modify files. No reboot or runtime switch requested."
        )?;
    } else {
        writeln!(
            out,
            "Approval changes the running system, can restart services and run privileged scripts with lasting effects. It does not request a boot target change."
        )?;
    }
    Ok(())
}

fn show(out: &mut impl Write, record: &Activation) -> Result<()> {
    let r = &record.request;
    describe(out, r, Some(record.phase))?;
    if let Some(generation) = record.registered_generation {
        writeln!(
            out,
            "Profile command succeeded. Registered generation: {generation}"
        )?;
    }
    match record.phase {
        Phase::Pending => {
            writeln!(out, "Expires at Unix second: {}", r.expires)?;
            impact(out, r)?;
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
                if let Some(target) = &first.target {
                    reading(out, target)?;
                }
            }
            writeln!(
                out,
                "Running when checked: {}",
                record.running().unwrap_or("unknown")
            )?;
            if let Some(last) = record.observations.last() {
                writeln!(out, "Observation boot: {}", last.boot)?;
            }
            if r.boot_plan.is_some() {
                match phase {
                    Phase::SettingProfile => {
                        writeln!(out, "Profile exit unknown. Loader update not requested.")?
                    }
                    Phase::ProfileFailed => writeln!(
                        out,
                        "Profile command failed. Its effects need review. Loader update not requested."
                    )?,
                    Phase::ProfileOnly => writeln!(
                        out,
                        "Profile command succeeded. Loader update withheld. Inspect both targets before recovery."
                    )?,
                    Phase::Dispatched => {
                        writeln!(out, "Loader exit unknown. Do not repeat the command.")?
                    }
                    Phase::Succeeded => writeln!(out, "Loader command exited successfully.")?,
                    Phase::Failed => {
                        writeln!(out, "Loader command failed. Boot files may have changed.")?
                    }
                    _ => unreachable!(),
                }
                if let Some(target) = record.observations.last().and_then(|o| o.target.as_ref()) {
                    reading(out, target)?;
                } else {
                    writeln!(out, "Observed profile and loader default: unverified")?;
                }
            }
            if phase.missing_exit() {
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
            } else if r.boot_plan.is_some() {
                writeln!(
                    out,
                    "Profile and configured default verified at the recorded observation. Review pikanix activation boot-status before a separate reboot."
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

fn recovery(out: &mut impl Write) -> Result<()> {
    let activation::Recovery {
        used,
        points,
        unverified_restores,
    } = activation::recovery()?;
    writeln!(
        out,
        "Recovery check only. No request saved. No activation or reboot."
    )?;
    writeln!(
        out,
        "Configuration sources and application data require separate recovery."
    )?;
    let remaining = crate::storage::activation::MAX_RECORDS - used;
    if remaining == 0 {
        writeln!(
            out,
            "Activation history full. Keep this journal and use native NixOS recovery."
        )?;
    } else if remaining == 1 {
        writeln!(
            out,
            "One journal entry remains. Saving a request consumes it even if it expires or is revoked. Keep a native NixOS recovery path."
        )?;
    }
    if used == 0 {
        writeln!(
            out,
            "No recorded rollback source. The host journal is empty."
        )?;
    } else if points.is_empty() && unverified_restores.is_empty() {
        writeln!(
            out,
            "No recorded rollback source. Inspect pikanix activation show --all or use native NixOS recovery."
        )?;
    }
    let mut incomplete = remaining == 0 || !unverified_restores.is_empty();
    for prior in unverified_restores {
        writeln!(
            out,
            "{:?} rollback remains unverified after acknowledgement. Instance {}   Phase {:?}. Inspect pikanix activation show --all. Do not replay.",
            prior.request.target(),
            prior.request.instance,
            prior.phase
        )?;
    }
    if let [runtime, boot] = points.as_slice()
        && remaining > 0
        && boot.preview.is_ok()
    {
        if remaining == 1 {
            writeln!(out, "There is room for only one rollback request.")?;
        } else if runtime.preview.is_ok() {
            writeln!(
                out,
                "If both are needed, restore runtime first, then run pikanix activation recovery again."
            )?;
        }
        writeln!(
            out,
            "Restoring boot first prevents a managed rollback of this runtime trial."
        )?;
    }
    for point in points {
        let old = &point.original.request;
        let (scope, command, target) = match old.target() {
            Target::Runtime => ("Runtime", "prepare-rollback", &old.baseline),
            Target::Boot => ("Boot", "prepare-boot-rollback", &old.profile),
        };
        writeln!(out, "{scope} rollback of: {}", old.instance)?;
        writeln!(
            out,
            "Owner UID: {}   Task: {}   Original action: {}   Phase: {:?}",
            old.uid, old.task, old.action, point.original.phase
        )?;
        if point.original.acknowledged_on.is_some() {
            writeln!(
                out,
                "Original effects were acknowledged with incomplete evidence. Prior outcome remains unverified."
            )?;
        }
        writeln!(out, "Recovery target: {target}")?;
        let (proposal, changes) = match point.preview {
            Ok(preview) => preview,
            Err(e) => {
                incomplete = true;
                writeln!(out, "Rollback unavailable: {e:#}")?;
                continue;
            }
        };
        let r = proposal.request;
        writeln!(
            out,
            "Handoff: {}   Store comparison base: {}",
            r.handoff, changes.before
        )?;
        writeln!(
            out,
            "Added Store paths: {}   Removed Store paths: {}",
            changes.added.len(),
            changes.removed.len()
        )?;
        impact(out, &r)?;
        writeln!(
            out,
            "Review differences: pikanix activation {command} {} --action {} --preview",
            old.instance, r.action
        )?;
    }
    ensure!(
        !incomplete,
        "some rollback checks failed. Preserve the journal and review the current system"
    );
    Ok(())
}

pub(super) fn run(args: &ArgMatches) -> Result<()> {
    let (op, m) = args.subcommand().context("missing activation operation")?;
    let mut out = io::stdout().lock();
    let owner = || *m.get_one::<u32>("owner").expect("required owner");
    let instance = || string(m, "instance");
    let target = match op {
        "prepare-boot" | "prepare-boot-rollback" | "boot" | "boot-rollback" => Target::Boot,
        _ => Target::Runtime,
    };
    match op {
        "recovery" => recovery(&mut out)?,
        "boot-status" => {
            let status = activation::boot_status(m.get_flag("verify-images"))?;
            writeln!(out, "Running system: {}", status.running)?;
            reading(&mut out, &status.reading)?;
            if let Some(report) = status.images {
                use crate::nixos::boot::Comparison;
                writeln!(
                    out,
                    "Configured default vs local Store now. Signatures and actual loaded bytes unverified."
                )?;
                let report = report.context("boot image comparison unavailable")?;
                for (label, check) in [
                    ("Kernel image", report.kernel),
                    ("Initrd image", report.initrd),
                    ("Kernel options", report.options),
                ] {
                    let result = match check {
                        Comparison::Match => "match",
                        Comparison::Different => "different",
                        Comparison::Unknown => "unknown (unsupported, changed or unreadable file)",
                        Comparison::Personalized => "unknown (initrd uses a local secret appender)",
                    };
                    writeln!(out, "{label}: {result}")?;
                }
                ensure!(
                    report.matches(),
                    "configured boot images and options not fully verified, inspect before reboot"
                );
            }
        }
        "build" => {
            let path = activation::build(owner())?;
            writeln!(out, "Built and retained: {path}\nNo activation requested.")?;
        }
        "prepare" | "prepare-boot" | "prepare-rollback" | "prepare-boot-rollback" | "review" => {
            let preview = op != "review" && m.get_flag("preview");
            let mode = if preview {
                Preparation::Preview
            } else {
                Preparation::Record
            };
            let all = op == "review" || m.get_flag("all");
            let (record, changes) = if op == "review" {
                activation::inspect(&instance())?
            } else if matches!(op, "prepare" | "prepare-boot") {
                let key = Key {
                    uid: owner(),
                    task: number(m, "task"),
                    action: string(m, "action"),
                    handoff: number(m, "handoff"),
                };
                activation::prepare(key, target, mode)?
            } else {
                activation::prepare_restore(&instance(), string(m, "action"), target, mode)?
            };
            if preview {
                writeln!(
                    out,
                    "Preview only. No request saved. No approval window started."
                )?;
                describe(&mut out, &record.request, None)?;
                impact(&mut out, &record.request)?;
            } else {
                show(&mut out, &record)?;
            }
            writeln!(out, "Store comparison base: {}", changes.before)?;
            if m.get_flag("declarations") {
                super::plan::installed_changes(&mut out, changes.before.as_ref(),
                    record.request.candidate.as_ref(), all)
                    .context("inspect declarations on both outputs or omit --declarations for the Store comparison only")?;
            }
            for (label, paths) in [("Added", changes.added), ("Removed", changes.removed)] {
                writeln!(out, "{label} Store paths: {}", paths.len())?;
                let count = if all { paths.len() } else { paths.len().min(8) };
                for path in &paths[..count] {
                    writeln!(out, "  {path}")?;
                }
                if paths.len() > count {
                    writeln!(out, "  ... {} more", paths.len() - count)?;
                }
            }
            writeln!(
                out,
                "Inspect changes before approval. Privileged scripts can modify application data. A system rollback cannot restore that data."
            )?;
            if preview {
                writeln!(
                    out,
                    "Configuration sources and application data require separate recovery. To request approval, repeat without --preview or --declarations and review the fresh results."
                )?;
                return Ok(());
            }
            activation::confirm_pending(&record.request)?;
            writeln!(
                out,
                "Approve and activate: pikanix activation {} {} --candidate {}",
                match (
                    record.request.target(),
                    record.request.source.restores().is_some()
                ) {
                    (Target::Runtime, false) => "test",
                    (Target::Runtime, true) => "rollback",
                    (Target::Boot, false) => "boot",
                    (Target::Boot, true) => "boot-rollback",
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
            if records.len() == capacity {
                writeln!(
                    out,
                    "Host history full. Preserve the journal and use native NixOS recovery for further changes."
                )?;
            } else if records.len() + 1 == capacity {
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
            if records.len() < capacity && !records.iter().any(Activation::blocks) {
                writeln!(
                    out,
                    "Check current rollback options: pikanix activation recovery"
                )?;
            }
        }
        "revoke" => show(&mut out, &activation::revoke(&instance())?)?,
        "reconcile" => show(&mut out, &activation::reconcile(&instance())?)?,
        "acknowledge" => show(
            &mut out,
            &activation::acknowledge(
                &instance(),
                &string(m, "running"),
                m.get_one::<String>("profile").map(String::as_str),
                m.get_one::<String>("entry").map(String::as_str),
            )?,
        )?,
        "test" | "rollback" | "boot" | "boot-rollback" => {
            let record = activation::activate(
                &instance(),
                &string(m, "candidate"),
                target,
                matches!(op, "rollback" | "boot-rollback"),
            )?;
            show(&mut out, &record)?;
            ensure!(!record.blocks(), "host activation not verified");
        }
        _ => unreachable!(),
    }
    Ok(())
}
