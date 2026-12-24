//! For `ono doctor`: whether each harness with ono's hooks can also reach ono's tools.
use crate::config::{self, State};
use ono_harnesses::{
    event::Harness,
    mcp::{self, McpServer},
};
use onod::{
    config::{self as names, Config},
    worker::link::Link,
};
use std::path::Path;

pub fn checks(state: &State, config: &Config) -> Result<Vec<(String, bool)>, String> {
    let endpoint = match Link::load(&state.0) {
        Ok(Some(link)) => format!("{}/mcp", link.worker),
        // Without a worker there are no tools to reach.
        Ok(None) => return Ok(vec![]),
        Err(error) => {
            return Ok(vec![(
                format!("cannot check for MCP servers: {error}"),
                false,
            )]);
        }
    };
    let home = config::home()?;
    config
        .harnesses
        .iter()
        .map(|(name, entry)| {
            let harness = names::harness(name)?;
            Ok(check(harness, &entry.config_dir, &home, &endpoint))
        })
        .collect()
}

fn check(harness: Harness, config_dir: &Path, home: &Path, endpoint: &str) -> (String, bool) {
    let name = names::name(harness);
    let found = mcp::file(harness, config_dir, home)
        .and_then(|file| Ok((mcp::find(harness, &file, endpoint)?, file)));
    let (found, file) = match found {
        Ok(found) => found,
        Err(error) => {
            return (
                format!("{name}: cannot check for ono's MCP server: {error}"),
                false,
            );
        }
    };
    let file = file.display();
    let problem = match found {
        McpServer::Present => return (format!("{name}: has ono's MCP server"), true),
        McpServer::Disabled => format!("ono's MCP server is turned off in {file}"),
        McpServer::Elsewhere => {
            format!("the MCP server `ono` in {file} is not at {endpoint}")
        }
        McpServer::Absent => format!(
            "has ono's hooks but no ono MCP server: add {endpoint} with a token for agents to {file}"
        ),
    };
    (format!("{name}: {problem}"), false)
}
