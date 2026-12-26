use super::{field, number, plan::check, positive, string};
use crate::{
    application::{
        environment::{Declaration, Scope, VerifiedTrial, tool},
        plan,
        task::Repository,
    },
    domain::{
        capability::{Capability, Tool},
        task::{Status, Task, TaskContext},
    },
    nixos::{
        NixOS,
        environment::{self, Executable},
    },
    storage::json::{
        Store,
        environment::{FileState, contents},
    },
};
use anyhow::{Context, Result, ensure};
use clap::{Arg, ArgAction, ArgMatches, Command};
use std::fs::File;
use std::io::{self, IsTerminal, Write};

pub(super) fn command() -> Command {
    let trial = || positive("trial").help("Task number of the tool trial");
    Command::new("env")
        .about("Try a pinned tool and optionally save a scoped Nix declaration")
        .subcommand_required(true)
        .subcommand(Command::new("try")
            .about("Run a fixed example in a temporary offline sandbox")
            .arg(Arg::new("tool").required(true).value_parser(["jq", "ripgrep"])))
        .subcommand(Command::new("resume")
            .about("Continue an unstarted trial or review its recorded result")
            .arg(trial()))
        .subcommand(Command::new("show")
            .about("Inspect a verified trial without starting a program")
            .arg(trial()))
        .subcommand(Command::new("keep")
            .about("Preview one new declaration in this directory. Never activates it")
            .arg(trial())
            .arg(field("scope").value_parser(["project", "user", "system"]))
            .arg(Arg::new("apply").long("apply").action(ArgAction::SetTrue)
                .help("Ask to create the reviewed file and save a new owner task")))
        .subcommand(Command::new("verify")
            .about("Check the write receipt, declaration and current executable without running it")
            .arg(positive("task").help("Declaration task")))
        .subcommand(Command::new("reconcile")
            .about("Compare the declaration in this directory to the recorded intent without writing")
            .arg(positive("task").help("Declaration task, distinct from the trial")))
}

fn terminal() -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "interactive terminal required for trials and writes"
    );
    Ok(())
}

fn find(store: &Store, id: u64) -> Result<Task> {
    store
        .list()?
        .into_iter()
        .find(|t| t.id == id)
        .with_context(|| format!("unknown task {id}"))
}

fn show(out: &mut impl Write, t: &Task) -> Result<()> {
    let trial = VerifiedTrial::history(t)?;
    let id = trial.task;
    let action = t.action(&trial.action)?;
    let facts = action
        .execution
        .as_ref()
        .and_then(|e| e.facts.as_ref())
        .context("missing trial sample")?;
    writeln!(
        out,
        "Verified trial: {}   Task {id} ({:?})\n{}\nEvidence: pikanix action show {id} {}",
        trial.tool.name(),
        t.status(),
        super::report::summary(&action.intent.baseline, facts),
        trial.action
    )?;
    writeln!(
        out,
        "Recorded trial. Current availability has not been checked."
    )?;
    if matches!(t.status(), Status::ReadyForAcceptance | Status::Completed)
        && t.context.agent.is_none()
        && trial.handoff == t.handoff
    {
        writeln!(
            out,
            "If the system or package changed, review a new trial: pikanix env try {}",
            trial.tool.name()
        )?;
        writeln!(
            out,
            "If still available, use temporarily in your own shell (ordinary local access to files and network):\nnix shell --offline '{}'",
            trial.output
        )?;
        writeln!(
            out,
            "To keep it, choose project, user or system. Project preview: pikanix env keep {id} --scope project"
        )?;
    }
    Ok(())
}

fn run_trial(
    out: &mut impl Write,
    store: &Store,
    existing: Option<u64>,
    args: &ArgMatches,
) -> Result<()> {
    terminal()?;
    let identity = store.identity()?;
    let (t, cap) = if let Some(id) = existing {
        let t = find(store, id)?;
        let cap = Capability::Trial(tool(&t)?);
        if t.status() != Status::Created {
            return show(out, &t)
                .with_context(|| format!("inspect task show {id} before resuming"));
        }
        ensure!(t.context.agent.is_none(), "owner-managed trial required");
        check::require_executor()?;
        (t, cap)
    } else {
        let cap = Capability::Trial(Tool::parse(&string(args, "tool"))?);
        check::require_executor()?;
        writeln!(
            out,
            "Saving a local trial task. No package installation or configuration change."
        )?;
        let t = store.insert(plan::request(cap), TaskContext::default())?;
        (t, cap)
    };
    writeln!(
        out,
        "Trial task {}. Continue: pikanix env resume {}",
        t.id, t.id
    )?;
    writeln!(
        out,
        "Task {}   {}@{}   {}\n{}",
        t.id,
        cap.name(),
        cap.version(),
        cap.resource(),
        cap.description()
    )?;
    check::run_reviewed(out, store, identity, &t, cap)
        .with_context(|| format!("inspect pikanix task show {} before continuing", t.id))?;
    show(out, &find(store, t.id)?)
}

