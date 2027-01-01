use super::*;
use crate::{
    application::task::Repository,
    domain::{
        action::{Observation, Outcome},
        agent::Agent,
        task::{Change, Control, Request, Status, TaskContext},
    },
    storage::json::Store,
};
use std::{cell::Cell, fs};

struct Fixture {
    store: Store,
    root: std::path::PathBuf,
    call: Call,
    actor: u32,
}

impl Fixture {
    fn new() -> Self {
        Self::with_context(false)
    }

    fn with_context(linked: bool) -> Self {
        let f = Self::fresh(linked);
        f.store
            .set_rule(f.call.capability, None, Some(Decision::Allow))
            .unwrap();
        f
    }
    fn fresh(linked: bool) -> Self {
        Self::for_cap(linked, Capability::CurrentSystem)
    }

    fn for_cap(linked: bool, cap: Capability) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pikanix-executor-{}-{}",
            std::process::id(),
            instance_id().unwrap()
        ));
        let store = Store::for_test(root.clone());
        let context = if linked {
            TaskContext {
                agent: Some(Agent::Pika),
                session: Some(store.create_session().unwrap().id),
            }
        } else {
            TaskContext::default()
        };
        let task = store
            .insert(
                Request {
                    goal: "inspect".into(),
                    scope: cap.resource().into(),
                    constraints: vec!["local".into()],
                    acceptance: "known".into(),
                },
                context,
            )
            .unwrap();
        let call = Call {
            submitted_ms: boot_ms().unwrap(),
            task: task.id,
            action: "inspect".into(),
            capability: cap,
            version: "1".into(),
            mode: Mode::Run,
            handoff: 0,
        };
        Self {
            store,
            root,
            call,
            actor: task.owner,
        }
    }

    fn approve(&self, id: u64, handoff: u64, cap: Capability, host: &impl Host) -> Result<()> {
        self.store.guarded(self.store.identity()?, id, |t, rules| {
            let reviewed = if cap.requires_baseline() {
                Some(host.baseline(&host.rule(cap)?)?)
            } else {
                None
            };
            approve(t, rules, handoff, cap, host, None, reviewed.as_deref())
        })
    }

    fn run(&self, r: &TestHost<'_>) -> Result<&'static str> {
        self.run_at(self.task().authority.revision, r)
    }

    fn run_at(&self, revision: u64, r: &TestHost<'_>) -> Result<&'static str> {
        execute(
            &self.store,
            self.store.identity()?,
            self.actor,
            revision,
            &self.call,
            r,
        )
    }

    fn task(&self) -> Task {
        self.store.list().unwrap().remove(0)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap()
    }
}

#[test]
fn queued_calls_expire_before_reservation_and_cannot_use_future_times() {
    let mut f = Fixture::new();
    let host = TestHost::new(&f);
    let original = f.task();
    f.call.submitted_ms = 1;
    assert!(f.call.check_age(5000).is_ok());
    assert!(f.call.check_age(5001).is_err());
    assert!(f.call.check_age(0).is_err());
    f.call.submitted_ms = u64::MAX;
    assert!(f.run(&host).is_err());
    assert_eq!(host.calls.get(), 0);
    assert_eq!(f.task(), original);
}

struct TestHost<'a> {
    owner: u32,
    allowed: Cell<bool>,
    time: Cell<u64>,
    calls: Cell<u32>,
    checks: Cell<u32>,
    postchecks: Cell<u32>,
    after_start: Option<Box<dyn Fn() + 'a>>,
    baseline: Cell<&'static str>,
    lost: Cell<bool>,
}
impl TestHost<'_> {
    fn new(f: &Fixture) -> Self {
        Self {
            owner: f.actor,
            allowed: Cell::new(true),
            time: Cell::new(10),
            calls: Cell::new(0),
            checks: Cell::new(0),
            postchecks: Cell::new(0),
            after_start: None,
            baseline: Cell::new("generation-A"),
            lost: Cell::new(false),
        }
    }
}

impl Host for TestHost<'_> {
    type Job = ();
    fn now(&self) -> Result<u64> {
        Ok(self.time.get())
    }
    fn rule(&self, cap: Capability) -> Result<Rule> {
        ensure!(self.allowed.get(), "revoked");
        Ok(Rule {
            capability: cap,
            users: vec![self.owner],
            version: "1".into(),
            ttl: 30,
            probe: None,
            trial: None,
            declarations_sha256: None,
            programs: if cap == Capability::ProgramOrigin {
                vec!["rg".into()]
            } else {
                Vec::new()
            },
            critical: if cap == Capability::CriticalServices {
                vec!["api.service".into(), "db.service".into()]
            } else {
                Vec::new()
            },
            unit: (cap == Capability::Restart).then(|| "demo.service".into()),
        })
    }
    fn baseline(&self, _: &Rule) -> Result<String> {
        Ok(self.baseline.get().into())
    }
    fn start(&self, _: &Rule, mode: Mode, _: &str, _: Instant) -> Result<()> {
        match mode {
            Mode::Run => self.calls.set(self.calls.get() + 1),
            Mode::Reconcile => self.checks.set(self.checks.get() + 1),
        }
        Ok(())
    }
    fn finish(
        &self,
        _: (),
        rule: &Rule,
        _baseline: &str,
        _: Instant,
        dispatch: &impl Dispatch,
    ) -> Result<Report> {
        if let Some(after) = &self.after_start {
            after();
        }
        ensure!(!self.lost.get(), "lost job result");
        dispatch.submit(|| {
            self.postchecks.set(self.postchecks.get() + 1);
            Ok(())
        })?;
        use crate::domain::evidence::{Facts, ServiceState, Snapshot};
        Ok(if rule.capability == Capability::Generations {
            Report::Facts(Facts::Generations {
                booted: None,
                profile: None,
                generation: None,
                candidate: None,
            })
        } else if rule.capability == Capability::ProgramOrigin {
            Report::Facts(Facts::ProgramOrigin {
                programs: vec![crate::domain::evidence::ProgramOrigin {
                    name: "rg".into(),
                    output: None,
                    listed: None,
                }],
            })
        } else if rule.capability == Capability::FailedServices {
            Report::Facts(Facts::FailedServices {
                total: 0,
                units: Vec::new(),
            })
        } else if rule.capability == Capability::Space {
            Report::Facts(Facts::Space {
                root: None,
                store: None,
                allocated: None,
                gc_roots: Some(0),
            })
        } else if rule.capability == Capability::CriticalServices {
            use crate::domain::evidence::CriticalState;
            Report::Facts(Facts::CriticalServices {
                units: vec![
                    ("api.service".into(), CriticalState::Inactive),
                    ("db.service".into(), CriticalState::Running),
                ],
            })
        } else if rule.capability == Capability::Restart {
            Report::Facts(Facts::Observed {
                unit: "demo.service".into(),
                current: Snapshot {
                    state: ServiceState::Running,
                    invocation: Some("1".repeat(32)),
                },
            })
        } else {
            Report::Path {
                receipt: "checked live system",
                reference: "generation-A".into(),
            }
        })
    }
}

