//! Data-only interchange for ordinary external clients. No task store,
//! executable discovery, credentials, policy lookup or gateway calls.
use super::plan::{preview_proposal, selection};
use crate::domain::capability::Capability;
use anyhow::{Result, anyhow};
use clap::{Arg, ArgMatches, Command};
use serde::{Deserialize, Serialize};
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

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalRejected {
    InvalidSelection,
    ReadFailed,
    TooLarge,
    InvalidObject,
    UnsupportedProtocol,
    InvalidOperations,
    OutsideSelection,
}

impl std::fmt::Display for ProposalRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("proposal rejected")
    }
}

// Keep the existing CLI diagnostic separate from the fixed public reason.
type Review = Result<Vec<Capability>, (ProposalRejected, anyhow::Error)>;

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
                    Arg::new("json")
                        .long("json")
                        .action(clap::ArgAction::SetTrue)
                        .help("Write a proposal_review result, including on rejection (exit 1)"),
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
                    Capability::Restart
                    | Capability::Trial(_)
                    | Capability::CriticalServices
                    | Capability::ProgramOrigin => false,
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
            let result = review(m, io::stdin().lock());
            if m.get_flag("json") {
                return write_review(&mut out, result);
            }
            let caps = result.map_err(|(_, error)| error)?;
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

fn review(args: &ArgMatches, input: impl Read) -> Review {
    use ProposalRejected::*;
    let only = args
        .get_many::<String>("only")
        .map(|pins| selection(pins, &PUBLIC))
        .transpose()
        .map_err(|error| (InvalidSelection, error))?
        .unwrap_or_else(|| vec![Capability::CurrentSystem]);
    let mut bytes = vec![];
    input
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| (ReadFailed, error.into()))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err((TooLarge, anyhow!("proposal too large")));
    }
    // Serde also accepts a positional array for a struct. Only the named
    // object is part of this protocol. Never echo untrusted parser text.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err((InvalidObject, anyhow!("expected a proposal object")));
    }
    let proposal: Proposal = serde_json::from_slice(&bytes)
        .map_err(|_| (InvalidObject, anyhow!("invalid proposal object")))?;
    if proposal.protocol != PROTOCOL {
        return Err((
            UnsupportedProtocol,
            anyhow!("unsupported proposal protocol"),
        ));
    }
    let caps =
        selection(&proposal.operations, &PUBLIC).map_err(|error| (InvalidOperations, error))?;
    if !caps.iter().all(|cap| only.contains(cap)) {
        return Err((
            OutsideSelection,
            anyhow!(
                "proposal exceeds the --only selection. Diagnostics and the developer probe require explicit --only pins"
            ),
        ));
    }
    Ok(caps)
}

fn write_review(out: &mut impl Write, result: Review) -> Result<()> {
    // Reject the entire proposal. Never serialize input text or a partial selection.
    let (reason, caps) = match &result {
        Ok(caps) => (json!("within_selection"), caps.as_slice()),
        Err((code, _)) => (json!(code), &[][..]),
    };
    let capabilities: Vec<_> = caps
        .iter()
        .map(|cap| json!({"capability": cap.name(), "version": cap.version()}))
        .collect();
    serde_json::to_writer(
        &mut *out,
        &json!({
            "kind": "proposal_review",
            "schema": 1,
            "accepted": result.is_ok(),
            "reason": reason,
            "capabilities": capabilities,
        }),
    )?;
    writeln!(out)?;
    result.map(|_| ()).map_err(|(code, _)| anyhow!(code))
}
