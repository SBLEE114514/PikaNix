//! Query system failures without reading the journal. Only validated unit
//! names, state and result codes, restart counts and exit times leave the adapter.
use crate::application::execution::Dispatch;
pub(super) use crate::domain::evidence::valid_service;
use crate::domain::evidence::{Facts, Failure, MAX_FAILED_UNITS, ServiceResult};
use anyhow::{Context, Result, ensure};
use rustix::fs::{OFlags, fcntl_setfl};
use serde::Deserialize;
use std::{
    io::{self, Read},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const MAX_OUTPUT: usize = 65536;

pub(super) fn inspect(system: &str, deadline: Instant, dispatch: &impl Dispatch) -> Result<Facts> {
    let rows = systemctl(
        system,
        &[
            "--system",
            "list-units",
            "--type=service",
            "--state=failed",
            "--output=json",
            "--no-legend",
            "--plain",
        ],
        deadline,
        dispatch,
    )?;
    summarize(&rows, |unit| {
        let args = [
            "--system",
            "show",
            "--timestamp=unix",
            "--property=Id,ActiveState,Result,NRestarts,ExecMainExitTimestamp",
            "--",
            unit,
        ];
        detail_query(system, &args, deadline, dispatch)
    })
}

// Every system service lookup needs its own grant check. Only a failed
// observation after dispatch can be represented as an unknown state.
pub(super) fn detail_query(
    system: &str,
    args: &[&str],
    deadline: Instant,
    dispatch: &impl Dispatch,
) -> Result<String> {
    let until = deadline.min(Instant::now() + Duration::from_secs(2));
    let child = dispatch.submit(|| spawn(system, args, until))?;
    Ok(collect(child, until).unwrap_or_default())
}

fn summarize(rows: &str, mut lookup: impl FnMut(&str) -> Result<String>) -> Result<Facts> {
    #[derive(Deserialize)]
    struct Row {
        unit: String,
        active: String,
    }
    let rows: Vec<Row> =
        serde_json::from_str(rows).map_err(|_| anyhow::anyhow!("invalid failed service list"))?;
    ensure!(
        rows.iter().all(|r| r.active == "failed"),
        "unexpected service state"
    );
    let total = rows.len();
    let mut units = Vec::new();
    for row in rows
        .into_iter()
        .filter(|r| valid_service(&r.unit))
        .take(MAX_FAILED_UNITS)
    {
        let text = lookup(&row.unit)?;
        let state = detail(&row.unit, &text).unwrap_or_else(|| ServiceResult::Unknown.into());
        units.push((row.unit, state));
    }
    Ok(Facts::FailedServices { total, units })
}

fn detail(unit: &str, text: &str) -> Option<Failure> {
    let (mut id, mut state, mut result) = (None, None, None);
    let (mut restarts, mut exit) = (None, None);
    for line in text.lines() {
        let (field, value) = line.split_once('=')?;
        let target = match field {
            "Id" => &mut id,
            "ActiveState" => &mut state,
            "Result" => &mut result,
            "NRestarts" => &mut restarts,
            "ExecMainExitTimestamp" => &mut exit,
            _ => return None,
        };
        target.replace(value).is_none().then_some(())?;
    }
    if id? != unit {
        return None;
    }
    let digits = |value: &&str| value.bytes().all(|c| c.is_ascii_digit());
    match state? {
        "inactive" => Some(ServiceResult::Inactive.into()),
        "active" => Some(ServiceResult::Active.into()),
        "activating" | "deactivating" | "reloading" => Some(ServiceResult::Changed.into()),
        "failed" => Some(Failure {
            result: match result.unwrap_or_default() {
                "resources" => ServiceResult::Resources,
                "protocol" => ServiceResult::Protocol,
                "timeout" => ServiceResult::Timeout,
                "exit-code" => ServiceResult::ExitCode,
                "signal" => ServiceResult::Signal,
                "core-dump" => ServiceResult::CoreDump,
                "watchdog" => ServiceResult::Watchdog,
                "start-limit-hit" => ServiceResult::StartLimitHit,
                "oom-kill" => ServiceResult::OomKill,
                "exec-condition" => ServiceResult::ExecCondition,
                _ => ServiceResult::Unknown,
            },
            n_restarts: restarts.filter(digits).and_then(|v| v.parse().ok()),
            exec_main_exit_unix_s: exit
                .and_then(|v| v.strip_prefix('@'))
                .filter(digits)
                .and_then(|v| v.parse().ok()),
        }),
        _ => None,
    }
}

// Shared by system diagnostics and separately authorized user operations.
// Callers provide fixed options and exact validated unit names only.
pub(super) fn systemctl(
    system: &str,
    args: &[&str],
    deadline: Instant,
    dispatch: &impl Dispatch,
) -> Result<String> {
    let child = dispatch.submit(|| spawn(system, args, deadline))?;
    collect(child, deadline)
}

fn spawn(system: &str, args: &[&str], deadline: Instant) -> Result<Child> {
    ensure!(Instant::now() < deadline, "systemctl deadline exceeded");
    let mut cmd = Command::new(format!("{system}/sw/bin/systemctl"));
    cmd.current_dir("/")
        .env_clear()
        .env("LC_ALL", "C")
        .env("SYSTEMD_COLORS", "0")
        .args(["--no-pager", "--no-ask-password"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if args.contains(&"--user") {
        let uid = rustix::process::geteuid().as_raw();
        cmd.env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"));
    }
    // SAFETY: the only child-side operation before exec is close_range.
    unsafe {
        cmd.pre_exec(|| {
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) == -1
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(cmd.spawn()?)
}

// Drain stdout as we wait. A long list can exceed the pipe's capacity.
fn collect(mut child: Child, deadline: Instant) -> Result<String> {
    let output = (|| {
        let mut pipe = child.stdout.take().context("missing systemctl output")?;
        fcntl_setfl(&pipe, OFlags::NONBLOCK)?;
        let mut bytes = Vec::new();
        let mut buf = [0; 4096];
        loop {
            ensure!(Instant::now() < deadline, "systemctl deadline exceeded");
            match pipe.read(&mut buf) {
                Ok(0) => {
                    if let Some(exit) = child.try_wait()? {
                        ensure!(exit.success(), "systemctl failed");
                        return String::from_utf8(bytes)
                            .map_err(|_| anyhow::anyhow!("invalid systemctl output"));
                    }
                }
                Ok(n) => {
                    ensure!(
                        bytes.len() + n <= MAX_OUTPUT,
                        "systemctl output limit exceeded"
                    );
                    bytes.extend_from_slice(&buf[..n]);
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                Err(e) => return Err(e.into()),
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if output.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::Cell;

    #[test]
    fn only_concrete_service_names_are_queryable() {
        for name in [
            "network-manager.service",
            "pika-demo@alice.service",
            "a_b.3.service",
        ] {
            assert!(valid_service(name), "{name}");
        }
        for name in [
            "x",
            "a.timer",
            ".service",
            "../etc.service",
            "a*.service",
            "a?.service",
            "x@.service",
            "-h.service",
            "a.service\nb.service",
            "@.service",
            &format!("{}.service", "x".repeat(256)),
        ] {
            assert!(!valid_service(name), "{name}");
        }
    }

    #[test]
    fn reports_only_selected_fields_and_marks_changed_or_unavailable_results() {
        let rows = json!([
            {"unit":"a.service","active":"failed","description":"private-line"},
            {"unit":"b.service","active":"failed"},
            {"unit":"c.service","active":"failed"},
            {"unit":"-x*.service","active":"failed"},
            {"unit":"d.service","active":"failed"}
        ]);
        let summary = summarize(&rows.to_string(), |unit| {
            Ok(match unit {
                "a.service" => "Id=a.service\nActiveState=failed\nResult=exit-code\n".into(),
                "b.service" => "Result=success\nId=b.service\nActiveState=active\n".into(),
                "c.service" => "Id=c.service\nActiveState=failed\nResult=private-line\n".into(),
                "d.service" => "Id=unrelated.service\nActiveState=failed\nResult=timeout\n".into(),
                _ => panic!("unexpected service lookup"),
            })
        })
        .unwrap();
        assert_eq!(
            summary,
            Facts::FailedServices {
                total: 5,
                units: vec![
                    ("a.service".into(), ServiceResult::ExitCode.into()),
                    ("b.service".into(), ServiceResult::Active.into()),
                    ("c.service".into(), ServiceResult::Unknown.into()),
                    ("d.service".into(), ServiceResult::Unknown.into()),
                ]
            }
        );
    }

    #[test]
    fn failure_metrics_belong_to_the_same_failed_unit_and_are_independently_optional() {
        let sample = include_str!("../../tests/fixtures/failed-service.show");
        let parse = |text: &str| detail("bravo.service", text);
        let failure = parse(sample).unwrap();
        assert_eq!(failure.result, ServiceResult::ExitCode);
        assert_eq!(failure.n_restarts, Some(0));
        assert_eq!(failure.exec_main_exit_unix_s.unwrap().get(), 1700000001);
        for bad in ["", "-1", "+1", "4294967296"] {
            let text = sample.replace("NRestarts=0", &format!("NRestarts={bad}"));
            assert_eq!(
                parse(&text),
                Some(Failure {
                    n_restarts: None,
                    ..failure
                })
            );
        }
        for bad in ["", "@0", "1970-01-01", "@+1", "@18446744073709551616"] {
            let text = sample.replace("@1700000001", bad);
            assert_eq!(
                parse(&text),
                Some(Failure {
                    exec_main_exit_unix_s: None,
                    ..failure
                })
            );
        }
        assert_eq!(
            parse(&sample.replace("Result=exit-code\n", "")),
            Some(Failure {
                result: ServiceResult::Unknown,
                ..failure
            })
        );
        assert_eq!(
            parse(&sample.replace("failed", "active")),
            Some(ServiceResult::Active.into())
        );
        assert!(parse(&format!("{sample}NRestarts=5\n")).is_none());
        assert!(parse(&sample.replace("bravo", "other")).is_none());
    }

    #[test]
    fn list_and_detail_queries_are_bounded_and_invalid_data_never_means_healthy() {
        let count = Cell::new(0);
        let mut lookup = |_: &str| {
            count.set(count.get() + 1);
            Ok(String::new())
        };
        assert_eq!(
            summarize("[]", &mut lookup).unwrap(),
            Facts::FailedServices {
                total: 0,
                units: vec![]
            }
        );
        for bad in [
            "",
            "private-line",
            "{}",
            r#"[{"unit":"foo.service","active":"active"}]"#,
        ] {
            let e = summarize(bad, &mut lookup).unwrap_err();
            assert!(!e.to_string().contains("private-line"));
        }
        assert_eq!(count.get(), 0);
        let data = (0..17)
            .map(|n| json!({"unit":format!("{}{}.service", "x".repeat(243),n),"active":"failed"}))
            .collect::<Vec<_>>();
        let summary = summarize(&json!(data).to_string(), lookup).unwrap();
        assert_eq!(count.get(), 10);
        let Facts::FailedServices { total, units } = summary else {
            panic!("missing initial list");
        };
        assert_eq!(total, 17);
        assert_eq!(units.len(), 10);
        assert!(
            units
                .iter()
                .all(|(_, state)| *state == ServiceResult::Unknown.into())
        );
    }

    struct Fence;
    impl Dispatch for Fence {
        fn submit<T>(&self, _: impl FnOnce() -> Result<T>) -> Result<T> {
            anyhow::bail!("fenced")
        }
    }

    #[test]
    fn no_client_can_run_outside_dispatch() {
        let deadline = Instant::now() + Duration::from_secs(1);
        assert_eq!(
            super::super::critical::inspect("/no-system", &["a.service".into()], deadline, &Fence)
                .unwrap_err()
                .to_string(),
            "fenced"
        );
        assert_eq!(
            inspect("/no-system", deadline, &Fence)
                .unwrap_err()
                .to_string(),
            "fenced"
        );
        assert_eq!(
            systemctl(
                "/no-system",
                &["--user", "restart", "--", "a.service"],
                deadline,
                &Fence
            )
            .unwrap_err()
            .to_string(),
            "fenced"
        );
    }

    #[test]
    fn client_output_exit_status_and_deadline_are_checked() {
        let run = |script: &str, deadline| {
            let child = Command::new("/bin/sh")
                .env_clear()
                .args(["-c", script])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            collect(child, deadline)
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        assert_eq!(run("printf '%30000s' x", deadline).unwrap().len(), 30000);
        assert!(run("echo private-line; exit 1", deadline).is_err());
        assert!(run("printf '%70000s' x", deadline).is_err());
        assert!(
            run(
                "while :; do :; done",
                Instant::now() + Duration::from_millis(50)
            )
            .is_err()
        );
    }
}