#[test]
fn zero_gc_roots_upgrade_v10_directly_and_preserve_the_reserved_operation() {
    use crate::domain::capability::Tool;
    let f = Fixture::for_cap(false, Capability::Space);
    f.store
        .set_rule(Capability::Trial(Tool::YqGo), None, Some(Decision::Deny))
        .unwrap();
    let path = f.root.join("tasks.json");
    let pending = Cell::new(Vec::new());
    let mut host = TestHost::new(&f);
    host.after_start = Some(Box::new(|| pending.set(fs::read(&path).unwrap())));
    f.approve(1, 0, Capability::Space, &host).unwrap();
    f.run(&host).unwrap();
    assert_eq!(
        fs::read(f.root.join("tasks.v10.json.bak")).unwrap(),
        pending.take()
    );
    assert!(!f.root.join("tasks.v11.json.bak").exists());
    let data: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(data["version"], 12);
    assert_eq!(
        data["tasks"][0]["progress"]["actions"][0]["execution"]["facts"]["v2"]["space"]["gc_roots"],
        0
    );
    assert_eq!(f.task().actions.len(), 1);
    assert_eq!(host.calls.get(), 1);
}

#[test]
fn program_origin_grants_pin_the_list_and_generation_through_commit() {
    let cap = Capability::ProgramOrigin;
    let f = Fixture::for_cap(false, cap);
    let host = TestHost::new(&f);
    const BASE: &str =
        "/nix/store/11111111111111111111111111111111-nixos-system-base | programs=rg";
    host.baseline.set(BASE);
    assert!(f.store.insert_check(&[cap], None).is_err());
    assert!(f.run(&host).is_err());
    assert!(approve(&mut f.task(), &[], 0, cap, &host, None, None).is_err());
    f.approve(1, 0, cap, &host).unwrap();
    let mut task = f.task();
    let mut grant = reserve(&mut task, &[], f.actor, &f.call, &host)
        .unwrap()
        .unwrap();
    for changed in [
        "/nix/store/11111111111111111111111111111111-nixos-system-base | programs=jq,rg",
        "/nix/store/22222222222222222222222222222222-nixos-system-next | programs=rg",
    ] {
        host.baseline.set(changed);
        assert!(approve(&mut f.task(), &[], 0, cap, &host, None, Some(BASE)).is_err());
        assert!(f.run(&host).is_err());
        assert!(grant.check(&task, &[], &host).is_err());
        assert_eq!(host.calls.get(), 0);
    }
    host.baseline.set(BASE);
    grant.rule.declarations_sha256 = Some("b".repeat(64));
    assert!(grant.check(&task, &[], &host).is_err());
    grant.rule.declarations_sha256 = None;
    grant.check(&task, &[], &host).unwrap();
    assert!(
        grant
            .record(
                &mut task,
                Report::Facts(Facts::ProgramOrigin { programs: vec![] })
            )
            .is_err()
    );
    assert_eq!(task, grant.reserved);
    assert_eq!(f.run(&host).unwrap(), "Verified");
    assert_eq!(f.run(&host).unwrap(), "Recorded");
    assert_eq!(host.calls.get(), 1);
}

#[test]
fn program_origin_rechecks_revocation_and_reconciles_only_on_the_original_selection() {
    let cap = Capability::ProgramOrigin;
    let mut f = Fixture::for_cap(false, cap);
    let mut host = TestHost::new(&f);
    const BASE: &str =
        "/nix/store/11111111111111111111111111111111-nixos-system-base | programs=rg";
    host.baseline.set(BASE);
    f.approve(1, 0, cap, &host).unwrap();
    host.after_start = Some(Box::new(|| {
        f.store
            .update(
                1,
                Change::Control {
                    operation: Control::Revoke,
                    after: 0,
                },
            )
            .unwrap();
    }));
    assert!(f.run(&host).is_err());
    assert_eq!(host.postchecks.get(), 0);
    assert!(f.task().artifacts.is_empty());
    drop(host);
    let host = TestHost::new(&f);
    f.store
        .update(
            1,
            Change::Control {
                operation: Control::Resume,
                after: 1,
            },
        )
        .unwrap();
    f.call.handoff = 2;
    f.call.mode = Mode::Reconcile;
    host.baseline
        .set("/nix/store/11111111111111111111111111111111-nixos-system-base | programs=jq");
    assert!(f.approve(1, 2, cap, &host).is_err());
    host.baseline.set(BASE);
    assert!(f.run(&host).is_err());
    f.approve(1, 2, cap, &host).unwrap();
    assert_eq!(f.run(&host).unwrap(), "Reconciled");
    assert_eq!((host.calls.get(), host.checks.get()), (0, 1));
    assert_eq!(
        f.task().actions[0].attempts[0]
            .receipt
            .as_ref()
            .unwrap()
            .outcome,
        Outcome::Unknown
    );
}

