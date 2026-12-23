//! `ono daemon`: onod as a LaunchAgent, or in the foreground.
use crate::{
    Outcome,
    args::Args,
    client::Client,
    config::{self, State},
};
use onod::{
    daemon,
    engine::{Settings, own_placeholder},
    ipc::{Request, Response},
    worker::{WorkerStatus, link::Approvals},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    thread,
    time::{Duration, Instant},
};

const LABEL: &str = "dev.ono-sendai.onod";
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
            };
            daemon::run_with_default_rex(settings, &config::home()?, allow_default)
                .map_err(|e| format!("onod: {e}"))?;
        }
        Some("install") => {
            let selection = parse_rex(&mut args)?;
            args.done()?;
            resolve_rex(&state, selection)?;
            install(&state)?;
        }
        Some("restart") => {
            args.done()?;
            launchctl(&["kickstart", "-k", &service()?])?;
        }
        Some("remove") => {
            args.done()?;
            launchctl(&["bootout", &service()?])?;
            let plist = plist_path()?;
            fs::remove_file(&plist).map_err(|e| format!("{}: {e}", plist.display()))?;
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

/// Slightly above launchd's default 20 s ExitTimeOut.
const BOOTOUT_WAIT: Duration = Duration::from_secs(25);
const BOOTOUT_POLL: Duration = Duration::from_millis(100);

fn install(state: &State) -> Result<(), String> {
    let ono = std::env::current_exe().map_err(|e| e.to_string())?;
    let path = plist_path()?;
    let write = || {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        fs::write(&path, plist(&ono, &state.0))
    };
    write().map_err(|e: std::io::Error| format!("{}: {e}", path.display()))?;
    // An older one would keep its old arguments. Wait for launchd to finish
    // unloading it before bootstrapping the replacement.
    let service = service()?;
    match launchctl(&["bootout", &service]) {
        Ok(()) => wait_for_unload(&service)?,
        Err(err) => {
            if service_loaded(&service)? {
                return Err(err);
            }
        }
    }
    launchctl(&["bootstrap", &domain()?, &path.to_string_lossy()])?;
    println!("onod runs now and at every login");
    Ok(())
}

fn service_loaded(service: &str) -> Result<bool, String> {
    if !cfg!(target_vendor = "apple") {
        return Err("there is no launchd here; run `ono daemon run` under your own".into());
    }
    let status = Command::new("/bin/launchctl")
        .args(["print", service])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("launchctl: {e}"))?;
    Ok(status.success())
}

fn wait_for_unload(service: &str) -> Result<(), String> {
    let deadline = Instant::now() + BOOTOUT_WAIT;
    while service_loaded(service)? {
        if Instant::now() >= deadline {
            return Err(format!(
                "timed out after {}s waiting for launchd to unload {service}",
                BOOTOUT_WAIT.as_secs()
            ));
        }
        thread::sleep(BOOTOUT_POLL);
    }
    Ok(())
}

fn plist_path() -> Result<PathBuf, String> {
    Ok(config::home()?.join(format!("Library/LaunchAgents/{LABEL}.plist")))
}

fn plist(ono: &Path, state: &Path) -> String {
    let text = |path: &Path| {
        path.to_string_lossy()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let (ono, errors, state) = (text(ono), text(&state.join("onod.stderr.log")), text(state));
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{ono}</string>
    <string>daemon</string>
    <string>run</string>
    <string>--state</string>
    <string>{state}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>ProcessType</key>
  <string>Interactive</string>
  <key>StandardErrorPath</key>
  <string>{errors}</string>
</dict>
</plist>
"#
    )
}

fn domain() -> Result<String, String> {
    let output = Command::new("/usr/bin/id")
        .arg("-u")
        .output()
        .map_err(|e| format!("id: {e}"))?;
    Ok(format!(
        "gui/{}",
        String::from_utf8_lossy(&output.stdout).trim()
    ))
}

fn service() -> Result<String, String> {
    Ok(format!("{}/{LABEL}", domain()?))
}

fn launchctl(args: &[&str]) -> Result<(), String> {
    if !cfg!(target_vendor = "apple") {
        return Err("there is no launchd here; run `ono daemon run` under your own".into());
    }
    let output = Command::new("/bin/launchctl")
        .args(args)
        .output()
        .map_err(|e| format!("launchctl: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(format!("launchctl {}: {}", args.join(" "), error.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg_attr(not(target_vendor = "apple"), ignore = "requires plutil")]
    fn the_plist_is_valid_whatever_the_paths_hold() {
        let text = plist(
            Path::new("/a & b/ono"),
            Path::new("/Application Support/<x>"),
        );
        let file = std::env::temp_dir().join(format!("ono-plist-{}", std::process::id()));
        fs::write(&file, text).unwrap();
        let output = Command::new("/usr/bin/plutil")
            .args(["-extract", "ProgramArguments", "json", "-o", "-"])
            .arg(&file)
            .output()
            .unwrap();
        fs::remove_file(file).unwrap();
        let arguments: Vec<String> = serde_json::from_slice(&output.stdout).unwrap();
        let state = "/Application Support/<x>";
        assert_eq!(arguments, ["/a & b/ono", "daemon", "run", "--state", state]);
    }

    /// launchd throttles any other type. On a busy machine that is enough for onod to miss
    /// the time it has to check a tab between the paste and Enter.
    #[test]
    #[cfg_attr(not(target_vendor = "apple"), ignore = "requires plutil")]
    fn launchd_does_not_throttle_onod() {
        let text = plist(Path::new("/ono"), Path::new("/state"));
        let file = std::env::temp_dir().join(format!("ono-plist-type-{}", std::process::id()));
        fs::write(&file, text).unwrap();
        let output = Command::new("/usr/bin/plutil")
            .args(["-extract", "ProcessType", "raw", "-o", "-"])
            .arg(&file)
            .output()
            .unwrap();
        fs::remove_file(file).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            "Interactive"
        );
    }

    #[test]
    fn switching_from_default_rex_to_custom_clears_allow_default_rex() {
        let dir = std::env::temp_dir().join(format!("ono-daemon-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let state = State(dir.clone());

        let (default_path, allow) = resolve_rex(&state, RexSelection::Default).unwrap();
        assert!(allow);
        assert_eq!(default_path, daemon::default_rex(&config::home().unwrap()));
        assert!(state.load().unwrap().allow_default_rex);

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

        let _ = fs::remove_dir_all(&dir);
    }
}
