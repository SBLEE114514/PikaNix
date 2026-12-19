use crate::{
    application::task::{Repository, Tasks},
    domain::task::Request,
};
use anyhow::Result;
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};

pub fn command() -> Command {
    Command::new("task")
        .about("Record and inspect local tasks without executing them")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("create")
                .about("Save a task and print its ID")
                .arg(Arg::new("goal").long("goal").required(true))
                .arg(Arg::new("scope").long("scope").required(true))
                .arg(
                    Arg::new("constraint")
                        .long("constraint")
                        .required(true)
                        .action(ArgAction::Append),
                )
                .arg(Arg::new("acceptance").long("acceptance").required(true)),
        )
        .subcommand(Command::new("list").about("List IDs, states and goals"))
        .subcommand(
            Command::new("show").about("Inspect a task").arg(
                Arg::new("id")
                    .required(true)
                    .value_parser(value_parser!(u64).range(1..)),
            ),
        )
}
pub fn run(args: &ArgMatches, tasks: Tasks<impl Repository>) -> Result<()> {
    match args.subcommand() {
        Some(("create", m)) => {
            let get = |key: &str| m.get_one::<String>(key).unwrap().clone();
            let task = tasks.create(Request {
                goal: get("goal"),
                scope: get("scope"),
                constraints: m
                    .get_many::<String>("constraint")
                    .unwrap()
                    .cloned()
                    .collect(),
                acceptance: get("acceptance"),
            })?;
            println!("{}", task.id);
        }
        Some(("list", _)) => {
            for t in tasks.list()? {
                println!("{}\t{:?}\t{}", t.id, t.status, t.request.goal);
            }
        }
        Some(("show", m)) => {
            let t = tasks.show(*m.get_one::<u64>("id").unwrap())?;
            let r = t.request;
            println!(
                "ID: {}\nOwner: {}\nStatus: {:?}\nGoal: {}\nScope: {}",
                t.id, t.owner, t.status, r.goal, r.scope
            );
            for c in r.constraints {
                println!("Constraint: {c}");
            }
            println!(
                "Acceptance: {}\nParent: {}\nExecutor: {}\nHandoff: {}\nPermissions: none",
                r.acceptance,
                t.parent.map_or_else(|| "none".into(), |id| id.to_string()),
                t.executor.as_deref().unwrap_or("none"),
                t.handoff
            );
        }
        _ => unreachable!(),
    }
    Ok(())
}