#[test]
fn critical_reports_must_cover_the_exact_approved_units() {
    use crate::domain::evidence::CriticalState;
    let cap = Capability::CriticalServices;
    let f = Fixture::for_cap(false, cap);
    let host = TestHost::new(&f);
    host.baseline
        .set("/nix/store/11111111111111111111111111111111-nixos-system-base");
    f.store
        .set_rule(Capability::FailedServices, None, Some(Decision::Allow))
        .unwrap();
    assert!(f.run(&host).is_err());
    assert!(f.task().actions.is_empty());
    f.approve(1, 0, cap, &host).unwrap();
    let mut task = f.task();
    let grant = reserve(
        &mut task,
        &f.store.rules().unwrap(),
        f.actor,
        &f.call,
        &host,
    )
    .unwrap()
    .unwrap();
    for names in [
        vec!["api.service"],
        vec!["api.service", "extra.service"],
        vec!["api.service", "db.service", "extra.service"],
    ] {
        let units = names
            .into_iter()
            .map(|name| (name.into(), CriticalState::Running))
            .collect();
        let error = grant
            .record(&mut task, Report::Facts(Facts::CriticalServices { units }))
            .unwrap_err();
        assert!(error.to_string().contains("reviewed selection"));
        assert_eq!(task, grant.reserved);
    }
    host.baseline
        .set("/nix/store/22222222222222222222222222222222-nixos-system-next");
    assert!(f.run(&host).is_err());
    assert_eq!(host.calls.get(), 0);
    let previous = f.task();
    let stale = previous.authority.approval.as_ref().unwrap();
    let result = f
        .store
        .guarded(f.store.identity().unwrap(), 1, |task, rules| {
            approve(task, rules, 0, cap, &host, None, Some(&stale.baseline))
        });
    assert!(result.unwrap_err().to_string().contains("baseline changed"));
    assert_eq!(f.task(), previous);
    f.approve(1, 0, cap, &host).unwrap();
    assert_eq!(f.run(&host).unwrap(), "Verified");
    assert_eq!(f.run(&host).unwrap(), "Recorded");
    assert_eq!(host.calls.get(), 1);
}

#[test]
fn lost_critical_results_need_handoff_and_same_generation_reconciliation() {
    const BASE: &str = "/nix/store/11111111111111111111111111111111-nixos-system-base";
    let mut f = Fixture::for_cap(false, Capability::CriticalServices);
    let host = TestHost::new(&f);
    host.baseline.set(BASE);
    host.lost.set(true);
    f.approve(1, 0, f.call.capability, &host).unwrap();
    assert!(f.run(&host).is_err());
    host.lost.set(false);
    assert!(f.run(&host).is_err());
    f.store
        .update(
            1,
            Change::Control {
                operation: Control::Handoff(None),
                after: 0,
            },
        )
        .unwrap();
    f.call.handoff = 1;
    f.call.mode = Mode::Reconcile;
    assert!(f.run(&host).is_err());
    host.baseline
        .set("/nix/store/22222222222222222222222222222222-nixos-system-next");
    let pending = f.task();
    assert!(f.approve(1, 1, f.call.capability, &host).is_err());
    assert_eq!(f.task(), pending);
    assert!(f.run(&host).is_err());
    assert_eq!(host.checks.get(), 0);
    host.baseline.set(BASE);
    f.approve(1, 1, f.call.capability, &host).unwrap();
    assert_eq!(f.run(&host).unwrap(), "Reconciled");
    assert_eq!((host.calls.get(), host.checks.get()), (1, 1));
    let task = f.task();
    let action = &task.actions[0];
    assert_eq!(
        action.attempts[0].receipt.as_ref().unwrap().outcome,
        Outcome::Unknown
    );
    assert!(matches!(
        action.execution.as_ref().unwrap().facts,
        Some(Facts::CriticalServices { .. })
    ));
}

#[test]
fn committed_results_do_not_run_again_and_cannot_be_overwritten_by_owner_evidence() {
    let f = Fixture::new();
    let host = TestHost::new(&f);
    assert_eq!(f.run(&host).unwrap(), "Verified");
    assert_eq!(f.run(&host).unwrap(), "Recorded");
    let t = f.task();
    assert_eq!(t.status(), Status::ReadyForAcceptance);
    assert_eq!(host.calls.get(), 1);
    assert_eq!(t.artifacts[0].action, "inspect");
    assert_eq!(t.artifacts[0].reference, "generation-A");
    assert!(t.executor.is_none());
    assert!(
        f.store
            .update(
                1,
                Change::Receipt {
                    action: "inspect".into(),
                    attempt: 1,
                    value: Observation {
                        outcome: Outcome::Succeeded,
                        evidence: "checked live system".into()
                    }
                }
            )
            .is_err()
    );
    assert_eq!(f.task(), t);
}

