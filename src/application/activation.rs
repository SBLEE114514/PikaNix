//! Administrative host tasks have a separate authority and audit log. A user
//! task ID can correlate the two records, but cannot grant a host operation.
//! The directory lock spans the final checks, dispatch and receipt, never the
//! time the administrator spends reading a prepared change.
use super::execution::instance_id;
use crate::{
    domain::activation::{Activation, Phase, Request},
    nixos::activation::{self as host, Changes, Selection},
    storage::activation::Journal,
};
use anyhow::{Context, Result, ensure};

pub(crate) struct Key {
    pub uid: u32,
    pub task: u64,
    pub action: String,
    pub handoff: u64,
}

impl Key {
    fn bind(self, selection: &Selection, instance: String, issued: u64) -> Result<Request> {
        Ok(Request {
            uid: self.uid,
            task: self.task,
            action: self.action,
            handoff: self.handoff,
            instance,
            issued,
            expires: issued
                .checked_add(selection.ttl)
                .context("invalid activation window")?,
            baseline: selection.baseline.clone(),
            candidate: selection.candidate.clone(),
            source: selection.source.clone(),
            boot: selection.boot.clone(),
            generation: selection.generation,
            profile: selection.profile.clone(),
        })
    }
}

pub(crate) fn build(owner: u32) -> Result<String> {
    let journal = Journal::open()?;
    ensure!(
        !journal.records.iter().any(Activation::blocks),
        "resolve outstanding activation first"
    );
    let selection = host::select(owner, None)?;
    // Only activation is serialized. Each immutable output has its own root.
    drop(journal);
    selection.build(owner)?;
    Ok(selection.candidate)
}

pub(crate) fn prepare(key: Key) -> Result<(Activation, Changes)> {
    let mut journal = Journal::open()?;
    review(&mut journal, key, None)
}

pub(crate) fn prepare_restore(instance: &str, action: String) -> Result<(Activation, Changes)> {
    let mut journal = Journal::open()?;
    let previous = &journal
        .records
        .iter()
        .rev()
        .find(|a| a.phase != Phase::Revoked)
        .context("no activation to restore")?
        .request;
    ensure!(previous.instance == instance, "select the last activation");
    let key = Key {
        uid: previous.uid,
        task: previous.task,
        action,
        handoff: previous.handoff,
    };
    review(&mut journal, key, Some(instance))
}

fn review(journal: &mut Journal, key: Key, restore: Option<&str>) -> Result<(Activation, Changes)> {
    let selection = host::select(key.uid, restore)?;
    let diff = selection.review()?;
    ensure!(
        selection == host::select(key.uid, restore)?,
        "host selection changed during review"
    );
    let request = key.bind(&selection, instance_id()?, host::now()?)?;
    let activation = Activation::prepare(&journal.records, request)?;
    journal.records.push(activation.clone());
    journal.commit()?;
    Ok((activation, diff))
}

fn latest(journal: &mut Journal) -> Result<&mut Activation> {
    journal
        .records
        .last_mut()
        .context("no host activation recorded")
}

pub(crate) fn history() -> Result<Vec<Activation>> {
    Ok(Journal::open()?.records)
}

pub(crate) fn revoke(instance: &str) -> Result<Activation> {
    let mut journal = Journal::open()?;
    latest(&mut journal)?.revoke(instance)?;
    journal.commit()?;
    Ok(latest(&mut journal)?.clone())
}

fn recheck(request: &Request) -> Result<(Selection, Request)> {
    let selection = host::select(request.uid, request.source.restores())?;
    let key = Key {
        uid: request.uid,
        task: request.task,
        action: request.action.clone(),
        handoff: request.handoff,
    };
    let live = key.bind(&selection, request.instance.clone(), request.issued)?;
    Ok((selection, live))
}

pub(crate) fn inspect(instance: &str) -> Result<(Activation, Changes)> {
    let mut journal = Journal::open()?;
    let record = latest(&mut journal)?;
    ensure!(
        record.phase == Phase::Pending && record.request.instance == instance,
        "select the current pending instance"
    );
    let (selection, live) = recheck(&record.request)?;
    ensure!(record.request == live, "reviewed host inputs changed");
    let diff = selection.review()?;
    Ok((record.clone(), diff))
}

pub(crate) fn activate(instance: &str, candidate: &str, restore: bool) -> Result<Activation> {
    let mut journal = Journal::open()?;
    let activation = latest(&mut journal)?;
    let request = &activation.request;
    ensure!(
        request.source.restores().is_some() == restore,
        "wrong activation operation"
    );
    let (selection, live) = recheck(request)?;
    activation.dispatch(instance, candidate, &live, host::now()?)?;
    selection.retain_baseline(instance)?;
    ensure!(
        (live.issued..live.expires).contains(&host::now()?),
        "activation expired while retaining baseline"
    );
    // Persist the single-use decision first. No retry on an ambiguous spawn,
    // missing exit status, signal or failed receipt publication.
    journal.commit()?;
    let job = match selection.preflight(&live) {
        Ok(job) => job,
        Err(error) => {
            // Still under the same lock, and the command has never been
            // started. A reopened journal cannot make this transition.
            latest(&mut journal)?.withdraw_before_start(instance)?;
            journal
                .commit()
                .context("could not record refusal, inspect activation show")?;
            return Err(error.context("activation withdrawn before the program started"));
        }
    };
    let exit = job
        .run()
        .context("dispatch recorded, inspect activation show before recovery")?
        .context("activation interrupted, reconcile without replay")?;
    latest(&mut journal)?.receipt(instance, exit, host::running().ok())?;
    journal
        .commit()
        .context("receipt uncertain, inspect activation show")?;
    Ok(latest(&mut journal)?.clone())
}

pub(crate) fn reconcile(instance: &str) -> Result<Activation> {
    let mut journal = Journal::open()?;
    let last = latest(&mut journal)?;
    ensure!(last.phase != Phase::Pending, "not dispatched");
    last.observe(instance, host::running()?, &crate::nixos::boot_id()?)?;
    journal.commit()?;
    Ok(latest(&mut journal)?.clone())
}

pub(crate) fn acknowledge(instance: &str, observed: &str) -> Result<Activation> {
    let mut journal = Journal::open()?;
    ensure!(
        host::running()? == observed,
        "running system changed since review"
    );
    latest(&mut journal)?.acknowledge(instance, observed, &crate::nixos::boot_id()?)?;
    journal.commit()?;
    Ok(latest(&mut journal)?.clone())
}
