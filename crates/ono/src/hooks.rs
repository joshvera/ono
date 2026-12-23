//! `ono hooks install|status|remove`.
use crate::{
    Outcome,
    args::Args,
    config::{self, State},
};
use ono_harnesses::{event::Harness, install::Installer};
use onod::config::{self as names, Config, HarnessConfig};
use std::{fs, path::Path, process::ExitCode};

const USAGE: &str = "\
usage: ono hooks install --harness NAME (--config-dir DIR | --default)
       ono hooks remove --harness NAME
       ono hooks status

NAME is claude, codex, agy or pi. DIR is what the agent will run with: its
CLAUDE_CONFIG_DIR or CODEX_HOME, or a whole HOME for agy and pi. Pass --default
only after stopping Axo so ono can install hooks in the default directory.";

pub fn run(mut args: Args) -> Outcome {
    if args.help(USAGE) {
        return Ok(ExitCode::SUCCESS);
    }
    let action = args.next_word();
    let state = State::from(&mut args)?;
    let mut config = state.load()?;
    match action.as_deref() {
        Some("install") => {
            let harness = required(&mut args)?;
            let use_default = args.flag("--default");
            let given = args.path("--config-dir")?;
            if use_default && given.is_some() {
                return Err("pass either --config-dir or --default, not both".into());
            }
            let config_dir = if use_default {
                Installer::default_config_dir(harness, &config::home()?)
            } else {
                given.ok_or("--config-dir is missing")?
            };
            args.done()?;
            let hooks = installer()?
                .allow_default(use_default)
                .install(harness, &config_dir)
                .map_err(|e| e.to_string())?;
            println!("installed ono's hooks in {}", hooks.display());
            let entry = HarnessConfig { config_dir, hooks };
            config
                .harnesses
                .insert(names::name(harness).to_owned(), entry);
            state.save(&config)?;
        }
        Some("remove") => {
            let harness = required(&mut args)?;
            args.done()?;
            let name = names::name(harness);
            let entry = config
                .harnesses
                .get(name)
                .ok_or_else(|| format!("ono's hooks are not installed for {name}"))?;
            let allow_default =
                entry.config_dir == Installer::default_config_dir(harness, &config::home()?);
            let hooks = installer()?
                .allow_default(allow_default)
                .uninstall(harness, &entry.config_dir)
                .map_err(|e| e.to_string())?;
            println!("removed ono's hooks from {}", hooks.display());
            config.harnesses.remove(name);
            state.save(&config)?;
        }
        Some("status") => {
            args.done()?;
            let mut good = true;
            for (line, ok) in check(&config) {
                println!("{line}");
                good &= ok;
            }
            return Ok(if good {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            });
        }
        _ => return Err(USAGE.into()),
    }
    Ok(ExitCode::SUCCESS)
}

fn required(args: &mut Args) -> Result<Harness, String> {
    names::harness(&args.option("--harness")?.ok_or("--harness is missing")?)
}

/// The hooks run this very program, wherever it is now.
fn installer() -> Result<Installer, String> {
    let ono = std::env::current_exe().map_err(|e| e.to_string())?;
    Installer::new(&ono, &config::home()?).map_err(|e| e.to_string())
}

/// A line for each configured harness, and whether its hooks are in place.
pub fn check(config: &Config) -> Vec<(String, bool)> {
    if config.harnesses.is_empty() {
        return vec![("no hooks are installed".into(), false)];
    }
    config
        .harnesses
        .iter()
        .map(|(name, entry)| {
            let file = entry.hooks.display();
            match find(&entry.hooks, name) {
                Ok(()) => (format!("{name}: hooks are in {file}"), true),
                Err(problem) => (format!("{name}: {problem} in {file}"), false),
            }
        })
        .collect()
}

fn find(file: &Path, name: &str) -> Result<(), String> {
    let text = fs::read_to_string(file).map_err(|e| format!("cannot read the hooks ({e})"))?;
    let ono = std::env::current_exe().map_err(|e| e.to_string())?;
    let ours = match name {
        "pi" => text.starts_with("// Installed by ono."),
        _ => text.contains(&format!(" hook --harness {name} --event ")),
    };
    if !ours {
        return Err("ono's hooks are missing".into());
    }
    if !text.contains(&*ono.to_string_lossy()) {
        return Err("the hooks run another copy of ono".into());
    }
    Ok(())
}