#[test]
fn a_later_lost_action_does_not_prevent_retrieving_a_verified_receipt() {
    let mut f = Fixture::new();
    let host = TestHost::new(&f);
    assert_eq!(f.run(&host).unwrap(), "Verified");
    f.call.action = "second".into();
    host.lost.set(true);
    assert!(f.run(&host).is_err());
    f.store
        .update(
            1,
            Change::Control {
                operation: Control::Handoff(None),
                after: 0,
            },
        )
        .unwrap();
    f.call.handoff = 1;
    host.baseline.set("generation-B");
    host.lost.set(false);
    let before = f.task();
    assert_eq!(before.actions.len(), 2);
    f.call.mode = Mode::Reconcile;
    assert!(f.run(&host).is_err());
    f.call.mode = Mode::Run;
    f.call.action = "inspect".into();
    assert_eq!(f.run(&host).unwrap(), "Recorded");
    assert_eq!(f.task(), before);
    f.store
        .set_rule(f.call.capability, None, Some(Decision::Deny))
        .unwrap();
    assert!(f.run(&host).is_err());
    assert_eq!((host.calls.get(), host.checks.get()), (2, 0));
}

#[test]
fn wrong_peer_scope_generation_version_policy_or_directory_blocks_even_the_first_start() {
    let mut f = Fixture::new();
    let host = TestHost::new(&f);
    let original = f.task();
    let call = f.call.clone();
    let identity = f.store.identity().unwrap();
    assert!(
        execute(
            &f.store,
            identity,
            f.actor ^ 1,
            original.authority.revision,
            &call,
            &host
        )
        .is_err()
    );
    assert!(
        execute(
            &f.store,
            (identity.0, identity.1 + 1),
            f.actor,
            original.authority.revision,
            &call,
            &host
        )
        .is_err()
    );
    f.call.version = "2".into();
    assert!(f.run(&host).is_err());
    f.call = call.clone();
    f.call.capability = Capability::BuildProbe;
    assert!(f.run(&host).is_err());
    f.call = call.clone();
    f.call.handoff = 1;
    assert!(f.run(&host).is_err());
    f.call = call;
    host.allowed.set(false);
    assert!(f.run(&host).is_err());
    assert_eq!(host.calls.get(), 0);
    assert_eq!(f.task(), original);
}

#[test]
fn a_lost_read_cannot_be_approved_on_a_different_baseline_after_handoff() {
    let mut f = Fixture::fresh(false);
    let cap = f.call.capability;
    let host = TestHost::new(&f);
    f.approve(1, 0, cap, &host).unwrap();
    host.lost.set(true);
    assert!(f.run(&host).is_err());
    f.store
        .update(
            1,
            Change::Control {
                operation: Control::Handoff(None),
                after: 0,
            },
        )
        .unwrap();
    f.call.handoff = 1;
    f.call.mode = Mode::Reconcile;
    host.lost.set(false);
    host.baseline.set("generation-B");
    let before = fs::read(f.root.join("tasks.json")).unwrap();
    let blocked = authorize(&f.task(), &[], cap, host.baseline.get()).unwrap_err();
    assert!(
        blocked.to_string().contains("baseline changed"),
        "{blocked}"
    );
    assert!(f.approve(1, 1, cap, &host).is_err());
    assert!(f.run(&host).is_err());
    assert_eq!(fs::read(f.root.join("tasks.json")).unwrap(), before);
    assert_eq!((host.calls.get(), host.checks.get()), (1, 0));

    host.baseline.set("generation-A");
    f.approve(1, 1, cap, &host).unwrap();
    assert_eq!(f.run(&host).unwrap(), "Reconciled");
    assert_eq!((host.calls.get(), host.checks.get()), (1, 1));

    // A resolved read does not bind a later, distinct owner action.
    host.baseline.set("generation-B");
    f.approve(1, 1, cap, &host).unwrap();
    assert!(f.task().authority.approved(cap, "generation-B"));
}

#[test]
fn lost_result_needs_explicit_fencing_and_readonly_reconciliation() {
    let mut f = Fixture::new();
    let host = TestHost::new(&f);
    host.lost.set(true);
    assert!(f.run(&host).is_err());
    assert_eq!(f.task().status(), Status::NeedsReview);
    for name in ["renamed", "inspect"] {
        f.call.action = name.into();
        assert_eq!(
            f.run(&host).unwrap_err().to_string(),
            "outstanding operation; inspect before handoff"
        );
    }
    host.lost.set(false);
    f.call.mode = Mode::Reconcile;
    assert!(f.run(&host).is_err());
    f.store
        .update(
            1,
            Change::Control {
                operation: Control::Handoff(None),
                after: 0,
            },
        )
        .unwrap();
    assert_eq!(
        f.run(&host).unwrap_err().to_string(),
        "owner, task or handoff mismatch"
    );
    f.call.handoff = 1;
    f.call.mode = Mode::Run;
    f.call.action = "renamed".into();
    assert_eq!(
        f.run(&host).unwrap_err().to_string(),
        "not eligible to begin work"
    );
    f.call.action = "inspect".into();
    assert_eq!(
        f.run(&host).unwrap_err().to_string(),
        "unresolved action requires handoff and reconciliation"
    );
    assert_eq!(host.calls.get(), 1);
    f.call.mode = Mode::Reconcile;
    assert_eq!(f.run(&host).unwrap(), "Reconciled");
    assert_eq!(host.calls.get(), 1);
    assert_eq!(host.checks.get(), 1);
    let t = f.task();
    let meta = t.actions[0].execution.as_ref().unwrap();
    assert_ne!(
        meta.started.instance,
        meta.checked.as_ref().unwrap().instance
    );
    assert_eq!(meta.checked.as_ref().unwrap().handoff, 1);
    assert_eq!(t.actions[0].attempts.len(), 1);
    let attempt = &t.actions[0].attempts[0];
    assert_eq!(attempt.receipt.as_ref().unwrap().outcome, Outcome::Unknown);
    assert_eq!(
        attempt.verification.as_ref().unwrap().outcome,
        Outcome::Succeeded
    );
    assert_eq!(t.status(), Status::ReadyForAcceptance);
}

