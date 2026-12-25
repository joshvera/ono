//! Installs ono's hooks beside whatever else is configured.
//!
//! Until cutover Axo owns the default directories, so they are refused unless
//! `allow_default(true)` is set. Only ono's own entries are ever changed, and a
//! file that cannot be understood is left alone.
use crate::{codex, event::Harness};
use serde_json::{Map, Value, json};
use std::{
    fmt,
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

/// As long as Axo waits. The harness then asks in its own tab.
const APPROVAL_TIMEOUT_SECONDS: u32 = 300;
/// onod answers within a second. This only bounds a stuck process.
const TIMEOUT_SECONDS: u32 = 10;

const PI_EXTENSION: &str = include_str!("extension.ts");
const PI_HEADER: &str = "// Installed by ono.";
/// The key in `agy`'s hooks file.
const AGY_NAME: &str = "ono";

#[derive(Debug)]
pub enum InstallError {
    /// The executable must be an absolute UTF-8 path to a file named `ono`, or
    /// its entries could not be recognized again.
    Executable(PathBuf),
    ConfigDirNotAbsolute(PathBuf),
    /// The file is, or links to, one that Axo and the user's own agents use.
    DefaultDirectory(PathBuf),
    /// The file does not have the shape its harness documents.
    Unexpected {
        path: PathBuf,
        reason: String,
    },
    /// Something else is where ono's own entry would go.
    NotOurs(PathBuf),
    /// Another program wrote the file meanwhile. Trying again is safe.
    ChangedMeanwhile(PathBuf),
    Io {
        path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Executable(path) => write!(
                f,
                "{} is not an absolute path to a program named ono",
                path.display()
            ),
            Self::ConfigDirNotAbsolute(path) => write!(
                f,
                "the configuration directory {} is not absolute",
                path.display()
            ),
            Self::DefaultDirectory(path) => write!(
                f,
                "{} belongs to a default configuration directory, which Axo still uses",
                path.display()
            ),
            Self::Unexpected { path, reason } => write!(f, "{}: {reason}", path.display()),
            Self::NotOurs(path) => {
                write!(f, "{} has an entry that ono did not write", path.display())
            }
            Self::ChangedMeanwhile(path) => {
                write!(f, "{} was changed by another program", path.display())
            }
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for InstallError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

pub struct Installer {
    ono: String,
    user_home: PathBuf,
    allow_default: bool,
}

impl Installer {
    /// `user_home` is the person's real home, whose default directories are
    /// refused, even if this process runs with another `HOME`, unless
    /// `allow_default(true)` is set for cutover.
    pub fn new(ono: &Path, user_home: &Path) -> Result<Self, InstallError> {
        let valid = ono.is_absolute() && ono.file_name().is_some_and(|name| name == "ono");
        match ono.to_str().filter(|_| valid) {
            Some(ono) => Ok(Self {
                ono: ono.to_owned(),
                user_home: user_home.to_owned(),
                allow_default: false,
            }),
            None => Err(InstallError::Executable(ono.to_owned())),
        }
    }

    /// Opts into installing or removing hooks in the default harness
    /// directories once Axo no longer owns them.
    pub fn allow_default(mut self, allow: bool) -> Self {
        self.allow_default = allow;
        self
    }

    /// The default configuration directory for `harness` under `home`.
    pub fn default_config_dir(harness: Harness, home: &Path) -> PathBuf {
        match harness {
            Harness::Claude => home.join(".claude"),
            Harness::Codex => home.join(".codex"),
            Harness::Agy | Harness::Pi => home.to_owned(),
        }
    }

    /// Adds or updates ono's hooks and returns the file they are in.
    /// `config_dir` is the same directory that a launch is given.
    pub fn install(&self, harness: Harness, config_dir: &Path) -> Result<PathBuf, InstallError> {
        self.apply(harness, config_dir, true)
    }

    /// Removes ono's hooks and nothing else.
    pub fn uninstall(&self, harness: Harness, config_dir: &Path) -> Result<PathBuf, InstallError> {
        self.apply(harness, config_dir, false)
    }

    fn apply(
        &self,
        harness: Harness,
        config_dir: &Path,
        enabled: bool,
    ) -> Result<PathBuf, InstallError> {
        let path = self.target(harness, config_dir)?;
        let before = read(&path)?;
        if harness == Harness::Pi {
            return self.apply_extension(path, before, enabled);
        }
        let old = parse(&path, before.as_deref())?;
        let mut new = old.clone();
        match harness {
            Harness::Agy => self.edit_agy(&path, &mut new, enabled)?,
            _ => self.edit_groups(&path, &mut new, harness, enabled)?,
        }
        // An unchanged file is not rewritten, whatever its formatting.
        if new != old {
            let mut text = serde_json::to_string_pretty(&Value::Object(new)).map_err(|error| {
                InstallError::Unexpected {
                    path: path.clone(),
                    reason: error.to_string(),
                }
            })?;
            text.push('\n');
            replace(&path, before.as_deref(), &text)?;
        }
        Ok(path)
    }

    /// The file to change, with links resolved, so that writing neither
    /// replaces a link nor reaches a default directory through one.
    fn target(&self, harness: Harness, config_dir: &Path) -> Result<PathBuf, InstallError> {
        if !config_dir.is_absolute() {
            return Err(InstallError::ConfigDirNotAbsolute(config_dir.to_owned()));
        }
        let target = resolve(&config_dir.join(file(harness)))?;
        if !self.allow_default {
            for (harness, root) in [
                (Harness::Claude, ".claude"),
                (Harness::Codex, ".codex"),
                (Harness::Agy, ".gemini"),
                (Harness::Pi, ".pi"),
            ] {
                let directory = self.user_home.join(root);
                let default_file = match harness {
                    Harness::Claude | Harness::Codex => directory.join(file(harness)),
                    Harness::Agy | Harness::Pi => self.user_home.join(file(harness)),
                };
                if target.starts_with(resolve(&directory)?) || target == resolve(&default_file)? {
                    return Err(InstallError::DefaultDirectory(target));
                }
            }
        }
        Ok(target)
    }

    /// Axo removes every Claude hook whose command contains `hook claude`, so
    /// the harness is an option here, and the two do not touch each other.
    fn command(&self, harness: Harness, event: &str) -> String {
        format!(
            "{} hook --harness {} --event {event}",
            shell_quote(&self.ono),
            name(harness)
        )
    }

    /// `settings.json` of Claude Code and `hooks.json` of Codex.
    fn edit_groups(
        &self,
        path: &Path,
        root: &mut Map<String, Value>,
        harness: Harness,
        enabled: bool,
    ) -> Result<(), InstallError> {
        let wanted: Vec<(&str, Value)> = if enabled {
            group_events(harness)
                .iter()
                .map(|event| (event.name, self.group(harness, event)))
                .collect()
        } else {
            Vec::new()
        };
        if wanted.is_empty() && !root.contains_key("hooks") {
            return Ok(());
        }
        let hooks = root
            .entry("hooks")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| unexpected(path, "`hooks` is not an object"))?;

        let mut emptied = Vec::new();
        for (event, groups) in hooks.iter_mut() {
            let groups = groups
                .as_array_mut()
                .ok_or_else(|| unexpected(path, &format!("`hooks.{event}` is not a list")))?;
            let mut group = wanted
                .iter()
                .find(|(name, _)| name == event)
                .map(|(_, group)| group.clone());
            let had_ours = groups.iter().any(|group| handlers(group).any(is_ours));
            // In place, because Codex remembers which hooks a person trusts by
            // their position in the list.
            groups.retain_mut(|existing| {
                if !handlers(existing).any(is_ours) {
                    return true;
                }
                if handlers(existing).all(is_ours) {
                    return match group.take() {
                        Some(group) => {
                            *existing = group;
                            true
                        }
                        None => false,
                    };
                }
                if let Some(list) = existing.get_mut("hooks").and_then(Value::as_array_mut) {
                    list.retain(|handler| !is_ours(handler));
                }
                true
            });
            groups.extend(group);
            if had_ours && groups.is_empty() {
                emptied.push(event.clone());
            }
        }
        for (event, group) in wanted {
            if !hooks.contains_key(event) {
                hooks.insert(event.to_owned(), json!([group]));
            }
        }
        for event in &emptied {
            hooks.shift_remove(event);
        }
        if hooks.is_empty() && !emptied.is_empty() {
            root.shift_remove("hooks");
        }
        Ok(())
    }

    fn group(&self, harness: Harness, event: &GroupEvent) -> Value {
        let handler = json!({
            "type": "command",
            "command": self.command(harness, event.name),
            "timeout": event.timeout,
        });
        match event.matcher {
            Some(matcher) => json!({ "matcher": matcher, "hooks": [handler] }),
            None => json!({ "hooks": [handler] }),
        }
    }

    fn edit_agy(
        &self,
        path: &Path,
        root: &mut Map<String, Value>,
        enabled: bool,
    ) -> Result<(), InstallError> {
        if let Some(existing) = root.get(AGY_NAME) {
            let events = existing
                .as_object()
                .ok_or_else(|| InstallError::NotOurs(path.to_owned()))?;
            let ours = events
                .iter()
                .filter(|(key, _)| key.as_str() != "enabled")
                .all(|(_, list)| {
                    list.as_array()
                        .is_some_and(|handlers| handlers.iter().all(is_ours))
                });
            if !ours {
                return Err(InstallError::NotOurs(path.to_owned()));
            }
        }
        if enabled {
            let handler = |event| {
                json!([{
                    "type": "command",
                    "command": self.command(Harness::Agy, event),
                    "timeout": TIMEOUT_SECONDS,
                }])
            };
            // No PreToolUse: it runs before every tool, asked about or not.
            root.insert(
                AGY_NAME.to_owned(),
                json!({
                    "enabled": true,
                    "SessionStart": handler("SessionStart"),
                    "PreInvocation": handler("PreInvocation"),
                    "Stop": handler("Stop"),
                }),
            );
        } else {
            root.shift_remove(AGY_NAME);
        }
        Ok(())
    }

    fn apply_extension(
        &self,
        path: PathBuf,
        before: Option<String>,
        enabled: bool,
    ) -> Result<PathBuf, InstallError> {
        if before
            .as_ref()
            .is_some_and(|text| !text.starts_with(PI_HEADER))
        {
            return Err(InstallError::NotOurs(path));
        }
        if enabled {
            // A JSON string is a valid TypeScript string.
            let program = Value::String(self.ono.clone()).to_string();
            let text = PI_EXTENSION.replace("\"__ONO__\"", &program);
            if before.as_deref() != Some(&text) {
                replace(&path, before.as_deref(), &text)?;
            }
        } else if before.is_some() {
            fs::remove_file(&path).map_err(|source| InstallError::Io {
                path: path.clone(),
                source,
            })?;
        }
        Ok(path)
    }
}

struct GroupEvent {
    name: &'static str,
    matcher: Option<&'static str>,
    timeout: u32,
}

/// Only what onod acts on. Turns come from Rex, so no hook reports them.
fn group_events(harness: Harness) -> &'static [GroupEvent] {
    const fn event(name: &'static str) -> GroupEvent {
        GroupEvent {
            name,
            matcher: None,
            timeout: TIMEOUT_SECONDS,
        }
    }
    const APPROVAL: GroupEvent = GroupEvent {
        name: "PermissionRequest",
        matcher: None,
        timeout: APPROVAL_TIMEOUT_SECONDS,
    };
    const CLAUDE: &[GroupEvent] = &[
        event("SessionStart"),
        event("UserPromptSubmit"),
        event("Stop"),
        APPROVAL,
    ];
    const CODEX: &[GroupEvent] = &[
        event("SessionStart"),
        event("UserPromptSubmit"),
        APPROVAL,
        GroupEvent {
            name: "PreToolUse",
            matcher: Some(codex::QUESTION_TOOL),
            timeout: TIMEOUT_SECONDS,
        },
        event("SubagentStart"),
        event("SubagentStop"),
    ];
    match harness {
        Harness::Claude => CLAUDE,
        Harness::Codex => CODEX,
        Harness::Agy | Harness::Pi => &[],
    }
}

fn name(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "claude",
        Harness::Codex => "codex",
        Harness::Agy => "agy",
        Harness::Pi => "pi",
    }
}

