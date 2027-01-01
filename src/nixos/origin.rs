//! Compare the selected files with the same generation's published outputs.
mod resolve;
use crate::{
    application::execution::{Dispatch, Rule},
    domain::evidence::{Facts, ProgramOrigin},
};
use anyhow::{Result, ensure};
use std::{collections::BTreeSet, path::Path, time::Instant};

pub(super) fn inspect(
    system: &str,
    rule: &Rule,
    deadline: Instant,
    dispatch: &impl Dispatch,
) -> Result<Facts> {
    // Only missing observations become unknown. A failed authorization
    // check must stop the entire operation, including the next file read.
    let (pinned, packages) = dispatch.submit(|| {
        let pinned = resolve::System::pin(Path::new("/"), system);
        let packages = rule
            .declarations_sha256
            .as_deref()
            .and_then(|digest| pinned.as_ref()?.packages(digest, deadline));
        ensure!(
            Instant::now() < deadline,
            "program origin inspection expired"
        );
        Ok((pinned, packages))
    })?;
    let mut programs = Vec::with_capacity(rule.programs.len());
    for name in &rule.programs {
        let output =
            dispatch.submit(|| Ok(pinned.as_ref().and_then(|s| s.output(name, deadline))))?;
        ensure!(
            Instant::now() < deadline,
            "program origin inspection expired"
        );
        programs.push(observation(name, output, packages.as_ref()));
    }
    Ok(Facts::ProgramOrigin { programs })
}

fn observation(
    name: &str,
    output: Option<String>,
    packages: Option<&BTreeSet<String>>,
) -> ProgramOrigin {
    let listed = output
        .as_ref()
        .zip(packages)
        .map(|(p, list)| list.contains(p));
    ProgramOrigin {
        name: name.to_owned(),
        output,
        listed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn membership_requires_the_same_complete_output_and_a_valid_manifest() {
        let path = "/nix/store/11111111111111111111111111111111-example-1";
        let set = BTreeSet::from([path.to_owned()]);
        let check = |p| observation("example", p, Some(&set)).listed;
        assert_eq!(check(Some(path.into())), Some(true));
        assert_eq!(check(Some(path.replace("1111", "2222"))), Some(false));
        assert_eq!(check(None), None);
        let program = observation("example", Some(path.into()), None);
        assert_eq!(program.output.as_deref(), Some(path));
        assert_eq!(program.listed, None);
    }
}
