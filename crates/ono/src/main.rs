//! The `ono` command. Everything but `hooks`, `trust`, `link` and `daemon` asks a running onod.
mod adopt;
mod args;
mod client;
mod config;
mod daemon;
mod doctor;
mod hook;
mod hooks;
mod link;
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
  settle   say that an open which Rex never answered has no tab
  hooks    install, check or remove ono's hooks for a harness
  trust    choose the folders that agents may work in without asking
  link     connect this machine to an ono-worker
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
        Some("settle") => settle::run(args),
        Some("hooks") => hooks::run(args),
        Some("trust") => trust::run(args),
        Some("link") => link::run(args),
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
