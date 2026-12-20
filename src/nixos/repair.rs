//! Restart one policy-selected user service. A failed or interrupted restart
//! can still take effect, so reconciliation must only call status().
use super::services::{systemctl, valid_service};
use crate::application::execution::Dispatch;
use anyhow::{Context, Result, ensure};
use std::time::Instant;

pub(super) fn restart(
    system: &str,
    unit: &str,
    deadline: Instant,
    dispatch: &impl Dispatch,
) -> Result<String> {
    restart_with(unit, |args| systemctl(system, args, deadline, dispatch))
}

pub(super) fn status(
    system: &str,
    unit: &str,
    deadline: Instant,
    dispatch: &impl Dispatch,
) -> Result<String> {
    let current = show(unit, |args| systemctl(system, args, deadline, dispatch))?;
    Ok(format!("{unit}: {}", current.evidence()))
}

fn restart_with(unit: &str, mut invoke: impl FnMut(&[&str]) -> Result<String>) -> Result<String> {
    let before = show(unit, &mut invoke)?;
    ensure!(
        before.active() || before.state == "failed/failed",
        "refusing to start an inactive user service"
    );
    // Never replace a pending job or start a previously active service
    // if it was stopped between inspection and dispatch.
    let operation = if before.active() {
        "try-restart"
    } else {
        "restart"
    };
    let output = invoke(&["--user", "--job-mode=fail", operation, "--", unit])?;
    ensure!(output.is_empty(), "unexpected restart response");
    let after = show(unit, invoke)?;
    ensure!(
        after.active() && after.invocation != before.invocation,
        "no new active user service invocation verified"
    );
    Ok(format!(
        "{unit}: {} -> {}",
        before.evidence(),
        after.evidence()
    ))
}

struct Snapshot {
    state: &'static str,
    invocation: String,
}

impl Snapshot {
    fn active(&self) -> bool {
        matches!(self.state, "active/running" | "active/exited")
    }

    fn evidence(&self) -> String {
        format!("{} invocation={}", self.state, self.invocation)
    }
}

fn show(unit: &str, invoke: impl FnOnce(&[&str]) -> Result<String>) -> Result<Snapshot> {
    ensure!(
        valid_service(unit) && unit != "pikanix-executor.service",
        "unsupported user service"
    );
    let reply = invoke(&[
        "--user",
        "show",
        "--all",
        "--property=Id,LoadState,ActiveState,SubState,InvocationID",
        "--",
        unit,
    ])?;
    parse(unit, &reply).context("unverified service identity, load state or invocation")
}

