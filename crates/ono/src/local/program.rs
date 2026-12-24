//! The files of the local worker, and the data that its version of workerd wrote.
use serde::Deserialize;
use std::{
    fs, io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// What `build:local` makes.
const FILES: [&str; 5] = [
    "workerd",
    "config.capnp",
    "worker.js",
    "web.json",
    "version.json",
];

/// The version of the workerd in a directory that `build:local` made.
pub fn version(directory: &Path) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Version {
        workerd: String,
    }
    for name in FILES {
        let file = directory.join(name);
        if !file.is_file() {
            return Err(format!("{} is missing", file.display()));
        }
    }
    let file = directory.join("version.json");
    let wrong = |e: String| format!("{}: {e}", file.display());
    let text = fs::read(&file).map_err(|e| wrong(e.to_string()))?;
    let version: Version = serde_json::from_slice(&text).map_err(|e| wrong(e.to_string()))?;
    Ok(version.workerd)
}

/// Copies, so that deleting the checkout does not break the server. Nothing uses the copy yet.
pub fn stage(from: &Path, local: &Path) -> io::Result<PathBuf> {
    let staged = local.join("program.new");
    remove(&staged)?;
    private(&staged)?;
    for name in FILES {
        fs::copy(from.join(name), staged.join(name))?;
    }
    Ok(staged)
}

/// Puts the staged program in place, with the server stopped. Returns where the data was copied
/// to if another workerd wrote it: the old one may not be able to read it after the new one has.
pub fn swap(staged: &Path, local: &Path) -> Result<Option<PathBuf>, String> {
    let (program, data) = (local.join("program"), local.join("data"));
    let old = version(&program).ok();
    let mut kept = None;
    if data.exists() && old.as_ref() != Some(&version(staged)?) {
        let old = old.as_deref().unwrap_or("unknown");
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let seconds = now.map_err(|e| e.to_string())?.as_secs();
        let copy = local.join(format!("data.{old}.{seconds}"));
        // Never a part of it under the name of a whole one.
        let part = local.join("data.part");
        let make = || {
            remove(&part)?;
            copy_all(&data, &part)?;
            fs::rename(&part, &copy)
        };
        make().map_err(|e| format!("the data could not be copied: {e}"))?;
        kept = Some(copy);
    }
    let replace = || {
        remove(&program)?;
        fs::rename(staged, &program)
    };
    replace().map_err(|e| format!("{}: {e}", program.display()))?;
    Ok(kept)
}

pub fn private(directory: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)
}

fn remove(directory: &Path) -> io::Result<()> {
    match fs::remove_dir_all(directory) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn copy_all(from: &Path, to: &Path) -> io::Result<()> {
    private(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type()?.is_dir() {
            copy_all(&from, &to)?;
        } else {
            fs::copy(from, to)?;
        }
    }
    Ok(())
}
