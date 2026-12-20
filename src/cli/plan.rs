//! An editable local proposal, independent of task storage and gateway RPC.
//! Never copy free text, credentials, approvals or execution history into it.
use crate::{
    application::{
        execution::{Host, authorize, system_rule},
        plan::{self, Next},
    },
    domain::{
        agent::Agent,
        capability::Capability,
        policy::{Preference, decide},
        task::Task,
    },
    nixos::{NixOS, inference::LocalModel},
    storage::json::Store,
};
use anyhow::{Context, Result, ensure};
use clap::{Arg, ArgMatches, Command};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufRead, IsTerminal, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

const SCHEMA: u32 = 1;
const MAX_BYTES: u64 = 65536;
pub(super) const MAX_TASKS: usize = 128;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    schema: u32,
    owner: u32,
    steps: Vec<Step>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Step {
    task: u64,
    capability: String,
    version: String,
    resource: String,
}

fn task(tasks: &[Task], id: u64) -> Result<&Task> {
    tasks
        .iter()
        .find(|t| t.id == id)
        .with_context(|| format!("unknown task {id}"))
}

fn validate<'a>(draft: &Draft, tasks: &'a [Task]) -> Result<Vec<(&'a Task, Capability)>> {
    ensure!(draft.schema == SCHEMA, "unknown plan schema");
    ensure!(
        (1..=MAX_TASKS).contains(&draft.steps.len()),
        "expected 1 to {MAX_TASKS} tasks"
    );
    let mut seen = HashSet::new();
    draft
        .steps
        .iter()
        .map(|step| {
            ensure!(seen.insert(step.task), "duplicate task {}", step.task);
            let t = task(tasks, step.task)?;
            let cap = Capability::lookup(&step.capability)?;
            ensure!(t.owner == draft.owner, "plan owner mismatch");
            ensure!(
                cap.version() == step.version
                    && cap.resource() == step.resource
                    && step.resource == t.request.scope,
                "plan does not match capability version or task scope for task {}",
                t.id
            );
            Ok((t, cap))
        })
        .collect()
}

pub(super) fn propose(out: &mut impl Write, args: &ArgMatches) -> Result<()> {
    let store = Store::local()?;
    let (tasks, _) = store.planning_snapshot()?;
    let mut steps = vec![];
    for &id in args.get_many::<u64>("task").expect("required task IDs") {
        let cap = plan::propose(task(&tasks, id)?)?;
        steps.push(Step {
            task: id,
            capability: cap.name().into(),
            version: cap.version().into(),
            resource: cap.resource().into(),
        });
    }
    let mut draft = Draft {
        schema: SCHEMA,
        owner: rustix::process::geteuid().as_raw(),
        steps,
    };
    let selected = validate(&draft, &tasks)?;
    if let Some(path) = args.get_one::<PathBuf>("local-model") {
        let options = plan::inference_options(&selected)?;
        let instruction = instruction()?;
        let order = plan::rank(&LocalModel(path), &instruction, &options)?;
        // Inference can be slow. Never hold the store lock while waiting or
        // publish a proposal for a selection that changed under us.
        let (latest, _) = store.planning_snapshot()?;
        ensure!(
            validate(&draft, &latest)? == selected,
            "task changed during inference; inspect before replanning"
        );
        draft.steps = order.into_iter().map(|i| draft.steps[i].clone()).collect();
    }
    serde_json::to_writer_pretty(&mut *out, &draft)?;
    writeln!(out)?;
    Ok(())
}

fn instruction() -> Result<String> {
    let input = io::stdin();
    let mut text = String::new();
    if input.is_terminal() {
        eprintln!("Local ordering instruction (one line, no credentials):");
        input.lock().take(1026).read_line(&mut text)?;
    } else {
        input.lock().take(1027).read_to_string(&mut text)?;
    }
    if text.ends_with('\n') {
        text.pop();
        if text.ends_with('\r') {
            text.pop();
        }
    }
    Ok(text)
}

