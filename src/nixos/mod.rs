//! NixOS-only adapter. No argument, file name or expression from an RPC is
//! passed to Nix. The probe and the administrator-only activation path have
//! separate pins, policies and execution authorities.
pub(crate) mod activation;
pub(crate) mod boot;
pub(crate) mod closure;
pub(crate) mod config;
mod critical;
pub(crate) mod environment;
mod generations;
pub(crate) use generations::boot_id;
pub(crate) mod inference;
mod origin;
mod policy;
mod repair;
mod services;
mod space;
use crate::{
    application::execution::{Dispatch, Host, Mode, Report, Rule, Trial},
    domain::{
        capability::{Capability, REGISTRY, Tool, probe_baseline},
        evidence::{Facts, store_name},
    },
};
use anyhow::{Context, Result, ensure};
use policy::{load_policy, system_path};
use rustix::fs::{MemfdFlags, OFlags, fcntl_setfl, memfd_create};
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PROBE_RESULT: &[u8] = b"PikaNix build probe v1\n";
pub(crate) struct NixOS;
pub(crate) enum Job {
    CurrentSystem,
    ProgramOrigin,
    Generations,
    FailedServices,
    CriticalServices,
    Space,
    Restart(Mode),
    Trial(Tool, Mode),
    Build(Child),
    InspectOutput,
}

pub(crate) fn current_system() -> Result<String> {
    let path = fs::read_link("/run/current-system")?;
    let path = path.to_str().context("non-UTF8 NixOS store path")?;
    system_path(path)?;
    ensure!(
        fs::symlink_metadata(path)?.is_dir(),
        "missing running system"
    );
    Ok(path.to_owned())
}

/// Advisory snapshot for the local owner. Execution rechecks the live
/// rule, resource, caller and task at the original submission boundaries.
pub(crate) fn permitted_capabilities() -> Result<Vec<Capability>> {
    let peer = rustix::process::geteuid().as_raw();
    let system = current_system()?;
    let policy = load_policy(&system)?;
    let permitted = REGISTRY
        .into_iter()
        .filter(|&cap| {
            policy
                .rule(cap, &system)
                .is_ok_and(|rule| rule.permits(peer, cap))
        })
        .collect();
    ensure!(
        system == current_system()?,
        "running system changed while inspecting policy"
    );
    Ok(permitted)
}

fn collect(mut child: Child, deadline: Instant) -> Result<String> {
    loop {
        if Instant::now() >= deadline {
            // Only the client is killed. The daemon may have committed work.
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("child deadline exceeded; reconcile the existing action");
        }
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "child failed; inspect the existing action"
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let stream = child.stdout.take().context("missing command output")?;
    read_result(stream, deadline)
}

fn read_result(stream: impl Read + std::os::fd::AsFd, deadline: Instant) -> Result<String> {
    fcntl_setfl(&stream, OFlags::NONBLOCK)?;
    // A concurrent fork can briefly keep the writer open after the
    // original child exits. Wait for EOF within the same deadline.
    let mut stream = stream.take(2049);
    let mut bytes = Vec::new();
    loop {
        ensure!(Instant::now() < deadline, "output deadline exceeded");
        match stream.read_to_end(&mut bytes) {
            Ok(_) => break,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e.into()),
        }
    }
    ensure!(bytes.len() <= 2048, "oversized command output");
    Ok(String::from_utf8(bytes)?)
}

