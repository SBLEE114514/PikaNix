use super::{Executable, FileState, Scope, Store, environment, tool};
use crate::application::environment::TrialEvidence;
use crate::storage::json::environment::DirectoryMatch;
use anyhow::{Result, ensure};
use std::{collections::BTreeMap, fs::File, io::Write};

fn receipt(recorded: bool) -> &'static str {
    if recorded { "recorded" } else { "unknown" }
}

pub(super) fn list(out: &mut impl Write, store: &Store, filter: Option<&str>) -> Result<()> {
    let Some(snapshot) = store.existing_snapshot()? else {
        return Ok(writeln!(out, "No saved tool trials.")?);
    };
    let mut declarations = BTreeMap::new();
    for saved in snapshot.declaration_history()? {
        declarations
            .entry(saved.declaration.source.task)
            .or_insert_with(Vec::new)
            .push(saved);
    }
    let mut found = false;
    for task in snapshot.tasks.iter().rev() {
        let Ok(tool) = tool(task) else { continue };
        if filter.is_some_and(|name| name != tool.name()) {
            continue;
        }
        found = true;
        let id = task.id;
        let (label, result, detail) = match TrialEvidence::classify(task) {
            TrialEvidence::Verified => ("Trial task", "result verified", "env"),
            TrialEvidence::Managed => ("Trial task", "result unverified", "task"),
            TrialEvidence::ScopeOnly => (
                "Same-scope task",
                "unverified, no managed trial evidence",
                "task",
            ),
        };
        writeln!(
            out,
            "{label} {id}   {}   {:?}   {result}   pikanix {detail} show {id}",
            tool.name(),
            task.status()
        )?;
        for saved in declarations.remove(&id).into_iter().flatten() {
            writeln!(
                out,
                "  Declaration task {}   {}   {:?}   receipt {}",
                saved.task.id,
                saved.declaration.scope.name(),
                saved.task.status(),
                receipt(saved.recorded())
            )?;
        }
    }
    if found {
        writeln!(
            out,
            "History only. Check files in their original directory with pikanix env reconcile --here."
        )?;
    } else {
        writeln!(out, "No saved tool trials.")?;
    }
    Ok(())
}

pub(super) fn here(out: &mut impl Write, store: &Store, verify: bool) -> Result<()> {
    let rows = store.reconcile_here(&File::open(".")?)?;
    ensure!(
        !rows.is_empty(),
        "no declarations recorded here, see pikanix env history"
    );
    let command = if verify { "verify" } else { "reconcile" };
    let mut ok = true;
    for row in rows {
        match row {
            DirectoryMatch::Multiple(name, ids) => {
                ok = false;
                let tasks = ids
                    .iter()
                    .map(u64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(
                    out,
                    "{name}   multiple tasks: {tasks}   choose one with pikanix env {command} TASK"
                )?;
            }
            DirectoryMatch::One(id, check) => {
                let d = &check.declaration;
                let file = match check.file {
                    FileState::Matches => "matches",
                    FileState::Changed => "changed",
                    FileState::Missing => "missing",
                    FileState::Unverified => "unverified",
                };
                write!(
                    out,
                    "{}   task {id}   receipt {}   file {file}",
                    d.name(),
                    receipt(check.recorded)
                )?;
                if verify {
                    let source = match d.scope {
                        Scope::Project | Scope::User => "PATH",
                        Scope::System => "running system sw/bin",
                    };
                    let result = environment::verify(d);
                    ok &= matches!(result, Ok(Executable::Matches(_)));
                    let label = match result {
                        Ok(Executable::Matches(_)) => "matches",
                        Ok(Executable::Different(_)) => "different",
                        Ok(Executable::Unavailable) => "unavailable",
                        Ok(Executable::SearchFailed(_) | Executable::Unverified(_)) | Err(_) => {
                            "unverified"
                        }
                    };
                    write!(out, "   executable {label} ({source})")?;
                }
                writeln!(out, "\n  pikanix env {command} {id}")?;
                if !check.recorded {
                    writeln!(out, "  Do not replay the write.")?;
                }
                ok &= check.recorded && check.file == FileState::Matches;
            }
        }
    }
    writeln!(
        out,
        "Configuration source and installation history: unverified"
    )?;
    ensure!(ok, "review the listed declarations individually");
    Ok(())
}
