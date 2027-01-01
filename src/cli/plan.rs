//! An editable local proposal, independent of task storage and gateway RPC.
//! Never copy free text, credentials, approvals or execution history into it.
mod change;
pub(super) mod check;
mod diff;
mod history;
pub(super) use history::overview;
mod preview;
pub(super) use preview::installed_changes;
mod verify;
pub(super) mod workbench;
use crate::{
    application::{
        execution::{Call, Host, Mode, authorize, boot_ms, system_rule},
        plan::{self, Next},
    },
    domain::{
        agent::Agent,
        capability::Capability,
        policy::{Preference, decide},
        task::{Task, TaskContext},
    },
    nixos::{NixOS, inference::LocalModel},
    storage::json::{PlanningSnapshot, Store},
};
use anyhow::{Context, Result, ensure};
use clap::{Arg, ArgGroup, ArgMatches, Command};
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
            ensure!(
                plan::OPTIONS.contains(&cap),
                "operation unavailable in plans"
            );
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

fn step(task: u64, cap: Capability) -> Step {
    Step {
        task,
        capability: cap.name().into(),
        version: cap.version().into(),
        resource: cap.resource().into(),
    }
}

pub(super) fn ask(out: &mut impl Write, args: &ArgMatches) -> Result<()> {
    let path = args.get_one::<PathBuf>("local-model")
        .context("agent ask requires --local-model PATH. Without a model, try pikanix plan check --preview or pikanix capability list. Neither creates tasks.")?;
    let caps = plan::ask(&instruction()?, &LocalModel(path))?;
    if caps.is_empty() {
        return Ok(writeln!(out, "No matching proposal. No tasks created.")?);
    }
    writeln!(
        out,
        "Proposal only. Check the scope and effects before creating tasks."
    )?;
    preview_proposal(out, &caps)?;
    writeln!(out, "Alternatively, create a new plan assigned to Pika:")?;
    write!(out, "pikanix plan create --read-only --agent pika")?;
    for cap in caps {
        write!(out, " {}@{}", cap.name(), cap.version())?;
    }
    writeln!(out)?;
    Ok(())
}

pub(super) fn preview(out: &mut impl Write, caps: &[Capability]) -> Result<()> {
    for (i, &cap) in caps.iter().enumerate() {
        let request = plan::request(cap);
        writeln!(
            out,
            "{}. {}@{}  {}",
            i + 1,
            cap.name(),
            cap.version(),
            request.scope,
        )?;
        super::prose(out, &format!("   {}", request.goal))?;
        writeln!(out, "   {}", request.constraints.join(", "))?;
        super::prose(out, &format!("   Acceptance: {}", request.acceptance))?;
    }
    Ok(())
}

pub(super) fn preview_proposal(out: &mut impl Write, caps: &[Capability]) -> Result<()> {
    preview(out, caps)?;
    // Print only canonical, locally resolved pins. Never execute proposal text.
    if !caps.is_empty() && caps.iter().all(|cap| cap.read_only()) {
        writeln!(
            out,
            "Review the matching unfinished check or confirm a new one as owner."
        )?;
        write!(out, "pikanix plan check --reuse")?;
        for cap in caps {
            write!(out, " {}@{}", cap.name(), cap.version())?;
        }
        writeln!(out)?;
    }
    Ok(())
}

pub(super) fn selection<'a>(
    pins: impl IntoIterator<Item = &'a String>,
    allowed: &[Capability],
) -> Result<Vec<Capability>> {
    let mut caps = vec![];
    for pin in pins {
        let (name, version) = pin.split_once('@').context("expected capability@version")?;
        let cap = Capability::lookup(name)?;
        ensure!(
            allowed.contains(&cap) && cap.version() == version,
            "unsupported operation or version"
        );
        ensure!(!caps.contains(&cap), "duplicate operation");
        caps.push(cap);
    }
    ensure!(!caps.is_empty(), "empty operation selection");
    Ok(caps)
}