pub fn command() -> Command {
    Command::new("plan")
        .about("Inspect an editable local proposal without executing it")
        .subcommand_required(true)
        .subcommand(
            Command::new("show")
                .about("Validate all steps and show current progress and next actions")
                .arg(
                    Arg::new("file")
                        .required(true)
                        .value_parser(clap::value_parser!(PathBuf)),
                ),
        )
}

pub fn run(args: &ArgMatches) -> Result<()> {
    let m = args
        .subcommand_matches("show")
        .expect("required plan command");
    let path = m.get_one::<PathBuf>("file").expect("required plan file");
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    ensure!(file.metadata()?.is_file(), "expected a regular plan file");
    let mut bytes = vec![];
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "plan too large");
    let draft: Draft = serde_json::from_slice(&bytes).context("invalid plan")?;
    ensure!(
        serde_json::from_slice::<serde_json::Value>(&bytes)? == serde_json::to_value(&draft)?,
        "invalid plan shape"
    );
    let (tasks, rules) = Store::local()?.planning_snapshot()?;
    let steps = validate(&draft, &tasks)?;
    let mut out = io::stdout().lock();
    for (i, (t, cap)) in steps.into_iter().enumerate() {
        if i > 0 {
            writeln!(out)?;
        }
        show(&mut out, t, &rules, cap, &NixOS)?;
    }
    Ok(())
}

fn show(
    out: &mut impl Write,
    t: &Task,
    rules: &[Preference],
    cap: Capability,
    host: &impl Host,
) -> Result<()> {
    writeln!(
        out,
        "Task {}  {:?}  {}@{}  {}",
        t.id,
        t.status(),
        cap.name(),
        cap.version(),
        cap.resource()
    )?;
    writeln!(
        out,
        "Agent: {}\nHandoff: {}\nEffect: {}\nUser decision: {}",
        t.context.agent.map_or("none", Agent::id),
        t.handoff,
        cap.description(),
        decide(rules, t, cap).name()
    )?;
    if t.paused {
        writeln!(
            out,
            "Resume: pikanix task resume {} --after {}",
            t.id, t.handoff
        )?;
    } else if t.closure.is_none() {
        writeln!(
            out,
            "Pause: pikanix task revoke {} --after {}",
            t.id, t.handoff
        )?;
    }
    let (op, action) = match plan::next(t) {
        Next::Stopped => return Ok(()),
        Next::Manual => {
            return Ok(writeln!(
                out,
                "Manual progress. Inspect pikanix task show {}",
                t.id
            )?);
        }
        Next::Inspect(id) => {
            return Ok(writeln!(
                out,
                "Inspect the original job and pikanix action show {} {id} before handoff.",
                t.id
            )?);
        }
        Next::Review(id) => {
            return Ok(writeln!(
                out,
                "Review pikanix action show {} {id} before acceptance.",
                t.id
            )?);
        }
        Next::Reconcile(id) => {
            writeln!(out, "Reconcile {id} without replay.")?;
            ("reconcile", id)
        }
        Next::Run => (
            "run",
            match cap {
                Capability::CurrentSystem => "inspect",
                Capability::BuildProbe => "probe",
            },
        ),
    };
    writeln!(
        out,
        "Check: pikanix policy explain {} {} --version {}",
        t.id,
        cap.name(),
        cap.version()
    )?;
    let baseline = system_rule(host, t.owner, cap).and_then(|r| host.baseline(&r));
    match baseline {
        Err(_) => writeln!(out, "System: blocked or unavailable")?,
        Ok(b) if op == "reconcile" && t.action(action)?.intent.baseline != b => {
            writeln!(out, "Baseline changed. Inspect the original job.")?
        }
        Ok(b) => match authorize(t, rules, cap, &b) {
            Err(e) => writeln!(out, "Authorization: {e}")?,
            Ok(()) => writeln!(
                out,
                "Next: pikanix capability {op} {} {action} {} --version {} --handoff {}",
                t.id,
                cap.name(),
                cap.version(),
                t.handoff
            )?,
        },
    }
    Ok(())
}
