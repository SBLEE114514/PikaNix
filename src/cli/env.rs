mod saved;

use super::{number, plan::check, positive, string};
use crate::{
    application::{
        environment::{Declaration, Scope, VerifiedTrial, tool},
        plan,
        task::Repository,
    },
    domain::{
        capability::{Capability, Tool},
        policy::{Decision, decide},
        task::{Status, Task, TaskContext},
    },
    nixos::{
        NixOS,
        environment::{self, Executable},
    },
    storage::json::{
        PlanningSnapshot, Store,
        environment::{FileState, contents},
    },
};
use anyhow::{Context, Result, ensure};
use clap::{Arg, ArgAction, ArgGroup, ArgMatches, Command};
use std::fs::File;
use std::io::{self, BufRead, IsTerminal, Write};

pub(super) fn command() -> Command {
    let trial = || positive("trial").help("Task number of the tool trial");
    let inspect = |name: &'static str| {
        Command::new(name)
            .arg(
                positive("task")
                    .required(false)
                    .help("Declaration task, distinct from the trial"),
            )
            .arg(
                Arg::new("here")
                    .long("here")
                    .action(ArgAction::SetTrue)
                    .help("Check all declarations recorded in this directory"),
            )
            .group(
                ArgGroup::new("target")
                    .args(["task", "here"])
                    .required(true),
            )
    };
    Command::new("env")
        .about("Try a pinned tool and optionally save a scoped Nix declaration")
        .subcommand_required(true)
        .subcommand(
            Command::new("try")
                .about("Run a fixed example in a temporary offline sandbox")
                .arg(
                    Arg::new("tool")
                        .required(true)
                        .value_parser(Tool::ALL.map(Tool::name)),
                ),
        )
        .subcommand(
            Command::new("resume")
                .about("Continue an unstarted trial or review its recorded result")
                .arg(trial()),
        )
        .subcommand(
            Command::new("history")
                .about("Find tool trials and their declaration tasks in local history")
                .arg(Arg::new("tool").value_parser(Tool::ALL.map(Tool::name))),
        )
        .subcommand(
            Command::new("show")
                .about(
                    "Review a verified trial and its saved declarations without running anything",
                )
                .arg(trial()),
        )
        .subcommand(
            Command::new("which")
                .about("Show the first PROGRAM on this process's PATH without running it")
                .arg(
                    Arg::new("program")
                        .required(true)
                        .help("One program name such as rg, not a path or arguments"),
                ),
        )
        .subcommand(
            Command::new("keep")
                .about("Preview one new declaration in this directory. Never activates it")
                .arg(trial())
                .arg(
                    Arg::new("scope")
                        .long("scope")
                        .value_parser(["project", "user", "system"])
                        .help("Choose a declaration scope. Omit in a terminal to compare options"),
                )
                .arg(
                    Arg::new("apply")
                        .long("apply")
                        .action(ArgAction::SetTrue)
                        .help("Ask to create the reviewed file and save a new owner task"),
                ),
        )
        .subcommand(inspect("verify").about(
            "Check the write receipt, declaration and current executable without running it",
        ))
        .subcommand(inspect("reconcile").about(
            "Compare the declaration in this directory to the recorded intent without writing",
        ))
}

fn terminal() -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "interactive terminal required for trials and writes"
    );
    Ok(())
}

fn history(store: &Store) -> Result<PlanningSnapshot> {
    store.existing_snapshot()?.context("no saved trials")
}

fn find(snapshot: &PlanningSnapshot, id: u64) -> Result<&Task> {
    snapshot
        .tasks
        .iter()
        .find(|t| t.id == id)
        .with_context(|| format!("unknown task {id}"))
}

