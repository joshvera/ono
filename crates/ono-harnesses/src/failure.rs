//! Why a turn failed, from what each harness writes or sends (RFD 0008, section 1).
//!
//! A provider's message is text from outside, so it goes no further than this file: only
//! a `FailureCause` leaves it. The formats are not documented. What cannot be read is no
//! evidence, and an error of a kind that is not known is `Other`.
use crate::event::{FailureCause, Harness, ResetsAt};
use serde::Deserialize;
use serde_json::Value;
use std::io::{self, Read, Seek, SeekFrom};

/// How much of the transcript's end is read at first, and at most.
const TAIL: u64 = 1024 * 1024;
const MAX_TAIL: u64 = 8 * TAIL;

/// What the transcript says by now about why a turn failed, or None. `native` is the
/// harness's own ID of the turn or its prompt, and `now` is in seconds since 1970. agy and
/// Pi tell it in a hook.
pub fn in_transcript(
    harness: Harness,
    transcript: &mut (impl Read + Seek),
    native: &str,
    now: u64,
) -> io::Result<Option<FailureCause>> {
    let length = transcript.seek(SeekFrom::End(0))?;
    let mut tail = TAIL;
    loop {
        let start = length.saturating_sub(tail);
        transcript.seek(SeekFrom::Start(start))?;
        let mut text = Vec::new();
        transcript.take(length - start).read_to_end(&mut text)?;
        let lines = lines(&text, start > 0);
        let found = match harness {
            Harness::Claude => in_claude(lines, native, now),
            Harness::Codex => in_codex(lines, native, now),
            Harness::Agy | Harness::Pi => return Ok(None),
        };
        if found.saw_turn || start == 0 || tail >= MAX_TAIL {
            return Ok(found.cause);
        }
        tail = MAX_TAIL;
    }
}

/// Without a first line that is cut off, and a last one that is still being written.
fn lines(text: &[u8], is_cut: bool) -> impl Iterator<Item = &[u8]> {
    let end = text.iter().rposition(|byte| *byte == b'\n').unwrap_or(0);
    text[..end]
        .split(|byte| *byte == b'\n')
        .skip(usize::from(is_cut))
}

#[derive(Default)]
struct Found {
    /// Whether the turn, or enough of it, is in what was read.
    saw_turn: bool,
    cause: Option<FailureCause>,
}

fn usage_limit(resets_at: Option<u64>, now: u64) -> FailureCause {
    FailureCause::UsageLimit {
        resets_at: resets_at.and_then(|at| ResetsAt::new(at, now)),
    }
}

// ─── Claude Code ─────────────────────────────────────────────────────────────

/// Of the fields whose form could change, only the kind and the IDs have a type here.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeLine {
    #[serde(rename = "type")]
    kind: String,
    is_sidechain: Option<bool>,
    prompt_id: Option<String>,
    is_api_error_message: Option<bool>,
    #[serde(default)]
    api_error: Value,
    #[serde(default)]
    api_error_status: Value,
    #[serde(default)]
    quota_limits: Value,
}

/// The error is the turn's own if it is the last thing in it. It has no ID, but the
/// prompt and the results of tools have the prompt's.
fn in_claude<'a>(lines: impl Iterator<Item = &'a [u8]>, native: &str, now: u64) -> Found {
    let mut found = Found::default();
    let mut is_in_turn = false;
    for line in lines {
        let Ok(line) = serde_json::from_slice::<ClaudeLine>(line) else {
            continue;
        };
        if line.is_sidechain == Some(true) {
            continue;
        }
        match (line.kind.as_str(), &line.prompt_id) {
            ("user", Some(prompt)) => {
                is_in_turn = prompt == native;
                if is_in_turn {
                    found.saw_turn = true;
                    found.cause = None;
                }
            }
            ("assistant", _) if is_in_turn => {
                let is_error = line.is_api_error_message == Some(true);
                found.cause = is_error.then(|| claude_cause(&line, now));
            }
            _ => {}
        }
    }
    found
}

fn claude_cause(line: &ClaudeLine, now: u64) -> FailureCause {
    match (line.api_error.as_str(), line.api_error_status.as_u64()) {
        (Some("usage_limit_reached"), _) => {
            usage_limit(line.quota_limits["resetsAt"].as_u64(), now)
        }
        (_, Some(401)) => FailureCause::Auth,
        (_, Some(429 | 529)) => FailureCause::Overloaded,
        (Some("connection_failed"), _) => FailureCause::Connection,
        _ => FailureCause::Other,
    }
}

// ─── Codex ───────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct CodexLine {
    #[serde(rename = "type")]
    kind: String,
    payload: CodexEvent,
}

