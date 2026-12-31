//! Administrative host tasks have a separate authority and audit log. A user
//! task ID can correlate the two records, but cannot grant a host operation.
//! The directory lock spans the final checks, dispatch and receipt, never the
//! time the administrator spends reading a prepared change.
use super::execution::instance_id;
use crate::{
    domain::activation::{Activation, BootReading, Phase, Request, Target},
    nixos::activation::{self as host, Changes, Selection},
    nixos::boot::{ImageReport, verify_images},
    storage::activation::Journal,
};
use anyhow::{Context, Result, ensure};

pub(crate) struct Key {
    pub uid: u32,
    pub task: u64,
    pub action: String,
    pub handoff: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Preparation {
    Preview,
    Record,
}

impl Key {
    fn restore(previous: &Request, handoff: u64, action: String) -> Self {
        Self {
            uid: previous.uid,
            task: previous.task,
            action,
            handoff,
        }
    }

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
            boot_plan: selection.boot_plan.clone(),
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
    let selection = host::select(owner, None, Target::Runtime)?;
    // Only activation is serialized. Each immutable output has its own root.
    drop(journal);
    selection.build(owner)?;
    Ok(selection.candidate)
}

pub(crate) fn prepare(
    key: Key,
    target: Target,
    mode: Preparation,
) -> Result<(Activation, Changes)> {
    let mut journal = Journal::open()?;
    review(&mut journal, key, None, target, mode)
}

pub(crate) fn prepare_restore(
    instance: &str,
    action: String,
    target: Target,
    mode: Preparation,
) -> Result<(Activation, Changes)> {
    let mut journal = Journal::open()?;
    let (record, handoff) = Activation::rollback_source(&journal.records, target)?;
    let previous = &record.request;
    ensure!(
        previous.instance == instance,
        "select the latest eligible activation"
    );
    let key = Key::restore(previous, handoff, action);
    review(&mut journal, key, Some(instance), target, mode)
}

pub(crate) struct RecoveryPoint {
    pub original: Activation,
    pub preview: Result<(Activation, Changes)>,
}

pub(crate) struct Recovery {
    pub used: usize,
    pub points: Vec<RecoveryPoint>,
    pub unverified_restores: Vec<Activation>,
}

// Discover both scopes under one host lock. The newest runtime operation
// may have no bearing on the persistent default. Neither check issues a
// request and a stale source cannot be replaced with an older one.
pub(crate) fn recovery() -> Result<Recovery> {
    let mut journal = Journal::open()?;
    ensure!(
        !journal.records.iter().any(Activation::blocks),
        "outstanding host request or uncertain effect. Inspect pikanix activation show first. Do not replay"
    );
    let mut points = Vec::new();
    let mut unverified_restores = Vec::new();
    for target in [Target::Runtime, Target::Boot] {
        let Ok((previous, handoff)) = Activation::rollback_source(&journal.records, target) else {
            continue;
        };
        if previous.request.source.restores().is_some() {
            // Acknowledgement unblocks the queue. It cannot establish
            // success or turn a rollback into another rollback target.
            if previous.acknowledged_on.is_some() {
                unverified_restores.push(previous.clone());
            }
            continue;
        }
        let original = previous.clone();
        let request = &original.request;
        let key = Key::restore(request, handoff, unused_action(&journal.records, request));
        let preview = review(
            &mut journal,
            key,
            Some(&request.instance),
            target,
            Preparation::Preview,
        );
        points.push(RecoveryPoint { original, preview });
    }
    Ok(Recovery {
        used: journal.records.len(),
        points,
        unverified_restores,
    })
}

fn unused_action(records: &[Activation], request: &Request) -> String {
    let prefix = match request.target() {
        Target::Runtime => "restore-runtime",
        Target::Boot => "restore-boot",
    };
    let used = records
        .iter()
        .map(|r| &r.request)
        .filter(|r| r.task == request.task && r.uid == request.uid)
        .map(|r| r.action.as_str())
        .collect::<std::collections::HashSet<_>>();
    (1..=used.len() + 1)
        .map(|n| format!("{prefix}-{n}"))
        .find(|s| !used.contains(s.as_str()))
        .expect("one more candidate than used names")
}

fn review(
    journal: &mut Journal,
    key: Key,
    restore: Option<&str>,
    target: Target,
    mode: Preparation,
) -> Result<(Activation, Changes)> {
    journal.check_slot(restore.is_some())?;
    let selection = host::select(key.uid, restore, target)?;
    let diff = selection.review()?;
    ensure!(
        selection == host::select(key.uid, restore, target)?,
        "host selection changed during review"
    );
    let request = key.bind(&selection, instance_id()?, host::now()?)?;
    let activation = Activation::prepare(&journal.records, request)?;
    // Use the same validation for a preview, but never publish its
    // tentative identity. A subsequent preparation must reread all inputs.
    if mode == Preparation::Record {
        journal.records.push(activation.clone());
        journal.commit()?;
    }
    Ok((activation, diff))
}

fn latest(journal: &mut Journal) -> Result<&mut Activation> {
    journal
        .records
        .last_mut()
        .context("no host activation recorded")
}

pub(crate) fn history() -> Result<Vec<Activation>> {
    Ok(Journal::open()?.into_records())
}

pub(crate) fn revoke(instance: &str) -> Result<Activation> {
    let mut journal = Journal::open()?;
    latest(&mut journal)?.revoke(instance)?;
    journal.commit()?;
    Ok(latest(&mut journal)?.clone())
}

fn recheck(request: &Request) -> Result<(Selection, Request)> {
    let selection = host::select(request.uid, request.source.restores(), request.target())?;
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
    ensure!(
        recheck(&record.request)?.1 == live,
        "host inputs changed during review"
    );
    Ok((record.clone(), diff))
}

// Printing a large diff can outlive the approval or a concurrent revoke.
// Never keep the journal locked while writing to the terminal.
pub(crate) fn confirm_pending(reviewed: &Request) -> Result<()> {
    let mut journal = Journal::open()?;
    let current = latest(&mut journal)?;
    current
        .check_pending(reviewed, host::now()?)
        .context("approval is no longer current, inspect pikanix activation show")?;
    Ok(())
}

pub(crate) fn activate(
    instance: &str,
    candidate: &str,
    target: Target,
    restore: bool,
) -> Result<Activation> {
    let mut journal = Journal::open()?;
    let activation = latest(&mut journal)?;
    let request = &activation.request;
    ensure!(
        request.target() == target && request.source.restores().is_some() == restore,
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
    match target {
        Target::Runtime => latest(&mut journal)?.receipt(instance, exit, host::running().ok())?,
        Target::Boot => update_loader(&mut journal, &selection, &live, exit)?,
    }
    journal
        .commit()
        .context("receipt uncertain, inspect activation show")?;
    Ok(latest(&mut journal)?.clone())
}

fn update_loader(
    journal: &mut Journal,
    selection: &Selection,
    live: &Request,
    profile_exit: bool,
) -> Result<()> {
    let instance = &live.instance;
    if !profile_exit {
        latest(journal)?.stop_after_profile(instance, false)?;
        return Ok(());
    }
    let generation = match selection.registered(live) {
        Ok(generation) => generation,
        Err(error) => {
            latest(journal)?.stop_after_profile(instance, true)?;
            journal.commit()?;
            return Err(error.context(
                "profile command succeeded, loader update withheld, inspect activation show",
            ));
        }
    };
    let before = latest(journal)?.clone();
    latest(journal)?.dispatch_loader(instance, generation)?;
    if let Err(error) = journal.commit() {
        // There has been no loader process. Try to use the previous receipt
        // reservation only if the original bytes are still current on disk.
        *latest(journal)? = before;
        latest(journal)?.stop_after_profile(instance, true)?;
        journal
            .commit()
            .context("cannot record profile exit, inspect activation show")?;
        return Err(error.context("profile changed, could not reserve a loader receipt"));
    }
    let job = match selection.preflight_loader(live, generation) {
        Ok(job) => job,
        Err(error) => {
            latest(journal)?.withdraw_before_start(instance)?;
            journal.commit()?;
            return Err(error.context(
                "profile changed, loader withheld before start, inspect activation show",
            ));
        }
    };
    let exit = job
        .run()
        .context("loader dispatch recorded, inspect activation show before recovery")?
        .context("loader exit unknown, reconcile without replay")?;
    let running = host::running().ok();
    let target = running
        .as_deref()
        .and_then(|path| host::boot_reading(path).ok());
    latest(journal)?.boot_receipt(instance, exit, running, target)
}

pub(crate) struct BootStatus {
    pub running: String,
    pub reading: BootReading,
    pub images: Option<Result<ImageReport>>,
}

pub(crate) fn boot_status(compare_images: bool) -> Result<BootStatus> {
    let _locked = Journal::open()?;
    let running = host::running()?;
    let reading = host::boot_reading(&running)?;
    let images = compare_images.then(|| {
        let report = verify_images(&reading)?;
        ensure!(
            host::running()? == running && host::boot_reading(&running)? == reading,
            "running system or boot configuration changed during image comparison"
        );
        Ok(report)
    });
    Ok(BootStatus {
        running,
        reading,
        images,
    })
}

pub(crate) fn reconcile(instance: &str) -> Result<Activation> {
    let mut journal = Journal::open()?;
    let last = latest(&mut journal)?;
    ensure!(last.phase != Phase::Pending, "not dispatched");
    let running = host::running()?;
    let boot = crate::nixos::boot_id()?;
    match last.request.target() {
        Target::Runtime => last.observe(instance, running, &boot)?,
        Target::Boot => {
            let target = host::boot_reading(&running).ok();
            last.observe_boot(instance, running, &boot, target)?;
        }
    }
    journal.commit()?;
    Ok(latest(&mut journal)?.clone())
}

pub(crate) fn acknowledge(
    instance: &str,
    observed: &str,
    profile: Option<&str>,
    entry: Option<&str>,
) -> Result<Activation> {
    let mut journal = Journal::open()?;
    ensure!(
        host::running()? == observed,
        "running system changed since review"
    );
    let record = latest(&mut journal)?;
    match record.request.target() {
        Target::Runtime => ensure!(
            profile.is_none() && entry.is_none(),
            "runtime change has no boot review"
        ),
        Target::Boot => {
            let target = host::boot_reading(observed)?;
            ensure!(
                profile == Some(&target.profile)
                    && entry == Some(&target.plan.entry)
                    && record.observations.last().and_then(|o| o.target.as_ref()) == Some(&target),
                "reconcile and review the current --profile and --entry before acknowledging"
            );
        }
    }
    record.acknowledge(instance, observed, &crate::nixos::boot_id()?)?;
    journal.commit()?;
    Ok(latest(&mut journal)?.clone())
}
