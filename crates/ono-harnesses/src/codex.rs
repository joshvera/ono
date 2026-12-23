//! Codex. Always with `--no-daemon`, so that its hooks descend from the tab.
use crate::{
    Approval, Conversation, Decision, GateInputs, HarnessAdapter, LaunchRequest, Moment,
    Observation, StatusState, TurnInputs,
    context::assignment_text,
    event::{Assignment, Harness, Lifecycle},
    hook::{self, HarnessError, Hook},
    launch::{self, Command},
    status,
};
use ono_rex::Launch;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// `config_dir` is `CODEX_HOME`.
#[derive(Debug, Clone)]
pub struct Codex {
    pub program: OsString,
}

impl Default for Codex {
    fn default() -> Self {
        Self {
            program: "codex".into(),
        }
    }
}

#[derive(Deserialize)]
struct Payload {
    hook_event_name: String,
    session_id: String,
    transcript_path: Option<PathBuf>,
    /// Set on every hook about or from a subagent.
    agent_id: Option<String>,
}

#[derive(Deserialize)]
struct SessionStart {
    source: String,
}

#[derive(Deserialize)]
struct UserPromptSubmit {
    prompt: String,
}

#[derive(Deserialize)]
struct PreToolUse {
    tool_name: String,
}

#[derive(Deserialize)]
struct PermissionRequest {
    tool_name: String,
    tool_input: Map<String, Value>,
}

/// The tool that asks a question and returns at once.
pub(crate) const QUESTION_TOOL: &str = "request_user_input_async";

impl Codex {
    fn command(&self, request: &LaunchRequest<'_>) -> Result<Command, HarnessError> {
        Ok(Command::new(&self.program, request)?
            .env("CODEX_HOME", request.config_dir)
            .arg("--no-daemon"))
    }
}

/// It has no flag of its own for it. The value is TOML.
fn effort(request: &LaunchRequest<'_>) -> Option<String> {
    let effort = request.effort?.as_str();
    Some(format!("model_reasoning_effort=\"{effort}\""))
}

/// A line of the transcript. Its payload is looked at only if the kind can name a model.
#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    payload: Option<Value>,
}
#[derive(Deserialize)]
struct SessionMeta {
    id: String,
}
#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
}
#[derive(Deserialize)]
struct SettingsApplied {
    thread_id: String,
    thread_settings: Settings,
}
/// Also what matters of a `turn_context`.
#[derive(Deserialize)]
struct Settings {
    model: String,
}

/// How much of the transcript's end is read at first, and at most.
const TAIL: u64 = 1024 * 1024;
const MAX_TAIL: u64 = 64 * TAIL;
/// The first line has the instructions in it.
const MAX_FIRST_LINE: u64 = 16 * 1024 * 1024;

/// The model that the conversation used last. Codex writes it down whoever runs it, so
/// this also knows of other tabs, and of changes while onod was not running. Codex does
/// not promise this format, so anything unexpected is an error and never an older model.
fn model_of(conversation: &str, transcript: &Path, home: &Path) -> io::Result<String> {
    let mut file = File::open(inside(home, transcript)?)?;
    let mut first = Vec::new();
    BufReader::new((&file).take(MAX_FIRST_LINE)).read_until(b'\n', &mut first)?;
    let first: Line = serde_json::from_slice(&first)?;
    if first.kind != "session_meta" || details::<SessionMeta>(first)?.id != conversation {
        return Err(unexpected("the transcript of another conversation"));
    }

    let length = file.metadata()?.len();
    let mut tail = TAIL;
    loop {
        let start = length.saturating_sub(tail);
        file.seek(SeekFrom::Start(start))?;
        let mut text = Vec::new();
        (&file).take(length - start).read_to_end(&mut text)?;
        let Some(mut lines) = text.strip_suffix(b"\n") else {
            return Err(unexpected("the last line is not complete"));
        };
        if start > 0 {
            // Only the first line can be cut off here. Any other has to be sound.
            let end = lines.iter().position(|byte| *byte == b'\n');
            lines = end.map_or(&[], |end| &lines[end + 1..]);
        }
        if !lines.is_empty() {
            for line in lines.rsplit(|byte| *byte == b'\n') {
                if let Some(model) = named(conversation, line)? {
                    return Ok(model);
                }
            }
        }
        if start == 0 || tail >= MAX_TAIL {
            return Err(unexpected("no line names a model"));
        }
        tail *= 8;
    }
}

/// The real path of the transcript, if Codex would find it there with this home. The
/// folder with the sessions can itself be a link.
fn inside(home: &Path, transcript: &Path) -> io::Result<PathBuf> {
    let path = fs::canonicalize(transcript)?;
    let holds = |folder: &Path| fs::canonicalize(folder).is_ok_and(|real| path.starts_with(real));
    if !fs::metadata(&path)?.is_file() || !(holds(home) || holds(&home.join("sessions"))) {
        return Err(unexpected("no transcript in this home"));
    }
    Ok(path)
}