#[test]
fn handoff_revocation_or_cancellation_while_waiting_blocks_late_completion() {
    for change in [
        Change::Control {
            operation: Control::Handoff(None),
            after: 0,
        },
        Change::Control {
            operation: Control::Revoke,
            after: 0,
        },
        Change::Cancel,
    ] {
        let f = Fixture::new();
        let change = std::cell::RefCell::new(Some(change));
        let mut host = TestHost::new(&f);
        host.after_start = Some(Box::new(|| {
            // Reading and fencing work while waiting must not deadlock.
            assert!(f.task().executor.is_some());
            f.store
                .update(1, change.borrow_mut().take().unwrap())
                .unwrap();
        }));
        assert!(f.run(&host).is_err());
        assert_eq!(host.calls.get(), 1);
        assert_eq!(host.postchecks.get(), 0, "new query after fencing");
        let t = f.task();
        assert!(t.artifacts.is_empty() && t.executor.is_none());
        assert!(t.actions[0].attempts[0].receipt.is_none());
        assert!(f.run(&host).is_err());
        assert_eq!(host.calls.get(), 1);
    }
}

#[test]
fn changed_policy_deadline_or_input_prevents_final_commit() {
    for fault in ["expired", "backwards", "policy", "generation"] {
        let f = Fixture::new();
        let mut host = TestHost::new(&f);
        // Test the exact boundaries separately from the waiting adapter.
        let mut t = f.task();
        let grant = reserve(&mut t, &f.store.rules().unwrap(), f.actor, &f.call, &host)
            .unwrap()
            .unwrap();
        assert!(grant.check(&t, &f.store.rules().unwrap(), &host).is_ok());
        match fault {
            "expired" => host.time.set(40),
            "backwards" => host.time.set(9),
            "policy" => host.allowed.set(false),
            "generation" => host.baseline.set("generation-B"),
            _ => unreachable!(),
        }
        assert!(
            grant.check(&t, &f.store.rules().unwrap(), &host).is_err(),
            "{fault}"
        );
        assert!(t.artifacts.is_empty());
        host.owner = f.actor ^ 1;
        assert!(f.run(&host).is_err());
    }
}

#[test]
fn input_or_authority_cannot_be_swapped_behind_a_grant() {
    let f = Fixture::new();
    let host = TestHost::new(&f);
    let mut task = f.task();
    let grant = reserve(
        &mut task,
        &f.store.rules().unwrap(),
        f.actor,
        &f.call,
        &host,
    )
    .unwrap()
    .unwrap();
    for change in [
        "owner", "id", "goal", "scope", "action", "worker", "handoff",
    ] {
        let mut t = task.clone();
        match change {
            "owner" => t.owner ^= 1,
            "id" => t.id += 1,
            "goal" => t.request.goal = "different".into(),
            "scope" => t.request.scope = "nix:probe".into(),
            "action" => t.actions[0].intent.id = "other".into(),
            "worker" => t.executor = Some(instance_id().unwrap()),
            "handoff" => t.handoff += 1,
            _ => unreachable!(),
        }
        assert!(
            grant.check(&t, &f.store.rules().unwrap(), &host).is_err(),
            "{change}"
        );
    }
}

#[test]
fn local_receipts_and_artifacts_cannot_close_a_pending_managed_action() {
    let f = Fixture::new();
    let host = TestHost::new(&f);
    host.lost.set(true);
    assert!(f.run(&host).is_err());
    let task = f.task();
    let value = Observation {
        outcome: Outcome::Succeeded,
        evidence: "owner statement".into(),
    };
    let action = f.call.action.clone();
    for change in [
        Change::Receipt {
            action: action.clone(),
            attempt: 1,
            value: value.clone(),
        },
        Change::Verify {
            action: action.clone(),
            attempt: 1,
            value,
        },
        Change::Retry {
            action: action.clone(),
            after: 1,
        },
        Change::Attach(Artifact {
            id: "result.inspect".into(),
            action: action.clone(),
            attempt: 1,
            version: "1".into(),
            reference: "output".into(),
            retain_until: 42,
        }),
        Change::Complete {
            through: action,
            evidence: "manual".into(),
        },
    ] {
        assert!(f.store.update(1, change).is_err());
    }
    assert_eq!(f.task(), task);
}

#[test]
fn verified_history_binds_the_reference_to_the_original_capability_input() {
    let f = Fixture::new();
    f.run(&TestHost::new(&f)).unwrap();
    let mut t = f.task();
    t.actions[0].intent.baseline = "generation-B".into();
    assert!(t.validate_history().is_err());
}

#[test]
fn probe_reference_must_match_the_pinned_output_even_if_the_artifact_agrees() {
    let f = Fixture::new();
    f.run(&TestHost::new(&f)).unwrap();
    let mut t = f.task();
    let cap = Capability::BuildProbe;
    t.request.scope = cap.resource().into();
    let a = &mut t.actions[0];
    a.execution.as_mut().unwrap().resource = cap.resource().into();
    a.intent.capability = cap.name().into();
    a.intent.baseline = "system | recipe -> generation-A".into();
    t.validate_history().unwrap();
    t.actions[0].intent.baseline = "system | recipe -> generation-B".into();
    assert!(t.validate_history().is_err());
}

