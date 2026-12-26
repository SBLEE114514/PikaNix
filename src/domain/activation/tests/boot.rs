use super::*;

fn entry(c: &str) -> String {
    format!("nixos-{}.conf", c.repeat(64))
}

fn initial() -> Request {
    let mut r = request();
    r.boot_plan = Some(BootPlan {
        entry: entry("a"),
        fingerprint: "e".repeat(64),
        booted: OLD.into(),
        selected: entry("a"),
    });
    r
}

fn setting() -> Activation {
    let r = initial();
    let mut a = Activation::prepare(&[], r.clone()).unwrap();
    a.dispatch(ID, NEW, &r, 101).unwrap();
    assert_eq!(a.phase, Phase::SettingProfile);
    a
}

fn loading() -> Activation {
    let mut a = setting();
    a.dispatch_loader(ID, 43).unwrap();
    a
}

fn reading() -> BootReading {
    BootReading {
        plan: BootPlan {
            entry: entry("b"),
            fingerprint: "d".repeat(64),
            booted: OLD.into(),
            selected: entry("a"),
        },
        system: NEW.into(),
        profile: NEW.into(),
        generation: 43,
    }
}

fn finish(mut a: Activation, r: BootReading) -> Activation {
    a.boot_receipt(ID, true, Some(OLD.into()), Some(r)).unwrap();
    a
}

#[test]
fn preparation_requires_a_known_selected_entry_and_an_intact_profile() {
    let bad: &[fn(&mut Request)] = &[
        |r| r.boot_plan.as_mut().unwrap().fingerprint = "a".repeat(63),
        |r| r.boot_plan.as_mut().unwrap().selected = "nixos-*.conf".into(),
        |r| r.boot_plan.as_mut().unwrap().entry = entry("d"),
        |r| r.boot_plan.as_mut().unwrap().booted = NEW.into(),
        |r| r.generation = None,
        |r| r.profile = NEW.into(),
        |r| r.baseline = OLD.replace("old", "other"),
    ];
    for edit in bad {
        let mut r = initial();
        edit(&mut r);
        assert!(Activation::prepare(&[], r.clone()).is_err(), "{r:?}");
    }
    let mut live_trial = initial();
    live_trial.baseline = NEW.into();
    assert!(Activation::prepare(&[], live_trial).is_ok());
}

#[test]
fn runtime_and_boot_approvals_are_not_interchangeable() {
    let r = initial();
    let mut a = Activation::prepare(&[], r.clone()).unwrap();
    assert!(a.dispatch(ID, NEW, &request(), 102).is_err());
    assert!(pending().dispatch(ID, NEW, &r, 102).is_err());
    let mut stale = r.clone();
    stale.boot_plan.as_mut().unwrap().fingerprint = "f".repeat(64);
    assert!(a.dispatch(ID, NEW, &stale, 102).is_err());
    assert!(dispatched().dispatch_loader(ID, 43).is_err());
    assert!(
        dispatched()
            .boot_receipt(ID, true, Some(NEW.into()), Some(reading()))
            .is_err()
    );
    assert!(loading().receipt(ID, true, Some(NEW.into())).is_err());
    assert!(setting().dispatch_loader(ID, 42).is_err());
    assert!(setting().dispatch_loader(ID, 0).is_err());
}

#[test]
fn partial_profile_effects_are_never_marked_as_withdrawn_or_successful() {
    let mut a = setting();
    a.withdraw_before_start(ID).unwrap();
    assert_eq!(a.phase, Phase::Revoked);
    assert!(!a.blocks());
    for success in [true, false] {
        let mut a = setting();
        a.stop_after_profile(ID, success).unwrap();
        assert_eq!(
            a.phase,
            if success {
                Phase::ProfileOnly
            } else {
                Phase::ProfileFailed
            }
        );
        assert!(a.blocks());
        assert!(a.dispatch_loader(ID, 43).is_err());
        assert!(a.withdraw_before_start(ID).is_err());
    }
    let mut a = loading();
    a.withdraw_before_start(ID).unwrap();
    assert_eq!(a.phase, Phase::ProfileOnly);
    assert_eq!(a.registered_generation, Some(43));
    assert!(a.blocks());
}

#[test]
fn profile_and_loader_must_agree_while_the_runtime_stays_unchanged() {
    let ok = finish(loading(), reading());
    assert!(!ok.blocks());
    assert_eq!(ok.running(), Some(OLD));
    let bad: &[fn(&mut BootReading)] = &[
        |r| r.generation += 1,
        |r| r.profile = OLD.into(),
        |r| r.system = OLD.into(),
        |r| r.plan.booted = NEW.into(),
        |r| r.plan.selected = entry("b"),
        |r| r.plan.entry = entry("a"),
        |r| r.plan.fingerprint = "e".repeat(64),
    ];
    for edit in bad {
        let mut r = reading();
        edit(&mut r);
        assert!(finish(loading(), r).blocks());
    }
    for (success, running, target) in [
        (false, OLD, Some(reading())),
        (true, NEW, Some(reading())),
        (true, OLD, None),
    ] {
        let mut a = loading();
        a.boot_receipt(ID, success, Some(running.into()), target)
            .unwrap();
        assert!(a.blocks());
    }
}

