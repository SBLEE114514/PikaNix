//! The exact system output supplies the path. The publisher cannot name a
//! second system inside its declaration or redirect the reader to a file.
use super::{Boot, Config, Service, object, services, unique};
use crate::domain::evidence::system_output;
use anyhow::{Context, Result, ensure};
use rustix::fs::{
    AtFlags, Mode, OFlags, StatVfsMountFlags, StatxFlags, fstatvfs, open, openat, statx,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
    time::Instant,
};

const LIMIT: u64 = 32 * 1024 * 1024;
const NAME: &str = "pikanix-declarations.json";

pub(crate) struct Installed {
    pub config: Config,
    pub revision: Option<String>,
    pub lock: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    schema: u32,
    #[serde(deserialize_with = "Option::deserialize")]
    configuration_revision: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    lock_sha256: Option<String>,
    #[serde(deserialize_with = "unique")]
    packages: BTreeSet<String>,
    #[serde(deserialize_with = "services")]
    services: BTreeMap<String, Service>,
    #[serde(deserialize_with = "object")]
    boot: Boot,
}

impl Installed {
    pub fn read(path: &Path) -> Result<Self> {
        let system = path.to_str().context("expected a UTF-8 Store path")?;
        system_output(system).context("expected an exact NixOS system output in /nix/store")?;
        let bytes = read_file(path).with_context(|| {
            format!(
                "cannot read declarations from {system}. Check that the output is retained and services.pikanix.declarations.enable was enabled"
            )
        })?;
        Self::parse(system, &bytes)
    }

    pub(crate) fn pinned_packages(
        system: &str,
        dir: &File,
        mount: u64,
        digest: &str,
        deadline: Instant,
    ) -> Result<BTreeSet<String>> {
        let bytes = read_contents(
            dir,
            Some(Pin {
                mount,
                digest,
                deadline,
            }),
        )?;
        Ok(Self::parse(system, &bytes)?.config.packages)
    }

    fn parse(system: &str, bytes: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Record(#[serde(deserialize_with = "object")] Manifest);
        let Record(data) = serde_json::from_slice(bytes)
            .ok()
            .context("invalid system declarations")?;
        ensure!(data.schema == 1, "unsupported system declarations version");
        let hex = |s: &str| {
            s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        ensure!(
            data.configuration_revision
                .as_deref()
                .is_none_or(|s| matches!(s.len(), 40 | 64) && hex(s))
                && data
                    .lock_sha256
                    .as_deref()
                    .is_none_or(|s| s.len() == 64 && hex(s)),
            "invalid declared source identifiers"
        );
        let config = Config {
            schema: 1,
            system: system.into(),
            packages: data.packages,
            services: data.services,
            boot: data.boot,
        }
        .validate()?;
        Ok(Self {
            config,
            revision: data.configuration_revision,
            lock: data.lock_sha256,
        })
    }
}

// Both components below the trusted /nix/store directory are single names.
// Hold the directory open across the read, even during concurrent GC.
fn read_file(path: &Path) -> Result<Vec<u8>> {
    let flags =
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY;
    let dir = File::from(open(path, flags | OFlags::DIRECTORY, Mode::empty())?);
    read_contents(&dir, None)
}

// PrivateUsers maps only the executor's UID. Other owners have the same
// overflow UID, so only an exact policy digest can attest the content here.
fn origin_owner(owner: u32, uid: u32, mapping: &str, read_only: bool) -> bool {
    if owner == 0 {
        return mapping.lines().any(|line| {
            let mut row = line.split_ascii_whitespace();
            row.next() == Some("0")
                && row.next() == Some("0")
                && row
                    .next()
                    .and_then(|n| n.parse::<u32>().ok())
                    .is_some_and(|n| n > 0)
        });
    }
    let id = uid.to_string();
    read_only
        && uid != 0
        && uid != owner
        && mapping
            .split_ascii_whitespace()
            .eq([id.as_str(), id.as_str(), "1"])
}

struct Pin<'a> {
    mount: u64,
    digest: &'a str,
    deadline: Instant,
}

impl Pin<'_> {
    fn read(&self, mut stream: impl Read) -> Result<Vec<u8>> {
        let mut hash = Sha256::new();
        let mut bytes = Vec::new();
        let mut buf = [0u8; 32768];
        loop {
            ensure!(
                Instant::now() < self.deadline,
                "program origin inspection expired"
            );
            let n = stream.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            bytes.extend_from_slice(&buf[..n]);
        }
        ensure!(
            format!("{:x}", hash.finalize()) == self.digest,
            "declarations differ from installed policy"
        );
        Ok(bytes)
    }
}

