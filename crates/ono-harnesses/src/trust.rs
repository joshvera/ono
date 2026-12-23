//! Answers a harness's folder-trust question before a launch, for the folders that a
//! person trusts and the linked worktrees of repositories in them.
//!
//! Only the exact folder is ever marked, and a file that cannot be understood is left
//! alone. The harness then asks in its own tab.
use crate::{
    event::Harness,
    install::{InstallError, parse, read, replace, resolve, unexpected},
};
use serde_json::{Map, Value};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// The harness, or a person's own tabs, can write the file at any time.
const ATTEMPTS: u32 = 5;
/// Git's own files here have one path in them.
const MAX_POINTER: u64 = 8 * 1024;

/// The real path of a folder that a person trusts. Only `find` makes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedWorkspace(PathBuf);

impl TrustedWorkspace {
    /// None unless the folder is in one of the roots, or is in a linked worktree of a
    /// repository in one of them. Links are followed first, on both sides.
    pub fn find(roots: &[PathBuf], workspace: &Path) -> io::Result<Option<Self>> {
        let workspace = fs::canonicalize(workspace)?;
        // A relative root would depend on where onod runs, which can be `/`. One that
        // is gone covers nothing.
        let roots: Vec<PathBuf> = roots
            .iter()
            .filter(|root| root.is_absolute())
            .filter_map(|root| fs::canonicalize(root).ok())
            .collect();
        let inside = |path: &Path| roots.iter().any(|root| path.starts_with(root));
        // A repository can keep its Git directory elsewhere, behind a link.
        let is_git_of_root = |path: &Path| {
            let mut gits = roots.iter().map(|root| fs::canonicalize(root.join(".git")));
            gits.any(|git| git.is_ok_and(|git| git == path))
        };
        let trusted = inside(&workspace)
            || repository_of_worktree(&workspace)
                .is_some_and(|common| inside(&common) || is_git_of_root(&common));
        Ok(trusted.then_some(Self(workspace)))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Marks the folder as trusted for a launch with this `config_dir`, and returns the
    /// file if that changed it. `user_home` is the person's real home.
    pub fn accept(
        &self,
        harness: Harness,
        config_dir: &Path,
        user_home: &Path,
    ) -> Result<Option<PathBuf>, InstallError> {
        if !config_dir.is_absolute() {
            return Err(InstallError::ConfigDirNotAbsolute(config_dir.to_owned()));
        }
        let (file, edit): (_, Edit) = match harness {
            // Claude Code keeps this file beside its default directory, and in any other.
            Harness::Claude if resolve(config_dir)? == resolve(&user_home.join(".claude"))? => {
                (user_home.join(".claude.json"), claude)
            }
            Harness::Claude => (config_dir.join(".claude.json"), claude),
            Harness::Codex => (config_dir.join("config.toml"), codex),
            Harness::Agy => (
                config_dir.join(".gemini/antigravity-cli/settings.json"),
                agy,
            ),
            Harness::Pi => return Ok(None),
        };
        let file = resolve(&file)?;
        let folder = self
            .0
            .to_str()
            .filter(|folder| !folder.contains(char::is_control))
            .ok_or_else(|| unexpected(&file, "the folder's name cannot be written in it"))?;
        let changed = update(&file, |before| edit(&file, before, folder))?;
        Ok(changed.then_some(file))
    }
}

/// The new text of a file that is at this path and has this text, with this folder
/// marked as trusted. None to leave it as it is.
type Edit = fn(&Path, Option<&str>, &str) -> Result<Option<String>, InstallError>;

/// The Git directory of the repository that this folder is a linked worktree of, or is
/// in one of. Reads the files itself, so no configuration or environment has a say.
///
/// Anybody can write a `.git` file that names a repository. So the repository has to
/// have the worktree registered in turn, in this very place.
fn repository_of_worktree(folder: &Path) -> Option<PathBuf> {
    // The nearest one counts: a repository in a worktree is a repository of its own.
    let top = folder.ancestors().find(|directory| {
        !matches!(
            fs::symlink_metadata(directory.join(".git")),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        )
    })?;
    let link = pointer(&top.join(".git"))?;
    let registration = top.join(OsStr::from_bytes(link.strip_prefix(b"gitdir: ")?));
    let registration = fs::canonicalize(registration).ok()?;
    let named = |file: &str| {
        let text = pointer(&registration.join(file))?;
        Some(registration.join(OsStr::from_bytes(&text)))
    };
    let common = fs::canonicalize(named("commondir")?).ok()?;
    let back = named("gitdir")?;
    let registered = registration.parent()? == common.join("worktrees")
        && back.file_name()? == ".git"
        && fs::canonicalize(back.parent()?).ok()? == top;
    registered.then_some(common)
}

/// What is in one of Git's small files. None for a link, a directory or a pipe.
fn pointer(file: &Path) -> Option<Vec<u8>> {
    let metadata = fs::symlink_metadata(file).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_POINTER {
        return None;
    }
    let mut text = Vec::new();
    let file = File::open(file).ok()?;
    file.take(MAX_POINTER).read_to_end(&mut text).ok()?;
    let end = text.iter().rposition(|byte| !b"\r\n".contains(byte))?;
    text.truncate(end + 1);
    Some(text)
}

/// Whether the file changed. `edit` returns the new text, or None to leave it as it is.
fn update(
    path: &Path,
    edit: impl Fn(Option<&str>) -> Result<Option<String>, InstallError>,
) -> Result<bool, InstallError> {
    let attempt = || {
        let before = read(path)?;
        let Some(text) = edit(before.as_deref())? else {
            return Ok(false);
        };
        replace(path, before.as_deref(), &text).map(|()| true)
    };
    for _ in 1..ATTEMPTS {
        match attempt() {
            Err(InstallError::ChangedMeanwhile(_)) => {}
            done => return done,
        }
    }
    attempt()
}

/// `.claude.json`. Claude Code writes the answer as false until a person has said yes.
fn claude(path: &Path, before: Option<&str>, folder: &str) -> Result<Option<String>, InstallError> {
    let mut root = parse(path, before)?;
    let projects = object(path, &mut root, "projects")?;
    let project = object(path, projects, folder)?;
    let answer = project.insert("hasTrustDialogAccepted".into(), Value::Bool(true));
    if answer == Some(Value::Bool(true)) {
        return Ok(None);
    }
    pretty(path, root).map(Some)
}

/// `settings.json` of the Antigravity CLI.
fn agy(path: &Path, before: Option<&str>, folder: &str) -> Result<Option<String>, InstallError> {
    let mut root = parse(path, before)?;
    let folders = root
        .entry("trustedWorkspaces")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(|| unexpected(path, "`trustedWorkspaces` is not a list"))?;
    if folders.iter().any(|known| known == folder) {
        return Ok(None);
    }
    folders.push(folder.into());
    pretty(path, root).map(Some)
}

fn object<'a>(
    path: &Path,
    parent: &'a mut Map<String, Value>,
    key: &str,
) -> Result<&'a mut Map<String, Value>, InstallError> {
    parent
        .entry(key)
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| unexpected(path, &format!("`{key}` is not an object")))
}

