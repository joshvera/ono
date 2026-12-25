//! `config.json` beside onod's state: the Rex server, and each harness's
//! configuration directory. `ono` writes it, except for `history`, which only a person
//! adds or changes. onod reads it for the tabs that the worker opens and for each
//! transcript that somebody asks for.
use ono_harnesses::{event::Harness, history::HistoryReader};
use serde::{Deserialize, Deserializer, Serialize};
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
    /// Who may read the transcripts of this machine's agents through the worker, if the
    /// person has said so. No command changes it, since an agent can run one. `ono` keeps
    /// it as it is, and adds none: an onod from before the key refuses a file with it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "said"
    )]
    pub history: Option<HistoryExport>,
}

/// Not `null`, which could be meant as a no.
fn said<'de, D: Deserializer<'de>>(value: D) -> Result<Option<HistoryExport>, D::Error> {
    HistoryExport::deserialize(value).map(Some)
}

/// It has no `Default`, so that no error can turn into one that allows something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryExport {
    /// The person, in the viewer.
    #[serde(default = "on")]
    pub viewer: bool,
    /// Every agent of the account: its token does not tell a supervisor from the others.
    #[serde(default = "on")]
    pub mcp: bool,
}

/// For a reader of whom the file says nothing.
fn on() -> bool {
    true
}

impl HistoryExport {
    const UNSAID: Self = Self {
        viewer: true,
        mcp: true,
    };
    const OFF: Self = Self {
        viewer: false,
        mcp: false,
    };

    /// As the file says now. One that cannot be read allows nothing. Nor does one that is
    /// missing: `ono link` writes it, so it was lost, perhaps with a no in it.
    pub fn load(state: &Path) -> Self {
        Self::said(state).unwrap_or(Self::OFF)
    }
    /// Nothing if there is no file to go by. Only with one can a person have said no.
    pub(crate) fn said(state: &Path) -> Option<Self> {
        let config = Config::read(state).ok().flatten()?;
        Some(config.history.unwrap_or(Self::UNSAID))
    }
    pub fn is_off(&self) -> bool {
        !self.viewer && !self.mcp
    }
    pub fn allows(self, reader: HistoryReader) -> bool {
        match reader {
            HistoryReader::Viewer => self.viewer,
            HistoryReader::Mcp => self.mcp,
        }
    }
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
        Self::read(state).map(Option::unwrap_or_default)
    }

    /// Nothing if there is no file.
    fn read(state: &Path) -> Result<Option<Self>, String> {
        let file = file(state);
        match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| format!("{}: {e}", file.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }

    /// What an open of this harness needs from here: its entry, the `PATH` and the program.
    pub(crate) fn launcher(&self, name: &str) -> Result<(&HarnessConfig, &str, PathBuf), String> {
        let entry = self.harnesses.get(name).ok_or_else(|| {
            format!(
                "ono's hooks for {name} are not installed on this machine: run `ono hooks install`"
            )
        })?;
        let path = self
            .path
            .as_ref()
            .ok_or("this machine has no PATH for agents: run `ono link` again")?;
        let program = find_program(name, path.as_ref())
            .ok_or_else(|| format!("{name} is not on the PATH that `ono link` was run with"))?;
        Ok((entry, path, program))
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

pub fn file(state: &Path) -> PathBuf {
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

    /// A state directory of its own, with this `config.json` in it.
    fn state(name: &str, config: Option<&str>) -> PathBuf {
        let state = std::env::temp_dir().join(format!("onod-{name}-{}", std::process::id()));
        fs::create_dir_all(&state).unwrap();
        if let Some(text) = config {
            fs::write(file(&state), text).unwrap();
        }
        state
    }
    fn readers(state: &Path) -> (bool, bool) {
        let export = HistoryExport::load(state);
        let allows = |reader| export.allows(reader);
        (allows(HistoryReader::Viewer), allows(HistoryReader::Mcp))
    }

    #[test]
    fn everybody_may_read_transcripts_unless_the_file_says_no_and_ono_keeps_what_it_says() {
        for (text, expected) in [
            ("{}", (true, true)),
            (r#"{"harnesses":{},"path":"/bin"}"#, (true, true)),
            (r#"{"history":{}}"#, (true, true)),
            // The other one keeps the default.
            (r#"{"history":{"mcp":false}}"#, (true, false)),
            (r#"{"history":{"viewer":false}}"#, (false, true)),
            // Also if it was written when the default was off.
            (r#"{"history":{"mcp":true}}"#, (true, true)),
            (r#"{"history":{"viewer":true}}"#, (true, true)),
            (r#"{"history":{"viewer":true,"mcp":false}}"#, (true, false)),
            (
                r#"{"history":{"viewer":false,"mcp":false}}"#,
                (false, false),
            ),
        ] {
            let state = state("export", Some(text));
            assert_eq!(readers(&state), expected, "{text}");
            // As `ono hooks` and `ono trust` do it, more than once.
            for root in ["/one", "/two"] {
                let mut config = Config::load(&state).unwrap();
                config.trusted_roots.push(root.into());
                config.save(&state).unwrap();
                assert_eq!(readers(&state), expected, "{text}, written again");
            }
            // An onod from before the key refuses a file with it, so nobody gets it unasked.
            let written = fs::read_to_string(file(&state)).unwrap();
            let had_key = text.contains("history");
            assert_eq!(written.contains("history"), had_key, "{text}: {written}");
            fs::remove_dir_all(state).unwrap();
        }
    }

    #[test]
    fn a_config_that_cannot_be_read_lets_nobody_read_transcripts() {
        let missing = state("no-config", None);
        assert_eq!(readers(&missing), (false, false), "there is no file");
        fs::create_dir(file(&missing)).unwrap();
        assert_eq!(readers(&missing), (false, false), "it is a directory");
        fs::remove_dir_all(missing).unwrap();
        for broken in [
            "",
            "{",
            "null",
            r#"{"history":null}"#,
            r#"{"history":true}"#,
            r#"{"history":false}"#,
            r#"{"history":{"mcp":null}}"#,
            r#"{"history":{"mcp":"false"}}"#,
            r#"{"history":{"everybody":false}}"#,
            r#"{"History":{"mcp":false}}"#,
            r#"{"history":{"mcp":false},"history":{}}"#,
        ] {
            let state = state("broken-config", Some(broken));
            assert_eq!(readers(&state), (false, false), "{broken}");
            fs::remove_dir_all(state).unwrap();
        }
    }
}
