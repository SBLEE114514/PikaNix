//! Versioned observation records. Serde's remote derives keep the file
//! vocabulary here and check field correspondence at compile time.
use crate::domain::evidence::{
    BootSource, Capacity, CriticalState, Facts, Failure, ProgramOrigin, ServiceResult,
    ServiceState, Snapshot,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum RecordedFacts {
    V1(#[serde(with = "FactsV1")] Facts),
    V2(Details),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub(super) enum Details {
    ProgramOrigin {
        programs: Vec<ProgramOrigin>,
    },
    FailedServices {
        total: usize,
        units: Vec<Unit>,
    },
    Space {
        root: Option<Capacity>,
        store: Option<Capacity>,
        #[serde(with = "optional_bytes")]
        allocated: Option<u128>,
        gc_roots: usize,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Unit {
    unit: String,
    result: ServiceResult,
    n_restarts: Option<u32>,
    exec_main_exit_unix_s: Option<std::num::NonZeroU64>,
}

impl From<Facts> for RecordedFacts {
    fn from(facts: Facts) -> Self {
        match facts {
            Facts::ProgramOrigin { programs } => Self::V2(Details::ProgramOrigin { programs }),
            Facts::FailedServices { total, units } if facts.has_service_metrics() => {
                Self::V2(Details::FailedServices {
                    total,
                    units: units
                        .into_iter()
                        .map(|(unit, f)| Unit {
                            unit,
                            result: f.result,
                            n_restarts: f.n_restarts,
                            exec_main_exit_unix_s: f.exec_main_exit_unix_s,
                        })
                        .collect(),
                })
            }
            Facts::Space {
                root,
                store,
                allocated,
                gc_roots: Some(gc_roots),
            } => Self::V2(Details::Space {
                root,
                store,
                allocated,
                gc_roots,
            }),
            other => Self::V1(other),
        }
    }
}

impl RecordedFacts {
    pub(super) fn decode(self) -> anyhow::Result<Facts> {
        match self {
            Self::V1(facts) => Ok(facts),
            Self::V2(Details::ProgramOrigin { programs }) => Ok(Facts::ProgramOrigin { programs }),
            Self::V2(Details::Space {
                root,
                store,
                allocated,
                gc_roots,
            }) => Ok(Facts::Space {
                root,
                store,
                allocated,
                gc_roots: Some(gc_roots),
            }),
            Self::V2(Details::FailedServices { total, units }) => {
                let facts = Facts::FailedServices {
                    total,
                    units: units
                        .into_iter()
                        .map(|u| {
                            (
                                u.unit,
                                Failure {
                                    result: u.result,
                                    n_restarts: u.n_restarts,
                                    exec_main_exit_unix_s: u.exec_main_exit_unix_s,
                                },
                            )
                        })
                        .collect(),
                };
                anyhow::ensure!(
                    facts.has_service_metrics(),
                    "missing failed service metrics"
                );
                Ok(facts)
            }
        }
    }
}

// Only v1 stores (name, result) pairs.
impl Serialize for Failure {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.has_metrics() {
            return Err(serde::ser::Error::custom(
                "service metrics require facts v2",
            ));
        }
        self.result.serialize(s)
    }
}
impl<'de> Deserialize<'de> for Failure {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        ServiceResult::deserialize(d).map(Into::into)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Facts", deny_unknown_fields, rename_all = "kebab-case")]
enum FactsV1 {
    #[serde(skip)]
    ProgramOrigin {
        programs: Vec<ProgramOrigin>,
    },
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
        units: Vec<(String, Failure)>,
    },
    CriticalServices {
        units: Vec<(String, CriticalState)>,
    },
    Space {
        root: Option<Capacity>,
        store: Option<Capacity>,
        #[serde(with = "optional_bytes")]
        allocated: Option<u128>,
        #[serde(skip)]
        gc_roots: Option<usize>,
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
#[serde(remote = "ProgramOrigin", deny_unknown_fields)]
struct ProgramOriginV2 {
    name: String,
    output: Option<String>,
    listed: Option<bool>,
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
elements!(ProgramOrigin, ProgramOriginV2);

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
        let restored: RecordedFacts = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(restored.decode().unwrap(), facts);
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
            gc_roots: None,
        };
        let record = RecordedFacts::V1(facts.clone());
        let json = serde_json::to_vec(&record).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&json).unwrap(),
            serde_json::to_value(&record).unwrap()
        );
        let saved: RecordedFacts = serde_json::from_slice(&json).unwrap();
        assert_eq!(saved.decode().unwrap(), facts);
    }
}
