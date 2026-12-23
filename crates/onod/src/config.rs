//! `config.json` beside onod's state: the Rex server, and each harness's
//! configuration directory. Only `ono` writes it. onod reads it for the tabs that
//! the worker opens.
use ono_harnesses::event::Harness;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

pub const HARNESSES: [(&str, Harness); 4] = [
    ("claude", Harness::Claude),
    ("codex", Harness::Codex),
    ("agy", Harness::Agy),
    ("pi", Harness::Pi),
];

/// The Rex session for tabs that nobody placed anywhere.
pub const DEFAULT_GROUP: &str = "ono";

pub fn harness(name: &str) -> Result<Harness, String> {
    HARNESSES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, harness)| *harness)
        .ok_or_else(|| format!("unknown harness {name}, expected claude, codex, agy or pi"))
}

pub fn name(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "claude",
        Harness::Codex => "codex",
        Harness::Agy => "agy",
        Harness::Pi => "pi",
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rex: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_default_rex: bool,
    #[serde(default)]
    pub harnesses: BTreeMap<String, HarnessConfig>,
    /// The `PATH` of agents that the worker opens. launchd gives onod a bare one, so
    /// `ono link` keeps that of the person's shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Folders whose agents are not asked whether they trust them, by real path. So are
    /// the linked worktrees of repositories in them, wherever those are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_roots: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessConfig {
    /// What the harness's launch is given: `CLAUDE_CONFIG_DIR`, `CODEX_HOME` or a `HOME`.
    pub config_dir: PathBuf,
    /// The file with ono's hooks in it.
    pub hooks: PathBuf,
}

impl Config {
    pub fn load(state: &Path) -> Result<Self, String> {
        let file = file(state);
        match fs::read(&file) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", file.display()))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }

    pub fn save(&self, state: &Path) -> Result<(), String> {
        let file = file(state);
        let write = || -> io::Result<()> {
            fs::create_dir_all(state)?;
            let temp = state.join(format!("config.json.{}", std::process::id()));
            let mut text = serde_json::to_vec_pretty(self)?;
            text.push(b'\n');
            fs::write(&temp, text)?;
            fs::rename(temp, &file)
        };
        write().map_err(|e| format!("{}: {e}", file.display()))
    }
}

fn file(state: &Path) -> PathBuf {
    state.join("config.json")
}

/// The program's file, as a shell with this `PATH` would find it.
pub fn find_program(name: &str, path: &OsStr) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(name))
        .find(|file| {
            fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_without_trusted_roots_reads_and_writes_as_it_always_has() {
        // As an ono from before `ono trust` wrote it.
        let old = r#"{"harnesses":{"claude":{"config_dir":"/c","hooks":"/c/settings.json"}},"path":"/bin"}"#;
        let mut config: Config = serde_json::from_str(old).unwrap();
        assert_eq!(config.trusted_roots, [] as [PathBuf; 0]);
        // An old onod refuses fields that it does not know.
        assert_eq!(serde_json::to_string(&config).unwrap(), old);

        config.trusted_roots = vec!["/repository".into()];
        let text = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), config);
    }
}
