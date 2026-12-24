//! `ono doctor`: is everything there that ono needs?
use crate::{
    Outcome,
    args::Args,
    client::Client,
    config::{self, State},
    daemon::describe,
    hooks, local, mcp,
};
use onod::{
    ipc::{Request, Response},
    worker::WorkerStatus,
};
use std::process::ExitCode;

const USAGE: &str = "usage: ono doctor";

pub fn run(mut args: Args) -> Outcome {
    if args.help(USAGE) {
        return Ok(ExitCode::SUCCESS);
    }
    let state = State::from(&mut args)?;
    args.done()?;
    let config = state.load()?;
    let mut checks = Vec::new();
    match Client::connect(&state).and_then(|mut client| client.ask(&Request::Status)) {
        Ok(Response::Status { status }) => {
            let ours = env!("CARGO_PKG_VERSION");
            checks.push((format!("onod runs as pid {}", status.pid), true));
            if status.version != ours {
                let line = format!(
                    "onod is version {}, but ono is {ours}: run `ono daemon restart`",
                    status.version
                );
                checks.push((line, false));
            }
            // Without a worker ono still runs agents on this machine.
            let linked = matches!(
                status.worker,
                WorkerStatus::NotLinked | WorkerStatus::Connected { .. }
            );
            checks.push((describe(&status.worker), linked));
            let rex = status.rex.display();
            checks.push(match status.rex_error {
                None => (format!("connected to Rex at {rex}"), true),
                Some(error) => (format!("no connection to Rex at {rex}: {error}"), false),
            });
        }
        Ok(other) => checks.push((format!("unexpected answer from onod: {other:?}"), false)),
        Err(_) => checks.push((
            "onod does not run: use `ono daemon install --rex SOCKET`".into(),
            false,
        )),
    }
    checks.extend(local::checks(&state));
    checks.extend(hooks::check(&config));
    checks.extend(mcp::checks(&state, &config)?);
    checks.extend(state.transcript_checks());
    for name in config.harnesses.keys() {
        checks.push(match config::find_program(name) {
            Some(program) => (format!("{name}: runs {}", program.display()), true),
            None => (format!("{name}: is not on the PATH"), false),
        });
    }
    let good = checks.iter().all(|(_, ok)| *ok);
    for (line, ok) in checks {
        println!("{} {line}", if ok { "ok  " } else { "FAIL" });
    }
    Ok(if good {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
