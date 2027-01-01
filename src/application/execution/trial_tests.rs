use super::*;
use crate::{
    application::plan,
    domain::{
        capability::Tool,
        evidence::Facts,
        task::{Change, Control},
    },
};

const SYSTEM: &str = "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-nixos-system-test";
pub(super) const OUTPUT: &str = "/nix/store/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-jq-1.8.2-bin";

pub(super) struct TestHost;
impl Host for TestHost {
    type Job = ();
    fn now(&self) -> Result<u64> {
        Ok(100)
    }
    fn rule(&self, capability: Capability) -> Result<Rule> {
        Ok(Rule {
            capability,
            version: "1".into(),
            users: vec![1000, rustix::process::geteuid().as_raw()],
            ttl: 30,
            probe: None,
            unit: None,
            critical: Vec::new(),
            programs: Vec::new(),
            declarations_sha256: None,
            trial: Some(Trial {
                output: OUTPUT.into(),
                sandbox: "/nix/store/cccccccccccccccccccccccccccccccc-bubblewrap-0.11.0".into(),
                closure: "/nix/store/dddddddddddddddddddddddddddddddd-closure-info".into(),
            }),
        })
    }
    fn baseline(&self, _: &Rule) -> Result<String> {
        Ok(format!("{SYSTEM} | trial={OUTPUT}"))
    }
    fn start(&self, _: &Rule, _: Mode, _: &str, _: Instant) -> Result<()> {
        unreachable!()
    }
    fn finish(&self, _: (), _: &Rule, _: &str, _: Instant, _: &impl Dispatch) -> Result<Report> {
        unreachable!()
    }
}

#[test]
fn trial_grants_bind_the_exact_tool_and_lost_receipts_cannot_authorize_keep() {
    let cap = Capability::Trial(Tool::Jq);
    let mut t = Task::create(1, 1000, plan::request(cap)).unwrap();
    let mut call = Call {
        submitted_ms: boot_ms().unwrap(),
        task: 1,
        action: "try".into(),
        capability: cap,
        version: "1".into(),
        handoff: 0,
        mode: Mode::Run,
    };
    let report = || {
        Report::Facts(Facts::Trial {
            sample: Some("pika".into()),
            output: OUTPUT.into(),
        })
    };
    assert!(reserve(&mut t, &[], 1000, &call, &TestHost).is_err());
    for other in Tool::ALL.into_iter().filter(|&other| other != Tool::Jq) {
        assert!(
            approve(
                &mut t,
                &[],
                0,
                Capability::Trial(other),
                &TestHost,
                None,
                None
            )
            .is_err(),
            "{other:?}"
        );
    }
    approve(&mut t, &[], 0, cap, &TestHost, None, None).unwrap();
    assert!(authorize(&t, &[], cap, &format!("{SYSTEM} | trial={OUTPUT}2")).is_err());
    let grant = reserve(&mut t, &[], 1000, &call, &TestHost)
        .unwrap()
        .unwrap();
    let mut success = t.clone();
    grant.record(&mut success, report()).unwrap();
    success.validate_history().unwrap();
    assert_eq!(success.status(), Status::ReadyForAcceptance);
    assert!(
        reserve(&mut success, &[], 1000, &call, &TestHost)
            .unwrap()
            .is_none()
    );
    t.apply(Change::Control {
        operation: Control::Handoff(None),
        after: 0,
    })
    .unwrap();
    assert!(grant.check(&t, &[], &TestHost).is_err());
    call.handoff = 1;
    approve(&mut t, &[], 1, cap, &TestHost, None, None).unwrap();
    assert!(reserve(&mut t, &[], 1000, &call, &TestHost).is_err());
    call.mode = Mode::Reconcile;
    let recovery = reserve(&mut t, &[], 1000, &call, &TestHost)
        .unwrap()
        .unwrap();
    assert!(recovery.record(&mut t, report()).is_err());
    recovery
        .record(
            &mut t,
            Report::Facts(Facts::Trial {
                output: OUTPUT.into(),
                sample: None,
            }),
        )
        .unwrap();
    t.validate_history().unwrap();
    assert_eq!(t.status(), Status::NeedsReview);
    assert!(t.artifacts.is_empty());
    assert!(reserve(&mut t, &[], 1000, &call, &TestHost).is_err());
}
