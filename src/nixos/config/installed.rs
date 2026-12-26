//! The exact system output supplies the path. The publisher cannot name a
//! second system inside its declaration or redirect the reader to a file.
use super::{Boot, Config, Service, object, services, unique};
use crate::domain::evidence::system_output;
use anyhow::{Context, Result, ensure};
use rustix::fs::{Mode, OFlags, open, openat};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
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
    let root = dir.metadata()?;
    ensure!(
        root.uid() == 0 && root.mode() & 0o222 == 0,
        "untrusted system directory"
    );
    let file = File::from(openat(&dir, NAME, flags, Mode::empty())?);
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == 0
            && metadata.mode() & 0o222 == 0
            && metadata.len() <= LIMIT,
        "expected a read-only system declaration up to 32 MiB"
    );
    let mut bytes = vec![];
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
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