fn create(out: &mut impl Write, args: &ArgMatches) -> Result<()> {
    let caps = selection(
        args.get_many::<String>("pin").expect("required pins"),
        &plan::OPTIONS,
    )?;
    ensure!(
        !args.get_flag("read-only") || caps.iter().all(|c| c.read_only()),
        "read-only plan cannot include a write"
    );
    let requests = caps.iter().copied().map(plan::request).collect();
    let tasks = Store::local()?.insert_many(requests, context(args)?)?;
    write_created(out, &tasks, caps)
}

pub(super) fn planner() -> Arg {
    Arg::new("agent")
        .long("agent")
        .value_name("AGENT")
        .help("Explicitly assign planning and match this agent's rules. Defaults to manual.")
}

pub(super) fn context(args: &ArgMatches) -> Result<TaskContext> {
    Ok(TaskContext {
        agent: args
            .get_one::<String>("agent")
            .map(|id| Agent::lookup(id))
            .transpose()?,
        session: args.get_one::<u64>("session").copied(),
    })
}

pub(super) fn write_created(
    out: &mut impl Write,
    tasks: &[Task],
    caps: Vec<Capability>,
) -> Result<()> {
    let draft = Draft {
        schema: SCHEMA,
        owner: tasks[0].owner,
        steps: tasks.iter().zip(caps).map(|(t, c)| step(t.id, c)).collect(),
    };
    write_draft(out, &draft).with_context(|| {
        let ids = tasks.iter().map(|t| t.id.to_string()).collect::<Vec<_>>().join(" ");
        format!("tasks saved but output failed; recover with pikanix plan export {ids} instead of repeating creation")
    })
}

fn write_draft(out: &mut impl Write, draft: &Draft) -> Result<()> {
    serde_json::to_writer_pretty(&mut *out, draft)?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}

pub(super) fn agent_plan(out: &mut impl Write, args: &ArgMatches) -> Result<()> {
    export(out, args, true)
}

fn export(out: &mut impl Write, args: &ArgMatches, as_agent: bool) -> Result<()> {
    let store = Store::local()?;
    let snapshot = store.planning_snapshot()?;
    let tasks = &snapshot.tasks;
    let mut steps = vec![];
    for &id in args.get_many::<u64>("task").expect("required task IDs") {
        let t = task(tasks, id)?;
        let cap = plan::resolve_scope(t)?;
        if as_agent {
            ensure!(
                t.context.agent == Some(Agent::Pika),
                "task {id} is not assigned to Pika"
            );
            ensure!(
                cap.read_only(),
                "automatic proposals are read-only. Recover an existing explicit plan with pikanix plan export"
            );
        }
        steps.push(step(id, cap));
    }
    let mut draft = Draft {
        schema: SCHEMA,
        owner: rustix::process::geteuid().as_raw(),
        steps,
    };
    let selected = validate(&draft, tasks)?;
    if as_agent && let Some(path) = args.get_one::<PathBuf>("local-model") {
        let options = plan::inference_options(&selected)?;
        let instruction = instruction()?;
        let order = plan::rank(&LocalModel(path), &instruction, &options)?;
        // Inference can be slow. Never hold the store lock while waiting or
        // publish a proposal for a selection that changed under us.
        let latest = store.planning_snapshot()?;
        ensure!(
            latest.identity == snapshot.identity && validate(&draft, &latest.tasks)? == selected,
            "task changed during inference; inspect before replanning"
        );
        draft.steps = order.into_iter().map(|i| draft.steps[i].clone()).collect();
    }
    write_draft(out, &draft)
}