fn close_descriptors(command: &mut Command) {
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
    close_descriptors(&mut command);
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

// Only the module supplies the executable, sandbox and closure. Each
// capability version fixes the entire input, argument list and expected reply.
fn sample(tool: Tool) -> (&'static str, &'static [&'static str]) {
    match tool {
        Tool::Jq => (
            "[{\"name\":\"pika\",\"ready\":true},{\"name\":\"demo\",\"ready\":false}]\n",
            &["-r", ".[] | select(.ready) | .name"],
        ),
        Tool::Ripgrep => (
            "waiting: demo\nready: pika\n",
            &[
                "--no-config",
                "--color=never",
                "--line-number",
                "^ready:",
                "-",
            ],
        ),
        Tool::YqGo => (
            "service:\n  port: 8080\n",
            &["eval", "-o=json", ".service.port", "-"],
        ),
    }
}

fn trial_command(tool: Tool, pin: &Trial, paths: &str) -> Result<Command> {
    let (input, args) = sample(tool);
    let mut stdin = File::from(memfd_create("trial", MemfdFlags::CLOEXEC)?);
    stdin.write_all(input.as_bytes())?;
    stdin.rewind()?;
    let mut cmd = Command::new(format!("{}/bin/bwrap", pin.sandbox));
    cmd.current_dir("/")
        .env_clear()
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args([
            "--unshare-all",
            "--new-session",
            "--die-with-parent",
            "--clearenv",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--chdir",
            "/",
        ]);
    ensure!(
        paths.lines().any(|path| path == pin.output),
        "missing trial package"
    );
    for path in paths.lines() {
        store_name(path)?;
        cmd.args(["--ro-bind", path, path]);
    }
    cmd.arg("--")
        .arg(format!("{}/bin/{}", pin.output, tool.binary()))
        .args(args);
    close_descriptors(&mut cmd);
    Ok(cmd)
}

fn trial(
    tool: Tool,
    mode: Mode,
    pin: &Trial,
    deadline: Instant,
    dispatch: &impl Dispatch,
) -> Result<Facts> {
    // A later observation may attest to availability only. Never repeat an
    // interrupted invocation to fabricate its original exit status.
    let sample = if mode == Mode::Run {
        let child = dispatch.submit(|| {
            let mut paths = String::new();
            File::open(format!("{}/store-paths", pin.closure))?
                .take(65537)
                .read_to_string(&mut paths)?;
            ensure!(paths.len() <= 65536, "oversized trial closure");
            let mut command = trial_command(tool, pin, &paths)?;
            ensure!(Instant::now() < deadline, "trial expired");
            Ok(command.spawn()?)
        })?;
        let result = collect(child, deadline)?;
        let line = result
            .strip_suffix('\n')
            .context("incomplete trial output")?;
        ensure!(line == tool.expected_sample(), "unexpected trial output");
        Some(line.to_owned())
    } else {
        None
    };
    Ok(Facts::Trial {
        output: pin.output.clone(),
        sample,
    })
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
            Capability::CriticalServices | Capability::ProgramOrigin => {
                // Do not approve a list from one generation against another.
                let system = current_system()?;
                ensure!(
                    load_policy(&system)?.rule(rule.capability, &system)? == *rule,
                    "configured selection changed"
                );
                if rule.capability == Capability::ProgramOrigin {
                    crate::domain::evidence::system_output(&system)?;
                    return Ok(format!("{system} | programs={}", rule.programs.join(",")));
                }
                Ok(system)
            }
            Capability::Trial(tool) => {
                let pin = rule.trial.as_ref().context("trial disabled")?;
                let exe = format!("{}/bin/{}", pin.output, tool.binary());
                ensure!(
                    tool.valid_output(&pin.output) && fs::metadata(exe)?.is_file(),
                    "missing trial executable"
                );
                Ok(format!("{} | trial={}", current_system()?, pin.output))
            }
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
            (Capability::CriticalServices, _) => Ok(Job::CriticalServices),
            (Capability::ProgramOrigin, _) => Ok(Job::ProgramOrigin),
            (Capability::Space, _) => Ok(Job::Space),
            (Capability::Restart, mode) => Ok(Job::Restart(mode)),
            (Capability::Trial(tool), mode) => Ok(Job::Trial(tool, mode)),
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
        let (receipt, reference) = match job {
            Job::Generations => return generations::inspect(baseline).map(Report::Facts),
            Job::FailedServices => {
                return services::inspect(baseline, deadline, dispatch).map(Report::Facts);
            }
            Job::CriticalServices => {
                return critical::inspect(baseline, &rule.critical, deadline, dispatch)
                    .map(Report::Facts);
            }
            Job::Space => return space::inspect(deadline).map(Report::Facts),
            Job::ProgramOrigin => {
                let (system, _) = crate::domain::evidence::program_selection(baseline)?;
                return origin::inspect(system, rule, deadline, dispatch).map(Report::Facts);
            }
            Job::Trial(tool, mode) => {
                let pin = rule.trial.as_ref().context("trial disabled")?;
                return trial(tool, mode, pin, deadline, dispatch).map(Report::Facts);
            }
            Job::Restart(mode) => {
                let (system, unit) = baseline
                    .split_once(" | unit=")
                    .context("missing user service")?;
                ensure!(Some(unit) == rule.unit.as_deref(), "user service changed");
                return match mode {
                    Mode::Run => repair::restart(system, unit, deadline, dispatch),
                    Mode::Reconcile => repair::status(system, unit, deadline, dispatch),
                }
                .map(Report::Facts);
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
        Ok(Report::Path { receipt, reference })
    }
}

#[cfg(test)]
mod tests;
