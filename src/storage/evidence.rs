//! Versioned observation records. Serde's remote derives keep the file
//! vocabulary here and check field correspondence at compile time.
use crate::domain::evidence::{
    BootSource, Capacity, CriticalState, Facts, ServiceResult, ServiceState, Snapshot,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum RecordedFacts {
    V1(#[serde(with = "FactsV1")] Facts),
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Facts", deny_unknown_fields, rename_all = "kebab-case")]
enum FactsV1 {
    Trial {
        output: String,
        sample: Option<String>,
    },
    Generations {
        booted: Option<String>,
        profile: Option<String>,
        generation: Option<u64>,
        candidate: Option<(BootSource, String)>,
    },
    FailedServices {
        total: usize,
        units: Vec<(String, ServiceResult)>,
    },
    CriticalServices {
        units: Vec<(String, CriticalState)>,
    },
    Space {
        root: Option<Capacity>,
        store: Option<Capacity>,
        #[serde(with = "optional_bytes")]
        allocated: Option<u128>,
    },
    Restart {
        unit: String,
        #[serde(with = "SnapshotV1")]
        before: Snapshot,
        #[serde(with = "SnapshotV1")]
        after: Snapshot,
    },
    Observed {
        unit: String,
        #[serde(with = "SnapshotV1")]
        current: Snapshot,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "BootSource", rename_all = "kebab-case")]
enum BootSourceV1 {
    OneShot,
    Default,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "ServiceResult", rename_all = "kebab-case")]
enum ServiceResultV1 {
    Inactive,
    Active,
    Changed,
    Unknown,
    Resources,
    Protocol,
    Timeout,
    ExitCode,
    Signal,
    CoreDump,
    Watchdog,
    StartLimitHit,
    OomKill,
    ExecCondition,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "CriticalState", rename_all = "kebab-case")]
enum CriticalStateV1 {
    Running,
    Exited,
    Inactive,
    Failed,
    Missing,
    Masked,
    Changing,
    Unknown,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "ServiceState", rename_all = "kebab-case")]
enum ServiceStateV1 {
    Running,
    Exited,
    Inactive,
    Failed,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Snapshot", deny_unknown_fields)]
struct SnapshotV1 {
    #[serde(with = "ServiceStateV1")]
    state: ServiceState,
    invocation: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Capacity", deny_unknown_fields)]
struct CapacityV1 {
    #[serde(with = "bytes")]
    total: u128,
    #[serde(with = "bytes")]
    available: u128,
}

// These types appear inside Option or Vec, where serde cannot apply a
// field-level adapter to the individual elements.
macro_rules! elements {
    ($ty:ty,$codec:ident) => {
        impl Serialize for $ty {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                $codec::serialize(self, s)
            }
        }
        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                $codec::deserialize(d)
            }
        }
    };
}
elements!(BootSource, BootSourceV1);
elements!(ServiceResult, ServiceResultV1);
elements!(CriticalState, CriticalStateV1);
elements!(Capacity, CapacityV1);

// Block counts multiplied by block size can exceed JSON's u64 range.
// Keep exact decimal bytes through the store's serde_json::Value check.
mod bytes {
    use super::*;
    pub(super) fn serialize<S: Serializer>(n: &u128, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(n)
    }
    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u128, D::Error> {
        String::deserialize(d)?.parse().map_err(D::Error::custom)
    }
}
mod optional_bytes {
    use super::*;
    pub(super) fn serialize<S: Serializer>(n: &Option<u128>, s: S) -> Result<S::Ok, S::Error> {
        n.map(|n| n.to_string()).serialize(s)
    }
    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u128>, D::Error> {
        Option::<String>::deserialize(d)?
            .map(|n| n.parse().map_err(D::Error::custom))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::evidence::{Capacity, Facts};
    #[test]
    fn critical_observations_round_trip_and_unknown_states_do_not_decode_as_unknown() {
        use CriticalState::*;
        let states = [
            Running, Exited, Inactive, Failed, Missing, Masked, Changing, Unknown,
        ];
        let facts = Facts::CriticalServices {
            units: states
                .into_iter()
                .enumerate()
                .map(|(i, state)| (format!("unit{i}.service"), state))
                .collect(),
        };
        let record = RecordedFacts::V1(facts.clone());
        let mut json = serde_json::to_value(record).unwrap();
        let RecordedFacts::V1(restored) = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(restored, facts);
        let body = &mut json["v1"]["critical-services"];
        assert_eq!(body["units"][7][1], "unknown");
        body["extra"] = true.into();
        assert!(serde_json::from_value::<RecordedFacts>(json.clone()).is_err());
        json["v1"]["critical-services"]
            .as_object_mut()
            .unwrap()
            .remove("extra");
        json["v1"]["critical-services"]["units"][7][1] = "future".into();
        assert!(serde_json::from_value::<RecordedFacts>(json).is_err());
    }

    #[test]
    fn large_filesystem_values_round_trip_through_snapshot_validation() {
        let bytes = u128::from(u64::MAX) * 4096;
        let facts = Facts::Space {
            root: Some(Capacity {
                total: bytes,
                available: bytes - 1,
            }),
            store: None,
            allocated: Some(bytes),
        };
        let record = RecordedFacts::V1(facts.clone());
        let json = serde_json::to_vec(&record).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&json).unwrap(),
            serde_json::to_value(&record).unwrap()
        );
        let RecordedFacts::V1(saved) = serde_json::from_slice(&json).unwrap();
        assert_eq!(saved, facts);
    }
}