fn parse(unit: &str, reply: &str) -> Option<Snapshot> {
    let (mut id, mut load, mut active, mut sub, mut invocation) = (None, None, None, None, None);
    for line in reply.lines() {
        let (key, value) = line.split_once('=')?;
        let slot = match key {
            "Id" => &mut id,
            "LoadState" => &mut load,
            "ActiveState" => &mut active,
            "SubState" => &mut sub,
            "InvocationID" => &mut invocation,
            _ => return None,
        };
        if slot.replace(value).is_some() {
            return None;
        }
    }
    if id? != unit || load? != "loaded" {
        return None;
    }
    let state = match (active?, sub?) {
        ("active", "running") => "active/running",
        ("active", "exited") => "active/exited",
        ("inactive", "dead") => "inactive/dead",
        ("failed", "failed") => "failed/failed",
        _ => return None,
    };
    let invocation = match invocation? {
        "" if matches!(state, "inactive/dead" | "failed/failed") => "none",
        id if id.len() == 32
            && id.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
            && id != "00000000000000000000000000000000" =>
        {
            id
        }
        _ => return None,
    };
    Some(Snapshot {
        state,
        invocation: invocation.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const UNIT: &str = "demo.service";
    const OLD: &str = "0123456789abcdef0123456789abcdef";
    const NEW: &str = "abcdef0123456789abcdef0123456789";
    const SHOW: &[&str] = &[
        "--user",
        "show",
        "--all",
        "--property=Id,LoadState,ActiveState,SubState,InvocationID",
        "--",
        UNIT,
    ];

    fn report(active: &str, sub: &str, id: &str) -> String {
        format!(
            "Id={UNIT}\nSubState={sub}\nInvocationID={id}\nLoadState=loaded\nActiveState={active}\n"
        )
    }

    #[test]
    fn status_allows_an_explicitly_empty_invocation_only_for_non_active_units() {
        for (active, sub) in [("inactive", "dead"), ("failed", "failed")] {
            let snapshot = show(UNIT, |args| {
                assert_eq!(args, SHOW);
                Ok(report(active, sub, ""))
            })
            .unwrap();
            assert_eq!(
                snapshot.evidence(),
                format!("{active}/{sub} invocation=none")
            );
        }
        let missing = report("failed", "failed", "").replace("InvocationID=\n", "");
        assert!(parse(UNIT, &missing).is_none());
    }

    #[test]
    fn restart_has_one_explicit_user_target_and_checks_both_invocations() {
        let mut steps = [
            (SHOW, report("failed", "failed", OLD)),
            (
                &["--user", "--job-mode=fail", "restart", "--", UNIT],
                String::new(),
            ),
            (SHOW, report("active", "running", NEW)),
        ]
        .into_iter();
        let evidence = restart_with(UNIT, |args| {
            let (command, reply) = steps.next().unwrap();
            assert_eq!(args, command);
            Ok(reply)
        })
        .unwrap();
        assert!(steps.next().is_none());
        assert_eq!(
            evidence,
            format!("{UNIT}: failed/failed invocation={OLD} -> active/running invocation={NEW}")
        );
    }

    #[test]
    fn refuses_names_aliases_transitions_and_ambiguous_fields_before_mutating() {
        for unit in [
            "pikanix-executor.service",
            "-a.service",
            "a*.service",
            "a.timer",
            "a@.service",
        ] {
            assert!(restart_with(unit, |_| panic!("dispatched invalid unit")).is_err());
        }
        let good = report("active", "running", OLD);
        for bad in [
            report("inactive", "dead", ""),
            report("activating", "start", OLD),
            report("active", "failed", OLD),
            report("active", "running", ""),
            report("active", "running", "private-line"),
            report("active", "running", "00000000000000000000000000000000"),
            good.replace("loaded", "masked"),
            good.replace(UNIT, "other.service"),
            good.replace("LoadState=loaded\n", ""),
            format!("{good}Id={UNIT}\n"),
            format!("{good}Description=private-line\n"),
        ] {
            let err = restart_with(UNIT, |args| {
                assert_eq!(args, SHOW);
                Ok(bad.clone())
            })
            .unwrap_err();
            assert!(!err.to_string().contains("private-line"));
        }
    }

    #[test]
    fn unknown_outcomes_and_stale_or_unhealthy_invocations_never_replay() {
        for after in [
            report("active", "running", OLD),
            report("failed", "failed", NEW),
            report("active", "running", ""),
            report("active", "running", NEW).replace(UNIT, "other.service"),
            String::new(),
        ] {
            let mut replies = [report("active", "running", OLD), String::new(), after].into_iter();
            let mut writes = 0;
            assert!(
                restart_with(UNIT, |args| {
                    if args != SHOW {
                        assert_eq!(
                            args,
                            ["--user", "--job-mode=fail", "try-restart", "--", UNIT]
                        );
                        writes += 1;
                    }
                    Ok(replies.next().unwrap())
                })
                .is_err()
            );
            assert_eq!(writes, 1);
        }
        for fail in 1..=3 {
            let mut count = 0;
            let result = restart_with(UNIT, |args| {
                count += 1;
                anyhow::ensure!(count != fail, "dispatch refused");
                Ok(if args == SHOW {
                    report("active", "exited", OLD)
                } else {
                    String::new()
                })
            });
            assert!(result.is_err());
            assert_eq!(count, fail);
        }
    }
}
