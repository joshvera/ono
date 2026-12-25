use host_watch::checks::{rex_is_usable, show};
use host_watch::config::{Config, expand};
use host_watch::machine::{Mac, MacPrograms};
use host_watch::ono::Client;
use host_watch::teller::TRY_EVERY;
use host_watch::watch::{CHECK_EVERY, Parts, run};
use std::fs::{DirBuilder, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: host-watch [--config FILE] [--state-dir DIR] [--no-delivery]

Records memory, disk and the largest programs of this Mac, and prompts one orchestrator when a problem begins,
gets worse or ends. It stops nothing.

  --config FILE     default: ~/.config/host-watch/config.json
  --state-dir DIR   default: ~/.local/state/host-watch. It has the record, the state and the heartbeat
  --no-delivery     tells nobody and shows nothing. The record says what it would have told";

struct Options {
    config: PathBuf,
    state_dir: PathBuf,
    is_silent: bool,
}

/// None if the usage was asked for.
fn options(mut given: impl Iterator<Item = String>) -> Result<Option<Options>, String> {
    let mut options = Options {
        config: expand("~/.config/host-watch/config.json"),
        state_dir: expand("~/.local/state/host-watch"),
        is_silent: false,
    };
    while let Some(option) = given.next() {
        let mut path = || {
            given
                .next()
                .map(|path| expand(&path))
                .ok_or_else(|| format!("{option} needs a path"))
        };
        match option.as_str() {
            "--config" => options.config = path()?,
            "--state-dir" => options.state_dir = path()?,
            "--no-delivery" => options.is_silent = true,
            "--help" | "-h" => return Ok(None),
            _ => return Err(format!("{option} is not known\n\n{USAGE}")),
        }
    }
    Ok(Some(options))
}

fn watch(options: Options) -> Result<(), String> {
    let mut config = Config::read(&options.config)?;
    if options.is_silent {
        config.tell.clear();
    }
    let folder = options.state_dir;
    let failed = |error: std::io::Error| format!("{}: {error}", folder.display());
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .map_err(failed)?;
    // Two of them would tell everything twice. The file stays open, and so locked, until the process ends.
    let only = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(folder.join("lock"));
    let only = only.map_err(failed)?;
    only.try_lock()
        .map_err(|_| format!("{}: another host-watch has it", folder.display()))?;

    let ono = Client::new(
        config.endpoint.clone(),
        config.project_id.clone(),
        config.token_file.clone(),
    );
    let (checked, rex) = (ono.clone(), config.rex.clone());
    let parts = Parts {
        machine: Mac::new(),
        programs: MacPrograms::new(),
        ono,
        is_rex_usable: Box::new(move || rex_is_usable(Path::new(&rex))),
        is_ono_usable: Box::new(move || checked.check()),
        show: Box::new(show),
        check_every: CHECK_EVERY,
        try_every: TRY_EVERY,
    };
    run(&config, &folder, parts).map_err(|error| error.to_string())
}

fn main() -> ExitCode {
    // A thread that is gone would be missed by nobody. launchd starts the program again.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        report(panic);
        std::process::abort();
    }));
    let result = match options(std::env::args().skip(1)) {
        Ok(Some(options)) => watch(options),
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(error) => Err(error),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("host-watch: {error}");
            ExitCode::FAILURE
        }
    }
}
