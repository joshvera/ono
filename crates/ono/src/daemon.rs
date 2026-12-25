//! `ono daemon`: onod as a LaunchAgent, or in the foreground.
use crate::{
    Outcome,
    args::Args,
    client::Client,
    config::{self, State},
    launchd::{self, Service},
};
use onod::{
    daemon,
    decision::{Decisions, Restarts},
    engine::{Settings, own_placeholder},
    ipc::{Request, Response},
    worker::{WorkerStatus, link::Approvals},
};
use std::{path::PathBuf, process::ExitCode};

const USAGE: &str = "\
usage: ono daemon install [--rex SOCKET | --default-rex]   start onod now and at every login
       ono daemon restart                                  no tab notices
       ono daemon status
       ono daemon remove
       ono daemon run [--rex SOCKET | --default-rex]       run it here until it is interrupted

SOCKET is the Unix socket of a Rex server of ono's own, from
`rex server run --listen unix://SOCKET --state-dir DIR`. The default server is
refused unless --default-rex is passed after stopping Axo. It is remembered
after the first time.";

pub fn run(mut args: Args) -> Outcome {
    if args.help(USAGE) {
        return Ok(ExitCode::SUCCESS);
    }
    let action = args.next_word();
    let state = State::from(&mut args)?;
    match action.as_deref() {
        Some("run") => {
            let selection = parse_rex(&mut args)?;
            args.done()?;
            let (rex, allow_default) = resolve_rex(&state, selection)?;
            let settings = Settings {
                state: state.0,
                rex,
                placeholder: own_placeholder().map_err(|e| e.to_string())?,
                approvals: Approvals::of_this_machine(),
                decisions: Decisions::of_this_machine(),
                restarts: Restarts::of_this_machine(),
            };
            daemon::run_with_default_rex(settings, &config::home()?, allow_default)
                .map_err(|e| format!("onod: {e}"))?;
        }
        Some("install") => {
            let selection = parse_rex(&mut args)?;
            args.done()?;
            resolve_rex(&state, selection)?;
            service(&state)?.install()?;
            println!("onod runs now and at every login");
        }
        Some("restart") => {
            args.done()?;
            service(&state)?.restart()?;
        }
        Some("remove") => {
            args.done()?;
            if !service(&state)?.remove()? {
                return Err("launchd does not run onod".into());
            }
        }
        Some("status") => {
            args.done()?;
            match Client::connect(&state)?.ask(&Request::Status)? {
                Response::Status { status } => {
                    println!("onod {} runs as pid {}", status.version, status.pid);
                    println!("{} open sessions", status.sessions);
                    match &status.rex_error {
                        None => println!("connected to Rex at {}", status.rex.display()),
                        Some(e) => println!("no Rex at {}: {e}", status.rex.display()),
                    }
                    println!("{}", describe(&status.worker));
                }
                other => return Err(format!("unexpected answer from onod: {other:?}")),
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(ExitCode::SUCCESS)
}

/// How onod gets on with its worker.
pub fn describe(worker: &WorkerStatus) -> String {
    match worker {
        WorkerStatus::NotLinked => "linked to no worker".into(),
        WorkerStatus::Unusable { reason } => format!("the link is not used: {reason}"),
        WorkerStatus::Offline { worker, reason } => {
            format!("no connection to the worker at {worker}: {reason}")
        }
        WorkerStatus::Connected { worker, host } => {
            format!("connected to the worker at {worker} as {host}")
        }
    }
}

enum RexSelection {
    Remembered,
    Default,
    Custom(String),
}

fn parse_rex(args: &mut Args) -> Result<RexSelection, String> {
    let default_rex = args.flag("--default-rex");
    let given = args.option("--rex")?;
    if default_rex && given.is_some() {
        return Err("pass either --rex or --default-rex, not both".into());
    }
    Ok(if default_rex {
        RexSelection::Default
    } else if let Some(given) = given {
        RexSelection::Custom(given)
    } else {
        RexSelection::Remembered
    })
}

/// `--rex` or `--default-rex`, which is then remembered, or the remembered one.
fn resolve_rex(state: &State, selection: RexSelection) -> Result<(PathBuf, bool), String> {
    let mut config = state.load()?;
    match selection {
        RexSelection::Default => {
            let path = daemon::default_rex(&config::home()?);
            if config.rex.as_ref() != Some(&path) || !config.allow_default_rex {
                config.rex = Some(path);
                config.allow_default_rex = true;
                state.save(&config)?;
            }
        }
        RexSelection::Custom(given) => {
            let path = given.strip_prefix("unix://").unwrap_or(&given);
            let path = crate::args::absolute(path)?;
            daemon::allowed_rex(&path, &config::home()?)?;
            if config.rex.as_ref() != Some(&path) || config.allow_default_rex {
                config.rex = Some(path);
                config.allow_default_rex = false;
                state.save(&config)?;
            }
        }
        RexSelection::Remembered => {}
    }
    let path = config.rex.ok_or_else(|| "--rex is missing".to_owned())?;
    Ok((path, config.allow_default_rex))
}

fn service(state: &State) -> Result<Service, String> {
    Ok(Service {
        label: "dev.ono-sendai.onod".into(),
        arguments: launchd::own(&["daemon", "run"], &state.0)?,
        stdout: None,
        stderr: state.0.join("onod.stderr.log"),
        exit_seconds: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use onod::config::{self as names, HistoryExport};
    use std::fs;

    #[test]
    fn switching_from_default_rex_to_custom_clears_allow_default_rex() {
        let dir = std::env::temp_dir().join(format!("ono-daemon-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let state = State(dir.clone());
        // Both write the file again, and a person's no has to last.
        fs::write(names::file(&dir), r#"{"history":{"mcp":false}}"#).unwrap();
        let no_mcp = HistoryExport {
            viewer: true,
            mcp: false,
        };

        let (default_path, allow) = resolve_rex(&state, RexSelection::Default).unwrap();
        assert!(allow);
        assert_eq!(default_path, daemon::default_rex(&config::home().unwrap()));
        assert!(state.load().unwrap().allow_default_rex);
        assert_eq!(HistoryExport::load(&dir), no_mcp);

        let custom = dir.join("custom-rex.sock");
        let (custom_path, allow) = resolve_rex(
            &state,
            RexSelection::Custom(custom.to_string_lossy().into()),
        )
        .unwrap();
        assert!(!allow);
        assert_eq!(custom_path, custom);
        let saved = state.load().unwrap();
        assert_eq!(saved.rex.as_deref(), Some(custom.as_path()));
        assert!(!saved.allow_default_rex);
        assert_eq!(HistoryExport::load(&dir), no_mcp);

        let _ = fs::remove_dir_all(&dir);
    }
}
