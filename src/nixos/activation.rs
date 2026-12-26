//! Only the local administrator can build or activate a host-pinned candidate.
//! The user executor never opens the journal, passes a command, or chooses a path.
use super::{boot::Install, current_system, policy::store_name};
use crate::domain::{
    activation::{BootPlan, BootReading, Request, Source, Target},
    evidence::{Facts, system_output},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const PIN: &str = "/var/lib/pikanix-activation/candidate";
// Separate Nix roots keep a later build from replacing an approved output
// or evicting the baseline of a previously completed change.
fn previous(instance: &str) -> Result<String> {
    ensure!(
        instance.len() == 32 && instance.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid activation instance"
    );
    Ok(format!("/var/lib/pikanix-activation/previous-{instance}"))
}
const MAX_CLOSURE: u64 = 32 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    schema: u32,
    version: String,
    owners: Vec<u32>,
    ttl: u64,
}

#[derive(Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Candidate {
    schema: u32,
    derivation: String,
    output: String,
}

#[derive(PartialEq, Eq)]
pub(crate) struct Selection {
    pub baseline: String,
    pub source: Source,
    pub candidate: String,
    pub boot: String,
    pub profile: String,
    pub generation: Option<u64>,
    pub boot_plan: Option<BootPlan>,
    pub ttl: u64,
}

fn installed(path: &Path, expected: &str) -> Result<Vec<u8>> {
    ensure!(
        store_name(path.to_str().context("non-UTF8 Store path")?)? == expected,
        "incorrect activation file"
    );
    let file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.uid() == 0 && meta.is_file() && meta.mode() & 0o222 == 0 && meta.len() <= 65536,
        "expected immutable administrator Store file"
    );
    let mut bytes = Vec::new();
    file.take(65537).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == meta.len(), "activation file changed");
    Ok(bytes)
}

fn policy(bytes: &[u8], owner: u32) -> Result<u64> {
    let p: Policy = object(bytes)?;
    ensure!(
        p.schema == 1
            && p.version == "1"
            && (1..=120).contains(&p.ttl)
            && p.owners.iter().all(|id| *id > 0 && *id < u32::MAX)
            && p.owners.contains(&owner),
        "host policy does not permit this owner"
    );
    Ok(p.ttl)
}

fn object<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    ensure!(
        bytes.trim_ascii_start().starts_with(b"{"),
        "expected activation object"
    );
    serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!("invalid activation object"))
}

fn candidate(bytes: &[u8]) -> Result<Candidate> {
    let c: Candidate = object(bytes)?;
    system_output(&c.output)?;
    ensure!(
        c.schema == 1
            && store_name(&c.derivation)?.strip_suffix(".drv") == Some(store_name(&c.output)?),
        "invalid system candidate"
    );
    Ok(c)
}

pub(crate) fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

pub(crate) fn running() -> Result<String> {
    let system = current_system()?;
    system_output(&system)?;
    ensure!(
        fs::symlink_metadata(&system)?.uid() == 0,
        "untrusted running system"
    );
    Ok(system)
}

pub(crate) fn boot_reading(baseline: &str) -> Result<BootReading> {
    inspect_boot(baseline, None)
}

fn inspect_boot(baseline: &str, install: Option<Install<'_>>) -> Result<BootReading> {
    let before = super::generations::inspect(baseline)?;
    let files = super::boot::inspect(install)?;
    ensure!(
        super::generations::inspect(baseline)? == before,
        "profile or boot files changed during inspection"
    );
    let Facts::Generations {
        booted: Some(booted),
        profile: Some(profile),
        generation: Some(generation),
        ..
    } = before
    else {
        anyhow::bail!("cannot establish the booted system and numbered profile")
    };
    system_output(&booted)?;
    system_output(&profile)?;
    let plan = BootPlan {
        entry: files.entry,
        fingerprint: files.fingerprint,
        booted,
        selected: files
            .selected
            .context("firmware did not report the selected boot entry")?,
    };
    Ok(BootReading {
        profile,
        generation,
        system: files.system,
        plan,
    })
}

