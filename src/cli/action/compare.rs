use crate::{
    application::compare::{Difference, Presence, compare},
    cli::{
        number, positive,
        report::{service_result, source_name},
    },
    domain::{evidence::Capacity, task::Task},
};
use anyhow::Result;
use clap::{Arg, ArgMatches, Command};
use std::io::{self, Write};

pub(super) fn command() -> Command {
    Command::new("compare")
        .about("Compare two saved read-only checks in the given order, without querying the system")
        .arg(positive("before").help("Reference task ID"))
        .arg(positive("after").help("Comparison task ID"))
        .arg(
            Arg::new("before-action")
                .long("before-action")
                .help("Select one action in the reference task"),
        )
        .arg(
            Arg::new("after-action")
                .long("after-action")
                .help("Select one action in the comparison task"),
        )
}

pub(super) fn run(args: &ArgMatches, tasks: &[Task]) -> Result<()> {
    let keys = [("before", "before-action"), ("after", "after-action")].map(|(task, action)| {
        (
            number(args, task),
            args.get_one::<String>(action).map(String::as_str),
        )
    });
    let comparison = compare(tasks, keys)?;
    let [a, b] = comparison.actions;
    let mut out = io::stdout().lock();
    writeln!(
        out,
        "Saved {}@{} (task {} -> task {}, input order, no live queries)",
        a.intent.capability, a.intent.capability_version, keys[0].0, keys[1].0
    )?;
    field(
        &mut out,
        "Running system",
        [
            Some(a.intent.baseline.as_str()),
            Some(b.intent.baseline.as_str()),
        ],
    )?;
    match comparison.difference {
        Difference::CurrentSystem => {}
        Difference::Critical(units) => crate::cli::report::critical_changes(&mut out, units)?,
        Difference::Generations {
            booted,
            profile,
            generation,
            candidate,
        } => {
            field(&mut out, "Booted system", booted)?;
            field(&mut out, "System profile", profile)?;
            field(&mut out, "Profile generation", generation)?;
            formatted_field(&mut out, "Boot candidate", candidate, |(source, path)| {
                format!("{} {path}", source_name(source))
            })?;
            writeln!(out, "Next boot: unknown (candidates only)")?;
        }
        Difference::Services {
            totals: [a, b],
            omitted,
            units,
        } => {
            writeln!(
                out,
                "Failed at initial listing: {a} -> {b}. Details refer to the follow-up lookup in each saved check."
            )?;
            if omitted != [0, 0] {
                writeln!(
                    out,
                    "Lists incomplete. Names omitted: {} -> {}",
                    omitted[0], omitted[1]
                )?;
            }
            for (name, presence) in units {
                let (label, detail) = match presence {
                    Presence::New(y) => ("New failure", service_result(&y).into()),
                    Presence::Gone(x) => ("No longer listed", service_result(&x).into()),
                    Presence::Both(x, y) => (
                        "Listed in both",
                        format!("{} -> {}", service_result(&x), service_result(&y)),
                    ),
                    Presence::UnknownBefore(y) => ("Unknown before", service_result(&y).into()),
                    Presence::UnknownAfter(x) => ("Unknown after", service_result(&x).into()),
                };
                writeln!(out, "{label}: {name} ({detail})")?;
            }
            writeln!(
                out,
                "List changes alone do not establish recovery or cause."
            )?;
        }
        Difference::Space {
            root,
            store,
            allocated,
        } => {
            filesystem(&mut out, "/", root)?;
            filesystem(&mut out, "/nix/store", store)?;
            writeln!(
                out,
                "Store allocated estimate: {} -> {} | reclaimable=unknown",
                bytes(allocated[0]),
                bytes(allocated[1])
            )?;
            writeln!(
                out,
                "Paths may share storage or refer to different filesystems across checks."
            )?;
        }
    }
    for ((id, _), action) in keys.into_iter().zip(comparison.actions) {
        writeln!(
            out,
            "Evidence: pikanix action show {id} {}",
            action.intent.id
        )?;
    }
    Ok(())
}

fn field<T: Eq + std::fmt::Display>(
    out: &mut impl Write,
    name: &str,
    pair: [Option<T>; 2],
) -> io::Result<()> {
    formatted_field(out, name, pair, |v| v.to_string())
}

fn formatted_field<T: Eq>(
    out: &mut impl Write,
    name: &str,
    [a, b]: [Option<T>; 2],
    render: impl Fn(&T) -> String,
) -> io::Result<()> {
    let status = match (&a, &b) {
        (Some(x), Some(y)) if x == y => return writeln!(out, "{name}: unchanged ({})", render(x)),
        (Some(_), Some(_)) => "changed",
        (None, None) => return writeln!(out, "{name}: unknown"),
        _ => "unknown",
    };
    let value = |v: Option<T>| v.as_ref().map_or_else(|| "unknown".into(), &render);
    writeln!(out, "{name}: {status} ({} -> {})", value(a), value(b))
}

fn bytes(value: Option<u128>) -> String {
    value.map_or_else(|| "unknown".into(), |n| format!("{n} B"))
}

fn filesystem(out: &mut impl Write, path: &str, pair: [Option<Capacity>; 2]) -> io::Result<()> {
    let [a, b] = pair.map(|value| bytes(value.map(|c| c.available)));
    let [total_before, total_after] = pair.map(|value| bytes(value.map(|c| c.total)));
    let [x, y] = pair.map(|value| value.map_or("unknown", |c| if c.low() { "yes" } else { "no" }));
    writeln!(
        out,
        "{path} available: {a} -> {b} | low-space={x} -> {y} | total={total_before} -> {total_after}"
    )
}
