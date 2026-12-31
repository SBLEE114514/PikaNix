//! The saved-check summary is a local output contract. Its fields cannot
//! carry arbitrary text, unit names, revisions, paths or raw receipts.
use super::{matches_running, source_name, state_code};
use crate::domain::{
    capability::Capability,
    evidence::{BootSource, Capacity, Facts, system_output},
};
use serde::{Serialize, Serializer};
use std::collections::BTreeMap;

#[derive(Serialize)]
pub(in crate::cli) struct Candidate {
    #[serde(serialize_with = "boot_source")]
    source: BootSource,
    matches_running: bool,
}

fn boot_source<S: Serializer>(source: &BootSource, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(match source {
        BootSource::OneShot => "efi_one_shot",
        BootSource::Default => "loader_default",
    })
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(in crate::cli) enum Finding {
    Unverified,
    LegacyText,
    RunningSystem,
    BootTargets {
        booted_matches_running: Option<bool>,
        profile_matches_running: Option<bool>,
        candidate: Option<Candidate>,
    },
    FailedServices {
        total: usize,
        unlisted: usize,
    },
    CriticalServices {
        counts: BTreeMap<&'static str, usize>,
    },
    Space {
        root_below_ten_percent: Option<bool>,
        store_below_ten_percent: Option<bool>,
    },
}

impl Finding {
    pub(in crate::cli) fn read(
        cap: Capability,
        observation: Option<(&str, Option<&Facts>)>,
    ) -> Self {
        let Some((running, facts)) = observation else {
            return Self::Unverified;
        };
        let Some(facts) = facts else {
            return if cap == Capability::CurrentSystem && system_output(running).is_ok() {
                Self::RunningSystem
            } else {
                Self::LegacyText
            };
        };
        match facts {
            Facts::Generations {
                booted,
                profile,
                candidate,
                ..
            } => Self::BootTargets {
                booted_matches_running: booted.as_ref().and_then(|p| matches_running(running, p)),
                profile_matches_running: profile.as_ref().and_then(|p| matches_running(running, p)),
                candidate: candidate.as_ref().and_then(|(source, path)| {
                    Some(Candidate {
                        source: *source,
                        matches_running: matches_running(running, path)?,
                    })
                }),
            },
            Facts::FailedServices { total, units } => Self::FailedServices {
                total: *total,
                unlisted: total - units.len(),
            },
            Facts::CriticalServices { units } => {
                let mut counts = BTreeMap::new();
                for (_, state) in units {
                    *counts.entry(state_code(*state)).or_insert(0) += 1;
                }
                Self::CriticalServices { counts }
            }
            Facts::Space { root, store, .. } => Self::Space {
                root_below_ten_percent: root.as_ref().map(Capacity::low),
                store_below_ten_percent: store.as_ref().map(Capacity::low),
            },
            Facts::Observed { .. } | Facts::Restart { .. } | Facts::Trial { .. } => {
                Self::Unverified
            }
        }
    }

    pub(in crate::cli) fn text(&self, cap: Capability) -> String {
        match self {
            Self::Unverified | Self::LegacyText => {
                let label = match cap {
                    Capability::Generations => "Boot targets",
                    Capability::FailedServices => "Failed system services",
                    Capability::Space => "Space available",
                    Capability::CriticalServices => "Critical system services",
                    Capability::CurrentSystem => "Running system path",
                    _ => cap.name(),
                };
                let why = if matches!(self, Self::LegacyText) {
                    " (legacy text only)"
                } else {
                    ""
                };
                format!("{label}: unknown{why}")
            }
            Self::RunningSystem => "Running system path verified.".into(),
            Self::BootTargets {
                booted_matches_running,
                profile_matches_running,
                candidate,
            } => {
                let relation = |value| match value {
                    Some(true) => "matches running",
                    Some(false) => "differs from running",
                    None => "unknown",
                };
                let target = candidate.as_ref().map_or_else(
                    || "candidate unknown".into(),
                    |c| {
                        format!(
                            "{} candidate {}",
                            source_name(&c.source),
                            relation(Some(c.matches_running))
                        )
                    },
                );
                format!(
                    "Booted {}, profile {}, {target}. Next boot unverified.",
                    relation(*booted_matches_running),
                    relation(*profile_matches_running)
                )
            }
            Self::FailedServices { total, unlisted } => {
                let mut summary = format!("Failed system services: {total} at first observation");
                if *unlisted != 0 {
                    summary.push_str(&format!(" ({unlisted} unlisted)"));
                }
                summary
            }
            Self::CriticalServices { counts } => {
                let states = counts
                    .iter()
                    .map(|(s, n)| format!("{n} {s}"))
                    .collect::<Vec<_>>();
                format!(
                    "Critical system services: {}. Application health unverified.",
                    states.join(", ")
                )
            }
            Self::Space {
                root_below_ten_percent,
                store_below_ten_percent,
            } => {
                let available = |low| match low {
                    Some(true) => "below 10%",
                    Some(false) => "at least 10%",
                    None => "unknown",
                };
                format!(
                    "Space available: / {}, /nix/store {}",
                    available(*root_below_ten_percent),
                    available(*store_below_ten_percent)
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::evidence::CriticalState::*;
    use serde_json::{json, to_value};

    const SYSTEM: &str = "/nix/store/11111111111111111111111111111111-nixos-system-one";

    #[test]
    fn compact_reports_keep_all_eight_service_state_codes_and_omit_unit_names() {
        let units = [
            Running, Exited, Inactive, Failed, Missing, Masked, Changing, Unknown,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, state)| (format!("private-{i}.service"), state))
        .collect();
        let facts = Facts::CriticalServices { units };
        let saved = Finding::read(Capability::CriticalServices, Some((SYSTEM, Some(&facts))));
        assert_eq!(
            to_value(saved).unwrap(),
            json!({
                "kind":"critical_services", "counts":{
                    "running":1, "exited":1, "inactive":1, "failed":1, "missing":1,
                    "masked":1, "changing":1, "unknown":1
                }
            })
        );
    }

    #[test]
    fn a_system_path_is_evidence_but_an_arbitrary_old_label_is_not() {
        for (path, kind) in [(SYSTEM, "running_system"), ("old", "legacy_text")] {
            let saved = Finding::read(Capability::CurrentSystem, Some((path, None)));
            assert_eq!(to_value(saved).unwrap(), json!({"kind":kind}));
        }
        let facts = Facts::Generations {
            booted: None,
            profile: None,
            candidate: Some((BootSource::Default, SYSTEM.to_owned())),
            generation: None,
        };
        let saved = Finding::read(Capability::Generations, Some((SYSTEM, Some(&facts))));
        assert_eq!(
            to_value(saved).unwrap()["candidate"],
            json!({"source":"loader_default","matches_running":true})
        );
    }
}