fn owner_policy(system: &str, owner: u32, name: &str, live: bool) -> Result<u64> {
    let stored = fs::canonicalize(format!("{system}/etc/pikanix/{name}.json"))
        .with_context(|| format!("missing {name} policy in selected system"))?;
    if live {
        ensure!(
            stored == fs::canonicalize(format!("/etc/pikanix/{name}.json"))?,
            "policy differs from running system"
        );
    }
    policy(&installed(&stored, &format!("pikanix-{name}.json"))?, owner)
}

pub(crate) fn select(owner: u32, restore: Option<&str>, target: Target) -> Result<Selection> {
    read_selection(owner, restore, target, None)
}

// Only the interval after a successful profile registration may have a
// profile different from the boot loader's reviewed default.
fn read_selection(
    owner: u32,
    restore: Option<&str>,
    target: Target,
    previous_loader: Option<&str>,
) -> Result<Selection> {
    let baseline = running()?;
    let ttl = owner_policy(&baseline, owner, "activation", true)?;
    let boot = super::boot_id()?;
    // Both pins reside in the same root-only directory as the host journal.
    let (source, candidate) = if let Some(instance) = restore {
        let target = fs::read_link(previous(instance)?).context("recovery baseline unavailable")?;
        let path = target.to_str().context("invalid recovery path")?;
        system_output(path)?;
        (Source::Restore(instance.to_owned()), path.to_owned())
    } else {
        let path = fs::read_link(PIN).context("administrator must pin a candidate first")?;
        let pin = candidate(&installed(&path, "pikanix-candidate.json")?)?;
        (Source::Build(pin.derivation), pin.output)
    };
    let (profile, generation, boot_plan) = match target {
        Target::Runtime => {
            let Facts::Generations {
                profile: Some(profile),
                generation,
                ..
            } = super::generations::inspect(&baseline)?
            else {
                anyhow::bail!("cannot establish the current system profile")
            };
            (profile, generation, None)
        }
        Target::Boot => {
            ensure!(
                owner_policy(&baseline, owner, "boot", true)? == ttl,
                "inconsistent boot policy"
            );
            let reading = inspect_boot(
                &baseline,
                Some(Install {
                    candidate: &candidate,
                    reserve_rollback: restore.is_none(),
                }),
            )?;
            ensure!(
                reading.system == previous_loader.unwrap_or(&reading.profile),
                "system profile and reviewed loader target differ"
            );
            // A prior test can make the running system the candidate. Check
            // the original boot target independently before promising an undo.
            // It remains the loader default even after profile registration.
            if restore.is_none() {
                for name in ["activation", "boot"] {
                    owner_policy(&reading.system, owner, name, false)
                        .context("original profile lacks recovery authority")?;
                }
                activation_program(&reading.system)
                    .context("original profile lacks a recovery program")?;
            }
            (
                reading.profile,
                Some(reading.generation),
                Some(reading.plan),
            )
        }
    };
    match target {
        Target::Runtime => ensure!(candidate != baseline, "selected system is already running"),
        Target::Boot => {
            // The destination needs the same recovery route after reboot.
            for name in ["activation", "boot"] {
                owner_policy(&candidate, owner, name, false)?;
            }
        }
    }
    Ok(Selection {
        baseline,
        source,
        candidate,
        boot_plan,
        ttl,
        boot,
        profile,
        generation,
    })
}

fn command(path: &str) -> Command {
    let mut cmd = Command::new(path);
    cmd.env_clear()
        .current_dir("/")
        .env("HOME", "/root")
        .env("USER", "root")
        .env("PATH", "/run/current-system/sw/bin:/bin")
        .env("NIX_REMOTE", "daemon")
        .env("NIX_USER_CONF_FILES", "/dev/null")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    super::close_descriptors(&mut cmd);
    cmd
}

fn store(system: &str, args: &[&str]) -> Result<String> {
    let mut job = command(&format!("{system}/sw/bin/nix-store"))
        .args(args)
        .stdout(Stdio::piped())
        .spawn()
        .context("cannot start Nix Store operation")?;
    let mut data = String::new();
    let read = job
        .stdout
        .take()
        .unwrap()
        .take(MAX_CLOSURE + 1)
        .read_to_string(&mut data);
    let exit = job.wait()?;
    read?;
    ensure!(
        exit.success() && data.len() as u64 <= MAX_CLOSURE,
        "Nix Store operation failed or exceeded the result limit"
    );
    Ok(data)
}

