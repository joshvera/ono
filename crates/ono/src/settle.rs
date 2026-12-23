//! `ono settle`: a person settles an open that onod cannot.
use crate::{Outcome, args::Args, client::Client, config::State};
use onod::ipc::{Request, Response, StrayTab};
use std::{
    io::{self, BufRead, Write},
    process::ExitCode,
    time::Duration,
};

const USAGE: &str = "\
usage: ono settle SESSION --no-tab

For a session that `ono ls` keeps showing as `unanswered`. Rex never said whether
its tab opened, and onod can no longer find out. This shows every tab that belongs
to no session, twice, two minutes apart: a closed tab can come back for a minute.
If none of them is the agent, the open has failed.

onod cannot check your answer. If you miss the tab, a second agent may be started
beside the first. If it is there, close it for good before you run this.";

/// Longer than Rex hides a closed tab.
const WAIT: Duration = Duration::from_secs(120);

pub fn run(mut args: Args) -> Outcome {
    if args.help(USAGE) {
        return Ok(ExitCode::SUCCESS);
    }
    let state = State::from(&mut args)?;
    let no_tab = args.flag("--no-tab");
    let words = args.rest()?;
    let ([session], true) = (&words[..], no_tab) else {
        return Err(USAGE.into());
    };
    show(&strays(&state, session)?);
    println!("\nLooking again in two minutes, in case one of them was just closed.");
    std::thread::sleep(WAIT);
    let shown = strays(&state, session)?;
    show(&shown);
    print!("\nIs the agent of {session} in none of these tabs? Type yes: ");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    let read = io::stdin().lock().read_line(&mut answer);
    read.map_err(|e| e.to_string())?;
    if answer.trim() != "yes" {
        return Err("nothing was settled".into());
    }
    let session = session.clone();
    match Client::connect(&state)?.ask(&Request::NoTab { session, shown })? {
        Response::Done => {
            println!("settled: the open has failed");
            Ok(ExitCode::SUCCESS)
        }
        other => Err(format!("unexpected answer from onod: {other:?}")),
    }
}

fn strays(state: &State, session: &str) -> Result<Vec<StrayTab>, String> {
    let session = session.to_owned();
    match Client::connect(state)?.ask(&Request::Strays { session })? {
        Response::Strays { tabs } => Ok(tabs),
        other => Err(format!("unexpected answer from onod: {other:?}")),
    }
}

fn show(tabs: &[StrayTab]) {
    if tabs.is_empty() {
        println!("Every tab in Rex belongs to a session.");
        return;
    }
    println!("These tabs belong to no session:");
    for tab in tabs {
        let program = tab.program.as_deref().unwrap_or("(ended)");
        let cwd = tab.cwd.as_deref().unwrap_or("".as_ref());
        println!(
            "  {}  {program}  {}  {:?}",
            tab.tab,
            cwd.display(),
            tab.label
        );
    }
}
