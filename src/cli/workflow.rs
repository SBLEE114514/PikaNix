//! Starting a workflow only prints a plan. The explicit check command
//! shares the interactive owner review with ordinary read-only checks.
use super::{plan, positive, string};
use crate::{
    application::{plan::OPTIONS, workflow::Workflow},
    storage::json::Store,
};
use anyhow::{Context, Result};
use clap::{Arg, ArgMatches, Command};
use std::io::{self, Write};

pub(super) fn command() -> Command {
    let id = Arg::new("id").value_name("NAME@REVISION").required(true);
    Command::new("workflow")
        .about("Reuse pinned operations without carrying over task approvals")
        .subcommand_required(true)
        .subcommand(
            Command::new("register")
                .about("Save an immutable revision of a user workflow")
                .arg(id.clone())
                .arg(plan::pins().required(false).required_unless_present("from-check"))
                .arg(positive("from-check").long("from-check").required(false)
                    .value_name("GROUP").conflicts_with("pin")
                    .help("Copy only the ordered versions and resources of an ordinary check")),
        )
        .subcommand(Command::new("list").about("List saved revisions and dependency availability"))
        .subcommand(Command::new("check")
            .about("Review a matching unfinished check or confirm new read-only tasks in a terminal")
            .arg(id.clone()))
        .subcommand(
            Command::new("show")
                .about("Inspect pinned effects and compare against a previous revision")
                .arg(id.clone())
                .arg(
                    Arg::new("compare")
                        .long("compare")
                        .value_name("NAME@REVISION"),
                ),
        )
        .subcommand(
            Command::new("start")
                .about("Create fresh tasks and print a JSON plan without running it")
                .arg(id)
                .arg(plan::planner())
                .arg(positive("session").long("session").required(false)),
        )
}

fn compare(out: &mut impl Write, old: &Workflow, new: &Workflow) -> Result<()> {
    writeln!(out, "Compared with {}", old.id)?;
    for (label, from, to) in [("Added", new, old), ("Removed", old, new)] {
        for step in &from.steps {
            if !to.steps.contains(step) {
                writeln!(
                    out,
                    "{label}: {}@{}  {}",
                    step.capability, step.version, step.resource
                )?;
            }
        }
    }
    let old_order = old.steps.iter().filter(|s| new.steps.contains(s));
    let new_order = new.steps.iter().filter(|s| old.steps.contains(s));
    if old_order.ne(new_order) {
        writeln!(out, "Order changed")?;
    }
    Ok(())
}

pub(super) fn run(args: &ArgMatches, store: Store) -> Result<()> {
    let (op, m) = args.subcommand().expect("required workflow command");
    let mut out = io::stdout().lock();
    if op == "register" {
        let id = string(m, "id");
        if let Some(&group) = m.get_one::<u64>("from-check") {
            store.register_from_check(id.clone(), group)?;
        } else {
            let caps = plan::selection(
                m.get_many::<String>("pin").expect("required pins"),
                &OPTIONS,
            )?;
            store.register_workflow(Workflow::new(id.clone(), &caps)?)?;
        }
        writeln!(out, "{id}")
            .and_then(|_| out.flush())
            .context("workflow saved but output failed; check workflow list")?;
        return Ok(());
    }
    if op == "start" {
        let (tasks, caps) = store.start_workflow(&string(m, "id"), plan::context(m)?)?;
        return plan::write_created(&mut out, &tasks, caps);
    }
    let records = store.workflows()?;
    if op == "list" {
        for w in records {
            let status = if w.resolve().is_ok() {
                "Available"
            } else {
                "Disabled"
            };
            writeln!(out, "{}\t{status}", w.id)?;
        }
        return Ok(());
    }
    let find = |id: &str| {
        records
            .iter()
            .find(|w| w.id == id)
            .context("workflow revision not found")
    };
    let w = find(&string(m, "id"))?;
    if op == "check" {
        return plan::check::workflow(&mut out, &store, w);
    }
    if let Some(previous) = m.get_one::<String>("compare") {
        compare(&mut out, find(previous)?, w)?;
    }
    match w.resolve() {
        Ok(caps) => {
            writeln!(
                out,
                "{}  Available (dependencies only)\nSystem access and executor readiness are checked separately.\nEach task requires separate authorization.\nInspect manual access with pikanix status --all --ping",
                w.id
            )?;
            plan::preview(&mut out, &caps)?;
            if caps.iter().all(|c| c.read_only()) {
                writeln!(
                    out,
                    "Review matching checks in a terminal: pikanix workflow check {}",
                    w.id
                )?;
            }
        }
        Err(e) => {
            writeln!(out, "Disabled: {e}")?;
            for step in &w.steps {
                writeln!(
                    out,
                    "{}@{}  {}",
                    step.capability, step.version, step.resource
                )?;
            }
        }
    }
    Ok(())
}
