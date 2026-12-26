//! Data-only interchange for ordinary external clients. No task store,
//! executable discovery, credentials, policy lookup or gateway calls.
use super::plan::{preview_proposal, selection};
use crate::domain::capability::Capability;
use anyhow::{Result, ensure};
use clap::{Arg, ArgMatches, Command};
use serde::Deserialize;
use serde_json::json;
use std::io::{self, Read, Write};

const PROTOCOL: u32 = 1;
const MAX_BYTES: u64 = 4096;
// Extending local planning must not automatically extend the public surface.
const PUBLIC: [Capability; 5] = [
    Capability::CurrentSystem,
    Capability::BuildProbe,
    Capability::Generations,
    Capability::FailedServices,
    Capability::Space,
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    protocol: u32,
    operations: Vec<String>,
}

pub(super) fn command() -> Command {
    Command::new("proposal")
        .about("Exchange public capability descriptions and review untrusted suggestions")
        .subcommand_required(true)
        .subcommand(
            Command::new("catalog")
                .about("Print the public JSON catalog without reading local state")
                .arg(
                    Arg::new("include-diagnostics")
                        .long("include-diagnostics")
                        .action(clap::ArgAction::SetTrue)
                        .help("Include the three optional read-only system diagnostics"),
                )
                .arg(
                    Arg::new("include-probe")
                        .long("include-probe")
                        .action(clap::ArgAction::SetTrue)
                        .help("Include the developer build probe for legacy clients"),
                ),
        )
        .subcommand(
            Command::new("review")
                .about(
                    "Read one JSON proposal from stdin (up to 4096 bytes) and preview its effects",
                )
                .arg(
                    Arg::new("only")
                        .long("only")
                        .value_name("CAPABILITY@VERSION")
                        .num_args(1..=PUBLIC.len())
                        .help(
                            "Reject the entire proposal if any operation falls outside this list",
                        ),
                ),
        )
}

pub(super) fn run(args: &ArgMatches) -> Result<()> {
    let mut out = io::stdout().lock();
    match args.subcommand() {
        Some(("catalog", m)) => {
            let capabilities: Vec<_> = PUBLIC
                .into_iter()
                .filter(|cap| match cap {
                    Capability::CurrentSystem => true,
                    Capability::BuildProbe => m.get_flag("include-probe"),
                    Capability::Generations | Capability::FailedServices | Capability::Space => {
                        m.get_flag("include-diagnostics")
                    }
                    Capability::Restart | Capability::Trial(_) | Capability::CriticalServices => {
                        false
                    }
                })
                .map(|cap| {
                    json!({
                        "pin": format!("{}@{}", cap.name(), cap.version()),
                        "resource": cap.resource(),
                        "effect": cap.description(),
                    })
                })
                .collect();
            let catalog = json!({"protocol": PROTOCOL, "capabilities": capabilities});
            serde_json::to_writer_pretty(&mut out, &catalog)?;
            writeln!(out)?;
        }
        Some(("review", m)) => {
            let only = m
                .get_many::<String>("only")
                .map(|pins| selection(pins, &PUBLIC))
                .transpose()?
                .unwrap_or_else(|| vec![Capability::CurrentSystem]);
            let caps = read(io::stdin().lock())?;
            ensure!(
                caps.iter().all(|cap| only.contains(cap)),
                "proposal exceeds the --only selection. Diagnostics and the developer probe require explicit --only pins"
            );
            writeln!(
                out,
                "Untrusted external proposal. No tasks created or permissions granted."
            )?;
            preview_proposal(&mut out, &caps)?;
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn read(input: impl Read) -> Result<Vec<Capability>> {
    let mut bytes = vec![];
    input.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "proposal too large");
    // Serde also accepts a positional array for a struct. Only the named
    // object is part of this protocol. Never echo untrusted parser text.
    ensure!(
        bytes.trim_ascii_start().starts_with(b"{"),
        "expected a proposal object"
    );
    let proposal: Proposal =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid proposal object"))?;
    ensure!(
        proposal.protocol == PROTOCOL,
        "unsupported proposal protocol"
    );
    selection(&proposal.operations, &PUBLIC)
}
