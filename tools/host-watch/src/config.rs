//! The configuration file. It names what differs from one machine to the next.

use crate::rule::Rule;
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

/// Until the others have run silently for a while and are known to be right.
const TOLD: [Rule; 2] = [Rule::DiskLow, Rule::DiskUrgent];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Given {
    worker_url: String,
    project_id: String,
    mcp_token_file: Option<String>,
    rex: Option<String>,
    project_roots: Option<Vec<String>>,
    tell: Option<Vec<Rule>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Config {
    /// The MCP endpoint of ono-worker.
    pub endpoint: String,
    pub project_id: String,
    pub token_file: PathBuf,
    pub rex: PathBuf,
    /// The folders whose subfolders are projects.
    pub project_roots: Vec<PathBuf>,
    /// The rules that are not silent.
    pub tell: Vec<Rule>,
}

pub fn expand(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// The token goes there, so it has to be https, or http on this machine.
fn endpoint(given: &str) -> Result<String, String> {
    let wrong = || "workerUrl must be https, or http on this machine, without a path".to_owned();
    let (scheme, rest) = given.split_once("://").ok_or_else(wrong)?;
    let host = rest.strip_suffix('/').unwrap_or(rest);
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b".-:[]".contains(&byte);
    if host.is_empty() || !host.bytes().all(is_plain) {
        return Err(wrong());
    }
    let is_local = ["localhost", "127.0.0.1", "[::1]"].iter().any(|local| {
        host.strip_prefix(local)
            .is_some_and(|port| port.is_empty() || port.starts_with(':'))
    });
    match scheme {
        "https" => {}
        "http" if is_local => {}
        _ => return Err(wrong()),
    }
    Ok(format!("{scheme}://{host}/mcp"))
}

impl Config {
    pub fn read(path: &Path) -> Result<Config, String> {
        let at = path.display();
        let source = fs::read_to_string(path).map_err(|error| format!("{at}: {error}"))?;
        Config::parse(&source).map_err(|error| format!("{at}: {error}"))
    }

    pub fn parse(source: &str) -> Result<Config, String> {
        let given: Given = serde_json::from_str(source).map_err(|error| error.to_string())?;
        let is_id = |byte: u8| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte);
        if !(1..=128).contains(&given.project_id.len()) || !given.project_id.bytes().all(is_id) {
            return Err("projectId is not one of ono's".to_owned());
        }
        // A program sees its folder without symbolic links.
        let root = |path: &String| expand(path).canonicalize().unwrap_or_else(|_| expand(path));
        Ok(Config {
            endpoint: endpoint(&given.worker_url)?,
            project_id: given.project_id,
            token_file: expand(
                given
                    .mcp_token_file
                    .as_deref()
                    .unwrap_or("~/.config/ono/tokens.json"),
            ),
            rex: expand(given.rex.as_deref().unwrap_or("rex")),
            project_roots: given.project_roots.iter().flatten().map(root).collect(),
            tell: given.tell.unwrap_or_else(|| TOLD.to_vec()),
        })
    }
}