#[test]
fn subsequent_execution_cannot_predate_an_earlier_check() {
    let mut f = Fixture::new();
    let host = TestHost::new(&f);
    host.lost.set(true);
    assert!(f.run(&host).is_err());
    f.store
        .update(
            1,
            Change::Control {
                operation: Control::Handoff(None),
                after: 0,
            },
        )
        .unwrap();
    host.lost.set(false);
    f.call.handoff = 1;
    f.call.mode = Mode::Reconcile;
    f.run(&host).unwrap();
    f.call.mode = Mode::Run;
    f.call.action = "second".into();
    f.run(&host).unwrap();
    let mut t = f.task();
    let second = t.actions[1].execution.as_mut().unwrap();
    second.started.handoff = 0;
    second.checked.as_mut().unwrap().handoff = 0;
    assert!(t.validate_history().is_err());
}

#[test]
fn closing_a_session_during_execution_neither_revokes_nor_grants() {
    let f = Fixture::with_context(true);
    let mut host = TestHost::new(&f);
    host.after_start = Some(Box::new(|| {
        f.store.set_closed(1, true).unwrap();
    }));
    assert_eq!(f.run(&host).unwrap(), "Verified");
    let done = f.task();
    assert_eq!(done.handoff, 0);
    assert_eq!(done.context.agent, Some(Agent::Pika));
    assert!(f.store.sessions().unwrap().0[0].closed);
    f.store.set_closed(1, false).unwrap();
    host.allowed.set(false);
    assert!(f.run(&host).is_err());
    assert_eq!(f.task(), done);
    assert_eq!(host.calls.get(), 1);
}

#[test]
fn another_agent_must_reconcile_a_fenced_job_and_cannot_repeat_it() {
    let mut f = Fixture::with_context(true);
    let mut host = TestHost::new(&f);
    host.after_start = Some(Box::new(|| {
        f.store
            .update(
                1,
                Change::Control {
                    operation: Control::Handoff(Some(Agent::StandIn)),
                    after: 0,
                },
            )
            .unwrap();
    }));
    assert!(f.run(&host).is_err());
    drop(host.after_start.take());
    let pending = f.task();
    assert_eq!(
        pending.context,
        TaskContext {
            agent: Some(Agent::StandIn),
            session: Some(1)
        }
    );
    assert_eq!(pending.status(), Status::NeedsReview);
    assert!(pending.executor.is_none() && pending.artifacts.is_empty());
    assert_eq!(host.postchecks.get(), 0);
    assert!(f.run(&host).is_err());
    f.call.handoff = 1;
    assert!(f.run(&host).is_err());
    f.call.mode = Mode::Reconcile;
    assert_eq!(f.run(&host).unwrap(), "Reconciled");
    f.store
        .update(
            1,
            Change::Control {
                operation: Control::Handoff(Some(Agent::Pika)),
                after: 1,
            },
        )
        .unwrap();
    f.call.handoff = 2;
    f.call.mode = Mode::Run;
    assert_eq!(f.run(&host).unwrap(), "Recorded");
    assert_eq!((host.calls.get(), host.checks.get()), (1, 1));
    let t = f.task();
    assert_eq!(t.context.agent, Some(Agent::Pika));
    assert_eq!(t.actions.len(), 1);
    assert_eq!(t.actions[0].attempts.len(), 1);
    assert_eq!(
        t.actions[0].attempts[0].receipt.as_ref().unwrap().outcome,
        Outcome::Unknown
    );
}

#[test]
fn default_ask_creates_no_intent_and_an_approval_is_bound_to_the_task_and_generation() {
    let mut f = Fixture::fresh(true);
    let host = TestHost::new(&f);
    assert!(f.run(&host).is_err());
    assert!(f.task().actions.is_empty());
    assert_eq!(host.calls.get(), 0);
    let cap = f.call.capability;
    host.allowed.set(false);
    assert!(f.approve(1, 0, cap, &host).is_err());
    host.allowed.set(true);
    assert!(f.approve(1, 1, cap, &host).is_err());
    assert!(f.approve(1, 0, Capability::BuildProbe, &host).is_err());
    f.approve(1, 0, cap, &host).unwrap();
    host.baseline.set("generation-B");
    assert!(f.run(&host).is_err());
    host.baseline.set("generation-A");
    f.store.set_closed(1, true).unwrap();
    assert_eq!(f.run(&host).unwrap(), "Verified");
    let other = f
        .store
        .insert(f.task().request, TaskContext::default())
        .unwrap();
    f.call.task = other.id;
    assert!(f.run(&host).is_err());
    f.call.task = 1;
    f.store
        .update(
            1,
            Change::Control {
                operation: Control::Handoff(Some(Agent::Pika)),
                after: 0,
            },
        )
        .unwrap();
    f.call.handoff = 1;
    f.call.action = "again".into();
    assert!(f.run(&host).is_err());
    assert_eq!(host.calls.get(), 1);
}

#[test]
fn changing_a_matching_rule_fences_late_work_even_if_restored() {
    for cap in [Capability::CurrentSystem, Capability::BuildProbe] {
        let f = Fixture::new();
        let mut host = TestHost::new(&f);
        host.after_start = Some(Box::new(|| {
            f.store.set_rule(cap, None, Some(Decision::Deny)).unwrap();
            f.store.set_rule(cap, None, Some(Decision::Allow)).unwrap();
        }));
        let affected = cap == f.call.capability;
        assert_eq!(f.run(&host).is_err(), affected);
        assert_eq!(host.postchecks.get(), u32::from(!affected));
        assert_eq!(f.task().artifacts.is_empty(), affected);
        assert_eq!(host.calls.get(), 1);
    }
}

