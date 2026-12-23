//! Where onod's state is, and the person's own directories.
use crate::args::Args;
use onod::{config::Config, ipc};
use std::path::PathBuf;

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

    pub fn load(&self) -> Result<Config, String> {
        Config::load(&self.0)
    }

    pub fn save(&self, config: &Config) -> Result<(), String> {
        config.save(&self.0)
    }
}

pub fn home() -> Result<PathBuf, String> {
    std::env::home_dir().ok_or_else(|| "there is no home directory".into())
}

/// The program's file, as this shell would find it.
pub fn find_program(name: &str) -> Option<PathBuf> {
    onod::config::find_program(name, &std::env::var_os("PATH")?)
}