fn read_contents(dir: &File, pin: Option<Pin<'_>>) -> Result<Vec<u8>> {
    let root = dir.metadata()?;
    let trusted = if pin.is_some() {
        origin_owner(
            root.uid(),
            rustix::process::geteuid().as_raw(),
            &std::fs::read_to_string("/proc/self/uid_map")?,
            fstatvfs(dir)?.f_flag.contains(StatVfsMountFlags::RDONLY),
        )
    } else {
        root.uid() == 0
    };
    ensure!(
        trusted && root.mode() & 0o222 == 0,
        "untrusted system directory"
    );
    let flags =
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY;
    let file = File::from(openat(dir, NAME, flags, Mode::empty())?);
    if let Some(pin) = &pin {
        let id = statx(&file, c"", AtFlags::EMPTY_PATH, StatxFlags::MNT_ID)?;
        ensure!(
            id.stx_mask & StatxFlags::MNT_ID.bits() != 0 && id.stx_mnt_id == pin.mount,
            "declarations are on a different mount"
        );
    }
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == root.uid()
            && metadata.mode() & 0o222 == 0
            && metadata.len() <= LIMIT,
        "expected a read-only system declaration up to 32 MiB"
    );
    let mut file = file.take(LIMIT + 1);
    let bytes = if let Some(pin) = pin {
        pin.read(file)?
    } else {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        bytes
    };
    ensure!(
        bytes.len() as u64 == metadata.len(),
        "system declaration changed"
    );
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const SYSTEM: &str = "/nix/store/11111111111111111111111111111111-nixos-system-host";
    const UNIT: &str = "/nix/store/22222222222222222222222222222222-unit-api";

    fn manifest() -> Value {
        json!({
            "schema":1, "configurationRevision":"a".repeat(40), "lockSha256":"1".repeat(64),
            "packages":[], "services":{"api.service":{"unit":UNIT, "wantedBy":[], "requiredBy":[]}},
            "boot":{"loader":"other", "kernel":UNIT, "initrd":null}
        })
    }

    #[test]
    fn origin_checks_the_whole_declaration_and_stops_before_an_expired_read() {
        let mut bytes = vec![b'a'; 70_000];
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let mut pin = Pin {
            mount: 1,
            digest: &hash,
            deadline: Instant::now() + std::time::Duration::from_secs(10),
        };
        assert_eq!(pin.read(&bytes[..]).unwrap(), bytes);
        bytes[65_536] = b'b';
        assert!(pin.read(&bytes[..]).is_err());
        pin.deadline = Instant::now();
        let mut reader = std::io::Cursor::new(bytes);
        assert!(pin.read(&mut reader).is_err());
        assert_eq!(reader.position(), 0);
    }

    #[test]
    fn origin_requires_root_or_an_unmapped_owner_on_a_read_only_private_mount() {
        let private = "      1000       1000          1\n";
        assert!(origin_owner(65534, 1000, private, true));
        assert!(!origin_owner(65534, 1000, private, false));
        assert!(!origin_owner(1000, 1000, private, true));
        assert!(!origin_owner(0, 1000, private, true));
        for mapping in ["0 0 4294967295", "0 0 1\n1000 1000 1", "1000 1000 1\n0 0 1"] {
            assert!(origin_owner(0, 1000, mapping, true));
            assert!(!origin_owner(65534, 1000, mapping, true));
            assert!(!origin_owner(1000, 1000, mapping, true));
        }
        for mapping in [
            "",
            "0 1000 1",
            "1000 0 1",
            "1000 1000 2",
            "1000 1000 1\n2000 2000 1",
        ] {
            assert!(!origin_owner(65534, 1000, mapping, true));
        }
    }

    #[test]
    fn system_path_comes_from_the_output_and_source_can_be_unknown() {
        let mut raw = manifest();
        for (revision, lock) in [
            (Some("a".repeat(40)), Some("1".repeat(64))),
            (Some("c".repeat(64)), None),
            (None, Some("0".repeat(64))),
            (None, None),
        ] {
            raw["configurationRevision"] = json!(revision);
            raw["lockSha256"] = json!(lock);
            let parsed = Installed::parse(SYSTEM, raw.to_string().as_bytes()).unwrap();
            assert_eq!(parsed.config.system, SYSTEM);
            assert_eq!(parsed.revision, revision);
            assert_eq!(parsed.lock, lock);
        }
    }

    #[test]
    fn malformed_store_declarations_cannot_claim_a_system_or_source() {
        for (name, value) in [
            ("schema", json!(2)),
            ("system", json!(SYSTEM)),
            ("configurationRevision", json!("dev")),
            ("configurationRevision", json!("a".repeat(39))),
            ("configurationRevision", json!("A".repeat(40))),
            ("lockSha256", json!("a".repeat(63))),
            ("lockSha256", json!("g".repeat(64))),
            ("packages", json!([UNIT, UNIT])),
            ("boot", json!([UNIT, null, "other"])),
            (
                "services",
                json!({"not-a-unit":{"unit":UNIT, "wantedBy":[], "requiredBy":[]}}),
            ),
        ] {
            let mut raw = manifest();
            raw[name] = value;
            assert!(
                Installed::parse(SYSTEM, raw.to_string().as_bytes()).is_err(),
                "{name}"
            );
        }
        for key in ["configurationRevision", "lockSha256"] {
            let mut raw = manifest();
            raw.as_object_mut().unwrap().remove(key);
            assert!(Installed::parse(SYSTEM, raw.to_string().as_bytes()).is_err());
        }
        let raw = manifest()
            .to_string()
            .replace("\"schema\":1", "\"schema\":1,\"schema\":1");
        assert!(Installed::parse(SYSTEM, raw.as_bytes()).is_err());
        assert!(Installed::parse(SYSTEM, b"[1,null,null,[],{},{}]").is_err());
    }
}