#[test]
fn owner_approval_cannot_be_retargeted_and_rule_edits_do_not_resurrect_it() {
    let f = Fixture::fresh(true);
    let host = TestHost::new(&f);
    let cap = f.call.capability;
    f.approve(1, 0, cap, &host).unwrap();
    let file = f.root.join("tasks.json");
    let original = fs::read(&file).unwrap();
    for (field, value) in [
        ("task", serde_json::json!(2)),
        ("handoff", serde_json::json!(1)),
        ("agent", serde_json::Value::Null),
        ("version", "2".into()),
        ("resource", "nix:probe".into()),
        ("capability", "nix.build-probe".into()),
        ("baseline", "".into()),
    ] {
        let mut data: serde_json::Value = serde_json::from_slice(&original).unwrap();
        data["tasks"][0]["authority"]["approval"][field] = value;
        fs::write(&file, serde_json::to_vec(&data).unwrap()).unwrap();
        assert!(f.store.list().is_err(), "{field}");
    }
    fs::write(&file, original).unwrap();
    f.store
        .set_rule(cap, Some(Agent::StandIn), Some(Decision::Allow))
        .unwrap();
    assert!(f.task().authority.approval.is_some());
    f.store.set_rule(cap, None, Some(Decision::Deny)).unwrap();
    assert!(f.approve(1, 0, cap, &host).is_err());
    f.store.set_rule(cap, None, None).unwrap();
    assert!(f.run(&host).unwrap_err().is::<ApprovalRequired>());
    f.approve(1, 0, cap, &host).unwrap();
    f.store
        .update(
            1,
            Change::Control {
                operation: Control::Revoke,
                after: 0,
            },
        )
        .unwrap();
    assert!(f.task().authority.approval.is_none());
    assert!(f.approve(1, 1, cap, &host).is_err());
    f.store
        .update(
            1,
            Change::Control {
                operation: Control::Resume,
                after: 1,
            },
        )
        .unwrap();
    f.approve(1, 2, cap, &host).unwrap();
    f.store.update(1, Change::Cancel).unwrap();
    assert!(f.task().authority.approval.is_none());
    assert_eq!(host.calls.get(), 0);
}

#[test]
fn a_queued_request_cannot_use_a_later_approval_or_a_restored_rule() {
    for initial_allow in [true, false] {
        let f = if initial_allow {
            Fixture::new()
        } else {
            Fixture::fresh(false)
        };
        let host = TestHost::new(&f);
        let revision = f.task().authority.revision;
        let cap = f.call.capability;
        if initial_allow {
            f.store.set_rule(cap, None, Some(Decision::Deny)).unwrap();
            f.store.set_rule(cap, None, Some(Decision::Allow)).unwrap();
        } else {
            f.approve(1, 0, cap, &host).unwrap();
        }
        assert!(
            f.run_at(revision, &host).is_err(),
            "initial allow = {initial_allow}"
        );
        assert!(f.task().actions.is_empty());
        assert_eq!(host.calls.get(), 0);
        let fresh = f.task().authority.revision;
        if initial_allow {
            f.store.set_rule(cap, None, Some(Decision::Allow)).unwrap();
        } else {
            f.approve(1, 0, cap, &host).unwrap();
        }
        assert_eq!(f.run_at(fresh, &host).unwrap(), "Verified");
    }
}

#[test]
fn planning_after_a_verified_action_never_proposes_another_run() {
    use crate::application::plan::{Next, next};
    let f = Fixture::with_context(true);
    let host = TestHost::new(&f);
    assert_eq!(next(&f.task()), Next::Run);
    assert_eq!(f.run(&host).unwrap(), "Verified");
    assert_eq!(next(&f.task()), Next::Review("inspect"));
    let task = f
        .store
        .update(
            1,
            Change::Control {
                operation: Control::Handoff(None),
                after: 0,
            },
        )
        .unwrap();
    assert_eq!(next(&task), Next::Review("inspect"));
    assert_eq!(host.calls.get(), 1);
}

#[test]
fn a_queued_resume_cannot_repeat_a_check_finished_under_another_action_id() {
    let mut f = Fixture::new();
    let host = TestHost::new(&f);
    let (_, tasks) = f
        .store
        .insert_check(&[Capability::CurrentSystem], None)
        .unwrap();
    f.call.task = tasks[0].id;
    let revision = tasks[0].authority.revision;
    f.call.action = "takeover".into();
    assert_eq!(f.run_at(revision, &host).unwrap(), "Verified");
    assert_eq!(f.run_at(revision, &host).unwrap(), "Recorded");
    f.call.action = "inspect".into();
    assert!(f.run_at(revision, &host).is_err());
    assert_eq!(host.calls.get(), 1);
    assert_eq!(f.store.list().unwrap()[1].actions.len(), 1);
}

