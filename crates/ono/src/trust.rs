//! `ono trust add|remove|list`.
use crate::{
    Outcome,
    args::{Args, absolute},
    config::State,
};
use std::{fs, path::PathBuf, process::ExitCode};

const USAGE: &str = "\
usage: ono trust add PATH...
       ono trust remove PATH...
       ono trust list

Agents that ono starts in a trusted folder do not ask whether to trust it. The
same goes for every linked worktree of a repository in one, wherever it is. Trust
a repository, not the folder with all of them: whatever is cloned there later
would be trusted too.

Each folder is marked in the harness's own settings when an agent starts there.
`remove` takes none of those marks back.";

pub fn run(mut args: Args) -> Outcome {
    if args.help(USAGE) {
        return Ok(ExitCode::SUCCESS);
    }
    let action = args.next_word();
    let state = State::from(&mut args)?;
    let mut config = state.load()?;
    let roots = &mut config.trusted_roots;
    match action.as_deref() {
        Some("add") => {
            for root in paths(args)?.iter().map(directory) {
                roots.push(root?);
            }
            roots.sort();
            roots.dedup();
            state.save(&config)?;
        }
        Some("remove") => {
            for path in paths(args)? {
                // A folder that is gone has no real path any more.
                let root = fs::canonicalize(&path).or_else(|_| absolute(&path))?;
                let before = roots.len();
                roots.retain(|known| *known != root);
                if roots.len() == before {
                    return Err(format!("{} is not in `ono trust list`", root.display()));
                }
            }
            state.save(&config)?;
        }
        Some("list") => {
            args.done()?;
            for root in roots {
                println!("{}", root.display());
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(ExitCode::SUCCESS)
}

fn paths(args: Args) -> Result<Vec<String>, String> {
    let paths = args.rest()?;
    if paths.is_empty() {
        return Err(USAGE.into());
    }
    Ok(paths)
}

fn directory(path: &String) -> Result<PathBuf, String> {
    let root = fs::canonicalize(path).map_err(|e| format!("{path}: {e}"))?;
    if !root.is_dir() {
        return Err(format!("{path} is not a directory"));
    }
    Ok(root)
}
