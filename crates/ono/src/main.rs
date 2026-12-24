//! The `ono` command. Everything but `hooks`, `trust`, `link`, `local` and `daemon` asks a running onod.
mod admin;
mod adopt;
mod args;
mod client;
mod config;
mod daemon;
mod doctor;
mod hook;
mod hooks;
mod launchd;
mod link;
mod local;
mod mcp;
mod restart;
mod sessions;
mod settle;
mod trust;

use args::Args;
use std::process::ExitCode;

const USAGE: &str = "\
usage: ono <command>

  open     start an agent in a new tab, or go to an open one
  ls       list the sessions on this machine
  adopt    put an agent that you started yourself under ono
  watch    follow what the sessions report
  restart  restart orchestrators, so that they load new mods and MCP servers
  settle   decide about a prompt that may not have arrived, or an open without an answer
  hooks    install, check or remove ono's hooks for a harness
  trust    choose the folders that agents may work in without asking
  link     connect this machine to an ono-worker
  local    run the worker and ono-web on this machine, and let browsers in
  daemon   install, restart, check or remove onod, or run it here
  doctor   check that everything ono needs is in place
  hook     what the harnesses run; not for people

Run `ono <command> --help` for its options.";

pub type Outcome = Result<ExitCode, String>;

fn main() -> ExitCode {
    let mut args = Args::new(std::env::args_os().skip(1));
    let command = args.next_word();
    let outcome = match command.as_deref() {
        // Before anything that could print or fail: a harness reads the output.
        Some("hook") => return hook::run(args),
        // onod runs this in a tab of its own, see `onod::placeholder`.
        Some("placeholder") => return onod::placeholder::run(),
        Some("open") => sessions::open(args),
        Some("ls") => sessions::list(args),
        Some("adopt") => adopt::run(args),
        Some("watch") => sessions::watch(args),
        Some("restart") => restart::run(args),
        Some("settle") => settle::run(args),
        Some("hooks") => hooks::run(args),
        Some("trust") => trust::run(args),
        Some("link") => link::run(args),
        Some("local") => local::run(args),
        Some("daemon") => daemon::run(args),
        Some("doctor") => doctor::run(args),
        Some("--version" | "-V") => {
            println!("ono {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        Some("--help" | "-h") => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!("unknown command {other}\n\n{USAGE}")),
        None => Err(USAGE.into()),
    };
    outcome.unwrap_or_else(|error| {
        eprintln!("{error}");
        ExitCode::FAILURE
    })
}

/// Tests that start programs take turns. A program inherits whatever socket or lock another
/// thread has just opened, and a port then seems taken for as long as it runs.
#[cfg(test)]
fn alone() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // A test that failed leaves nothing behind that matters to the next one.
    TURN.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