#[test]
fn tracked_reads_stay_on_one_running_system_even_with_standing_approval() {
    use crate::application::plan::tracking::{Phase, Tracking, steps};
    const OLD: &str = "/nix/store/11111111111111111111111111111111-nixos-system-old";
    const NEW: &str = "/nix/store/22222222222222222222222222222222-nixos-system-new";
    // A low-level takeover may run either task first. A lost result must
    // still pin the original system until the operation is reconciled.
    for (first, second, lost) in [
        (0, 1, false),
        (1, 0, false),
        (0, 1, true),
        (0, 2, false),
        (2, 0, true),
        (2, 1, false),
    ] {
        let critical = first == 2 || second == 2;
        let selected = steps(critical);
        let mut f = Fixture::fresh(false);
        let host = TestHost::new(&f);
        host.baseline.set(OLD);
        host.lost.set(lost);
        let snapshot = f.store.planning_snapshot().unwrap();
        let (_, tasks) = f
            .store
            .insert_tracked(
                &snapshot,
                Tracking {
                    boot: crate::nixos::boot_id().unwrap(),
                    phase: Phase::Before(NEW.into()),
                },
                critical,
            )
            .unwrap();
        let revision = |store: &Store, index: usize| {
            store.list().unwrap()[tasks[index].id as usize - 1]
                .authority
                .revision
        };
        f.call.task = tasks[first].id;
        f.call.capability = selected[first];
        f.approve(f.call.task, 0, f.call.capability, &host).unwrap();
        let result = f.run_at(revision(&f.store, first), &host);
        assert_eq!(result.is_err(), lost);
        assert_eq!(host.calls.get(), 1);
        f.call.task = tasks[second].id;
        f.call.capability = selected[second];
        host.lost.set(false);
        host.baseline.set(NEW);
        let before = f.store.list().unwrap();
        let review: Result<()> =
            f.store
                .guarded_at(snapshot.identity, f.call.task, Some(NEW), |_, _| {
                    panic!("a stale system must not reach interactive review")
                });
        assert!(
            review
                .unwrap_err()
                .to_string()
                .contains("different running system")
        );
        assert!(f.approve(f.call.task, 0, f.call.capability, &host).is_err());
        assert_eq!(f.store.list().unwrap(), before);
        f.store
            .set_rule(f.call.capability, None, Some(Decision::Allow))
            .unwrap();
        let original = f.store.list().unwrap();
        let current = revision(&f.store, second);
        assert!(f.run_at(current, &host).is_err());
        assert_eq!(host.calls.get(), 1);
        assert_eq!(f.store.list().unwrap(), original);
        host.baseline.set(OLD);
        assert_eq!(f.run_at(current, &host).unwrap(), "Verified");
        assert_eq!(host.calls.get(), 2);
    }
}

#[test]
fn workflow_expansion_does_not_copy_approvals_to_later_runs_or_added_effects() {
    use crate::application::workflow::Workflow;
    let mut f = Fixture::fresh(true);
    let host = TestHost::new(&f);
    let read = Capability::CurrentSystem;
    let build = Capability::BuildProbe;
    let context = f.task().context;
    f.store
        .register_workflow(Workflow::new("check@1".into(), &[read]).unwrap())
        .unwrap();
    let (first, _) = f.store.start_workflow("check@1", context).unwrap();
    f.call.task = first[0].id;
    f.approve(f.call.task, 0, read, &host).unwrap();
    let revision = f.store.list().unwrap().last().unwrap().authority.revision;
    assert_eq!(f.run_at(revision, &host).unwrap(), "Verified");
    f.store
        .register_workflow(Workflow::new("check@2".into(), &[read, build]).unwrap())
        .unwrap();
    for id in ["check@1", "check@2"] {
        let (tasks, caps) = f.store.start_workflow(id, context).unwrap();
        for (task, cap) in tasks.into_iter().zip(caps) {
            f.call.task = task.id;
            f.call.capability = cap;
            f.call.action = crate::application::plan::action_id(cap).into();
            assert!(
                f.run_at(task.authority.revision, &host)
                    .unwrap_err()
                    .is::<ApprovalRequired>()
            );
        }
    }
    assert_eq!(host.calls.get(), 1);
}

#[test]
fn service_status_after_lost_response_never_proves_restart_or_permits_replay() {
    let cap = Capability::Restart;
    let mut f = Fixture::for_cap(false, cap);
    let host = TestHost::new(&f);
    host.baseline.set("generation-A | unit=demo.service");
    let grant = |handoff, unit| {
        f.store.guarded(f.store.identity()?, 1, |t, rules| {
            approve(t, rules, handoff, cap, &host, unit, None)
        })
    };
    assert!(grant(0, None).is_err());
    assert!(grant(0, Some("other.service")).is_err());
    grant(0, Some("demo.service")).unwrap();
    host.baseline.set("generation-B | unit=demo.service");
    assert!(f.run(&host).is_err());
    host.baseline.set("generation-A | unit=demo.service");
    host.lost.set(true);
    assert!(f.run(&host).is_err());
    host.lost.set(false);
    f.store
        .update(
            1,
            Change::Control {
                operation: Control::Handoff(None),
                after: 0,
            },
        )
        .unwrap();
    f.call.handoff = 1;
    f.call.mode = Mode::Reconcile;
    assert!(f.run(&host).is_err());
    host.baseline.set("generation-B | unit=demo.service");
    assert!(grant(1, Some("demo.service")).is_err());
    assert!(
        !authorize(&f.task(), &[], cap, host.baseline.get())
            .unwrap_err()
            .is::<ApprovalRequired>()
    );
    host.baseline.set("generation-A | unit=demo.service");
    grant(1, Some("demo.service")).unwrap();
    assert_eq!(f.run(&host).unwrap(), "NeedsReview");
    let task = f.task();
    assert_eq!(task.status(), Status::NeedsReview);
    assert!(task.artifacts.is_empty());
    assert!(task.executor.is_none());
    assert_eq!(
        task.actions[0].attempts[0]
            .receipt
            .as_ref()
            .unwrap()
            .outcome,
        Outcome::Unknown
    );
    assert!(f.run(&host).is_err());
    f.call.mode = Mode::Run;
    assert!(f.run(&host).is_err());
    f.call.action = "again".into();
    assert!(f.run(&host).is_err());
    assert_eq!(host.calls.get(), 1);
    assert_eq!(host.checks.get(), 1);
}

mod environment;
