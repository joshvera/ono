//! Whether a harness has ono's MCP server in its own configuration. This only reads.
use crate::{
    event::Harness,
    install::{InstallError, parse, read, resolve},
    trust::dotted_key,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpServer {
    /// One that is turned on has the worker's address, whatever it is called.
    Present,
    /// The one with that address is turned off.
    Disabled,
    /// One is called `ono`, and it has another address.
    Elsewhere,
    Absent,
}

/// The file in which the harness keeps the MCP servers that it has in every folder.
pub fn file(
    harness: Harness,
    config_dir: &Path,
    user_home: &Path,
) -> Result<PathBuf, InstallError> {
    Ok(match harness {
        Harness::Claude => claude_file(config_dir, user_home)?,
        Harness::Codex => config_dir.join("config.toml"),
        Harness::Agy => config_dir.join(".gemini/config/mcp_config.json"),
        Harness::Pi => config_dir.join(".pi/agent/mcp.json"),
    })
}

/// Claude Code keeps `.claude.json` beside its default directory, and in any other.
pub(crate) fn claude_file(config_dir: &Path, user_home: &Path) -> Result<PathBuf, InstallError> {
    let is_default = resolve(config_dir)? == resolve(&user_home.join(".claude"))?;
    Ok(if is_default { user_home } else { config_dir }.join(".claude.json"))
}

/// Whether the harness reaches `endpoint`, the worker's `/mcp`, from `file`.
pub fn find(harness: Harness, file: &Path, endpoint: &str) -> Result<McpServer, InstallError> {
    let text = read(file)?;
    let servers = match harness {
        Harness::Codex => toml_servers(text.as_deref().unwrap_or_default()),
        _ => json_servers(file, text.as_deref())?,
    };
    let endpoint = normal(endpoint);
    let mut found = McpServer::Absent;
    for (name, server) in servers {
        if server.addresses.iter().any(|a| normal(a) == endpoint) {
            if !server.is_off {
                return Ok(McpServer::Present);
            }
            found = McpServer::Disabled;
        } else if name == "ono" && found == McpServer::Absent {
            found = McpServer::Elsewhere;
        }
    }
    Ok(found)
}

/// `localhost` is how a person may write this machine.
fn normal(address: &str) -> String {
    let address = address.trim_end_matches('/');
    address.replacen("http://localhost:", "http://127.0.0.1:", 1)
}

#[derive(Default)]
struct Server {
    /// What can be its address: a URL, or an argument of a program that passes it on.
    addresses: Vec<String>,
    is_off: bool,
}

fn json_servers(file: &Path, text: Option<&str>) -> Result<BTreeMap<String, Server>, InstallError> {
    let root = parse(file, text)?;
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Ok(BTreeMap::new());
    };
    let server = |entry: &Value| {
        // `agy` calls it `serverUrl`.
        let urls = ["url", "serverUrl"]
            .into_iter()
            .filter_map(|key| entry.get(key));
        let args = entry.get("args").and_then(Value::as_array);
        Server {
            addresses: urls
                .chain(args.into_iter().flatten())
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            is_off: entry.get("enabled") == Some(&Value::Bool(false))
                || entry.get("disabled") == Some(&Value::Bool(true)),
        }
    };
    Ok(servers
        .iter()
        .map(|(name, entry)| (name.clone(), server(entry)))
        .collect())
}

/// The `mcp_servers` of Codex's `config.toml`, read line by line: there is no TOML
/// reader here, and only addresses and `enabled` matter.
fn toml_servers(text: &str) -> BTreeMap<String, Server> {
    let mut servers = BTreeMap::<String, Server>::new();
    let mut table = Vec::new();
    // What a list over several lines is the value of.
    let mut assigned = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = code(line).trim();
        // A table, or one of a list of tables, which is nobody's server.
        if line.starts_with('[') && line.ends_with(']') {
            table = match dotted_key(&line[1..]) {
                Some((key, "]")) => key,
                _ => Vec::new(),
            };
            assigned.clear();
            if let [root, name, ..] = &table[..]
                && root == "mcp_servers"
            {
                servers.entry(name.clone()).or_default();
            }
            continue;
        }
        let assignment = dotted_key(line)
            .and_then(|(key, rest)| Some((key, rest.strip_prefix('=')?.trim_start())));
        let is_first_line = assignment.is_some();
        let value = match assignment {
            Some((key, value)) => {
                assigned = [table.clone(), key].concat();
                value
            }
            None => line,
        };
        let [root, name, rest @ ..] = &assigned[..] else {
            continue;
        };
        if root != "mcp_servers" {
            continue;
        }
        let server = servers.entry(name.clone()).or_default();
        let compact: String = value.chars().filter(|c| !c.is_whitespace()).collect();
        match rest.first().map(String::as_str) {
            // An inline table.
            None if is_first_line => {
                server.addresses.extend(quoted(value));
                server.is_off |= compact.contains("enabled=false");
            }
            Some("url" | "args") => server.addresses.extend(quoted(value)),
            Some("enabled") => server.is_off |= compact.starts_with("false"),
            None | Some(_) => {}
        }
    }
    servers
}

/// The line without its comment.
fn code(line: &str) -> &str {
    let mut open = None;
    let mut escaped = false;
    for (at, c) in line.char_indices() {
        match open {
            None if c == '#' => return &line[..at],
            None if matches!(c, '"' | '\'') => open = Some(c),
            Some(quote) if c == quote && !escaped => open = None,
            _ => {}
        }
        escaped = open == Some('"') && c == '\\' && !escaped;
    }
    line
}