#[derive(Deserialize)]
struct CodexEvent {
    #[serde(rename = "type")]
    kind: Option<String>,
    turn_id: Option<String>,
    #[serde(default)]
    error: Value,
    #[serde(default)]
    rate_limits: Value,
}

fn in_codex<'a>(lines: impl Iterator<Item = &'a [u8]>, native: &str, now: u64) -> Found {
    let mut found = Found::default();
    let mut is_in_turn = false;
    // Of this turn's last answer. The record does not name its turn.
    let mut limits = Value::Null;
    for line in lines {
        let Ok(CodexLine { kind, payload }) = serde_json::from_slice(line) else {
            continue;
        };
        if kind != "event_msg" {
            continue;
        }
        let is_own = payload.turn_id.as_deref() == Some(native);
        match payload.kind.as_deref() {
            Some("task_started") => {
                is_in_turn = is_own;
                if is_own {
                    found = Found {
                        saw_turn: true,
                        cause: None,
                    };
                    limits = Value::Null;
                }
            }
            Some("token_count") if is_in_turn && !payload.rate_limits.is_null() => {
                limits = payload.rate_limits;
            }
            Some("task_complete") => {
                if is_own && !payload.error.is_null() {
                    let info = &payload.error["codex_error_info"];
                    found.cause = Some(codex_cause(info, &limits, now));
                }
                is_in_turn = false;
            }
            _ => {}
        }
    }
    found
}

/// A name, or an object with the name as its only key and a status below it.
fn codex_cause(info: &Value, limits: &Value, now: u64) -> FailureCause {
    let (name, status) = match info {
        Value::String(name) => (name.as_str(), None),
        Value::Object(fields) => match fields.iter().next() {
            Some((name, details)) => (name.as_str(), details["http_status_code"].as_u64()),
            None => return FailureCause::Other,
        },
        _ => return FailureCause::Other,
    };
    match (name, status) {
        ("usage_limit_exceeded", _) => usage_limit(used_up_until(limits), now),
        ("unauthorized", _) | (_, Some(401)) => FailureCause::Auth,
        ("server_overloaded" | "rate_limit_exceeded", _) | (_, Some(429 | 503)) => {
            FailureCause::Overloaded
        }
        ("http_connection_failed", None) => FailureCause::Connection,
        (name, None) if name.starts_with("response_stream_") => FailureCause::Connection,
        _ => FailureCause::Other,
    }
}

/// The work can go on once every window that is used up has ended.
fn used_up_until(limits: &Value) -> Option<u64> {
    ["primary", "secondary"]
        .into_iter()
        .map(|name| &limits[name])
        .filter(|window| window["used_percent"].as_f64().is_some_and(|p| p >= 100.0))
        .filter_map(|window| window["resets_at"].as_u64())
        .max()
}

// ─── agy ─────────────────────────────────────────────────────────────────────

/// What the `Stop` hook says of a turn that ended with an error. It has only text, so
/// fixed words are looked for at fixed places. A provider could write them into its
/// message, and would cause a wrong kind and nothing more.
pub(crate) fn of_agy(error: Option<&str>) -> FailureCause {
    let error = error.unwrap_or_default();
    let error = error
        .strip_prefix("generating and executing: ")
        .unwrap_or(error);
    if error.starts_with("doRequest: error sending request") {
        return FailureCause::Connection;
    }
    let status = error.strip_prefix("Error ");
    let status = status.and_then(|rest| rest.split_once(',')).map(|(s, _)| s);
    let details = error.rsplit_once(", Details: ").map_or("", |(_, d)| d);
    let is_used_up = details
        .split(|c: char| c.is_whitespace() || "[]".contains(c))
        .any(|word| word == "reason:QUOTA_EXHAUSTED");
    match status {
        Some("429") if is_used_up => FailureCause::UsageLimit { resets_at: None },
        Some("401") => FailureCause::Auth,
        Some("429" | "503") => FailureCause::Overloaded,
        _ => FailureCause::Other,
    }
}

// ─── Pi ──────────────────────────────────────────────────────────────────────

/// What a hook says of a turn that failed. Only whoever takes it knows the time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Report {
    Known(FailureCause),
    /// The provider's answer to the last request of the turn.
    Answer(Answer),
}

/// What `extension.ts` sends.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Answer {
    status: u16,
    /// The provider's header says that a usage limit is why.
    limited: bool,
    resets_at: Option<u64>,
}

impl Report {
    pub(crate) fn cause(&self, now: u64) -> FailureCause {
        let answer = match self {
            Self::Known(cause) => return *cause,
            Self::Answer(answer) => answer,
        };
        match answer.status {
            429 if answer.limited => usage_limit(answer.resets_at, now),
            401 => FailureCause::Auth,
            429 | 503 | 529 => FailureCause::Overloaded,
            _ => FailureCause::Other,
        }
    }
}
