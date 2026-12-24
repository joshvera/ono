//! `ono adopt`: puts an agent that a person started under ono.
use crate::{Outcome, args::Args, client::Client, config::State};
use onod::ipc::{Request, Response};
use std::process::ExitCode;

const USAGE: &str = "\
usage: ono adopt [SESSION] [--name NAME] [--emoji EMOJI]

Puts an agent that you started in a tab under ono, as it is. The tab stays open
and nothing is typed into it. `ono ls` shows such an agent as `by hand`. Without
SESSION it is the agent in whose tab this runs.

  --name NAME     what to call the agent and its tab (default: as the tab is called)
  --emoji EMOJI   the same for its emoji

It belongs to no project then. File it into one from ono-web, or with the tools
projects_move and projects_orchestrate.";

pub fn run(mut args: Args) -> Outcome {
    if args.help(USAGE) {
        return Ok(ExitCode::SUCCESS);
    }
    let state = State::from(&mut args)?;
    let name = args.option("--name")?;
    let emoji = args.option("--emoji")?;
    let mut words = args.rest()?.into_iter();
    let session = words.next();
    if let Some(word) = words.next() {
        return Err(format!("unexpected argument {word}"));
    }
    let mut client = Client::connect(&state)?;
    // A hidden tab is adopted once it is back.
    client.wait_forever()?;
    let request = Request::Adopt {
        session,
        name,
        emoji,
    };
    match client.ask(&request)? {
        Response::Adopted { session } => {
            println!("{session}");
            Ok(ExitCode::SUCCESS)
        }
        other => Err(format!("unexpected answer from onod: {other:?}")),
    }
}
