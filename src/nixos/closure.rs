//! Offline input from `nix path-info --recursive --json`. These exports
//! describe a proposed change, never a locally verified system or a grant.
use crate::domain::evidence::{store_name, system_output};
use anyhow::{Context, Result, ensure};
use serde::{
    Deserialize, Deserializer,
    de::{Error, IgnoredAny, MapAccess, Visitor},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::File,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PATHS: usize = 65536;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    nar_size: u64,
    nar_hash: Option<String>,
    references: Vec<String>,
    // Nix also includes signatures, timestamps and other local metadata.
    #[serde(flatten)]
    _metadata: BTreeMap<String, IgnoredAny>,
}

type Entries = BTreeMap<String, Entry>;

struct Export;
impl<'de> Visitor<'de> for Export {
    type Value = Entries;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a Nix path-info object keyed by Store path")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entries, A::Error> {
        let mut entries = Entries::new();
        while let Some(path) = map.next_key::<String>()? {
            if entries.len() >= MAX_PATHS || store_name(&path).is_err() {
                return Err(A::Error::custom("invalid or oversized closure"));
            }
            let mut entry = map.next_value::<Entry>()?;
            entry.references.sort_unstable();
            if entry.nar_size == 0
                || entry.references.windows(2).any(|w| w[0] == w[1])
                || entries.insert(path, entry).is_some()
            {
                return Err(A::Error::custom("invalid or duplicate entry"));
            }
        }
        Ok(entries)
    }
}

pub(crate) struct Closure {
    pub root: String,
    entries: Entries,
}

pub(super) fn read_export(path: &Path) -> Result<Vec<u8>> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_BYTES,
        "expected a regular export up to 32 MiB"
    );
    let mut bytes = vec![];
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "export too large");
    Ok(bytes)
}

impl Closure {
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = read_export(path)?;
        let mut decoder = serde_json::Deserializer::from_slice(&bytes);
        let entries = (&mut decoder)
            .deserialize_map(Export)
            .map_err(|_| anyhow::anyhow!("invalid Nix path-info object"))?;
        decoder.end().context("trailing data after closure")?;

        // A system may contain specialisations. Select by graph membership,
        // never by lexicographic order or by the first system-like name.
        let mut roots: BTreeSet<_> = entries.keys().collect();
        for (path, entry) in &entries {
            for dep in &entry.references {
                if dep != path {
                    roots.remove(dep);
                }
            }
        }
        ensure!(roots.len() == 1, "expected one system root");
        let root = roots.pop_first().unwrap();
        system_output(root)?;
        let mut pending = vec![root];
        let mut seen = BTreeSet::new();
        while let Some(path) = pending.pop() {
            if seen.insert(path) {
                let entry = entries.get(path).context("missing closure dependency")?;
                pending.extend(&entry.references);
            }
        }
        ensure!(seen.len() == entries.len(), "unreachable paths in export");
        Ok(Self {
            root: root.clone(),
            entries,
        })
    }

    pub fn nar_bytes(&self) -> u128 {
        self.entries
            .values()
            .map(|item| u128::from(item.nar_size))
            .sum()
    }

    pub fn unique_to<'a>(&'a self, other: &Self) -> Result<Vec<(u64, &'a str)>> {
        let mut unique = Vec::new();
        for (path, item) in &self.entries {
            if let Some(shared) = other.entries.get(path) {
                ensure!(
                    item.nar_size == shared.nar_size
                        && item.references == shared.references
                        && item.nar_hash == shared.nar_hash,
                    "inconsistent metadata for a shared Store path"
                );
            } else {
                unique.push((item.nar_size, path.as_str()));
            }
        }
        unique.sort_unstable_by_key(|&(bytes, path)| (std::cmp::Reverse(bytes), path));
        Ok(unique)
    }
}