/// Relative to the directory a launch is given.
fn file(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "settings.json",
        Harness::Codex => "hooks.json",
        Harness::Agy => ".gemini/config/hooks.json",
        Harness::Pi => ".pi/agent/extensions/ono.ts",
    }
}

fn handlers(group: &Value) -> impl Iterator<Item = &Value> {
    group
        .get("hooks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// Our command from any version and any place: a program named `ono`, then
/// `hook --harness`.
fn is_ours(handler: &Value) -> bool {
    handler
        .get("command")
        .and_then(Value::as_str)
        .and_then(|command| command.split_once(" hook --harness "))
        .is_some_and(|(program, _)| {
            Path::new(program.trim_matches('\''))
                .file_name()
                .is_some_and(|name| name == "ono")
        })
}

pub(crate) fn unexpected(path: &Path, reason: &str) -> InstallError {
    InstallError::Unexpected {
        path: path.to_owned(),
        reason: reason.to_owned(),
    }
}

/// None if there is no such file.
pub(crate) fn read(path: &Path) -> Result<Option<String>, InstallError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(InstallError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

pub(crate) fn parse(path: &Path, text: Option<&str>) -> Result<Map<String, Value>, InstallError> {
    let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
        return Ok(Map::new());
    };
    match serde_json::from_str(text) {
        Ok(Value::Object(root)) => Ok(root),
        Ok(_) => Err(unexpected(path, "not a JSON object")),
        Err(error) => Err(unexpected(path, &error.to_string())),
    }
}

/// Follows every link in the part of the path that exists.
pub(crate) fn resolve(path: &Path) -> Result<PathBuf, InstallError> {
    let error = |source| InstallError::Io {
        path: path.to_owned(),
        source,
    };
    match fs::canonicalize(path) {
        Ok(path) => Ok(path),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            // A link whose target is missing would be replaced by the write.
            if fs::symlink_metadata(path).is_ok() {
                return Err(error(source));
            }
            match (path.parent(), path.file_name()) {
                (Some(parent), Some(name)) => Ok(resolve(parent)?.join(name)),
                _ => Err(error(source)),
            }
        }
        Err(source) => Err(error(source)),
    }
}

/// Puts the new text in place in one step, if the file is still what it was.
pub(crate) fn replace(path: &Path, before: Option<&str>, text: &str) -> Result<(), InstallError> {
    let error = |source| InstallError::Io {
        path: path.to_owned(),
        source,
    };
    let (Some(directory), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(unexpected(path, "not a file path"));
    };
    fs::create_dir_all(directory).map_err(error)?;
    let (mut file, temporary) =
        create_temporary(directory, &name.to_string_lossy()).map_err(error)?;
    // From here on the file is ours to remove.
    let written = fill(&mut file, path, text).map_err(error).and_then(|()| {
        if read(path)?.as_deref() != before {
            return Err(InstallError::ChangedMeanwhile(path.to_owned()));
        }
        fs::rename(&temporary, path).map_err(error)
    });
    if written.is_err() {
        // The first error is the one worth reporting.
        let _ = fs::remove_file(&temporary);
    }
    written
}

const TEMPORARY_NAMES: u32 = 100;

/// A new file beside the original. A name that is taken belongs to another
/// writer, perhaps in this process, so it is left alone and the next one tried.
fn create_temporary(directory: &Path, name: &str) -> io::Result<(fs::File, PathBuf)> {
    let process = std::process::id();
    for attempt in 0..TEMPORARY_NAMES {
        let path = directory.join(format!(".{name}.{process}-{attempt}.ono-tmp"));
        // The harness goes on to keep account details in some of these.
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(0o600);
        match options.open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
            Err(source) => return Err(source),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many temporary files left beside it",
    ))
}

fn fill(file: &mut fs::File, original: &Path, text: &str) -> io::Result<()> {
    // Settings can hold keys, so a private file stays private.
    if let Ok(metadata) = fs::metadata(original) {
        file.set_permissions(metadata.permissions())?;
    }
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

fn shell_quote(path: &str) -> String {
    let plain = path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'));
    if plain {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

/// Whether this text of a harness's hooks file still has ono's hooks in it. For most
/// harnesses it is the person's own settings file, which outlasts them.
pub fn has_hooks(text: &str, harness: &str) -> bool {
    match harness {
        "pi" => text.starts_with("// Installed by ono."),
        _ => text.contains(&format!(" hook --harness {harness} --event ")),
    }
}
