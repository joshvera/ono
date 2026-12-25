//! `ono settle`: a person settles what onod cannot, an open or a prompt.
pub mod prompt;

use crate::{Outcome, args::Args, client::Client, config::State};
use onod::ipc::{Request, Response, StrayTab};
use prompt::ThisMachine;
use std::{
    io::{self, BufRead, Write},
    process::ExitCode,
    time::Duration,
};

const USAGE: &str = "\
usage: ono settle SESSION --read|--retry|--release [--attempt ID] [--no-sudo]
       ono settle SESSION --no-tab

The first is for a prompt that was sent to SESSION when nothing shows whether the
agent got it. Look at its tab, then say what is to happen:

  --read         the agent has it. It is not sent again
  --retry        send it again to the same session
  --release      give up this attempt. The prompt goes back to the mailbox, for whoever
                 is to get it now. That can be the same session, and then it is sent
                 there again. To have it sent to nobody, use --read
  --attempt ID   which one, if there are several
  --no-sudo      print the command that approves it, for another terminal, and exit with 2

It shows the prompt and asks for an administrator's password, since an agent could
run this too. The password approves this one decision about this one attempt.

--no-tab is for a session that `ono ls` keeps showing as `unanswered`. Rex never said whether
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
    let actions: Vec<_> = prompt::ACTIONS
        .into_iter()
        .filter(|action| args.flag(prompt::flag(*action)))
        .collect();
    let attempt = args.option("--attempt")?;
    let no_sudo = args.flag("--no-sudo");
    let words = args.rest()?;
    let [session] = &words[..] else {
        return Err(USAGE.into());
    };
    match (no_tab, &actions[..]) {
        (true, []) if attempt.is_none() && !no_sudo => without_tab(&state, session),
        (false, [action]) => {
            let attempt = attempt.as_deref();
            prompt::settle(&ThisMachine, &state, session, *action, attempt, no_sudo)
        }
        _ => Err(USAGE.into()),
    }
}

fn without_tab(state: &State, session: &str) -> Outcome {
    show(&strays(state, session)?);
    println!("\nLooking again in two minutes, in case one of them was just closed.");
    std::thread::sleep(WAIT);
    let shown = strays(state, session)?;
    show(&shown);
    print!("\nIs the agent of {session} in none of these tabs? Type yes: ");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    let read = io::stdin().lock().read_line(&mut answer);
    read.map_err(|e| e.to_string())?;
    if answer.trim() != "yes" {
        return Err("nothing was settled".into());
    }
    let session = session.to_owned();
    match Client::connect(state)?.ask(&Request::NoTab { session, shown })? {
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
