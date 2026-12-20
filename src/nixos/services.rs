//! Query system failures without reading the journal. Only validated unit
//! names and a small set of state and result codes leave the adapter.
use crate::application::execution::Dispatch;
use anyhow::{Context, Result, ensure};
use rustix::fs::{OFlags, fcntl_setfl};
use serde::Deserialize;
use std::{
    io::{self, Read},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const MAX_UNITS: usize = 10;
const MAX_OUTPUT: usize = 65536;

pub(super) fn valid_service(unit: &str) -> bool {
    let Some(name) = unit.strip_suffix(".service") else {
        return false;
    };
    unit.len() <= 255
        && name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.:@-".contains(&c))
        && !name.ends_with('@')
        && name.matches('@').count() <= 1
}

pub(super) fn inspect(system: &str, deadline: Instant, dispatch: &impl Dispatch) -> Result<String> {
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
        // A unit may vanish after listing. Keep other observations if a
        // detail query fails, but always propagate a rejected dispatch.
        let until = deadline.min(Instant::now() + Duration::from_secs(2));
        let child = dispatch.submit(|| spawn(system, &args, until))?;
        Ok(collect(child, until).unwrap_or_default())
    })
}

fn summarize(rows: &str, mut lookup: impl FnMut(&str) -> Result<String>) -> Result<String> {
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
    if rows.is_empty() {
        return Ok("No failed system services".into());
    }
    let mut result = format!("Failed system services at initial check: {}", rows.len());
    let mut shown = 0;
    for row in &rows {
        if shown == MAX_UNITS {
            break;
        }
        if !valid_service(&row.unit) {
            continue;
        }
        let text = lookup(&row.unit)?;
        let state = detail(&row.unit, &text).unwrap_or("unknown");
        result.push_str(&format!(" | {}: {state}", row.unit));
        shown += 1;
    }
    if shown < rows.len() {
        result.push_str(&format!(
            " | {} omitted (limit or unsupported name)",
            rows.len() - shown
        ));
    }
    Ok(result)
}

fn detail<'a>(unit: &str, text: &'a str) -> Option<&'a str> {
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
        "inactive" => Some("now inactive"),
        "active" => Some("now active"),
        "activating" | "deactivating" | "reloading" => Some("state changed"),
        "failed" => match result? {
            code @ ("resources" | "protocol" | "timeout" | "exit-code" | "signal" | "core-dump"
            | "watchdog" | "start-limit-hit" | "oom-kill" | "exec-condition") => Some(code),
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
        assert!(
            summary.contains("a.service") && summary.contains("exit-code"),
            "{summary}"
        );
        assert!(summary.contains("b.service") && summary.contains("active"));
        assert!(!summary.contains("private-line") && !summary.contains("timeout"));
        assert!(
            !summary.contains("-x*") && summary.contains("unknown") && summary.contains("omitted")
        );
        assert!(!summary.chars().any(char::is_control));
    }

    #[test]
    fn list_and_detail_queries_are_bounded_and_invalid_data_never_means_healthy() {
        let count = Cell::new(0);
        let mut lookup = |_: &str| {
            count.set(count.get() + 1);
            Ok(String::new())
        };
        assert!(summarize("[]", &mut lookup).unwrap().contains("No failed"));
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
        assert!(
            summary.contains("7 omitted") && summary.len() <= 4096,
            "{summary}"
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
