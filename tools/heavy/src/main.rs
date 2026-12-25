use heavy::exit;
use heavy::request::Request;
use heavy::run::{self, Failed, Places, say};
use heavy::status;
use std::env;
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
heavy run [--memory GB] [--cores N] -- command [arguments]
    Waits until the job fits, runs it, and stops it if it uses more than it reserved.
    HEAVY_GB and HEAVY_CPUS say the same as the options.
heavy status [--json]
    What runs and what waits.

Exit codes of its own: 86 internal error, 87 refused, 88 over budget, 89 the machine was low on memory.";

fn print(text: &str) {
    // Whoever read it may be gone.
    let _ = writeln!(std::io::stdout(), "{text}");
}

fn show_status(arguments: Vec<OsString>) -> Result<i32, Failed> {
    let mut arguments = arguments.into_iter();
    let (mut as_json, mut state) = (false, None);
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--json") => as_json = true,
            Some("--state") => state = arguments.next().map(PathBuf::from),
            _ => {
                let why = format!("unknown option {}", argument.display());
                return Err(Failed(exit::REFUSED, why));
            }
        }
    }
    let status = status::read(&Places::new(state)?)?;
    print(&if as_json {
        serde_json::to_string_pretty(&status).map_err(std::io::Error::from)?
    } else {
        status.text()
    });
    Ok(0)
}

fn act() -> Result<i32, Failed> {
    let mut arguments = env::args_os().skip(1);
    let word = arguments.next().unwrap_or_default();
    let rest: Vec<OsString> = arguments.collect();
    match word.to_str() {
        Some("run") => {
            let request = Request::parse(rest).map_err(|why| Failed(exit::REFUSED, why))?;
            run::run(&request)
        }
        Some("status") => show_status(rest),
        // For itself.
        Some("guard") => Ok(run::guard(&rest)),
        Some("help" | "--help" | "-h") => {
            print(HELP);
            Ok(0)
        }
        _ => Err(Failed(exit::REFUSED, HELP.to_owned())),
    }
}

fn main() -> ExitCode {
    let code = act().unwrap_or_else(|Failed(code, why)| {
        say(&why);
        code
    });
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
