//! `onod --rex SOCKET [--state DIR]`. `ono daemon install` starts it at login.
use onod::{
    daemon,
    decision::{Decisions, Restarts},
    engine::{Settings, own_placeholder},
    ipc, placeholder,
    worker::link::Approvals,
};
use std::{path::PathBuf, process::ExitCode};

fn settings(home: &std::path::Path) -> Result<Settings, String> {
    let (mut state, mut rex) = (ipc::default_state(home), None);
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .map(PathBuf::from)
                .ok_or_else(|| format!("{} needs a value", arg.display()))
        };
        match arg.to_str() {
            Some("--state") => state = value()?,
            Some("--rex") => rex = Some(value()?),
            _ => return Err(format!("unknown argument {}", arg.display())),
        }
    }
    let rex = rex.ok_or("usage: onod --rex SOCKET [--state DIR]")?;
    let placeholder = own_placeholder().map_err(|e| e.to_string())?;
    Ok(Settings {
        state,
        rex,
        placeholder,
        approvals: Approvals::of_this_machine(),
        decisions: Decisions::of_this_machine(),
        restarts: Restarts::of_this_machine(),
    })
}

fn main() -> ExitCode {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == "placeholder")
    {
        return placeholder::run();
    }
    let Some(home) = std::env::home_dir() else {
        eprintln!("onod: there is no home directory");
        return ExitCode::FAILURE;
    };
    let result = settings(&home).and_then(|s| daemon::run(s, &home).map_err(|e| e.to_string()));
    if let Err(error) = result {
        eprintln!("onod: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