#[test]
fn neither_lost_exit_can_be_recovered_by_replaying_or_observing_a_boot() {
    for mut a in [setting(), loading()] {
        let phase = a.phase;
        let boot = a.request.boot.clone();
        a.observe_boot(ID, OLD.into(), &boot, Some(reading()))
            .unwrap();
        assert!(a.blocks());
        assert!(a.acknowledge(ID, OLD, &boot).is_err());
        assert!(a.dispatch_loader(ID, 43).is_err());
        assert!(
            a.boot_receipt(ID, true, Some(OLD.into()), Some(reading()))
                .is_err()
        );
        let next = "ffffffff-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
        let mut after = reading();
        after.plan.booted = NEW.into();
        after.plan.selected = entry("b");
        a.observe_boot(ID, NEW.into(), next, Some(after)).unwrap();
        assert!(a.blocks());
        assert_eq!(a.observations.len(), 2);
        a.acknowledge(ID, NEW, next).unwrap();
        assert!(!a.blocks());
        assert_eq!(a.phase, phase);
    }
}

#[test]
fn boot_rollback_requires_the_reviewed_profile_and_exact_prior_loader_snapshot() {
    let old = finish(loading(), reading());
    let mut rollback = initial();
    rollback.instance = NEXT.into();
    rollback.action = "restore-boot".into();
    rollback.source = Source::Restore(ID.into());
    rollback.candidate = OLD.into();
    rollback.profile = NEW.into();
    rollback.generation = Some(43);
    rollback.boot_plan = Some(reading().plan);
    let prepare = |r| Activation::prepare(std::slice::from_ref(&old), r);
    // Before and after boot, the profile rollback has the same effect.
    assert!(prepare(rollback.clone()).is_ok());
    rollback.boot = "ffffffff-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into();
    rollback.baseline = NEW.into();
    let plan = rollback.boot_plan.as_mut().unwrap();
    plan.booted = NEW.into();
    plan.selected = entry("b");
    assert!(prepare(rollback.clone()).is_ok());
    for edit in [
        (|r: &mut Request| r.boot_plan = None) as fn(&mut Request),
        |r| r.generation = Some(45),
        |r| r.boot_plan.as_mut().unwrap().entry = entry("c"),
        |r| r.boot_plan.as_mut().unwrap().fingerprint = "f".repeat(64),
    ] {
        let mut wrong = rollback.clone();
        edit(&mut wrong);
        assert!(prepare(wrong).is_err());
    }
}

#[test]
fn an_incomplete_boot_observation_cannot_release_the_host_queue() {
    let mut a = loading();
    let next = "ffffffff-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    a.observe_boot(ID, OLD.into(), next, None).unwrap();
    let mut edited = a.clone();
    edited.acknowledged_on = Some(next.into());
    assert!(edited.validate().is_err());
    assert!(a.acknowledge(ID, OLD, next).is_err());
    assert!(a.blocks());
}

#[test]
fn restoring_a_boot_default_survives_a_later_trial_but_not_another_boot_change() {
    let installed = finish(loading(), reading());
    let mut rollback = initial();
    rollback.instance = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into();
    rollback.action = "restore-boot".into();
    rollback.source = Source::Restore(ID.into());
    rollback.candidate = OLD.into();
    rollback.profile = NEW.into();
    rollback.generation = Some(43);
    rollback.boot_plan = Some(reading().plan);

    let mut trial = dispatched();
    trial.request.instance = NEXT.into();
    trial.request.task += 1;
    trial.receipt(NEXT, true, Some(NEW.into())).unwrap();
    rollback.baseline = NEW.into();
    let history = [installed.clone(), trial.clone()];
    Activation::prepare(&history, rollback.clone()).unwrap();
    rollback.generation = Some(44);
    assert!(Activation::prepare(&history, rollback.clone()).is_err());
    rollback.generation = Some(43);
    trial.phase = Phase::Dispatched;
    trial.observations.clear();
    assert!(Activation::prepare(&[installed.clone(), trial], rollback.clone()).is_err());
    let mut newer = installed.clone();
    newer.request.instance = NEXT.into();
    newer.request.task += 1;
    assert!(Activation::prepare(&[installed, newer], rollback).is_err());
}
