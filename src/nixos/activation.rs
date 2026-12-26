//! Only the local administrator can build or activate a host-pinned candidate.
//! The user executor never opens the journal, passes a command, or chooses a path.
use super::{current_system, policy::store_name};
use crate::domain::{
    activation::{Request, Source},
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

pub(crate) fn select(owner: u32, restore: Option<&str>) -> Result<Selection> {
    let baseline = running()?;
    let path =
        fs::canonicalize("/etc/pikanix/activation.json").context("host activation disabled")?;
    ensure!(
        path == fs::canonicalize(format!("{baseline}/etc/pikanix/activation.json"))?,
        "activation policy differs from running system"
    );
    let ttl = policy(&installed(&path, "pikanix-activation.json")?, owner)?;
    let boot = super::boot_id()?;
    let Facts::Generations {
        profile: Some(profile),
        generation,
        ..
    } = super::generations::inspect(&baseline)?
    else {
        anyhow::bail!("cannot establish the current system profile")
    };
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
    ensure!(candidate != baseline, "selected system is already running");
    Ok(Selection {
        baseline,
        source,
        candidate,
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
        let system = fs::symlink_metadata(&self.candidate)?;
        let script =
            fs::symlink_metadata(format!("{}/bin/switch-to-configuration", self.candidate))?;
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

    pub(crate) fn build(&self, owner: u32) -> Result<()> {
        let drv = self.recipe()?;
        // Nix roots keep the reviewed build and the recovery baseline alive.
        // The administrator's durable pin already names the exact derivation.
        ensure!(
            select(owner, None)? == *self,
            "host inputs changed before build"
        );
        store(
            &self.baseline,
            &["--realise", drv, "--add-root", &self.result()?],
        )?;
        self.built()?;
        ensure!(
            select(owner, None)? == *self,
            "candidate or running system changed during build"
        );
        Ok(())
    }

    pub(crate) fn review(&self) -> Result<Changes> {
        self.built()?;
        let before = closure(&self.baseline, &self.baseline)?;
        let after = closure(&self.baseline, &self.candidate)?;
        Ok(Changes {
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
        store(&self.baseline, &["--check-validity", &self.baseline])?;
        store(
            &self.baseline,
            &["--realise", &self.baseline, "--add-root", &root],
        )?;
        link(&root, &self.baseline)
    }

    // Until this function returns, no activation process can have started.
    pub(crate) fn preflight(&self, request: &Request) -> Result<RuntimeTest> {
        ensure!(
            select(request.uid, request.source.restores())? == *self,
            "selection changed at dispatch"
        );
        if matches!(self.source, Source::Build(_)) {
            link(&previous(&request.instance)?, &self.baseline)?;
            link(&self.result()?, &self.candidate)?;
        }
        ensure!(
            (request.issued..request.expires).contains(&now()?),
            "activation expired before dispatch"
        );
        Ok(RuntimeTest(command(&format!(
            "{}/bin/switch-to-configuration",
            self.candidate
        ))))
    }
}

pub(crate) struct RuntimeTest(Command);

impl RuntimeTest {
    pub(crate) fn run(mut self) -> Result<Option<bool>> {
        let status = self
            .0
            .arg("test")
            .status()
            .context("cannot confirm activation command outcome")?;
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
