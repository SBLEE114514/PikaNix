//! Owner commands are deliberately absent from the executor protocol.
use super::{field, number, positive, string};
use crate::{
    application::execution::{ApprovalRequired, Host, approve, authorize, system_rule},
    domain::{
        agent::Agent,
        capability::Capability,
        policy::{Decision, Preference, check_scope, decide},
        task::Task,
    },
    nixos::NixOS,
    storage::json::{CheckGroup, PlanningSnapshot, Store},
};
use anyhow::{Context, Result, ensure};
use clap::{Arg, ArgMatches, Command};
use std::io::{self, Write};

pub fn command() -> Command {
    let target = |name: &'static str| {
        Command::new(name)
            .arg(
                Arg::new("name")
                    .required(true)
                    .help("Capability with a fixed resource"),
            )
            .arg(field("version").help("Exact capability version"))
    };
    let selector = |name| {
        target(name).arg(
            Arg::new("agent")
                .long("agent")
                .help("Match this task planner only (default includes manual tasks)"),
        )
    };
    let request = |name| {
        target(name)
            .mut_arg("name", |a| a.index(2))
            .arg(positive("task").index(1))
    };
    Command::new("policy")
        .about("Manage local owner decisions within NixOS limits")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(Command::new("list").about("List long-term rules"))
        .subcommand(
            selector("set")
                .about("Replace one exact rule")
                .arg(field("decision").value_parser(["allow", "ask", "deny"])),
        )
        .subcommand(selector("remove").about("Forget one exact rule"))
        .subcommand(request("explain").about("Preview scope, matching rules and required approval"))
        .subcommand(
            request("approve")
                .about("Approve this task and handoff for the current baseline")
                .arg(Arg::new("baseline").long("baseline").help(
                    "Reviewed baseline from policy explain, required for critical services and program origin",
                ))
                .arg(
                    Arg::new("unit")
                        .long("unit")
                        .help("Exact configured user service, required only for restart"),
                )
                .arg(field("handoff").value_parser(clap::value_parser!(u64))),
        )
}

fn describe(r: &Preference) -> String {
    format!(
        "{}@{} {} agent={} {}",
        r.capability.name(),
        r.capability.version(),
        r.capability.resource(),
        r.agent.map_or("any", Agent::id),
        r.decision.name()
    )
}