pub(crate) struct Changes {
    pub before: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

fn closure(system: &str, path: &str) -> Result<BTreeSet<String>> {
    let result = store(system, &["--query", "--requisites", path])?;
    let mut set = BTreeSet::new();
    for line in result.lines() {
        store_name(line)?;
        ensure!(
            set.len() < 65536 && set.insert(line.to_owned()),
            "invalid Store closure"
        );
    }
    ensure!(set.contains(path), "incomplete Store closure");
    Ok(set)
}

fn link(path: &str, expected: &str) -> Result<()> {
    ensure!(
        fs::read_link(path)?.as_os_str() == expected,
        "unexpected GC root"
    );
    Ok(())
}

fn activation_program(path: &str) -> Result<()> {
    let system = fs::symlink_metadata(path)?;
    let script = fs::symlink_metadata(format!("{path}/bin/switch-to-configuration"))?;
    ensure!(
        system.is_dir()
            && system.uid() == 0
            && script.is_file()
            && script.uid() == 0
            && script.mode() & 0o111 != 0
            && script.mode() & 0o222 == 0,
        "invalid NixOS activation program"
    );
    Ok(())
}

impl Selection {
    fn result(&self) -> Result<String> {
        system_output(&self.candidate)?;
        let name = self
            .candidate
            .strip_prefix("/nix/store/")
            .context("invalid candidate")?;
        Ok(format!("/var/lib/pikanix-activation/result-{name}"))
    }

    fn recipe(&self) -> Result<&str> {
        let Source::Build(drv) = &self.source else {
            anyhow::bail!("cannot rebuild a recovery baseline")
        };
        let result = store(&self.baseline, &["--query", "--outputs", drv])?;
        ensure!(
            result == format!("{}\n", self.candidate),
            "unexpected system derivation outputs"
        );
        Ok(drv)
    }

    fn built(&self) -> Result<()> {
        if matches!(self.source, Source::Build(_)) {
            self.recipe()?;
            link(&self.result()?, &self.candidate).context("build the pinned candidate first")?;
        } else if let Source::Restore(id) = &self.source {
            link(&previous(id)?, &self.candidate)?;
        }
        store(&self.baseline, &["--check-validity", &self.candidate])?;
        activation_program(&self.candidate)
    }

    pub(crate) fn build(&self, owner: u32) -> Result<()> {
        let drv = self.recipe()?;
        // Nix roots keep the reviewed build and the recovery baseline alive.
        // The administrator's durable pin already names the exact derivation.
        ensure!(
            select(owner, None, Target::Runtime)? == *self,
            "host inputs changed before build"
        );
        store(
            &self.baseline,
            &["--realise", drv, "--add-root", &self.result()?],
        )?;
        self.built()?;
        ensure!(
            select(owner, None, Target::Runtime)? == *self,
            "candidate or running system changed during build"
        );
        Ok(())
    }

    fn previous_system(&self) -> &str {
        if self.boot_plan.is_some() {
            &self.profile
        } else {
            &self.baseline
        }
    }

    pub(crate) fn review(&self) -> Result<Changes> {
        self.built()?;
        let before = closure(&self.baseline, self.previous_system())?;
        let after = closure(&self.baseline, &self.candidate)?;
        Ok(Changes {
            before: self.previous_system().to_owned(),
            added: after.difference(&before).cloned().collect(),
            removed: before.difference(&after).cloned().collect(),
        })
    }

    pub(crate) fn retain_baseline(&self, instance: &str) -> Result<()> {
        self.built()?;
        if matches!(self.source, Source::Restore(_)) {
            return Ok(());
        }
        let root = previous(instance)?;
        store(
            &self.baseline,
            &["--check-validity", self.previous_system()],
        )?;
        store(
            &self.baseline,
            &["--realise", self.previous_system(), "--add-root", &root],
        )?;
        link(&root, self.previous_system())
    }

    fn pins(&self, request: &Request) -> Result<()> {
        self.built()?;
        if matches!(self.source, Source::Build(_)) {
            link(&previous(&request.instance)?, self.previous_system())?;
        }
        Ok(())
    }

