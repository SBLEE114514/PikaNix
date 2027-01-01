//! Offline input from `nix path-info --recursive --json`. These exports
//! describe a proposed change, never a locally verified system or a grant.
use crate::domain::evidence::{store_name, system_output};
use anyhow::{Context, Result, ensure};
use serde::{
    Deserialize, Deserializer,
    de::{Error, IgnoredAny, MapAccess, Visitor},
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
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
    // It is collected but unused; duplicate keys in this map are not
    // detected. Known fields and top-level entry paths are rejected below.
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

    pub(crate) fn reference_chain(&self, target: &str) -> Result<Vec<&str>> {
        ensure!(
            self.entries.contains_key(target),
            "target is not in this export; this does not show whether it is installed or what introduced it"
        );
        // Breadth-first from the root in sorted reference order. The first
        // discovery of a node records its predecessor, so equal-length chains
        // resolve by ascending full path at each layer regardless of JSON order.
        let mut previous: BTreeMap<&str, &str> = BTreeMap::new();
        let mut seen = BTreeSet::from([self.root.as_str()]);
        let mut queue = VecDeque::from([self.root.as_str()]);
        while let Some(path) = queue.pop_front() {
            if path == target {
                let mut chain = vec![path];
                while let Some(&parent) = previous.get(chain.last().unwrap()) {
                    chain.push(parent);
                }
                chain.reverse();
                return Ok(chain);
            }
            for dep in &self.entries[path].references {
                let dep = dep.as_str();
                if seen.insert(dep) {
                    previous.insert(dep, path);
                    queue.push_back(dep);
                }
            }
        }
        anyhow::bail!("target is not reachable from the export root")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(nar_size: u64, mut references: Vec<&str>) -> Entry {
        references.sort_unstable();
        Entry {
            nar_size,
            nar_hash: None,
            references: references.into_iter().map(str::to_owned).collect(),
            _metadata: BTreeMap::new(),
        }
    }

    #[test]
    fn reference_chain_is_shortest_sorted_and_cycle_safe() {
        const ROOT: &str = "/nix/store/11111111111111111111111111111111-nixos-system-root";
        const LEFT: &str = "/nix/store/22222222222222222222222222222222-left";
        const RIGHT: &str = "/nix/store/33333333333333333333333333333333-right";
        const TARGET: &str = "/nix/store/44444444444444444444444444444444-target";
        let closure = Closure {
            root: ROOT.into(),
            entries: [
                (ROOT, entry(100, vec![ROOT, LEFT, RIGHT])),
                (LEFT, entry(20, vec![RIGHT, TARGET])),
                (RIGHT, entry(20, vec![LEFT, TARGET])),
                (TARGET, entry(10, vec![])),
            ]
            .into_iter()
            .map(|(path, entry)| (path.to_owned(), entry))
            .collect(),
        };
        assert_eq!(
            closure.reference_chain(TARGET).unwrap(),
            [ROOT, LEFT, TARGET]
        );
        assert_eq!(closure.reference_chain(ROOT).unwrap(), [ROOT]);
        let error = closure
            .reference_chain("/nix/store/55555555555555555555555555555555-target")
            .unwrap_err();
        assert!(error.to_string().contains("not in this export"));
    }
}