fn pretty(path: &Path, root: Map<String, Value>) -> Result<String, InstallError> {
    let text = serde_json::to_string_pretty(&Value::Object(root));
    text.map(|text| text + "\n")
        .map_err(|error| unexpected(path, &error.to_string()))
}

/// `config.toml`. A table of its own at the end is valid whatever comes before it, unless
/// the folder has an entry or `projects` is not made of tables. This looks for just that,
/// line by line, and changes nothing if in doubt. Whatever an entry says, it stays.
fn codex(path: &Path, before: Option<&str>, folder: &str) -> Result<Option<String>, InstallError> {
    let before = before.unwrap_or_default();
    for (at, line) in before.lines().enumerate() {
        let line = line.trim_start();
        let unclear = || {
            let reason = format!(
                "line {} sets `projects` in a way that ono does not edit",
                at + 1
            );
            Err(unexpected(path, &reason))
        };
        let header = line.strip_prefix('[');
        let Some((key, rest)) = dotted_key(header.unwrap_or(line)) else {
            // A list of tables, or a header with an escape that only TOML has.
            if header.is_some_and(|header| header.contains("projects")) {
                return unclear();
            }
            continue;
        };
        let key: Vec<&str> = key.iter().map(String::as_str).collect();
        match (header, &key[..]) {
            (Some(_), ["projects", known, ..]) if *known == folder => return Ok(None),
            // An entry of a plain `[projects]` table.
            (None, [known, ..]) if *known == folder && rest.starts_with('=') => return Ok(None),
            (None, ["projects", ..]) if rest.starts_with('=') => return unclear(),
            _ => {}
        }
    }
    let gap = match before {
        "" => "",
        text if text.ends_with('\n') => "\n",
        _ => "\n\n",
    };
    // A JSON string without control characters is a valid TOML string.
    let folder = Value::from(folder);
    Ok(Some(format!(
        "{before}{gap}[projects.{folder}]\ntrust_level = \"trusted\"\n"
    )))
}

/// The TOML key that the text starts with, in parts, and what comes after it.
fn dotted_key(text: &str) -> Option<(Vec<String>, &str)> {
    let mut parts = Vec::new();
    let mut rest = text;
    loop {
        rest = rest.trim_start();
        let end = match rest.chars().next()? {
            '"' => {
                let mut escaped = false;
                let mut closing = rest.char_indices().skip(1).filter(|(_, c)| {
                    let closes = *c == '"' && !escaped;
                    escaped = *c == '\\' && !escaped;
                    closes
                });
                let end = closing.next()?.0 + 1;
                parts.push(serde_json::from_str(&rest[..end]).ok()?);
                end
            }
            '\'' => {
                let end = rest[1..].find('\'')? + 2;
                parts.push(rest[1..end - 1].to_owned());
                end
            }
            _ => {
                let bare = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
                let end = rest.find(|c| !bare(c)).unwrap_or(rest.len());
                if end == 0 {
                    return None;
                }
                parts.push(rest[..end].to_owned());
                end
            }
        };
        rest = rest[end..].trim_start();
        match rest.strip_prefix('.') {
            Some(more) => rest = more,
            None => return Some((parts, rest)),
        }
    }
}
