//! Query system failures without reading the journal. Only validated unit
//! names and a small set of state and result codes leave the adapter.
use crate::application::execution::Dispatch;
pub(super) use crate::domain::evidence::valid_service;
use crate::domain::evidence::{Facts, MAX_FAILED_UNITS, ServiceResult};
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
            "--property=Id,ActiveState,Result",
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
        let state = detail(&row.unit, &text).unwrap_or(ServiceResult::Unknown);
        units.push((row.unit, state));
    }
    Ok(Facts::FailedServices { total, units })
}

fn detail(unit: &str, text: &str) -> Option<ServiceResult> {
    let (mut id, mut state, mut result) = (None, None, None);
    for line in text.lines() {
        let (field, value) = line.split_once('=')?;
        let target = match field {
            "Id" => &mut id,
            "ActiveState" => &mut state,
            "Result" => &mut result,
            _ => return None,
        };
        target.replace(value).is_none().then_some(())?;
    }
    if id? != unit {
        return None;
    }
    match state? {
        "inactive" => Some(ServiceResult::Inactive),
        "active" => Some(ServiceResult::Active),
        "activating" | "deactivating" | "reloading" => Some(ServiceResult::Changed),
        "failed" => match result? {
            "resources" => Some(ServiceResult::Resources),
            "protocol" => Some(ServiceResult::Protocol),
            "timeout" => Some(ServiceResult::Timeout),
            "exit-code" => Some(ServiceResult::ExitCode),
            "signal" => Some(ServiceResult::Signal),
            "core-dump" => Some(ServiceResult::CoreDump),
            "watchdog" => Some(ServiceResult::Watchdog),
            "start-limit-hit" => Some(ServiceResult::StartLimitHit),
            "oom-kill" => Some(ServiceResult::OomKill),
            "exec-condition" => Some(ServiceResult::ExecCondition),
            _ => None,
        },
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
                    ("a.service".into(), ServiceResult::ExitCode),
                    ("b.service".into(), ServiceResult::Active),
                    ("c.service".into(), ServiceResult::Unknown),
                    ("d.service".into(), ServiceResult::Unknown),
                ]
            }
        );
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
                .all(|(_, state)| *state == ServiceResult::Unknown)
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
