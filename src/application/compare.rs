//! Compare two observations from one validated snapshot. Argument order is
//! explicit: neither task IDs nor artifact retention dates imply chronology.
use crate::domain::{
    action::{Action, Step},
    capability::Capability,
    evidence::{BootSource, Capacity, CriticalState, Facts, ServiceResult},
    task::Task,
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

pub(crate) struct Comparison<'a> {
    pub actions: [&'a Action; 2],
    pub difference: Difference<'a>,
}

pub(crate) enum Difference<'a> {
    CurrentSystem,
    Critical(UnitPairs<'a, CriticalState>),
    Generations {
        booted: [Option<&'a str>; 2],
        profile: [Option<&'a str>; 2],
        generation: [Option<u64>; 2],
        candidate: [Option<&'a (BootSource, String)>; 2],
    },
    Services {
        totals: [usize; 2],
        omitted: [usize; 2],
        units: BTreeMap<&'a str, Presence>,
    },
    Space {
        root: [Option<Capacity>; 2],
        store: [Option<Capacity>; 2],
        allocated: [Option<u128>; 2],
    },
}

/// Membership refers to the initial failed list. A later detail lookup
/// may already show a different service state.
pub(crate) enum Presence {
    New(ServiceResult),
    Gone(ServiceResult),
    Both(ServiceResult, ServiceResult),
    UnknownBefore(ServiceResult),
    UnknownAfter(ServiceResult),
}

fn select<'a>(tasks: &'a [Task], (id, key): (u64, Option<&str>)) -> Result<&'a Action> {
    let t = tasks
        .iter()
        .find(|t| t.id == id)
        .with_context(|| format!("unknown task {id}"))?;
    let a = if let Some(key) = key {
        t.action(key)?
    } else {
        let mut managed = t.actions.iter().filter(|a| a.execution.is_some());
        let first = managed.next().context("no managed action to compare")?;
        ensure!(
            managed.next().is_none(),
            "multiple managed actions in task {id}; specify --before-action or --after-action"
        );
        first
    };
    ensure!(
        a.execution.is_some() && a.latest() == Step::Verified,
        "expected a verified managed action in task {id}"
    );
    Ok(a)
}

pub(crate) fn compare<'a>(
    tasks: &'a [Task],
    keys: [(u64, Option<&str>); 2],
) -> Result<Comparison<'a>> {
    let a = select(tasks, keys[0])?;
    let b = select(tasks, keys[1])?;
    ensure!(
        keys[0].0 != keys[1].0 || a.intent.id != b.intent.id,
        "select two distinct actions"
    );
    let cap = Capability::lookup(&a.intent.capability)?;
    ensure!(
        cap.read_only()
            && a.intent.capability == b.intent.capability
            && a.intent.capability_version == b.intent.capability_version,
        "expected two read-only observations of the same capability and version"
    );
    let facts = |a: &'a Action| a.execution.as_ref().and_then(|e| e.facts.as_ref());
    let difference = match (facts(a), facts(b)) {
        (None, None) if cap == Capability::CurrentSystem => Difference::CurrentSystem,
        (None, _) | (_, None) => {
            bail!("legacy report has no structured facts; inspect the original with action show")
        }
        (Some(before), Some(after)) => difference(before, after)?,
    };
    Ok(Comparison {
        actions: [a, b],
        difference,
    })
}

pub(crate) type UnitPairs<'a, T> = BTreeMap<&'a str, [Option<T>; 2]>;

fn pair_units<'a, T: Copy>(
    before: &'a [(String, T)],
    after: &'a [(String, T)],
) -> Result<UnitPairs<'a, T>> {
    let mut rows = BTreeMap::new();
    for (i, units) in [before, after].into_iter().enumerate() {
        for (name, result) in units {
            let pair = rows.entry(name.as_str()).or_insert([None, None]);
            ensure!(
                pair[i].replace(*result).is_none(),
                "duplicate service observation"
            );
        }
    }
    Ok(rows)
}

pub(crate) fn difference<'a>(before: &'a Facts, after: &'a Facts) -> Result<Difference<'a>> {
    Ok(match (before, after) {
        (Facts::CriticalServices { units: a }, Facts::CriticalServices { units: b }) => {
            Difference::Critical(pair_units(a, b)?)
        }
        (
            Facts::Generations {
                booted: x,
                profile: p,
                generation: g,
                candidate: c,
            },
            Facts::Generations {
                booted: y,
                profile: q,
                generation: h,
                candidate: d,
            },
        ) => Difference::Generations {
            booted: [x.as_deref(), y.as_deref()],
            profile: [p.as_deref(), q.as_deref()],
            generation: [*g, *h],
            candidate: [c.as_ref(), d.as_ref()],
        },
        (
            Facts::Space {
                root: x,
                store: p,
                allocated: g,
                ..
            },
            Facts::Space {
                root: y,
                store: q,
                allocated: h,
                ..
            },
        ) => Difference::Space {
            root: [*x, *y],
            store: [*p, *q],
            allocated: [*g, *h],
        },
        (
            Facts::FailedServices {
                total: left,
                units: before,
            },
            Facts::FailedServices {
                total: right,
                units: after,
            },
        ) => {
            let omitted = [
                left.checked_sub(before.len())
                    .context("invalid service total")?,
                right
                    .checked_sub(after.len())
                    .context("invalid service total")?,
            ];
            let rows = pair_units(before, after)?;
            let units = rows
                .into_iter()
                .map(|(name, pair)| {
                    let presence = match pair.map(|entry| entry.map(|f| f.result)) {
                        [Some(x), Some(y)] => Presence::Both(x, y),
                        [None, Some(y)] if omitted[0] == 0 => Presence::New(y),
                        [None, Some(y)] => Presence::UnknownBefore(y),
                        [Some(x), None] if omitted[1] == 0 => Presence::Gone(x),
                        [Some(x), None] => Presence::UnknownAfter(x),
                        [None, None] => unreachable!(),
                    };
                    (name, presence)
                })
                .collect();
            Difference::Services {
                totals: [*left, *right],
                omitted,
                units,
            }
        }
        _ => bail!("unsupported comparison"),
    })
}