fn show(out: &mut impl Write, snapshot: &PlanningSnapshot, id: u64) -> Result<()> {
    let t = find(snapshot, id)?;
    let trial = VerifiedTrial::history(t)?;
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
    let mut pending = false;
    for saved in snapshot
        .declaration_history()?
        .into_iter()
        .filter(|entry| entry.declaration.source.task == id)
    {
        let d = &saved.declaration;
        let task = saved.task.id;
        writeln!(
            out,
            "Declaration task {task} ({})  {:?}\nRecorded location: {}/{}",
            d.scope.name(),
            saved.task.status(),
            d.directory.escape_debug(),
            d.name()
        )?;
        if saved.recorded() {
            writeln!(
                out,
                "Original write receipt: recorded. After applying separately, run in the original directory: pikanix env verify {task}"
            )?;
        } else {
            writeln!(
                out,
                "Original write receipt: unknown. Do not replay. In the original directory run pikanix env reconcile {task}"
            )?;
            pending |= saved.pending();
        }
    }
    if !pending
        && decide(&snapshot.rules, t, Capability::Trial(trial.tool)) != Decision::Deny
        && matches!(t.status(), Status::ReadyForAcceptance | Status::Completed)
        && t.context.agent.is_none()
        && trial.handoff == t.handoff
    {
        if t.actions.len() != 1 {
            return Ok(writeln!(
                out,
                "This task has additional actions. To save a declaration, start a new trial with pikanix env try {}",
                trial.tool.name()
            )?);
        }
        writeln!(
            out,
            "If the system or package changed, review a new trial: pikanix env try {}",
            trial.tool.name()
        )?;
        writeln!(
            out,
            "If still available, use temporarily in your own shell (ordinary local access to files and network):\nnix --extra-experimental-features 'nix-command flakes' shell --offline '{}'",
            trial.output
        )?;
        writeln!(
            out,
            "Choose a scope: pikanix env keep {id}\nProject preview: pikanix env keep {id} --scope project"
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
    let (identity, t, cap) = if let Some(id) = existing {
        let snapshot = history(store)?;
        let t = find(&snapshot, id)?;
        let cap = Capability::Trial(tool(t)?);
        if t.status() != Status::Created {
            return show(out, &snapshot, id)
                .with_context(|| format!("inspect task show {id} before resuming"));
        }
        ensure!(t.context.agent.is_none(), "owner-managed trial required");
        check::require_executor()?;
        (snapshot.identity, t.clone(), cap)
    } else {
        let cap = Capability::Trial(Tool::parse(&string(args, "tool"))?);
        check::require_executor()?;
        writeln!(
            out,
            "Saving a local trial task. No package installation or configuration change."
        )?;
        let identity = store.initialize()?;
        let t = store.insert(plan::request(cap), TaskContext::default())?;
        (identity, t, cap)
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
    let snapshot = history(store)?;
    ensure!(identity == snapshot.identity, "changed task store");
    show(out, &snapshot, t.id)
}

fn choose_scope(
    out: &mut impl Write,
    input: impl BufRead,
    trial: &VerifiedTrial,
) -> Result<Option<Scope>> {
    writeln!(
        out,
        concat!(
            "Trial task {}   {}\n",
            "  temporary  Finish with the trial only. No declaration.\n",
            "  project    Declare it for the project's development shell.\n",
            "  user       Declare it for one account's package list.\n",
            "  system     Propose it for all users, subject to administrator review."
        ),
        trial.task,
        trial.tool.name()
    )?;
    write!(out, "Choose one scope (Enter to cancel): ")?;
    out.flush()?;
    let answer = input.lines().next().transpose()?.unwrap_or_default();
    match answer.as_str() {
        "" => writeln!(out, "Cancelled. No new task or file.")?,
        "temporary" => writeln!(out, "Trial only. No new task or file.")?,
        value => {
            return Scope::parse(value)
                .map(Some)
                .map_err(|_| anyhow::anyhow!("choose exactly temporary, project, user or system"));
        }
    }
    Ok(None)
}

fn keep(out: &mut impl Write, store: &Store, args: &ArgMatches) -> Result<()> {
    let apply = args.get_flag("apply");
    let trial = number(args, "trial");
    let review = |scope| store.review_declaration(File::open(".")?, trial, scope, &NixOS);
    let review = if let Some(value) = args.get_one::<String>("scope") {
        if apply {
            terminal()?;
        }
        review(Scope::parse(value)?)?
    } else {
        ensure!(
            io::stdin().is_terminal() && io::stdout().is_terminal(),
            "--scope is required outside an interactive terminal"
        );
        // Never hold the task lock while waiting for a choice. The normal
        // review rechecks host policy, the current system and the new file.
        let snapshot = store.planning_snapshot()?;
        let source = snapshot
            .tasks
            .into_iter()
            .find(|t| t.id == trial)
            .with_context(|| format!("unknown task {trial}"))?;
        let current = VerifiedTrial::current(&source, &snapshot.rules, &NixOS)?;
        let Some(scope) = choose_scope(out, io::stdin().lock(), &current)? else {
            return Ok(());
        };
        let review = review(scope)?;
        review.check_source(snapshot.identity, &source)?;
        review
    };
    let d = &review.declaration;
    writeln!(
        out,
        "Scope: {} ({})\nNew file: {}/{}\n+ {}",
        d.scope.name(),
        d.scope.consumer(),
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
        Ok(Executable::SearchFailed(path)) => {
            writeln!(
                out,
                "First executable: unverified. Cannot check {path:?}. {hint}"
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

fn which(out: &mut impl Write, program: &str) -> Result<()> {
    writeln!(
        out,
        "Search: this process's PATH only. Trials, declarations, enabled modules and target programs are not consulted."
    )?;
    match environment::locate(program) {
        Ok(located) => {
            writeln!(out, "First executable: {:?}", located.path)?;
            writeln!(out, "Resolved path: {:?}", located.resolved)?;
            match located.store_entry() {
                Ok(root) => writeln!(out, "Store entry: {root:?}")?,
                Err(reason) => writeln!(out, "Store entry: none; resolved path is {reason}")?,
            }
            writeln!(
                out,
                "Only this observation: it does not prove who installed the program, which configuration selected it, which version or source it came from, or that it is trustworthy."
            )?;
            Ok(())
        }
        Err(error) => {
            writeln!(out, "First executable: unverified ({error:#})")?;
            writeln!(out, "Store entry: unknown")?;
            Err(error)
        }
    }
}

pub(super) fn run(args: &ArgMatches) -> Result<()> {
    let (name, args) = args
        .subcommand()
        .context("expected an environment operation")?;
    let mut out = io::stdout().lock();
    if name == "which" {
        return which(&mut out, &string(args, "program"));
    }
    let store = Store::local()?;
    match name {
        "try" => run_trial(&mut out, &store, None, args),
        "resume" => run_trial(&mut out, &store, Some(number(args, "trial")), args),
        "history" => saved::list(
            &mut out,
            &store,
            args.get_one::<String>("tool").map(String::as_str),
        ),
        "show" => show(&mut out, &history(&store)?, number(args, "trial")),
        "keep" => keep(&mut out, &store, args),
        "verify" | "reconcile" if args.get_flag("here") => {
            saved::here(&mut out, &store, name == "verify")
        }
        "verify" | "reconcile" => inspect(&mut out, &store, number(args, "task"), name == "verify"),
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scope_is_an_exact_choice_and_never_consumes_the_write_confirmation() {
        let trial = VerifiedTrial {
            task: 7,
            action: "try".into(),
            handoff: 0,
            tool: Tool::Ripgrep,
            output: "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-ripgrep-14".into(),
        };
        for (answer, expected) in [
            ("temporary", None),
            ("", None),
            ("project", Some(Scope::Project)),
            ("user", Some(Scope::User)),
            ("system", Some(Scope::System)),
        ] {
            let lines = format!("{answer}\nyes\n");
            let mut input = lines.as_bytes();
            let mut output = Vec::new();
            assert_eq!(
                choose_scope(&mut output, &mut input, &trial).unwrap(),
                expected
            );
            assert_eq!(input, b"yes\n");
            let text = String::from_utf8(output).unwrap();
            for part in [
                "Trial task 7",
                "ripgrep",
                "temporary",
                "project",
                "user",
                "system",
            ] {
                assert!(text.contains(part), "{text}");
            }
            assert!(!text.contains("Create this exact declaration?"));
        }
        for answer in [
            "yes",
            "y",
            "default",
            "Project",
            " user",
            "system ",
            "project yes",
            "install jq",
        ] {
            let input = format!("{answer}\n");
            assert!(choose_scope(&mut Vec::new(), input.as_bytes(), &trial).is_err());
        }
        assert_eq!(
            choose_scope(&mut Vec::new(), "".as_bytes(), &trial).unwrap(),
            None
        );
    }
}
