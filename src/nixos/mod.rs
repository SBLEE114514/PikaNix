//! NixOS-only adapter. No argument, file name or expression from an RPC is
//! passed to Nix. The only derivation is pinned by the installed module.
mod generations;
pub(crate) mod inference;
mod policy;
mod repair;
mod services;
mod space;
use crate::{
    application::execution::{Dispatch, Host, Mode, Report, Rule},
    domain::capability::{Capability, probe_baseline},
};
use anyhow::{Context, Result, ensure};
use policy::{load_policy, system_path};
use rustix::fs::{OFlags, fcntl_setfl};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PROBE_RESULT: &[u8] = b"PikaNix build probe v1\n";
pub(crate) struct NixOS;
pub(crate) enum Job {
    CurrentSystem,
    Generations,
    FailedServices,
    Space,
    Restart(Mode),
    Build(Child),
    InspectOutput,
}

fn current_system() -> Result<String> {
    let path = fs::read_link("/run/current-system")?;
    let path = path.to_str().context("non-UTF8 NixOS store path")?;
    system_path(path)?;
    ensure!(
        fs::symlink_metadata(path)?.is_dir(),
        "missing running system"
    );
    Ok(path.to_owned())
}

fn collect(mut child: Child, deadline: Instant) -> Result<String> {
    loop {
        if Instant::now() >= deadline {
            // Only the client is killed. The daemon may have committed work.
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Nix client deadline exceeded; reconcile the existing action");
        }
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "Nix client failed; inspect the existing action"
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let stream = child.stdout.take().context("missing Nix output")?;
    fcntl_setfl(&stream, OFlags::NONBLOCK)?;
    let mut value = String::new();
    stream.take(2049).read_to_string(&mut value)?;
    ensure!(value.len() <= 2048, "oversized Nix reply");
    Ok(value)
}

fn client(system: &str, op: &[&str], path: &str, deadline: Instant) -> Result<Child> {
    ensure!(Instant::now() < deadline, "execution deadline exceeded");
    // Do not resolve /run/current-system again between checking the generation
    // and spawning a client. The selected system is an immutable store path.
    let mut command = Command::new(format!("{system}/sw/bin/nix-store"));
    command
        .args(op)
        .arg(path)
        .current_dir("/")
        .env_clear()
        .env("HOME", "/var/empty")
        .env("NIX_REMOTE", "daemon")
        .env("NIX_USER_CONF_FILES", "/dev/null")
        .env("NIX_CONFIG", "substitute = false\n")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: the forked child runs only the close_range syscall. Marking
    // inherited descriptors CLOEXEC preserves Rust's spawn-error pipe until exec.
    unsafe {
        command.pre_exec(|| {
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) == -1
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(command.spawn()?)
}

fn verify_probe(rule: &Rule, deadline: Instant, dispatch: &impl Dispatch) -> Result<String> {
    let probe = rule.probe.as_ref().context("build disabled")?;
    let query = |op: &[&str], path: &str| {
        let job = dispatch.submit(|| client(&probe.system, op, path, deadline))?;
        collect(job, deadline)
    };
    let outputs = query(&["--query"], &probe.derivation)?;
    ensure!(
        outputs == format!("{}\n", probe.output),
        "derivation output mismatch"
    );
    ensure!(
        query(&["--check-validity"], &probe.output)?.is_empty(),
        "missing store validity"
    );
    ensure!(
        query(&["--query", "--deriver"], &probe.output)? == format!("{}\n", probe.derivation),
        "store deriver mismatch"
    );
    let mut data = vec![];
    let file = dispatch.submit(|| {
        Ok(File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&probe.output)?)
    })?;
    ensure!(file.metadata()?.is_file(), "probe result is not a file");
    file.take(PROBE_RESULT.len() as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(data == PROBE_RESULT, "probe result mismatch");
    Ok(probe.output.clone())
}

impl Host for NixOS {
    type Job = Job;
    fn now(&self) -> Result<u64> {
        Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
    }
    fn rule(&self, capability: Capability) -> Result<Rule> {
        let system = current_system()?;
        load_policy(&system)?.rule(capability, &system)
    }
    fn baseline(&self, rule: &Rule) -> Result<String> {
        match rule.capability {
            Capability::CurrentSystem
            | Capability::Generations
            | Capability::FailedServices
            | Capability::Space => current_system(),
            Capability::Restart => Ok(format!(
                "{} | unit={}",
                current_system()?,
                rule.unit.as_deref().context("missing user service")?
            )),
            Capability::BuildProbe => {
                let probe = rule.probe.as_ref().context("probe disabled")?;
                ensure!(
                    fs::symlink_metadata(&probe.derivation)?.is_file(),
                    "missing pinned derivation"
                );
                Ok(probe_baseline(
                    &probe.system,
                    &probe.derivation,
                    &probe.output,
                ))
            }
        }
    }
    fn start(&self, rule: &Rule, mode: Mode, _: &str, deadline: Instant) -> Result<Job> {
        match (rule.capability, mode) {
            (Capability::Generations, _) => Ok(Job::Generations),
            (Capability::FailedServices, _) => Ok(Job::FailedServices),
            (Capability::Space, _) => Ok(Job::Space),
            (Capability::Restart, mode) => Ok(Job::Restart(mode)),
            (Capability::CurrentSystem, _) => Ok(Job::CurrentSystem),
            (Capability::BuildProbe, Mode::Reconcile) => Ok(Job::InspectOutput),
            (Capability::BuildProbe, Mode::Run) => {
                let probe = rule.probe.as_ref().context("probe disabled")?;
                Ok(Job::Build(client(
                    &probe.system,
                    &["--realise"],
                    &probe.derivation,
                    deadline,
                )?))
            }
        }
    }
    fn finish(
        &self,
        job: Job,
        rule: &Rule,
        baseline: &str,
        deadline: Instant,
        dispatch: &impl Dispatch,
    ) -> Result<Report> {
        let report = |details: String| format!("running={baseline} | {details}");
        let (receipt, reference) = match job {
            Job::Generations => (
                "system links and boot evidence checked",
                report(generations::inspect(baseline)?),
            ),
            Job::FailedServices => (
                "system service state queried",
                report(services::inspect(baseline, deadline, dispatch)?),
            ),
            Job::Space => (
                "filesystem usage checked",
                report(space::inspect(deadline)?),
            ),
            Job::Restart(mode) => {
                let (system, unit) = baseline
                    .split_once(" | unit=")
                    .context("missing user service")?;
                ensure!(Some(unit) == rule.unit.as_deref(), "user service changed");
                match mode {
                    Mode::Run => (
                        "user service restart and new invocation checked",
                        report(repair::restart(system, unit, deadline, dispatch)?),
                    ),
                    Mode::Reconcile => {
                        let state = repair::status(system, unit, deadline, dispatch)?;
                        (
                            "current state only",
                            report(format!(
                                "{state} (current state only, restart outcome unknown)"
                            )),
                        )
                    }
                }
            }
            Job::CurrentSystem => {
                let current = dispatch.submit(current_system)?;
                ensure!(current == baseline, "running system changed");
                ("running system link rechecked", current)
            }
            Job::Build(child) => {
                let output = collect(child, deadline)?;
                let reference = verify_probe(rule, deadline, dispatch)?;
                ensure!(
                    output == format!("{reference}\n"),
                    "realisation output mismatch"
                );
                (
                    "nix-store realisation succeeded and output verified",
                    reference,
                )
            }
            Job::InspectOutput => (
                "existing store result reconciled; original exit status unknown",
                verify_probe(rule, deadline, dispatch)?,
            ),
        };
        Ok(Report {
            receipt: receipt.into(),
            reference,
        })
    }
}

#[cfg(test)]
mod tests;
