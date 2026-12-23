//! `config.json` beside onod's state: the Rex server, and each harness's
//! configuration directory. Only `ono` reads and writes it.
use crate::args::Args;
use ono_harnesses::event::Harness;
use onod::ipc;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::PathBuf};

pub const HARNESSES: [(&str, Harness); 4] = [
    ("claude", Harness::Claude),
    ("codex", Harness::Codex),
    ("agy", Harness::Agy),
    ("pi", Harness::Pi),
];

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
    #[serde(default)]
    pub harnesses: BTreeMap<String, HarnessConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessConfig {
    /// What the harness's launch is given: `CLAUDE_CONFIG_DIR`, `CODEX_HOME` or a `HOME`.
    pub config_dir: PathBuf,
    /// The file with ono's hooks in it.
    pub hooks: PathBuf,
}

/// The directory that onod and `ono` share.
pub struct State(pub PathBuf);

impl State {
    /// `--state`, or `ONO_STATE`, or the default one.
    pub fn from(args: &mut Args) -> Result<Self, String> {
        if let Some(path) = args.path("--state")? {
            return Ok(Self(path));
        }
        match std::env::var_os("ONO_STATE").filter(|v| !v.is_empty()) {
            Some(path) => crate::args::absolute(path).map(Self),
            None => Ok(Self(ipc::default_state(&home()?))),
        }
    }

    fn file(&self) -> PathBuf {
        self.0.join("config.json")
    }

    pub fn load(&self) -> Result<Config, String> {
        let file = self.file();
        match fs::read(&file) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", file.display()))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }

    pub fn save(&self, config: &Config) -> Result<(), String> {
        let file = self.file();
        let write = || -> io::Result<()> {
            fs::create_dir_all(&self.0)?;
            let temp = self.0.join(format!("config.json.{}", std::process::id()));
            let mut text = serde_json::to_vec_pretty(config)?;
            text.push(b'\n');
            fs::write(&temp, text)?;
            fs::rename(temp, &file)
        };
        write().map_err(|e| format!("{}: {e}", file.display()))
    }
}

pub fn home() -> Result<PathBuf, String> {
    std::env::home_dir().ok_or_else(|| "there is no home directory".into())
}

/// The program's file, as a shell would find it.
pub fn find_program(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(name))
        .find(|file| {
            fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}
