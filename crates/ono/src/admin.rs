//! What needs an administrator's password: writing the files that decide for the person.
use std::{
    path::Path,
    process::{Command, Stdio},
};

/// What `sudo` runs. It can have a rule for one program alone.
const SHELL: &str = "/bin/sh";

/// Runs as root, and nothing else does: no file that an agent could replace. Its
/// arguments are a directory, and for each file in it a name and what goes into it.
const WRITE: &str = r#"umask 022 && /bin/mkdir -p "$1" && if [ -L "$1" ] || [ ! -O "$1" ] || [ -n "$(/usr/bin/find "$1" -prune \( -perm -020 -o -perm -002 \))" ]; then echo "$1 is not a directory that only an administrator can write to" >&2; exit 1; fi && directory=$1 && shift && while [ "$#" -gt 1 ]; do new=$(/usr/bin/mktemp "$directory/.new.XXXXXX") && printf '%s\n' "$2" >"$new" && /bin/chmod 644 "$new" && /bin/mv -f "$new" "$directory/$1" || exit 1; shift 2; done"#;

/// The command that writes these files, for `sudo`. All have to be in one directory.
pub fn write(files: &[(&Path, String)]) -> Result<Vec<String>, String> {
    let unusable = "the administrator's files have no usable place";
    let directory = files.first().and_then(|(file, _)| file.parent());
    let mut words: Vec<String> = [SHELL, "-c", WRITE, "ono"].map(str::to_owned).into();
    words.push(directory.and_then(Path::to_str).ok_or(unusable)?.into());
    for (file, text) in files {
        if file.parent() != directory {
            return Err(unusable.into());
        }
        let name = file.file_name().and_then(|name| name.to_str());
        words.push(name.ok_or(unusable)?.into());
        words.push(text.clone());
    }
    Ok(words)
}

/// `-k` asks for the password even if somebody gave it a minute ago.
pub fn sudo(command: &[String]) -> Result<(), String> {
    let status = Command::new("/usr/bin/sudo")
        .arg("-k")
        .args(command)
        .status()
        .map_err(|e| format!("sudo: {e}"))?;
    if status.success() {
        return Ok(());
    }
    Err("no administrator approved it, so nothing was changed".into())
}

/// Where `sudo` asks for nothing, an agent could approve anything. This only asks about what
/// `write` runs. There can be a rule for another program that writes files.
pub fn sudo_asks() -> Result<bool, String> {
    let status = Command::new("/usr/bin/sudo")
        .args(["-k", "-n", SHELL, "-c", ":"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("sudo: {e}"))?;
    Ok(!status.success())
}

/// As a person can paste it.
pub fn quoted(command: &[String]) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
    let words = command.iter().map(|word| {
        if !word.is_empty() && word.chars().all(plain) {
            word.clone()
        } else {
            format!("'{}'", word.replace('\'', r"'\''"))
        }
    });
    words.collect::<Vec<_>>().join(" ")
}
