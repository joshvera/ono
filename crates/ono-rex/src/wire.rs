use crate::{
    Agent, Launch, RecordId, Report, Reporter, Status, TabId, WindowLabel,
    control::{Result, invalid},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, ffi::OsStr};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub(crate) fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .ok_or_else(|| invalid(format!("missing Rex {key}")))
}

pub(crate) fn tab(session: &str, block: &str) -> TabId {
    TabId(format!("{session}/{block}"))
}

pub(crate) fn ids(tab: &TabId) -> Result<(&str, &str)> {
    tab.0
        .split_once('/')
        .filter(|(s, b)| s.starts_with("session:") && b.starts_with("block:") && !b.contains('/'))
        .ok_or_else(|| invalid("expected session:<id>/block:<id>"))
}

pub(crate) const TERMINAL: &str = "com.superlogical.terminal";

pub(crate) fn layout(launch: &Launch, label: Option<&str>) -> Result<Value> {
    fn text(value: &OsStr) -> Result<&str> {
        value
            .to_str()
            .filter(|s| !s.contains('\0'))
            .ok_or_else(|| invalid("Rex launch requires UTF-8 without NUL"))
    }
    let mut command = Vec::with_capacity(if launch.env_remove.is_empty() {
        1 + launch.args.len()
    } else {
        2 + 2 * launch.env_remove.len() + launch.args.len()
    });
    if !launch.env_remove.is_empty() {
        command.push("/usr/bin/env");
        for name in &launch.env_remove {
            command.push("-u");
            command.push(text(name)?);
        }
    }
    command.push(text(&launch.program)?);
    for arg in &launch.args {
        command.push(text(arg)?);
    }
    let env = launch
        .env
        .iter()
        .map(|(k, v)| Ok((text(k)?, text(v)?)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut block = json!({"flavor":"com.superlogical.terminal.shell","options":{
        "command":command,"env":env,"cwd":text(launch.cwd.as_os_str())?,"shell":"none","login":false
    }});
    if let Some(label) = label {
        block["label"] = json!(label);
    }
    Ok(json!({ "block": block }))
}

#[derive(Deserialize)]
pub(crate) struct Session {
    pub session_id: String,
    pub label: String,
}

#[derive(Deserialize)]
struct View {
    session_id: String,
    revision: u64,
    // Rex omits windows after the last block closes.
    windows: Option<Vec<Window>>,
}
#[derive(Deserialize)]
struct Window {
    window_id: String,
    label: String,
    layers: Vec<Layer>,
}
#[derive(Deserialize)]
struct Layer {
    blocks: Vec<Block>,
}
/// From `session.list_blocks`.
#[derive(Deserialize)]
pub(crate) struct Listed {
    pub block_id: String,
    pub creator_name: String,
    #[serde(default)]
    pub label: String,
}
#[derive(Deserialize)]
struct Block {
    block_id: String,
    creator_name: String,
}

/// The window that a tab is in.
pub(crate) type Location = WindowLabel;
pub(crate) type Locations = BTreeMap<TabId, Location>;
pub(crate) fn locations(session: &str, view: Value) -> Result<Locations> {
    let view: View = serde_json::from_value(view)?;
    if view.session_id != session {
        return Err(invalid("Rex view belongs to a different session"));
    }
    let mut tabs = Locations::new();
    for window in view.windows.into_iter().flatten() {
        let at = WindowLabel {
            session: session.into(),
            label: label(&window.window_id, window.label),
            window: window.window_id,
            revision: view.revision,
        };
        for block in window.layers.into_iter().flat_map(|layer| layer.blocks) {
            if block.creator_name == TERMINAL {
                tabs.insert(tab(session, &block.block_id), at.clone());
            }
        }
    }
    Ok(tabs)
}

/// Without the one that Rex gives a window which nobody has named. That is made of
/// the last eight digits of its id.
pub(crate) fn label(window: &str, label: String) -> Option<String> {
    let default = label
        .strip_prefix("Window ")
        .is_some_and(|digits| digits.len() == 8 && window.ends_with(digits));
    (!default).then_some(label)
}

pub(crate) fn record_id(id: &str) -> RecordId {
    if id.is_empty() {
        RecordId::Main
    } else {
        RecordId::Named(id.into())
    }
}

#[derive(Deserialize)]
struct Record {
    #[serde(default)]
    id: String,
    updated_at: String,
    // Only a rest needs these two. Whatever else is in them must not cost the report.
    #[serde(default)]
    effective_app: Value,
    #[serde(default)]
    msg: Value,
    #[serde(flatten)]
    state: State,
}
#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum State {
    Idle,
    Working,
    Blocked {
        #[serde(default)]
        kind: String,
    },
    Done,
    Error,
}

/// The main record's, or without one any other's. Codex asks its first question
/// before it has a main record.
pub(crate) fn agent(records: &[Value]) -> Option<Agent> {
    #[derive(Deserialize)]
    struct Owner {
        pid: u32,
    }
    #[derive(Deserialize)]
    struct Reporter {
        #[serde(default)]
        id: String,
        effective_app: String,
        owner: Owner,
    }
    // A program that Rex cannot name is no agent that anybody knows.
    let mut reporters: Vec<_> = records
        .iter()
        .filter_map(|record| Reporter::deserialize(record).ok())
        .collect();
    reporters.sort_by_key(|reporter| !reporter.id.is_empty());
    let first = reporters.into_iter().next()?;
    Some(Agent {
        app: first.effective_app,
        pid: first.owner.pid,
    })
}

pub(crate) fn reporter(record: &Value) -> Reporter {
    u32::try_from(record["owner"]["pid"].as_u64()?).ok()
}

/// Claude Code's words for a turn that is over while jobs of that turn run on. During
/// a turn it can show what a tool is doing there. So only the whole text counts, and any
/// other means that it works, as before. That includes the words for a kind of job that
/// nobody has seen at rest.
fn rest(msg: &str) -> Option<Status> {
    let jobs = msg.strip_suffix(" still running")?;
    if let Some(tasks) = count(jobs, "background task").filter(|tasks| *tasks > 1) {
        return Some(Status::RestingBeside { tasks });
    }
    let is_known = match jobs.split_once(", ") {
        Some((shells, monitors)) => {
            count(shells, "shell").is_some() && count(monitors, "monitor").is_some()
        }
        None => ["shell", "monitor", "MCP task"]
            .iter()
            .any(|kind| count(jobs, kind).is_some()),
    };
    is_known.then_some(Status::Resting)
}

/// The number in "1 shell" or "2 shells".
fn count(jobs: &str, kind: &str) -> Option<u32> {
    let (number, name) = jobs.split_once(' ')?;
    if !number.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    let number = number.parse().ok().filter(|number| *number > 0)?;
    let singular = match number {
        1 => name,
        _ => name.strip_suffix('s')?,
    };
    (singular == kind).then_some(number)
}

pub(crate) fn report(value: Value) -> Result<(RecordId, Report)> {
    let record: Record = serde_json::from_value(value)?;
    let speaks_for_claude = record.id.is_empty() && record.effective_app == "claude-code";
    let rest = record
        .msg
        .as_str()
        .filter(|_| speaks_for_claude)
        .and_then(rest);
    let status = match record.state {
        State::Idle => Status::Idle,
        State::Working => rest.unwrap_or(Status::Working),
        State::Blocked { kind } => Status::Blocked { kind },
        State::Done => Status::Done,
        State::Error => Status::Error,
    };
    // Preserve subsecond ordering and normalize Rex's local UTC offset.
    let timestamp =
        OffsetDateTime::parse(&record.updated_at, &Rfc3339).map_err(|e| invalid(e.to_string()))?;
    let updated_at = u64::try_from(timestamp.unix_timestamp_nanos())
        .map_err(|_| invalid("Rex timestamp outside u64 nanoseconds"))?;
    Ok((record_id(&record.id), Report { status, updated_at }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn sample_launch() -> Launch {
        Launch {
            program: "claude".into(),
            args: vec!["--model".into(), "opus".into()],
            cwd: "/work".into(),
            env: BTreeMap::from([("FOO".into(), "bar".into())]),
            env_remove: BTreeSet::new(),
            key: "k1".into(),
        }
    }

    /// The main record of Claude Code 2.1.358 with one shell left, but for the fields given.
    fn reported(fields: Value) -> Status {
        let mut record = json!({
            "state": "working",
            "app": "claude-code",
            "effective_app": "claude-code",
            "msg": "1 shell still running",
            "updated_at": "2026-12-25T07:53:54.652776-06:00",
            "owner": { "pid": 1, "name": "claude" },
        });
        for (name, value) in fields.as_object().unwrap() {
            record[name] = value.clone();
        }
        report(record).unwrap().1.status
    }

    #[test]
    fn claude_code_rests_beside_its_jobs_only_in_its_own_words() {
        assert_eq!(reported(json!({})), Status::Resting);
        for jobs in [
            "2 shells",
            "1 monitor",
            "2 monitors",
            "1 shell, 1 monitor",
            "2 shells, 1 monitor",
            "1 shell, 2 monitors",
            "1 MCP task",
            "2 MCP tasks",
        ] {
            let msg = json!({ "msg": format!("{jobs} still running") });
            assert_eq!(reported(msg), Status::Resting, "{jobs}");
        }
        let unnamed = json!({ "msg": "3 background tasks still running" });
        assert_eq!(reported(unnamed), Status::RestingBeside { tasks: 3 });
        for fields in [
            json!({ "msg": null }),
            json!({ "msg": "" }),
            json!({ "msg": "waiting" }),
            json!({ "msg": "0 shells still running" }),
            json!({ "msg": "1 shells still running" }),
            json!({ "msg": "2 shell still running" }),
            json!({ "msg": "+2 shells still running" }),
            json!({ "msg": "Check that 1 shell still running" }),
            json!({ "msg": "1 shell still running, 1 agent" }),
            json!({ "msg": "1 agent still running" }),
            json!({ "msg": "1 background agent still running" }),
            json!({ "msg": "2 background agents still running" }),
            json!({ "msg": "1 background dynamic workflow still running" }),
            json!({ "msg": "1 cloud session still running" }),
            json!({ "msg": "1 shell, 1 background agent still running" }),
            json!({ "msg": "1 monitor, 1 shell still running" }),
            json!({ "msg": "1 shell, 1 monitor, 1 MCP task still running" }),
            json!({ "msg": "0 monitors still running" }),
            json!({ "msg": "1 background task still running" }),
            json!({ "msg": "0 background tasks still running" }),
            json!({ "msg": "background tasks still running" }),
            json!({ "msg": "2 background tasks" }),
            // The shell's own record.
            json!({ "id": "b5wsia321" }),
            json!({ "id": "b5wsia321", "msg": "2 background tasks still running" }),
            json!({ "effective_app": "codex" }),
            json!({ "effective_app": null }),
            json!({ "msg": 1 }),
        ] {
            assert_eq!(reported(fields.clone()), Status::Working, "{fields}");
        }
        assert_eq!(reported(json!({ "state": "done" })), Status::Done);
    }

    #[test]
    fn layout_leaves_command_unchanged_when_env_remove_is_empty() {
        let value = layout(&sample_launch(), None).unwrap();
        assert_eq!(
            value["block"]["options"]["command"],
            json!(["claude", "--model", "opus"])
        );
    }

    #[test]
    fn layout_prefixes_env_u_when_env_remove_is_non_empty() {
        let mut launch = sample_launch();
        launch.env_remove.insert("CLAUDE_CONFIG_DIR".into());
        launch.env_remove.insert("OTHER_VAR".into());
        let value = layout(&launch, None).unwrap();
        assert_eq!(
            value["block"]["options"]["command"],
            json!([
                "/usr/bin/env",
                "-u",
                "CLAUDE_CONFIG_DIR",
                "-u",
                "OTHER_VAR",
                "claude",
                "--model",
                "opus"
            ])
        );
    }
}