/// None if this line is about something else. There is one for each turn, and one for
/// each change of the settings.
fn named(conversation: &str, line: &[u8]) -> io::Result<Option<String>> {
    let line: Line = serde_json::from_slice(line)?;
    let model = match line.kind.as_str() {
        "turn_context" => details::<Settings>(line)?.model,
        "event_msg" => {
            let payload = line.payload.unwrap_or_default();
            if Event::deserialize(&payload)?.kind != "thread_settings_applied" {
                return Ok(None);
            }
            let applied = SettingsApplied::deserialize(payload)?;
            if applied.thread_id != conversation {
                return Ok(None);
            }
            applied.thread_settings.model
        }
        _ => return Ok(None),
    };
    if model.trim().is_empty() {
        return Err(unexpected("a model without a name"));
    }
    Ok(Some(model))
}

fn details<T: DeserializeOwned>(line: Line) -> io::Result<T> {
    Ok(T::deserialize(line.payload.unwrap_or_default())?)
}

fn unexpected(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

impl HarnessAdapter for Codex {
    type Error = HarnessError;
    type Hook = Hook;

    fn harness(&self) -> Harness {
        Harness::Codex
    }

    fn launch(&self, request: LaunchRequest<'_>) -> Result<Launch, HarnessError> {
        launch::chooses_own_id(&request)?;
        Ok(self
            .command(&request)?
            .option("--model", request.model)
            .option("-c", effort(&request).as_deref())
            .prompt(request.prompt)
            .finish())
    }

    fn resume(
        &self,
        request: LaunchRequest<'_>,
        conversation: &Conversation,
    ) -> Result<Launch, HarnessError> {
        let id = launch::resumed(conversation)?;
        // With only an effort it goes back to the model in its configuration file.
        let model = match (request.model, request.effort) {
            (None, Some(_)) => {
                let own = conversation.transcript.as_deref();
                let own = own.and_then(|path| model_of(id, path, request.config_dir).ok());
                Some(own.ok_or(HarnessError::UnknownModel)?)
            }
            (model, _) => model.map(str::to_owned),
        };
        Ok(self
            .command(&request)?
            .arg("resume")
            .option("--model", model.as_deref())
            .option("-c", effort(&request).as_deref())
            .arg(id)
            .prompt(request.prompt)
            .finish())
    }

    fn parse_hook(&self, name: &str, payload: &[u8]) -> Result<Hook, HarnessError> {
        let common: Payload = hook::payload(name, payload)?;
        let mut parsed = Hook::new(
            name,
            common.hook_event_name,
            common.session_id,
            // When a subagent starts, this is its own.
            common.transcript_path.filter(|_| common.agent_id.is_none()),
            Moment::Other,
        )?;
        parsed.moment = match (name, common.agent_id) {
            ("SubagentStart", Some(agent_id)) => Moment::SubagentStarted { agent_id },
            ("SubagentStop", Some(agent_id)) => Moment::SubagentStopped { agent_id },
            (_, Some(agent)) => Moment::Foreign {
                reason: format!("from subagent {agent}"),
            },
            ("SessionStart", None) => {
                let start: SessionStart = hook::payload(name, payload)?;
                parsed.resumed = start.source == "resume";
                match start.source.as_str() {
                    "clear" => Moment::Clear,
                    _ => Moment::Start,
                }
            }
            ("UserPromptSubmit", None) => {
                let submitted: UserPromptSubmit = hook::payload(name, payload)?;
                parsed.prompt = Some(submitted.prompt);
                Moment::Prompt
            }
            ("PreToolUse", None) => {
                let call: PreToolUse = hook::payload(name, payload)?;
                if call.tool_name == QUESTION_TOOL {
                    Moment::QuestionAsked
                } else {
                    Moment::Other
                }
            }
            ("PermissionRequest", None) => {
                let request: PermissionRequest = hook::payload(name, payload)?;
                parsed.approval = Some(Approval {
                    tool: request.tool_name,
                    description: hook::describe(&request.tool_input),
                });
                Moment::Approval
            }
            _ => Moment::Other,
        };
        Ok(parsed)
    }

    fn moment(&self, hook: &Hook) -> Moment {
        hook.moment.clone()
    }

    fn approval(&self, hook: &Hook) -> Option<Approval> {
        hook.approval.clone()
    }

    fn approval_reply(&self, hook: &Hook, decision: Decision) -> Result<Vec<u8>, HarnessError> {
        hook::permission_reply(hook, decision)
    }

    fn project_context(
        &self,
        hook: &Hook,
        assignment: &Assignment,
    ) -> Result<Vec<u8>, HarnessError> {
        // Codex moves long text to a file by itself.
        hook.takes_context()?;
        Ok(hook::additional_context(hook, assignment_text(assignment)))
    }

    fn conversation_id<'a>(&self, hook: &'a Hook) -> &'a str {
        &hook.conversation
    }

    fn transcript_path(&self, hook: &Hook) -> Option<PathBuf> {
        hook.transcript.clone()
    }

    fn submitted_prompt<'a>(&self, hook: &'a Hook) -> Option<&'a str> {
        hook.prompt.as_deref()
    }

    fn transition(
        previous: StatusState,
        observation: Observation,
        turn: TurnInputs,
        gate: GateInputs,
    ) -> (StatusState, Vec<Lifecycle>) {
        status::transition(Harness::Codex, previous, observation, turn, gate)
    }
}
