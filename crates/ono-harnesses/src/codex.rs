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
use serde::Deserialize;
use serde_json::{Map, Value};
use std::{ffi::OsString, path::PathBuf};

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
    model: Option<String>,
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
                let own = conversation.model.as_deref();
                Some(own.ok_or(HarnessError::UnknownModel)?)
            }
            (model, _) => model,
        };
        Ok(self
            .command(&request)?
            .arg("resume")
            .option("--model", model)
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
            common.transcript_path,
            Moment::Other,
        )?;
        parsed.model = common.model.filter(|model| !model.trim().is_empty());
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
