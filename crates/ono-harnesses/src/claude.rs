//! Claude Code.
use crate::{
    Approval, Conversation, Decision, GateInputs, HarnessAdapter, LaunchRequest, Moment,
    Observation, StatusState, TurnInputs,
    context::assignment_text,
    event::{Assignment, Harness, Lifecycle},
    hook::{self, HarnessError, Hook, Origin},
    launch::{self, Command},
    status,
};
use ono_rex::Launch;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::{ffi::OsString, path::PathBuf};

/// Claude Code cuts longer hook context off.
const CONTEXT_LIMIT: usize = 10_000;

/// `config_dir` is `CLAUDE_CONFIG_DIR`.
#[derive(Debug, Clone)]
pub struct Claude {
    pub program: OsString,
    home: Option<PathBuf>,
}

impl Default for Claude {
    fn default() -> Self {
        Self {
            program: "claude".into(),
            home: None,
        }
    }
}

#[derive(Deserialize)]
struct Payload {
    background_tasks: Option<Vec<Value>>,
    hook_event_name: String,
    session_id: String,
    transcript_path: Option<PathBuf>,
    /// Set on every hook that runs inside a subagent.
    agent_id: Option<String>,
}

#[derive(Deserialize)]
struct SessionStart {
    source: String,
}

#[derive(Deserialize)]
struct UserPromptSubmit {
    prompt: String,
    prompt_id: Option<String>,
}

#[derive(Deserialize)]
struct PermissionRequest {
    tool_name: String,
    tool_input: Map<String, Value>,
}

/// A prompt without the two tags that Claude Code puts around a paste of more than a
/// few lines, if it begins with one. Anything else stays as it is.
fn as_typed(prompt: String) -> String {
    let unwrapped = || {
        let tag = prompt.strip_prefix("\n\n<pasted_content id=\"")?;
        let (id, rest) = tag.split_once("\">\n")?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let (text, after) = rest.split_once(&format!("</pasted_content id=\"{id}\">\n"))?;
        Some(format!("{text}{after}"))
    };
    unwrapped().unwrap_or(prompt)
}

impl Claude {
    /// Overrides the home directory used to detect `~/.claude` (mainly for tests).
    pub fn with_home(mut self, home: PathBuf) -> Self {
        self.home = Some(home);
        self
    }

    fn command(&self, request: &LaunchRequest<'_>) -> Result<Command, HarnessError> {
        let mut command = Command::new(&self.program, request)?;
        // Setting CLAUDE_CONFIG_DIR to ~/.claude makes Claude Code read
        // ~/.claude/.claude.json instead of ~/.claude.json, losing onboarding
        // and trusted-folder state. Unset it for the default directory so any
        // value inherited from the Rex server cannot leak into the tab.
        let home = self.home.clone().or_else(std::env::home_dir);
        let is_default = home.is_some_and(|home| {
            let default = home.join(".claude");
            let resolve = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
            resolve(request.config_dir) == resolve(&default)
        });
        if is_default {
            command = command.env_remove("CLAUDE_CONFIG_DIR");
        } else {
            command = command.env("CLAUDE_CONFIG_DIR", request.config_dir);
        }
        Ok(command)
    }
}

impl HarnessAdapter for Claude {
    type Error = HarnessError;
    type Hook = Hook;

    fn harness(&self) -> Harness {
        Harness::Claude
    }

    fn launch(&self, request: LaunchRequest<'_>) -> Result<Launch, HarnessError> {
        let id = request
            .conversation_id
            .map(launch::conversation_arg)
            .transpose()?;
        Ok(self
            .command(&request)?
            .option("--session-id", id)
            .option("--model", request.model)
            .effort("--effort", request.effort)
            .prompt(request.prompt)
            .finish())
    }

    fn resume(
        &self,
        request: LaunchRequest<'_>,
        conversation: &Conversation,
    ) -> Result<Launch, HarnessError> {
        Ok(self
            .command(&request)?
            .option("--resume", Some(launch::resumed(conversation)?))
            .option("--model", request.model)
            .effort("--effort", request.effort)
            .prompt(request.prompt)
            .finish())
    }

    fn parse_hook(&self, name: &str, payload: &[u8]) -> Result<Hook, HarnessError> {
        let common: Payload = hook::payload(name, payload)?;
        let mut parsed = Hook::new(
            name,
            common.hook_event_name,
            common.session_id,
            common.transcript_path,
            Moment::Other,
        )?;
        if let Some(agent) = common.agent_id {
            parsed.moment = Moment::Foreign {
                reason: format!("from subagent {agent}"),
            };
            return Ok(parsed);
        }
        match name {
            "Stop" => {
                parsed.moment = Moment::Stopped {
                    background: common.background_tasks.is_some_and(|jobs| !jobs.is_empty()),
                }
            }
            "SessionStart" => {
                let start: SessionStart = hook::payload(name, payload)?;
                parsed.moment = match start.source.as_str() {
                    "clear" => Moment::Clear,
                    _ => Moment::Start,
                };
                parsed.origin = match start.source.as_str() {
                    "startup" => Some(Origin::New),
                    "fork" => Some(Origin::Copy),
                    _ => None,
                };
            }
            "UserPromptSubmit" => {
                let submitted: UserPromptSubmit = hook::payload(name, payload)?;
                if submitted.prompt.starts_with("<task-notification>") {
                    parsed.moment = Moment::AgentPrompt;
                } else {
                    parsed.moment = Moment::Prompt;
                    parsed.prompt = Some(as_typed(submitted.prompt));
                    parsed.native = submitted.prompt_id;
                }
            }
            "PermissionRequest" => {
                let request: PermissionRequest = hook::payload(name, payload)?;
                // These two need an answer that allow and deny cannot give.
                if !matches!(
                    request.tool_name.as_str(),
                    "AskUserQuestion" | "ExitPlanMode"
                ) {
                    parsed.moment = Moment::Approval;
                    parsed.approval = Some(Approval {
                        tool: request.tool_name,
                        description: hook::describe(&request.tool_input),
                    });
                }
            }
            _ => {}
        }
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
        hook.takes_context()?;
        let text = assignment_text(assignment);
        let length = text.encode_utf16().count();
        if length > CONTEXT_LIMIT {
            return Err(HarnessError::ContextTooLong {
                length,
                limit: CONTEXT_LIMIT,
            });
        }
        Ok(hook::additional_context(hook, text))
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
        status::transition(Harness::Claude, previous, observation, turn, gate)
    }
}
