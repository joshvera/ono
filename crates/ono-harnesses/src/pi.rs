//! Pi. Its hooks come from the extension that the installer writes.
use crate::{
    Approval, Conversation, Decision, GateInputs, HarnessAdapter, LaunchRequest, Moment,
    Observation, StatusState, TurnInputs,
    context::assignment_text,
    event::{Assignment, Harness, Lifecycle},
    failure::{Answer, Report},
    hook::{self, HarnessError, Hook},
    launch::{self, Command},
    status,
};
use ono_rex::Launch;
use serde::Deserialize;
use serde_json::json;
use std::{ffi::OsString, path::PathBuf};

/// `config_dir` is a whole `HOME`, as for `agy`.
#[derive(Debug, Clone)]
pub struct Pi {
    pub program: OsString,
}

impl Default for Pi {
    fn default() -> Self {
        Self {
            program: "pi".into(),
        }
    }
}

/// What `extension.ts` sends before each run.
#[derive(Deserialize)]
struct Payload {
    hook_event_name: String,
    session_id: String,
    transcript_path: Option<PathBuf>,
    /// None when an extension's message, not a person, started the run.
    prompt: Option<String>,
    /// The first run since the session started or was compacted.
    start: bool,
}

/// What it sends once a run has failed and Pi does not try again.
#[derive(Deserialize)]
struct Settled {
    hook_event_name: String,
    session_id: String,
    transcript_path: Option<PathBuf>,
    answer: Answer,
}

pub(crate) const HOOK_EVENT: &str = "before_agent_start";
const FAILURE_EVENT: &str = "agent_settled";

impl Pi {
    fn command(&self, request: &LaunchRequest<'_>) -> Result<Command, HarnessError> {
        Ok(Command::new(&self.program, request)?
            .env("HOME", request.config_dir)
            // It wins over HOME, so an inherited one would lead back to the
            // default directory.
            .env("PI_CODING_AGENT_DIR", &request.config_dir.join(".pi/agent"))
            .option("--model", request.model)
            .effort("--thinking", request.effort))
    }
}

impl HarnessAdapter for Pi {
    type Error = HarnessError;
    type Hook = Hook;

    fn harness(&self) -> Harness {
        Harness::Pi
    }

    fn launch(&self, request: LaunchRequest<'_>) -> Result<Launch, HarnessError> {
        launch::chooses_own_id(&request)?;
        Ok(self
            .command(&request)?
            .prompt(text_prompt(&request).as_deref())
            .finish())
    }

    fn resume(
        &self,
        request: LaunchRequest<'_>,
        conversation: &Conversation,
    ) -> Result<Launch, HarnessError> {
        let command = self.command(&request)?.arg("--session");
        let command = match &conversation.transcript {
            Some(file) => command.arg(file),
            None => command.arg(launch::resumed(conversation)?),
        };
        Ok(command.prompt(text_prompt(&request).as_deref()).finish())
    }

    fn parse_hook(&self, name: &str, payload: &[u8]) -> Result<Hook, HarnessError> {
        if name == FAILURE_EVENT {
            let settled: Settled = hook::payload(name, payload)?;
            let mut parsed = Hook::new(
                name,
                settled.hook_event_name,
                settled.session_id,
                settled.transcript_path,
                Moment::Other,
            )?;
            parsed.failure = Some(Report::Answer(settled.answer));
            return Ok(parsed);
        }
        let payload: Payload = hook::payload(name, payload)?;
        let moment = match (&payload.prompt, payload.start) {
            _ if name != HOOK_EVENT => Moment::Other,
            (_, true) => Moment::Start,
            (Some(_), false) => Moment::Prompt,
            (None, false) => Moment::AgentPrompt,
        };
        let mut parsed = Hook::new(
            name,
            payload.hook_event_name,
            payload.session_id,
            payload.transcript_path,
            moment,
        )?;
        parsed.prompt = payload.prompt;
        Ok(parsed)
    }

    fn moment(&self, hook: &Hook) -> Moment {
        hook.moment.clone()
    }

    fn approval(&self, hook: &Hook) -> Option<Approval> {
        hook.approval.clone()
    }

    fn approval_reply(&self, hook: &Hook, decision: Decision) -> Result<Vec<u8>, HarnessError> {
        // Pi asks for no permissions.
        let _ = decision;
        Err(HarnessError::NoApproval {
            event: hook.event.clone(),
        })
    }

    fn project_context(
        &self,
        hook: &Hook,
        assignment: &Assignment,
    ) -> Result<Vec<u8>, HarnessError> {
        hook.takes_context()?;
        // A message, not `systemPrompt`, so that the cached prefix stays valid.
        Ok(json!({
            "message": {
                "customType": "ono-assignment",
                "content": assignment_text(assignment),
                "display": true,
            }
        })
        .to_string()
        .into_bytes())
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
        status::transition(Harness::Pi, previous, observation, turn, gate)
    }
}

/// Pi reads an argument that starts with `@` as a file, even after `--`.
fn text_prompt(request: &LaunchRequest<'_>) -> Option<String> {
    request.prompt.map(|prompt| {
        if prompt.starts_with('@') {
            format!(" {prompt}")
        } else {
            prompt.to_owned()
        }
    })
}
