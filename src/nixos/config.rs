//! Only the explicit, data-only projection from nix/preview.nix is accepted.
//! This input is never passed to Nix, systemd or a privileged operation.
use super::closure::read_export;
use crate::domain::evidence::{store_name, system_path};
use anyhow::{Context, Result, ensure};
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::Path,
};

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    schema: u32,
    pub system: String,
    #[serde(deserialize_with = "unique")]
    pub packages: BTreeSet<String>,
    #[serde(deserialize_with = "services")]
    pub services: BTreeMap<String, Service>,
    pub boot: Boot,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Service {
    pub unit: String,
    #[serde(deserialize_with = "unique")]
    pub wanted_by: BTreeSet<String>,
    #[serde(deserialize_with = "unique")]
    pub required_by: BTreeSet<String>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Boot {
    pub kernel: String,
    // A missing key must not be interpreted as an explicitly disabled initrd.
    #[serde(deserialize_with = "Option::deserialize")]
    pub initrd: Option<String>,
    pub loader: String,
}

fn unique<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeSet<String>, D::Error> {
    let items = Vec::<String>::deserialize(d)?;
    let count = items.len();
    let names: BTreeSet<_> = items.into_iter().collect();
    if count > 65536 || count != names.len() {
        return Err(D::Error::custom("invalid list"));
    }
    Ok(names)
}

fn services<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, Service>, D::Error> {
    struct Units;
    impl<'de> Visitor<'de> for Units {
        type Value = BTreeMap<String, Service>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("system services")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut entries = BTreeMap::new();
            while let Some((name, unit)) = map.next_entry()? {
                if entries.len() >= 65536 || entries.insert(name, unit).is_some() {
                    return Err(A::Error::custom("invalid service list"));
                }
            }
            Ok(entries)
        }
    }
    d.deserialize_map(Units)
}

// Display only. Template names are valid here, even though they cannot be
// passed to the separate restart operation. Keep systemd escapes literal.
fn unit_name(name: &str) -> bool {
    if name.len() > 255
        || !name
            .rsplit_once('.')
            .is_some_and(|(stem, suffix)| !stem.is_empty() && !suffix.is_empty())
    {
        return false;
    }
    let mut bytes = name.bytes();
    while let Some(c) = bytes.next() {
        if c == b'\\' {
            if bytes.next() != Some(b'x')
                || !(0..2).all(|_| bytes.next().is_some_and(|b| b.is_ascii_hexdigit()))
            {
                return false;
            }
        } else if !(c.is_ascii_alphanumeric() || b"._:@-".contains(&c)) {
            return false;
        }
    }
    true
}

impl Config {
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = read_export(path)?;
        let config: Self = serde_json::from_slice(&bytes)
            .ok()
            .context("invalid configuration export")?;
        ensure!(
            config.schema == 1,
            "unsupported configuration export version"
        );
        system_path(&config.system)?;
        ensure!(
            matches!(
                config.boot.loader.as_str(),
                "systemd-boot" | "grub" | "other"
            ),
            "invalid loader"
        );
        for p in config
            .packages
            .iter()
            .chain([&config.boot.kernel])
            .chain(&config.boot.initrd)
        {
            store_name(p)?;
        }
        for (name, service) in &config.services {
            ensure!(
                name.ends_with(".service")
                    && unit_name(name)
                    && service
                        .wanted_by
                        .iter()
                        .chain(&service.required_by)
                        .all(|s| unit_name(s)),
                "invalid system unit name"
            );
            store_name(&service.unit)?;
        }
        Ok(config)
    }
}
