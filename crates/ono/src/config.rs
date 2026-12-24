//! Where onod's state is, and the person's own directories.
use crate::args::Args;
use onod::{
    config::{self, Config, HistoryExport},
    ipc,
};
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

    /// For `ono doctor`. Off is a choice that only a person makes, so neither is a failure.
    pub fn transcript_checks(&self) -> [(String, bool); 2] {
        let export = HistoryExport::load(&self.0);
        [("viewer", export.viewer), ("mcp", export.mcp)].map(|(reader, is_on)| {
            let word = if is_on { "on" } else { "off" };
            (format!("transcripts for {reader}: {word}"), true)
        })
    }

    /// Who can read transcripts once this machine is linked, and how a person changes it.
    pub fn transcripts(&self) -> String {
        let HistoryExport { viewer, mcp } = HistoryExport::load(&self.0);
        let word = |is_on| if is_on { "on " } else { "off" };
        format!(
            "\
Agents' transcripts on this machine can be read through the worker by:

  viewer: {}  you, in ono-web
  mcp:    {}  every agent with the account's token, wherever it runs

What looks like a secret is taken out, but only by its pattern. To turn a reader
off, set it to false in {}:

  \"history\": {{ \"viewer\": false, \"mcp\": false }}
",
            word(viewer),
            word(mcp),
            config::file(&self.0).display()
        )
    }
}

pub fn home() -> Result<PathBuf, String> {
    std::env::home_dir().ok_or_else(|| "there is no home directory".into())
}

/// The program's file, as this shell would find it.
pub fn find_program(name: &str) -> Option<PathBuf> {
    onod::config::find_program(name, &std::env::var_os("PATH")?)
}
