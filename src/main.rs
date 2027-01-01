use std::process::ExitCode;

fn main() -> anyhow::Result<ExitCode> {
    match pikanix::cli::run() {
        // The JSON response already includes the reason. Do not add a diagnostic or backtrace.
        Err(error) if error.is::<pikanix::cli::ProposalRejected>() => Ok(ExitCode::FAILURE),
        result => result.map(|()| ExitCode::SUCCESS),
    }
}