pub fn run(args: &ArgMatches, store: Store) -> Result<()> {
    let (op, m) = args.subcommand().expect("required policy command");
    let mut out = io::stdout().lock();
    if op == "list" {
        writeln!(out, "Default: ask")?;
        for r in store.rules()? {
            writeln!(out, "{}", describe(&r))?;
        }
        return Ok(());
    }
    let cap = Capability::lookup(&string(m, "name"))?;
    ensure!(
        cap.version() == string(m, "version"),
        "unknown capability version"
    );
    match op {
        "set" | "remove" => {
            let agent = m
                .get_one::<String>("agent")
                .map(|s| Agent::lookup(s))
                .transpose()?;
            let decision = if op == "set" {
                Some(Decision::parse(&string(m, "decision"))?)
            } else {
                None
            };
            store.set_rule(cap, agent, decision)?;
        }
        "approve" => {
            let id = number(m, "task");
            let baseline = m.get_one::<String>("baseline").map(String::as_str);
            ensure!(
                baseline.is_none() || cap.requires_baseline(),
                "--baseline is only for critical services and program origin"
            );
            // Repeating an old approval can leave the task byte-for-byte
            // unchanged. Check the proposed path under lock in that case too.
            let snapshot = store.existing_snapshot()?.context("missing task store")?;
            let observed = if cap.requires_baseline() {
                // This path must always come from the owner's explicit review.
                None
            } else {
                tracked_target(&snapshot, find(&snapshot, id)?, cap)?
            };
            let baseline = baseline.or(observed.as_deref());
            store.guarded_at(snapshot.identity, id, baseline, |t, rules| {
                approve(
                    t,
                    rules,
                    number(m, "handoff"),
                    cap,
                    &NixOS,
                    m.get_one::<String>("unit").map(String::as_str),
                    baseline,
                )
            })?;
            return super::saved(
                id,
                format!("Approved {}@{} for task {id}", cap.name(), cap.version()),
            );
        }
        "explain" => {
            let snapshot = store.existing_snapshot()?.context("missing task store")?;
            explain(&mut out, &snapshot, number(m, "task"), cap, false)?;
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn find(snapshot: &PlanningSnapshot, id: u64) -> Result<&Task> {
    snapshot
        .tasks
        .iter()
        .find(|t| t.id == id)
        .context("task not found")
}

// An exported task keeps its original group. Use one path both to check the
// group and to display or submit the proposed authorization.
pub(super) fn tracked_target(
    snapshot: &PlanningSnapshot,
    t: &Task,
    cap: Capability,
) -> Result<Option<String>> {
    let Some(group) =
        CheckGroup::active_for(&snapshot.checks, t.id)?.filter(|g| g.tracking.is_some())
    else {
        return Ok(None);
    };
    check_scope(t, cap)?;
    let rule = system_rule(&NixOS, t.owner, cap)?;
    let path = NixOS.baseline(&rule)?;
    group.check_system(&snapshot.tasks, Some(&path))?;
    Ok(Some(path))
}

pub(super) fn explain(
    out: &mut impl Write,
    snapshot: &PlanningSnapshot,
    id: u64,
    cap: Capability,
    compact: bool,
) -> Result<()> {
    let t = find(snapshot, id)?;
    let rules = &snapshot.rules;
    let group = CheckGroup::active_for(&snapshot.checks, id)?;
    writeln!(
        out,
        "Task: {}\nOwner: {}\nHandoff: {}\nAgent: {}\nTask scope: {}",
        t.id,
        t.owner,
        t.handoff,
        t.context.agent.map_or("none", Agent::id),
        t.request.scope
    )?;
    let mut details = Vec::new();
    writeln!(
        details,
        "Requested scope: {}@{} on {} for task {}, handoff {}\nEffect: {}",
        cap.name(),
        cap.version(),
        cap.resource(),
        t.id,
        t.handoff,
        cap.description()
    )?;
    super::request_details(&mut details, t)?;
    let mut matched = false;
    for r in rules.iter().filter(|r| r.matches(t, cap)) {
        writeln!(details, "Match: {}", describe(r))?;
        matched = true;
    }
    if !matched {
        writeln!(details, "Match: default ask")?;
    }
    let decision = decide(rules, t, cap);
    writeln!(details, "User decision: {}", decision.name())?;
    let rule = system_rule(&NixOS, t.owner, cap);
    if cap == Capability::CriticalServices
        && decision != Decision::Deny
        && let Ok(r) = &rule
    {
        writeln!(
            details,
            "Configured system services: {}",
            r.critical.join(", ")
        )?;
    }
    if compact {
        for line in std::str::from_utf8(&details)?.lines() {
            let mut safe = String::new();
            for ch in line.chars() {
                if ch.is_ascii() {
                    safe.push(ch);
                } else {
                    safe.extend(ch.escape_debug());
                }
            }
            super::prose(out, &safe)?;
        }
    } else {
        out.write_all(&details)?;
    }
    let mut target = String::new();
    if let Ok(r) = &rule
        && let Some(unit) = &r.unit
    {
        writeln!(
            out,
            "User service: {unit} (systemd --user, dependencies may also be affected)"
        )?;
        if !t.actions.is_empty() {
            writeln!(
                out,
                "Existing action: check status only, no second restart."
            )?;
        }
        target = format!(" --unit {unit}");
    }
    let system = rule.and_then(|rule| {
        let path = NixOS.baseline(&rule)?;
        if let Some(group) = group {
            group.check_system(&snapshot.tasks, Some(&path))?;
        }
        Ok(path)
    });
    if cap == Capability::ProgramOrigin
        && decision != Decision::Deny
        && let Ok(baseline) = &system
    {
        let (running, names) = crate::domain::evidence::program_selection(baseline)?;
        writeln!(
            out,
            "Running system: {running}\nConfigured programs: {names}"
        )?;
        writeln!(
            out,
            "Read sw/bin metadata and pikanix-declarations.json from this system."
        )?;
        writeln!(
            out,
            "Save program names, Store outputs and direct package listings locally."
        )?;
        target = format!(" --baseline '{baseline}'");
    }
    if cap == Capability::CriticalServices
        && let Ok(path) = &system
    {
        // The generation pins the immutable service selection. Quote the
        // path so a valid Nix store name containing '?' stays literal.
        crate::domain::evidence::system_output(path)?;
        target = format!(" --baseline '{path}'");
    }
    match &system {
        Ok(_) => writeln!(out, "System: eligible")?,
        Err(e) => writeln!(out, "System: blocked ({e})")?,
    }
    let approved = system.as_ref().is_ok_and(|b| t.authority.approved(cap, b));
    writeln!(
        out,
        "Task approval: {}",
        if approved {
            "current"
        } else if t.authority.approval.is_some() {
            "not applicable"
        } else {
            "none"
        }
    )?;
    if let Err(e) = check_scope(t, cap) {
        writeln!(out, "Authorization: blocked ({e})")?;
    } else if let Ok(baseline) = system {
        match authorize(t, rules, cap, &baseline) {
            Ok(()) => writeln!(out, "Authorization: eligible for executor checks")?,
            Err(e) if e.is::<ApprovalRequired>() => writeln!(
                out,
                "Authorization: approval required\nApprove: pikanix policy approve {} {} --version {} --handoff {}{target}",
                t.id,
                cap.name(),
                cap.version(),
                t.handoff
            )?,
            Err(e) => writeln!(out, "Authorization: blocked ({e})")?,
        }
    } else {
        writeln!(out, "Authorization: blocked")?;
    }
    Ok(())
}