/// The strings on a line without a comment.
fn quoted(text: &str) -> Vec<String> {
    let mut strings = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if matches!(c, '"' | '\'') {
            strings.push(chars.by_ref().take_while(|next| *next != c).collect());
        }
    }
    strings
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const URL: &str = "https://ono.test/mcp";

    fn found(harness: Harness, name: &str, text: Option<&str>, endpoint: &str) -> McpServer {
        let file = std::env::temp_dir().join(format!("ono-mcp-{name}-{}", std::process::id()));
        match text {
            Some(text) => fs::write(&file, text).unwrap(),
            None => drop(fs::remove_file(&file)),
        }
        let found = find(harness, &file, endpoint).unwrap();
        drop(fs::remove_file(&file));
        found
    }

    #[test]
    fn a_json_configuration_has_the_server_only_with_the_workers_address() {
        use McpServer::*;
        for (text, expected) in [
            (None, Absent),
            (Some("{}"), Absent),
            (
                Some(r#"{"mcpServers":{"ono":{"url":"https://ono.test/mcp"}}}"#),
                Present,
            ),
            (
                Some(r#"{"mcpServers":{"other":{"serverUrl":"https://ono.test/mcp/"}}}"#),
                Present,
            ),
            (
                Some(
                    r#"{"mcpServers":{"o":{"command":"npx","args":["mcp-remote","https://ono.test/mcp"]}}}"#,
                ),
                Present,
            ),
            (
                Some(r#"{"mcpServers":{"ono":{"url":"https://old.test/mcp"}}}"#),
                Elsewhere,
            ),
            (
                Some(r#"{"mcpServers":{"ono":{"url":"https://ono.test/mcp","enabled":false}}}"#),
                Disabled,
            ),
            // Only for one folder.
            (
                Some(
                    r#"{"projects":{"/a":{"mcpServers":{"ono":{"url":"https://ono.test/mcp"}}}}}"#,
                ),
                Absent,
            ),
        ] {
            assert_eq!(
                found(Harness::Claude, "json", text, URL),
                expected,
                "{text:?}"
            );
        }
    }

    #[test]
    fn codex_has_the_server_in_any_way_that_toml_writes_it() {
        use McpServer::*;
        for (text, expected) in [
            ("model = \"m\"\n", Absent),
            (
                "[mcp_servers.ono]\nurl = \"https://ono.test/mcp\"\n",
                Present,
            ),
            (
                "[mcp_servers.\"x\"] # mine\nurl='https://ono.test/mcp'\n",
                Present,
            ),
            ("mcp_servers.ono.url = \"https://ono.test/mcp\"\n", Present),
            (
                "[mcp_servers]\nono = { url = \"https://ono.test/mcp\" }\n",
                Present,
            ),
            (
                "[mcp_servers.ono]\ncommand = \"npx\"\nargs = [\n  \"mcp-remote\",\n  \"https://ono.test/mcp\",\n]\n",
                Present,
            ),
            (
                "# [mcp_servers.ono]\n# url = \"https://ono.test/mcp\"\n",
                Absent,
            ),
            (
                "[mcp_servers.ono]\nurl = \"https://old.test/mcp\"\n",
                Elsewhere,
            ),
            (
                "[mcp_servers.ono]\nurl = \"https://ono.test/mcp\"\nenabled = false\n",
                Disabled,
            ),
            // A comment turns nothing off.
            (
                "[mcp_servers.ono]\n#enabled=false\nurl = \"https://ono.test/mcp\" # enabled = false\n# enabled = false\n",
                Present,
            ),
            (
                "[mcp_servers]\nono = { url = \"https://ono.test/mcp\" } # enabled = false\n",
                Present,
            ),
            // Nor does another list of tables, and its address is not the server's.
            (
                "[mcp_servers.ono]\nurl = \"https://ono.test/mcp\"\n[[skills.config]]\nenabled = false\n",
                Present,
            ),
            (
                "[mcp_servers.ono]\nurl = \"https://old.test/mcp\"\n[[x]]\nurl = \"https://ono.test/mcp\"\n",
                Elsewhere,
            ),
            (
                "mcp_servers.ono.args = [\n  \"https://ono.test/mcp\",\n]\n",
                Present,
            ),
            // Another table's address is not the server's.
            (
                "[mcp_servers.a]\ncommand = \"a\"\n[b]\nurl = \"https://ono.test/mcp\"\n",
                Absent,
            ),
        ] {
            assert_eq!(
                found(Harness::Codex, "toml", Some(text), URL),
                expected,
                "{text}"
            );
        }
    }

    #[test]
    fn the_local_worker_can_be_written_as_localhost() {
        let text = r#"{"mcpServers":{"ono":{"url":"http://localhost:47800/mcp"}}}"#;
        let endpoint = "http://127.0.0.1:47800/mcp";
        assert_eq!(
            found(Harness::Pi, "local", Some(text), endpoint),
            McpServer::Present
        );
    }

    #[test]
    fn claude_keeps_the_file_beside_its_default_directory_only() {
        let home = Path::new("/nonexistent/home");
        for (dir, expected) in [
            (".claude", "/nonexistent/home/.claude.json"),
            ("other", "/nonexistent/home/other/.claude.json"),
        ] {
            let file = file(Harness::Claude, &home.join(dir), home).unwrap();
            assert_eq!(file, Path::new(expected));
        }
    }
}