fn keep(out: &mut impl Write, store: &Store, args: &ArgMatches) -> Result<()> {
    let apply = args.get_flag("apply");
    if apply {
        terminal()?;
    }
    let scope = Scope::parse(&string(args, "scope"))?;
    let review =
        store.review_declaration(File::open(".")?, number(args, "trial"), scope, &NixOS)?;
    let d = &review.declaration;
    writeln!(
        out,
        "Scope: {} ({})\nNew file: {}/{}\n+ {}",
        scope.name(),
        scope.consumer(),
        d.directory.escape_debug(),
        d.name(),
        contents(d).trim_end()
    )?;
    writeln!(
        out,
        "Saves one owner task and one file. A consuming configuration may include this package on its next evaluation. No installation, profile update or activation now."
    )?;
    if !apply {
        return Ok(writeln!(
            out,
            "Preview only. To review and save: pikanix env keep {} --scope {} --apply",
            d.source.task,
            d.scope.name()
        )?);
    }
    write!(out, "Create this exact declaration? Type yes to save [no] ")?;
    if !check::confirm(out)? {
        return Ok(writeln!(out, "No declaration created.")?);
    }
    let id = store.keep(&review, &NixOS)?;
    writeln!(
        out,
        "Saved {}. Declaration task {id}. Inspect: pikanix env reconcile {id}\nAfter applying the configuration separately: pikanix env verify {id}",
        d.name()
    )
    .and_then(|_| out.flush())
    .with_context(|| format!("declaration saved, inspect pikanix env reconcile {id}"))?;
    Ok(())
}

fn report_executable(out: &mut impl Write, d: &Declaration) -> Result<bool> {
    let binary = d.source.tool.binary();
    let (where_found, hint) = match d.scope {
        Scope::Project => (
            "this process's PATH",
            "Re-enter the reviewed project environment and check PATH order.",
        ),
        Scope::User => (
            "this process's PATH",
            "Check PATH order in a new login session after applying the user configuration.",
        ),
        Scope::System => (
            "the running system's sw/bin",
            "Review the running system and its system package list.",
        ),
    };
    writeln!(
        out,
        "Expected executable: {}/bin/{binary}\nSearch: {where_found}",
        d.source.output
    )?;
    // PATH entries may contain control characters or arbitrary Unix bytes.
    // Debug formatting quotes and escapes the one path being reported.
    let matched = match environment::verify(d) {
        Ok(Executable::Matches(path)) => {
            writeln!(
                out,
                "First executable: {path:?}\nMatches {binary} in {where_found}: {}",
                d.source.output
            )?;
            true
        }
        Ok(Executable::Different(path)) => {
            writeln!(
                out,
                "First executable: {path:?}\nAnother {binary} takes precedence. {hint}"
            )?;
            false
        }
        Ok(Executable::Unverified(path)) => {
            writeln!(
                out,
                "First executable: {path:?}\nComparison unverified. Check whether the trial output is still available."
            )?;
            false
        }
        Ok(Executable::Unavailable) => {
            writeln!(out, "First executable: unavailable. {hint}")?;
            false
        }
        Err(error) => {
            writeln!(
                out,
                "First executable: unverified ({}). {hint}",
                error.to_string().escape_debug()
            )?;
            false
        }
    };
    writeln!(
        out,
        "Configuration source and installation history: unverified"
    )?;
    Ok(matched)
}

fn inspect(out: &mut impl Write, store: &Store, id: u64, verify: bool) -> Result<()> {
    let check = store.reconcile_declaration(&File::open(".")?, id)?;
    let d = &check.declaration;
    writeln!(
        out,
        "Declaration task: {id}\nTrial task: {}\nScope: {}\nDirectory: {}",
        d.source.task,
        d.scope.name(),
        check.directory.escape_debug()
    )?;
    if check.directory != d.directory {
        writeln!(
            out,
            "Directory moved: {} -> {}",
            d.directory.escape_debug(),
            check.directory.escape_debug()
        )?;
    }
    if check.recorded {
        writeln!(out, "Original write receipt: recorded")?;
    } else {
        writeln!(
            out,
            "Original write receipt: unknown. Do not replay the write."
        )?;
    }
    match check.file {
        FileState::Matches => writeln!(out, "File matches: {}", d.name())?,
        FileState::Missing => writeln!(out, "Declaration file: missing ({})", d.name())?,
        FileState::Changed => writeln!(out, "Declaration file: changed ({})", d.name())?,
        FileState::Unverified => writeln!(
            out,
            "Declaration file: unverified ({}). Check ownership, links and permissions.",
            d.name()
        )?,
    }
    let available = if verify {
        report_executable(out, d)?
    } else {
        writeln!(
            out,
            "Output: {}\nInstallation and activation: unverified",
            d.source.output
        )?;
        true
    };
    ensure!(check.recorded, "original write receipt unknown, no replay");
    ensure!(
        check.file == FileState::Matches,
        "inspect the declaration before continuing"
    );
    ensure!(available, "executable match unverified");
    Ok(())
}

pub(super) fn run(args: &ArgMatches) -> Result<()> {
    let (name, args) = args
        .subcommand()
        .context("expected an environment operation")?;
    let mut out = io::stdout().lock();
    let store = Store::local()?;
    match name {
        "try" => run_trial(&mut out, &store, None, args),
        "resume" => run_trial(&mut out, &store, Some(number(args, "trial")), args),
        "show" => show(&mut out, &find(&store, number(args, "trial"))?),
        "keep" => keep(&mut out, &store, args),
        "verify" | "reconcile" => inspect(&mut out, &store, number(args, "task"), name == "verify"),
        _ => unreachable!(),
    }
}
