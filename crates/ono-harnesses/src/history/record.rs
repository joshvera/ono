//! One line of a transcript, as far as a reader needs it. Everything else in it, such as
//! reasoning, tool results and system messages, goes no further than here.
use crate::{event::Harness, history::ToolStatus};
use serde_json::Value;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Record {
    /// A prompt of the top level. It ends the turn before it.
    Prompt(Prompt),
    /// What the harness put in by itself. It is a prompt if the turn was over, and
    /// context of that turn if not.
    Notice,
    /// A person typed it during a turn, and it became part of that turn.
    Aside(String),
    Answer(Answer),
    Results(Vec<(String, ToolStatus)>),
    /// The result of the next tool call that has none, in `agy`.
    Step(ToolStatus),
    /// Codex says itself where its turns begin and end.
    Begins(String),
    Ends(String),
    Other,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Prompt {
    /// Not if the harness wrote it.
    pub is_persons: bool,
    pub text: String,
    /// The harness's own ID of the prompt or its turn.
    pub native: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Answer {
    pub blocks: Vec<Block>,
    pub results: Vec<(String, ToolStatus)>,
    /// The agent rests after this one.
    pub ends: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Block {
    Text(String),
    Tool { name: String, status: Status },
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Status {
    Known(ToolStatus),
    /// Another line has the result under this ID.
    Of(String),
    /// Another line has it, and only the order tells which.
    InOrder,
}

/// Whether the line can matter for where a turn ends. The names are those of JSON
/// strings, so a line that only quotes one has backslashes before its quotation marks.
pub(super) fn may_bound(harness: Harness, line: &str) -> bool {
    let any = |names: &[&str]| names.iter().any(|name| line.contains(name));
    match harness {
        Harness::Claude => {
            any(&["\"assistant\""]) || any(&["\"user\""]) && !line.contains("\"tool_use_id\"")
        }
        Harness::Codex => any(&[
            "\"UserMessage\"",
            "\"task_started\"",
            "\"task_complete\"",
            "\"turn_aborted\"",
        ]),
        Harness::Agy => any(&[
            "\"USER_INPUT\"",
            "\"SYSTEM_MESSAGE\"",
            "\"PLANNER_RESPONSE\"",
        ]),
        Harness::Pi => any(&["\"user\"", "\"assistant\"", "\"custom_message\""]),
    }
}

/// None if the line cannot be read.
pub(super) fn parse(harness: Harness, conversation: &str, line: &str) -> Option<Record> {
    let line: Value = serde_json::from_str(line).ok()?;
    line.as_object()?;
    Some(match harness {
        Harness::Claude => claude(&line),
        Harness::Codex => codex(&line, conversation),
        Harness::Agy => agy(&line),
        Harness::Pi => pi(&line),
    })
}

/// The conversation that the file's first line names, where the format has one.
pub(super) fn names(harness: Harness, line: &str) -> Option<String> {
    let line: Value = serde_json::from_str(line).ok()?;
    let id = match harness {
        Harness::Codex if text(&line, "type") == Some("session_meta") => {
            text(&line["payload"], "id")
        }
        Harness::Pi if text(&line, "type") == Some("session") => text(&line, "id"),
        _ => None,
    };
    id.map(str::to_owned)
}

fn text<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value.get(name)?.as_str()
}
fn owned(value: &Value, name: &str) -> Option<String> {
    text(value, name).map(str::to_owned)
}
fn is(value: &Value, name: &str) -> bool {
    value.get(name).and_then(Value::as_bool) == Some(true)
}
fn blocks(content: &Value) -> &[Value] {
    content.as_array().map_or(&[], Vec::as_slice)
}
fn is_text(block: &Value) -> bool {
    matches!(
        text(block, "type"),
        Some("text" | "Text" | "input_text" | "output_text")
    )
}
/// A text, or a list with texts in it.
fn joined(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }
    let texts = blocks(content).iter().filter(|block| is_text(block));
    texts.filter_map(|block| text(block, "text")).collect()
}
fn result(is_error: bool) -> ToolStatus {
    if is_error {
        ToolStatus::Error
    } else {
        ToolStatus::Ok
    }
}

fn claude(line: &Value) -> Record {
    if ["isSidechain", "isMeta", "isCompactSummary"]
        .iter()
        .any(|name| is(line, name))
    {
        return Record::Other;
    }
    let message = &line["message"];
    let content = &message["content"];
    match text(line, "type") {
        Some("user") => {
            let results = claude_results(content);
            if !results.is_empty() {
                return Record::Results(results);
            }
            if line
                .get("interruptedMessageId")
                .is_some_and(|id| !id.is_null())
            {
                return Record::Other;
            }
            Record::Prompt(Prompt {
                is_persons: text(&line["origin"], "kind") == Some("human"),
                text: unpasted(&joined(content)).to_owned(),
                native: owned(line, "promptId"),
            })
        }
        Some("assistant") => {
            let mut answer = Answer {
                results: claude_results(content),
                ..Answer::default()
            };
            if let Some(text) = content.as_str() {
                answer.say(text);
            }
            for block in blocks(content) {
                match (text(block, "type"), text(block, "id")) {
                    (Some("text"), _) => answer.say(text(block, "text").unwrap_or_default()),
                    (Some("tool_use" | "server_tool_use"), Some(id)) => {
                        answer.call(text(block, "name"), Status::Of(id.to_owned()));
                    }
                    _ => {}
                }
            }
            // Each block has a line of its own, with the reason of the whole message.
            let stops = text(message, "stop_reason")
                .is_some_and(|reason| !matches!(reason, "tool_use" | "pause_turn"));
            answer.ends = stops && answer.has_text();
            Record::Answer(answer)
        }
        Some("attachment") => {
            let queued = &line["attachment"];
            let is_persons = text(queued, "type") == Some("queued_command")
                && text(&queued["origin"], "kind") == Some("human");
            if is_persons {
                Record::Aside(unpasted(&joined(&queued["prompt"])).to_owned())
            } else {
                Record::Other
            }
        }
        _ => Record::Other,
    }
}

fn claude_results(content: &Value) -> Vec<(String, ToolStatus)> {
    let results = blocks(content)
        .iter()
        .filter(|block| text(block, "type").is_some_and(|kind| kind.ends_with("tool_result")));
    results
        .filter_map(|block| Some((owned(block, "tool_use_id")?, result(is(block, "is_error")))))
        .collect()
}

/// Without the tag that Claude Code puts around a longer paste, if it is around all of it.
fn unpasted(text: &str) -> &str {
    let inner = || {
        let rest = text.trim().strip_prefix("<pasted_content id=\"")?;
        let (id, rest) = rest.split_once("\">\n")?;
        let is_id = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric());
        let rest = rest.strip_suffix("\">").filter(|_| is_id)?;
        rest.strip_suffix(id)?
            .strip_suffix("\n</pasted_content id=\"")
    };
    inner().unwrap_or(text)
}

/// Codex writes each message twice. Only `item_completed` is what the person saw.
fn codex(line: &Value, conversation: &str) -> Record {
    let event = &line["payload"];
    if text(line, "type") != Some("event_msg")
        || text(event, "thread_id").is_some_and(|thread| thread != conversation)
    {
        return Record::Other;
    }
    let turn = owned(event, "turn_id");
    match (text(event, "type"), turn) {
        (Some("task_started"), Some(turn)) => Record::Begins(turn),
        (Some("task_complete" | "turn_aborted"), Some(turn)) => Record::Ends(turn),
        (Some("item_completed"), native) => {
            let item = &event["item"];
            let mut answer = Answer::default();
            match text(item, "type") {
                Some("UserMessage") => {
                    return Record::Prompt(Prompt {
                        is_persons: true,
                        text: joined(&item["content"]),
                        native,
                    });
                }
                Some("AgentMessage") => answer.say(&joined(&item["content"])),
                Some("CommandExecution") => answer.call(Some("shell"), codex_status(item)),
                Some("FileChange") => answer.call(Some("apply_patch"), codex_status(item)),
                Some("McpToolCall") => {
                    let name = |of| text(item, of).unwrap_or("unknown");
                    let name = format!("mcp__{}__{}", name("server"), name("tool"));
                    answer.call(Some(&name), codex_status(item));
                }
                Some("FunctionCallOutput") => answer.call(text(item, "name"), codex_status(item)),
                Some("WebSearch") => answer.call(Some("web_search"), codex_status(item)),
                Some("Extension") => answer.call(text(item, "kind"), codex_status(item)),
                _ => return Record::Other,
            }
            Record::Answer(answer)
        }
        _ => Record::Other,
    }
}

fn codex_status(item: &Value) -> Status {
    let failed = item.get("exit_code").and_then(Value::as_i64);
    Status::Known(match text(item, "status") {
        Some("completed") => result(failed.is_some_and(|code| code != 0)),
        Some("failed" | "declined") => ToolStatus::Error,
        _ => ToolStatus::Unknown,
    })
}

fn agy(line: &Value) -> Record {
    let content = text(line, "content").unwrap_or_default();
    match text(line, "type") {
        Some("USER_INPUT") => Record::Prompt(Prompt {
            is_persons: true,
            text: requested(content).to_owned(),
            native: None,
        }),
        Some("SYSTEM_MESSAGE") => Record::Notice,
        Some("PLANNER_RESPONSE") => {
            let mut answer = Answer::default();
            answer.say(content);
            for call in blocks(&line["tool_calls"]) {
                answer.call(text(call, "name"), Status::InOrder);
            }
            answer.ends = blocks(&line["tool_calls"]).is_empty();
            Record::Answer(answer)
        }
        Some("GENERIC") => Record::Step(match text(line, "status") {
            Some("DONE") => ToolStatus::Ok,
            Some("ERROR") => ToolStatus::Error,
            _ => ToolStatus::Unknown,
        }),
        _ => Record::Other,
    }
}

/// `agy` puts the prompt into a tag, and what it adds itself behind that.
fn requested(text: &str) -> &str {
    let inner = || {
        let rest = text.strip_prefix("<USER_REQUEST>\n")?;
        Some(rest.rsplit_once("\n</USER_REQUEST>")?.0)
    };
    inner().unwrap_or(text)
}

fn pi(line: &Value) -> Record {
    let message = &line["message"];
    let content = &message["content"];
    match (text(line, "type"), text(message, "role")) {
        (Some("custom_message"), _) => Record::Notice,
        (Some("message"), Some("user")) => Record::Prompt(Prompt {
            is_persons: true,
            text: joined(content),
            native: None,
        }),
        (Some("message"), Some("assistant")) => {
            let mut answer = Answer::default();
            for block in blocks(content) {
                match (text(block, "type"), text(block, "id")) {
                    (Some("text"), _) => answer.say(text(block, "text").unwrap_or_default()),
                    (Some("toolCall"), Some(id)) => {
                        answer.call(text(block, "name"), Status::Of(id.to_owned()));
                    }
                    _ => {}
                }
            }
            answer.ends = text(message, "stopReason").is_some_and(|reason| reason != "toolUse");
            Record::Answer(answer)
        }
        (Some("message"), Some("toolResult")) => {
            let id = owned(message, "toolCallId");
            let status = result(is(message, "isError"));
            Record::Results(id.map(|id| (id, status)).into_iter().collect())
        }
        _ => Record::Other,
    }
}

impl Answer {
    fn say(&mut self, text: &str) {
        if !text.trim().is_empty() {
            self.blocks.push(Block::Text(text.to_owned()));
        }
    }
    fn call(&mut self, name: Option<&str>, status: Status) {
        // It comes from the model, so it can be anything.
        let name = name.unwrap_or("unknown").chars().take(100).collect();
        self.blocks.push(Block::Tool { name, status });
    }
    fn has_text(&self) -> bool {
        self.blocks.iter().any(|b| matches!(b, Block::Text(_)))
    }
}
