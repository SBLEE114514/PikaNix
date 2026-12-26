//! Observe exactly the system services in the running generation's policy.
use super::services::detail_query;
use crate::{
    application::execution::Dispatch,
    domain::evidence::{CriticalState, Facts, valid_critical_units},
};
use anyhow::{Result, ensure};
use std::time::Instant;

pub(super) fn valid_units(names: &[String]) -> bool {
    valid_critical_units(names.iter().map(String::as_str))
}

pub(super) fn inspect(
    system: &str,
    names: &[String],
    deadline: Instant,
    dispatch: &impl Dispatch,
) -> Result<Facts> {
    inspect_with(names, |args| detail_query(system, args, deadline, dispatch))
}

fn inspect_with(
    names: &[String],
    mut query: impl FnMut(&[&str]) -> Result<String>,
) -> Result<Facts> {
    ensure!(valid_units(names), "invalid critical service list");
    let mut units = Vec::with_capacity(names.len());
    for name in names {
        let text = query(&[
            "--system",
            "show",
            "--all",
            "--property=Id,LoadState,ActiveState,SubState",
            "--",
            name,
        ])?;
        units.push((name.clone(), state(name, &text)));
    }
    Ok(Facts::CriticalServices { units })
}

fn state(unit: &str, text: &str) -> CriticalState {
    use CriticalState::*;
    let (mut id, mut load, mut active, mut sub) = (None, None, None, None);
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            return Unknown;
        };
        let field = match key {
            "Id" => &mut id,
            "LoadState" => &mut load,
            "ActiveState" => &mut active,
            "SubState" => &mut sub,
            _ => return Unknown,
        };
        if field.replace(value).is_some() {
            return Unknown;
        }
    }
    // A unit may resolve to a different canonical Id through an alias.
    if id != Some(unit) {
        return Unknown;
    }
    let (Some(load), Some(active), Some(sub)) = (load, active, sub) else {
        return Unknown;
    };
    match (load, active, sub) {
        ("loaded", "active", "running") => Running,
        ("loaded", "active", "exited") => Exited,
        ("loaded", "inactive", "dead") => Inactive,
        ("loaded", "failed", "failed") => Failed,
        ("not-found", "inactive", "dead") => Missing,
        ("masked", "inactive", "dead") => Masked,
        (
            "loaded",
            "activating",
            "condition"
            | "start-pre"
            | "start"
            | "start-post"
            | "auto-restart"
            | "auto-restart-queued",
        )
        | (
            "loaded",
            "deactivating",
            "stop" | "stop-watchdog" | "stop-sigterm" | "stop-sigkill" | "stop-post"
            | "final-watchdog" | "final-sigterm" | "final-sigkill",
        )
        | ("loaded", "reloading", "reload" | "reload-signal" | "reload-notify") => Changing,
        _ => Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CriticalState::*;

    fn reply(load: &str, active: &str, sub: &str) -> String {
        format!("SubState={sub}\nId=a.service\nLoadState={load}\nActiveState={active}\n")
    }

    #[test]
    fn only_exact_service_states_and_identities_are_evidence() {
        for (load, active, sub, expected) in [
            ("loaded", "active", "running", Running),
            ("loaded", "active", "exited", Exited),
            ("loaded", "inactive", "dead", Inactive),
            ("loaded", "failed", "failed", Failed),
            ("not-found", "inactive", "dead", Missing),
            ("masked", "inactive", "dead", Masked),
            ("loaded", "activating", "auto-restart", Changing),
            ("loaded", "deactivating", "stop-sigterm", Changing),
            ("loaded", "reloading", "reload", Changing),
            ("error", "active", "running", Unknown),
            ("not-found", "active", "running", Unknown),
            ("loaded", "active", "dead", Unknown),
            ("loaded", "activating", "running", Unknown),
        ] {
            let text = reply(load, active, sub);
            assert_eq!(state("a.service", &text), expected, "{text}");
        }
        let running = reply("loaded", "active", "running");
        for invalid in [
            String::new(),
            running.replace("a.service", "other.service"),
            running.replace("Id=a.service\n", ""),
            running.replace("LoadState=loaded\n", ""),
            running.replace("ActiveState=active\n", ""),
            running.replace("SubState=running\n", ""),
            format!("{running}Id=a.service\n"),
            format!("{running}SubState=dead\n"),
            format!("{running}Description=private\n"),
            format!("{running}invalid\n"),
        ] {
            assert_eq!(state("a.service", &invalid), Unknown);
        }
    }

    #[test]
    fn each_fixed_query_keeps_unknown_results_but_stops_on_dispatch_error() {
        let names = ["a.service".into(), "b.service".into(), "c.service".into()];
        let mut calls = 0;
        let result = inspect_with(&names, |args| {
            assert_eq!(
                args,
                [
                    "--system",
                    "show",
                    "--all",
                    "--property=Id,LoadState,ActiveState,SubState",
                    "--",
                    names[calls].as_str()
                ]
            );
            calls += 1;
            Ok(match calls {
                1 => reply("loaded", "active", "running"),
                2 => String::new(), // timeout or failed client
                _ => reply("loaded", "active", "running"), // alias to a
            })
        })
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(
            result,
            Facts::CriticalServices {
                units: vec![
                    ("a.service".into(), Running),
                    ("b.service".into(), Unknown),
                    ("c.service".into(), Unknown)
                ]
            }
        );
        let mut calls = 0;
        let error = inspect_with(&names, |_| {
            calls += 1;
            if calls == 2 {
                anyhow::bail!("fenced")
            }
            Ok(String::new())
        })
        .unwrap_err();
        assert_eq!(calls, 2);
        assert_eq!(error.to_string(), "fenced");
        assert!(inspect_with(&["a.service".into(), "z*.service".into()], |_| panic!()).is_err());
    }
}
