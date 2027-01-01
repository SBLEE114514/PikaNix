use crate::{
    application::execution::{Probe, Rule, Trial},
    domain::capability::{Capability, Tool},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, os::unix::fs::OpenOptionsExt};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Policy {
    schema: u32,
    ttl: u64,
    current_system: Readers,
    build_probe: Option<Builders>,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation_readers: Option<Readers>,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_readers: Option<Readers>,
    #[serde(skip_serializing_if = "Option::is_none")]
    critical_services: Option<CriticalServices>,
    #[serde(skip_serializing_if = "Option::is_none")]
    program_origin: Option<ProgramOrigin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    space_readers: Option<Readers>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restart_user_service: Option<Restart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    try_jq: Option<TrialPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    try_ripgrep: Option<TrialPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    try_yq_go: Option<TrialPolicy>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrialPolicy {
    users: Vec<u32>,
    version: String,
    output: String,
    sandbox: String,
    closure: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Readers {
    users: Vec<u32>,
    version: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CriticalServices {
    users: Vec<u32>,
    version: String,
    units: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ProgramOrigin {
    users: Vec<u32>,
    version: String,
    programs: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    declarations_sha256: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Builders {
    users: Vec<u32>,
    version: String,
    derivation: String,
    output: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Restart {
    users: Vec<u32>,
    version: String,
    unit: String,
}

pub(super) use crate::domain::evidence::{store_name, system_path};

pub(super) fn load_policy(system: &str) -> Result<Policy> {
    // This path belongs to the NixOS configuration, never to the requester.
    let path = fs::canonicalize("/etc/pikanix/policy.json").context("NixOS policy unavailable")?;
    ensure!(
        path == fs::canonicalize(format!("{system}/etc/pikanix/policy.json"))?,
        "policy does not match running generation"
    );
    ensure!(
        store_name(path.to_str().context("invalid policy path")?)? == "pikanix-policy.json",
        "policy must be an installed store file"
    );
    let file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.permissions().readonly() && meta.len() <= 65536,
        "invalid policy file"
    );
    let mut bytes = Vec::new();
    file.take(65537).read_to_end(&mut bytes)?;
    parse_policy(&bytes)
}

pub(super) fn parse_policy(bytes: &[u8]) -> Result<Policy> {
    let p: Policy = serde_json::from_slice(bytes)?;
    ensure!(
        p.schema == 1
            && (1..=120).contains(&p.ttl)
            && serde_json::from_slice::<serde_json::Value>(bytes)? == serde_json::to_value(&p)?,
        "unsupported policy"
    );
    ensure!(
        p.current_system.version == Capability::CurrentSystem.version()
            && !p.current_system.users.contains(&0),
        "unsupported reader rule"
    );
    if let Some(b) = &p.build_probe {
        ensure!(
            b.version == Capability::BuildProbe.version()
                && !b.users.contains(&0)
                && store_name(&b.derivation)? == "pikanix-probe-v1.drv"
                && store_name(&b.output)? == "pikanix-probe-v1",
            "invalid probe policy"
        );
    }
    let valid_users =
        |users: &[u32]| !users.is_empty() && users.iter().all(|&uid| uid != 0 && uid != u32::MAX);
    for (cap, readers) in [
        (Capability::Generations, &p.generation_readers),
        (Capability::FailedServices, &p.service_readers),
        (Capability::Space, &p.space_readers),
    ] {
        if let Some(r) = readers {
            ensure!(
                r.version == cap.version() && valid_users(&r.users),
                "invalid diagnostic policy"
            );
        }
    }
    if let Some(r) = &p.critical_services {
        ensure!(
            r.version == Capability::CriticalServices.version()
                && valid_users(&r.users)
                && r.users.windows(2).all(|pair| pair[0] < pair[1])
                && super::critical::valid_units(&r.units),
            "invalid critical service policy"
        );
    }
    if let Some(r) = &p.program_origin {
        ensure!(
            r.version == Capability::ProgramOrigin.version()
                && valid_users(&r.users)
                && r.users.windows(2).all(|pair| pair[0] < pair[1])
                && crate::domain::evidence::valid_programs(r.programs.iter().map(String::as_str))
                && r.declarations_sha256.as_ref().is_none_or(|hash| {
                    hash.len() == 64
                        && hash
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                }),
            "invalid program origin policy"
        );
    }
    for (tool, trial) in [
        (Tool::Jq, &p.try_jq),
        (Tool::Ripgrep, &p.try_ripgrep),
        (Tool::YqGo, &p.try_yq_go),
    ] {
        if let Some(t) = trial {
            ensure!(
                valid_users(&t.users)
                    && t.version == Capability::Trial(tool).version()
                    && tool.valid_output(&t.output)
                    && store_name(&t.sandbox)?.starts_with("bubblewrap-")
                    && store_name(&t.closure)? == "closure-info",
                "invalid trial policy"
            );
        }
    }
    if let Some(r) = &p.restart_user_service {
        ensure!(
            r.version == Capability::Restart.version()
                && valid_users(&r.users)
                && super::services::valid_service(&r.unit)
                && r.unit != "pikanix-executor.service",
            "invalid restart policy"
        );
    }
    Ok(p)
}

impl Policy {
    pub(super) fn rule(&self, capability: Capability, system: &str) -> Result<Rule> {
        let mut probe = None;
        let mut unit = None;
        let mut trial = None;
        let mut critical = Vec::new();
        let mut programs = Vec::new();
        let mut declarations_sha256 = None;
        let users = match capability {
            Capability::CurrentSystem => &self.current_system.users,
            Capability::ProgramOrigin => {
                let r = self
                    .program_origin
                    .as_ref()
                    .context("program origin disabled")?;
                programs = r.programs.clone();
                declarations_sha256 = r.declarations_sha256.clone();
                &r.users
            }
            Capability::Generations => {
                &self
                    .generation_readers
                    .as_ref()
                    .context("generation check disabled")?
                    .users
            }
            Capability::FailedServices => {
                &self
                    .service_readers
                    .as_ref()
                    .context("service check disabled")?
                    .users
            }
            Capability::CriticalServices => {
                let r = self
                    .critical_services
                    .as_ref()
                    .context("critical service check disabled")?;
                critical = r.units.clone();
                &r.users
            }
            Capability::Space => {
                &self
                    .space_readers
                    .as_ref()
                    .context("space check disabled")?
                    .users
            }
            Capability::Restart => {
                let r = self
                    .restart_user_service
                    .as_ref()
                    .context("restart disabled by policy")?;
                unit = Some(r.unit.clone());
                &r.users
            }
            Capability::Trial(tool) => {
                let t = match tool {
                    Tool::Jq => &self.try_jq,
                    Tool::Ripgrep => &self.try_ripgrep,
                    Tool::YqGo => &self.try_yq_go,
                }
                .as_ref()
                .context("trial disabled by policy")?;
                trial = Some(Trial {
                    output: t.output.clone(),
                    sandbox: t.sandbox.clone(),
                    closure: t.closure.clone(),
                });
                &t.users
            }
            Capability::BuildProbe => {
                let b = self
                    .build_probe
                    .as_ref()
                    .context("build disabled by policy")?;
                probe = Some(Probe {
                    system: system.to_owned(),
                    derivation: b.derivation.clone(),
                    output: b.output.clone(),
                });
                &b.users
            }
        };
        Ok(Rule {
            capability,
            version: capability.version().into(),
            users: users.clone(),
            ttl: self.ttl,
            probe,
            trial,
            unit,
            critical,
            programs,
            declarations_sha256,
        })
    }
}