    pub(crate) fn preflight(&self, request: &Request) -> Result<HostCommand> {
        self.pins(request)?;
        ensure!(
            select(request.uid, request.source.restores(), request.target())? == *self,
            "selection changed at dispatch"
        );
        let mut job = match request.target() {
            Target::Runtime => command(&format!("{}/bin/switch-to-configuration", self.candidate)),
            Target::Boot => command(&format!("{}/sw/bin/nix-env", self.baseline)),
        };
        match request.target() {
            Target::Runtime => job.arg("test"),
            Target::Boot => job.args([
                "--profile",
                "/nix/var/nix/profiles/system",
                "--set",
                &self.candidate,
            ]),
        };
        ensure_window(request)?;
        Ok(HostCommand(job))
    }

    pub(crate) fn registered(&self, request: &Request) -> Result<u64> {
        ensure!(request.target() == Target::Boot, "expected a boot change");
        self.pins(request)?;
        let mut live = read_selection(
            request.uid,
            request.source.restores(),
            Target::Boot,
            Some(&self.profile),
        )?;
        let generation = live.generation.context("missing registered generation")?;
        ensure!(
            live.profile == self.candidate && live.generation != self.generation,
            "system profile registration unverified"
        );
        // Only the profile and generation were meant to change.
        live.profile.clone_from(&self.profile);
        live.generation = self.generation;
        ensure!(
            live == *self,
            "host inputs changed after profile registration"
        );
        ensure_window(request)?;
        Ok(generation)
    }

    pub(crate) fn preflight_loader(
        &self,
        request: &Request,
        generation: u64,
    ) -> Result<HostCommand> {
        let mut job = command(&format!("{}/bin/switch-to-configuration", self.candidate));
        job.arg("boot");
        ensure!(
            self.registered(request)? == generation,
            "profile changed before loader update"
        );
        Ok(HostCommand(job))
    }
}

fn ensure_window(request: &Request) -> Result<()> {
    ensure!(
        (request.issued..request.expires).contains(&now()?),
        "activation expired before dispatch"
    );
    Ok(())
}

pub(crate) struct HostCommand(Command);

impl HostCommand {
    pub(crate) fn run(mut self) -> Result<Option<bool>> {
        let status = self
            .0
            .status()
            .context("cannot confirm host command outcome")?;
        Ok(status.code().map(|code| code == 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_permitted_owners_in_a_known_host_policy() {
        let mut p = json!({"version":"1","schema":1,"ttl":60,"owners":[1000]});
        assert_eq!(policy(p.to_string().as_bytes(), 1000).unwrap(), 60);
        assert!(policy(p.to_string().as_bytes(), 1001).is_err());
        for (key, value) in [
            ("schema", json!(2)),
            ("version", json!("2")),
            ("ttl", json!(0)),
            ("ttl", json!(121)),
            ("owners", json!([0, 1000])),
            ("unknown", json!(false)),
        ] {
            let mut invalid = p.clone();
            invalid[key] = value;
            assert!(policy(invalid.to_string().as_bytes(), 1000).is_err());
        }
        p["owners"] = json!([]);
        assert!(policy(p.to_string().as_bytes(), 0).is_err());
    }

    #[test]
    fn cannot_smuggle_a_user_path_or_command_in_a_system_pin() {
        let output = "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-nixos-system-test";
        let drv = "/nix/store/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-nixos-system-test.drv";
        let pin = json!({"schema":1,"output":output,"derivation":drv});
        candidate(pin.to_string().as_bytes()).unwrap();
        for (key, value) in [
            ("schema", json!(2)),
            ("output", json!(drv)),
            ("output", json!("/tmp/nixos-system-test")),
            ("output", json!(format!("{output}/bin"))),
            ("derivation", json!(format!("{output}-v2.drv"))),
            ("command", json!("switch")),
        ] {
            let mut edited = pin.clone();
            edited[key] = value;
            assert!(candidate(edited.to_string().as_bytes()).is_err());
        }
        assert!(candidate(json!([1, drv, output]).to_string().as_bytes()).is_err());
    }
}