fn instruction() -> Result<String> {
    let input = io::stdin();
    let mut text = String::new();
    if input.is_terminal() {
        eprintln!("Local instruction (one line, no credentials):");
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

pub(super) fn pins() -> Arg {
    Arg::new("pin")
        .value_name("CAPABILITY@VERSION")
        .required(true)
        .num_args(1..=plan::OPTIONS.len())
}

pub fn command() -> Command {
    let from_store = || {
        Arg::new("from-store").long("from-store")
            .action(clap::ArgAction::SetTrue)
            .conflicts_with("config")
            .help("Read declarations published in local NixOS outputs. Use exact /nix/store system paths")
    };
    let file = Arg::new("file")
        .required(true)
        .value_parser(clap::value_parser!(PathBuf));
    Command::new("plan")
        .about("Create, inspect and run an editable local proposal")
        .subcommand_required(true)
        .subcommand(
            Command::new("check")
                .about("Review and run local read-only checks as owner")
                .arg(Arg::new("preview").long("preview").action(clap::ArgAction::SetTrue)
                    .help("Show scope and current access without creating tasks or contacting the executor"))
                .arg(Arg::new("reuse").long("reuse").action(clap::ArgAction::SetTrue)
                    .help("Review the latest unfinished check with these exact steps or confirm a new group"))
                .arg(Arg::new("pick").long("pick").action(clap::ArgAction::SetTrue)
                    .conflicts_with_all(["preview", "pin"])
                    .help("Choose one default read-only check in the terminal, then review it"))
                .arg(pins().required(false)),
        )
        .subcommand(Command::new("history").about("List saved system checks, newest first"))
        .subcommand(
            Command::new("track")
                .about("Record a read-only baseline before a NixOS change, without activating it")
                .arg(from_store())
                .arg(Arg::new("config").long("config").action(clap::ArgAction::SetTrue)
                    .help("Use a flake lib.preview configuration export instead of a closure"))
                .arg(Arg::new("critical").long("critical").action(clap::ArgAction::SetTrue)
                    .help("Also check the configured critical system services now and on verification"))
                .arg(Arg::new("candidate").required(true).value_name("CANDIDATE")
                    .value_parser(clap::value_parser!(PathBuf))),
        )
        .subcommand(
            Command::new("verify")
                .about("Continue a tracked check or verify it on a later boot (default: latest baseline)")
                .arg(Arg::new("live").long("live").action(clap::ArgAction::SetTrue)
                    .help("Check a runtime change on the same boot after a completed baseline"))
                .arg(Arg::new("recovery").long("recovery").action(clap::ArgAction::SetTrue)
                    .conflicts_with("live")
                    .help("Check again after a separate recovery on this boot. Never rolls back the system"))
                .arg(super::positive("before").required(false).value_name("BASELINE")),
        )
        .subcommand(
            Command::new("preview")
                .about("Compare local Nix exports or system declarations without activation")
                .arg(from_store().help("Read local NixOS declarations from two exact Store paths or a tracked --change"))
                .arg(Arg::new("config").long("config").action(clap::ArgAction::SetTrue).help("Compare evaluated declarations from the flake lib.preview function"))
                .arg(super::positive("change").required(false).long("change").value_name("BASELINE")
                    .requires("from-store").conflicts_with_all(["before", "after", "config"])
                    .help("Compare the original observed running system and tracked candidate in the local Store"))
                .arg(Arg::new("before").required_unless_present("change").value_name("BEFORE").value_parser(clap::value_parser!(PathBuf)))
                .arg(Arg::new("after").required_unless_present("change").value_name("AFTER").value_parser(clap::value_parser!(PathBuf)))
                .arg(Arg::new("all").long("all").action(clap::ArgAction::SetTrue)
                    .help("Show all changed paths instead of the five largest on each side")),
        )
        .subcommand(
            Command::new("diff")
                .about("Compare two saved check groups in the given order without running checks")
                .arg(from_store().conflicts_with("candidate")
                    .help("Also read declarations in both observed NixOS outputs from the local Store"))
                .arg(super::positive("before").value_name("BEFORE").required(false)
                    .required_unless_present_any(["last", "previous"]))
                .arg(super::positive("after").value_name("AFTER").required(false)
                    .required_unless_present_any(["last", "previous"]))
                .arg(Arg::new("last").long("last").action(clap::ArgAction::SetTrue)
                    .conflicts_with_all(["before", "after", "previous"])
                    .help("Compare the two most recently created checks, including incomplete ones"))
                .arg(Arg::new("previous").long("previous")
                    .value_name("ANCHOR")
                    .num_args(0..=1)
                    .value_parser(clap::value_parser!(u64).range(1..))
                    .conflicts_with_all(["before", "after", "last"])
                    .help("Compare the last created check, or the named check, with the newest earlier ordinary check with the same steps"))
                .arg(Arg::new("config").long("config").num_args(2)
                    .value_names(["BEFORE.json", "AFTER.json"]).value_parser(clap::value_parser!(PathBuf))
                    .conflicts_with("candidate")
                    .help("Relate new failures and critical service state changes to matching system exports"))
                .arg(Arg::new("candidate").long("candidate")
                    .value_name("CANDIDATE.json").value_parser(clap::value_parser!(PathBuf))
                    .help("Compare the second group's generation evidence with a Nix closure export")),
        )
        .subcommand(
            Command::new("why")
                .about("Trace an unverified export's shortest reference chain to a Store path or located program")
                .override_usage("pikanix plan why <CLOSURE.json> <STORE_PATH|--program <NAME>>")
                .arg(Arg::new("export")
                    .required(true).value_name("CLOSURE.json")
                    .value_parser(clap::value_parser!(PathBuf)))
                .arg(Arg::new("program").long("program").value_name("NAME")
                    .help("Locate this program on the current PATH and trace its Store entry instead of a given path"))
                .arg(Arg::new("target").value_name("STORE_PATH"))
                .group(ArgGroup::new("target_kind").args(["target", "program"])
                    .required(true).multiple(false)),
        )
        .subcommand(
            Command::new("resume")
                .about("Review and continue a saved check in this terminal (default: latest unfinished)")
                .arg(super::positive("check").required(false).value_name("GROUP")),
        )
        .subcommand(
            Command::new("export")
                .about("Rebuild a JSON draft for existing exact task scopes without changing assignments")
                .arg(super::positive("task").num_args(1..=MAX_TASKS)),
        )
        .subcommand(
            Command::new("report")
                .about("Review saved read-only checks together without issuing new requests")
                .arg(Arg::new("json").long("json").action(clap::ArgAction::SetTrue)
                    .conflicts_with_all(["task", "from-store"])
                    .help("Local summary of --check, --last or --change without paths, service names or free text"))
                .arg(super::positive("task").required(false).num_args(1..=MAX_TASKS))
                .arg(super::positive("check").required(false).long("check").value_name("GROUP"))
                .arg(Arg::new("last").long("last").action(clap::ArgAction::SetTrue))
                .arg(super::positive("change").required(false).long("change").value_name("BASELINE")
                    .help("Review the baseline and all linked checks from saved evidence"))
                .arg(Arg::new("from-store").long("from-store").action(clap::ArgAction::SetTrue)
                    .requires("change").conflicts_with_all(["task", "check", "last"])
                    .help("Also compare declarations in the observed local NixOS outputs"))
                .group(ArgGroup::new("source").args(["task", "check", "last", "change"]).required(true)),
        )
        .subcommand(
            Command::new("create")
                .about("Create tasks for selected operations and print a JSON draft")
                .arg(planner())
                .arg(super::read_only())
                .arg(pins())
                .arg(super::positive("session").long("session").required(false)),
        )
        .subcommand(
            Command::new("show")
                .about("Validate all steps and show current progress and next actions")
                .arg(file.clone()),
        )
        .subcommand(
            Command::new("run")
                .about("Run confirmed steps in order until blocked")
                .arg(file)
                .arg(
                    super::field("confirm")
                        .help("Exact confirmation from plan show, grants no permissions"),
                ),
        )
}

pub fn run(args: &ArgMatches) -> Result<()> {
    let (op, m) = args.subcommand().expect("required plan command");
    let mut out = io::stdout().lock();
    if op == "check" {
        return check::run(&mut out, m);
    }
    if op == "history" {
        return history::list(&mut out);
    }
    if op == "track" {
        return verify::track(
            &mut out,
            m.get_one::<PathBuf>("candidate").unwrap(),
            m.get_flag("config"),
            m.get_flag("from-store"),
            m.get_flag("critical"),
        );
    }
    if op == "verify" {
        return verify::resume(&mut out, m);
    }
    if op == "preview" {
        if let Some(id) = m.get_one::<u64>("change") {
            ensure!(
                m.get_flag("from-store"),
                "change previews require explicit --from-store"
            );
            return change::preview(&mut out, *id, m.get_flag("all"));
        }
        let render = if m.get_flag("from-store") {
            preview::installed
        } else if m.get_flag("config") {
            preview::configuration
        } else {
            preview::run
        };
        return render(
            &mut out,
            m.get_one::<PathBuf>("before").unwrap(),
            m.get_one::<PathBuf>("after").unwrap(),
            m.get_flag("all"),
        );
    }
    if op == "diff" {
        let selection = if m.get_flag("last") {
            diff::Selection::Last
        } else if m.contains_id("previous") {
            diff::Selection::Previous(m.get_one::<u64>("previous").copied())
        } else {
            diff::Selection::Pair(
                m.get_one::<u64>("before")
                    .copied()
                    .expect("required before"),
                m.get_one::<u64>("after").copied().expect("required after"),
            )
        };
        return diff::run(
            &mut out,
            selection,
            m.get_one::<PathBuf>("candidate").map(PathBuf::as_path),
            if m.get_flag("from-store") {
                Some(diff::Declarations::Store)
            } else {
                m.get_many::<PathBuf>("config").map(|mut files| {
                    diff::Declarations::Exports(
                        files.next().unwrap().as_path(),
                        files.next().unwrap().as_path(),
                    )
                })
            },
        );
    }
    if op == "why" {
        let export = m.get_one::<PathBuf>("export").unwrap();
        if let Some(program) = m.get_one::<String>("program") {
            return preview::why_program(&mut out, export, program);
        }
        let target = m.get_one::<String>("target").expect("required STORE_PATH");
        return preview::why(&mut out, export, target);
    }
    if op == "resume" {
        return history::resume(&mut out, m.get_one::<u64>("check").copied());
    }
    if op == "export" {
        return export(&mut out, m, false);
    }
    if op == "report" {
        if let Some(&id) = m.get_one::<u64>("change") {
            if m.get_flag("json") {
                return change::json(&mut out, id);
            }
            return change::report(&mut out, id, m.get_flag("from-store"));
        }
        if !m.contains_id("task") {
            return history::report(
                &mut out,
                m.get_one::<u64>("check").copied(),
                m.get_flag("json"),
            );
        }
        return check::report(&mut out, m);
    }
    if op == "create" {
        return create(&mut out, m);
    }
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
    let store = Store::local()?;
    let snapshot = store.planning_snapshot()?;
    let steps = validate(&draft, &snapshot.tasks)?;
    let confirmation = steps
        .iter()
        .map(|(t, c)| {
            let id = format!("{}@{}", t.id, t.handoff);
            match c {
                Capability::CurrentSystem | Capability::BuildProbe => id,
                _ => format!("{id}={}@{}", c.name(), c.version()),
            }
        })
        .collect::<Vec<_>>()
        .join(",");
    if op == "run" {
        ensure!(
            super::string(m, "confirm") == confirmation,
            "plan confirmation mismatch; check plan show"
        );
        return dispatch(&mut out, &store, &snapshot, &steps);
    }
    let mut confirmable = true;
    for (i, &(t, cap)) in steps.iter().enumerate() {
        if i > 0 {
            writeln!(out)?;
        }
        // Verified history remains reviewable after another boot.
        let target = match plan::next(t) {
            Next::Run | Next::Reconcile(_) => super::policy::tracked_target(&snapshot, t, cap),
            _ => Ok(None),
        };
        confirmable &= target.is_ok() && plan::pending(t, cap).is_ok();
        show(&mut out, t, &snapshot.rules, cap, target)?;
    }
    if confirmable {
        writeln!(out, "\nPlan order and handoffs: --confirm {confirmation}")?;
    }
    Ok(())
}

fn dispatch(
    out: &mut impl Write,
    store: &Store,
    initial: &PlanningSnapshot,
    steps: &[(&Task, Capability)],
) -> Result<()> {
    let identity = initial.identity;
    // Inspect the entire selection before the first side effect.
    let pending = steps
        .iter()
        .map(|&(t, c)| {
            let pending = plan::pending(t, c)?;
            if pending {
                super::policy::tracked_target(initial, t, c)
                    .with_context(|| format!("task {} cannot continue", t.id))?;
            }
            Ok(pending)
        })
        .collect::<Result<Vec<_>>>()?;
    for (index, &(expected, cap)) in steps.iter().enumerate() {
        if !pending[index] {
            writeln!(out, "{}\tAlready verified", expected.id)?;
            continue;
        }
        // Do not hold the lock across RPC. Stop after a pause, handoff or
        // cancellation, including changes to other steps while we waited.
        let snapshot = store.planning_snapshot()?;
        ensure!(
            snapshot.identity == identity,
            "different task store; check plan show"
        );
        for (i, &(original, operation)) in steps.iter().enumerate() {
            let current = task(&snapshot.tasks, original.id)?;
            ensure!(
                current.handoff == original.handoff,
                "handoff changed; check plan show"
            );
            if i < index {
                ensure!(
                    !plan::pending(current, operation)?,
                    "missing verified result; check plan show"
                );
            } else {
                ensure!(current == original, "task changed; check plan show");
            }
        }
        let id = expected.id;
        let reply = run_step(store, identity, expected, cap, &snapshot.rules)?;
        writeln!(
            out,
            "{id}\t{}\t{}\nResult: {}",
            plan::action_id(cap),
            reply.status,
            super::report::result(&reply)
        )
        .and_then(|_| out.flush())
        .with_context(|| format!("task {id} verified but output failed; check plan show"))?;
    }
    Ok(())
}

fn run_step(
    store: &Store,
    identity: (u64, u64),
    expected: &Task,
    cap: Capability,
    rules: &[Preference],
) -> Result<crate::gateway::Verified> {
    let id = expected.id;
    let baseline = system_rule(&NixOS, expected.owner, cap)
        .and_then(|rule| NixOS.baseline(&rule))
        .with_context(|| format!("task {id}: system blocked or unavailable"))?;
    authorize(expected, rules, cap, &baseline).with_context(|| {
        format!(
            "task {id} stopped; inspect pikanix policy explain {id} {} --version {}",
            cap.name(),
            cap.version()
        )
    })?;
    let call = Call {
        task: id,
        action: plan::action_id(cap).into(),
        capability: cap,
        version: cap.version().into(),
        handoff: expected.handoff,
        mode: Mode::Run,
        submitted_ms: boot_ms()?,
    };
    let reply = crate::gateway::submit_at(store, &call, identity, expected.authority.revision)
        .with_context(|| format!("task {id} stopped; inspect pikanix task show {id}"))?;
    Ok(reply)
}

fn show(
    out: &mut impl Write,
    t: &Task,
    rules: &[Preference],
    cap: Capability,
    target: Result<Option<String>>,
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
    super::request_details(out, t)?;
    writeln!(
        out,
        "Executor: {}",
        if crate::gateway::socket_present() {
            "socket present, live checks at dispatch"
        } else {
            "socket unavailable, check systemctl --user status pikanix-executor.service"
        }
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
        Next::Run => ("run", plan::action_id(cap)),
    };
    writeln!(
        out,
        "Check: pikanix policy explain {} {} --version {}",
        t.id,
        cap.name(),
        cap.version()
    )?;
    let baseline = match target {
        Err(e) => return Ok(writeln!(out, "Tracked check blocked ({e}).")?),
        Ok(Some(path)) => Ok(path),
        Ok(None) => system_rule(&NixOS, t.owner, cap).and_then(|r| NixOS.baseline(&r)),
    };
    match baseline {
        Err(e) => writeln!(
            out,
            "System: blocked or unavailable ({e}). Check the NixOS module and UID permissions."
        )?,
        Ok(b) if op == "reconcile" && t.action(action)?.intent.baseline != b => {
            writeln!(out, "Baseline changed. Inspect the original job.")?
        }
        Ok(b) => {
            writeln!(out, "System: eligible")?;
            match authorize(t, rules, cap, &b) {
                Err(e) => writeln!(out, "Authorization: {e}")?,
                Ok(()) => writeln!(
                    out,
                    "Next: pikanix capability {op} {} {action} {} --version {} --handoff {}",
                    t.id,
                    cap.name(),
                    cap.version(),
                    t.handoff
                )?,
            }
        }
    }
    Ok(())
}
