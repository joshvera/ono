//! `agy`, the Antigravity CLI.
use crate::{
    Approval, Conversation, Decision, GateInputs, HarnessAdapter, LaunchRequest, Moment,
    Observation, StatusState, TurnInputs,
    context::{assignment_text, has_assignment},
    event::{Assignment, Harness, Lifecycle},
    hook::{self, HarnessError, Hook},
    launch::{self, Command},
    status,
};
use ono_rex::Launch;
use serde::Deserialize;
use serde_json::json;
use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

/// `agy` has no setting for its configuration, so `config_dir` is a whole `HOME`.
#[derive(Debug, Clone)]
pub struct Agy {
    pub program: OsString,
}

impl Default for Agy {
    fn default() -> Self {
        Self {
            program: "agy".into(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    hook_event_name: String,
    conversation_id: String,
    /// Subagents run the same hooks in the same tab. Only this tells them apart.
    root_conversation_id: String,
    transcript_path: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreInvocation {
    invocation_num: u64,
    initial_num_steps: u64,
    last_user_input: String,
}

impl Agy {
    fn command(&self, request: &LaunchRequest<'_>) -> Result<Command, HarnessError> {
        Ok(Command::new(&self.program, request)?
            .env("HOME", request.config_dir)
            .option("--model", request.model))
    }
}

/// `agy` calls this hook before every model call and says neither that it
/// compacted the conversation nor that it started the turn by itself. The
/// transcript, which is up to date at this point, shows both.
fn before_invocation(call: PreInvocation, transcript: Option<&Path>) -> (Moment, Option<String>) {
    let first = call.invocation_num == 0;
    if first && call.last_user_input.trim() == "/compact" {
        // Whatever is added now is summarized away with the rest.
        return (Moment::Other, Some(call.last_user_input));
    }
    let history = transcript.and_then(|path| History::read(path, call.initial_num_steps).ok());
    if !first {
        let compacted = history.is_some_and(|history| history.context == Context::Compacted);
        let moment = if compacted {
            Moment::Start
        } else {
            Moment::Other
        };
        return (moment, None);
    }
    // Without the transcript, add the assignment twice rather than not at all,
    // and let a prompt count as one.
    let Some(history) = history else {
        return (Moment::Start, Some(call.last_user_input));
    };
    // After a subagent has finished, `lastUserInput` is still the old prompt.
    let prompt = history.prompted.then_some(call.last_user_input);
    let moment = match (history.context, &prompt) {
        (Context::Missing | Context::Compacted, _) => Moment::Start,
        (Context::Present, Some(_)) => Moment::Prompt,
        (Context::Present, None) => Moment::AgentPrompt,
    };
    (moment, prompt)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Context {
    /// An assignment was added and is still there.
    Present,
    /// A compaction came after the last one.
    Compacted,
    /// None was ever added.
    Missing,
}

struct History {
    /// A person's prompt started this turn.
    prompted: bool,
    context: Context,
}

#[derive(Deserialize)]
struct Step {
    step_index: u64,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    content: Option<String>,
}

const MAX_TRANSCRIPT: u64 = 64 * 1024 * 1024;

impl History {
    fn read(path: &Path, initial_num_steps: u64) -> io::Result<Self> {
        let file = fs::metadata(path)?;
        if !file.is_file() || file.len() > MAX_TRANSCRIPT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a transcript of a readable size",
            ));
        }
        let text = fs::read(path)?;
        let last = initial_num_steps.checked_sub(1);
        let mut prompted = None;
        let mut context = None;
        // From the end, since both answers are usually in the last few steps.
        // A step still being written does not parse and is skipped.
        for step in text
            .rsplit(|byte| *byte == b'\n')
            .filter_map(|line| serde_json::from_slice::<Step>(line).ok())
        {
            if Some(step.step_index) == last {
                prompted = Some(step.kind == "USER_INPUT");
            }
            if context.is_none() {
                context = match step.kind.as_str() {
                    // First, since a summary may quote the assignment.
                    "CHECKPOINT" => Some(Context::Compacted),
                    "SYSTEM_MESSAGE" | "USER_INPUT"
                        if step.content.as_deref().is_some_and(has_assignment) =>
                    {
                        Some(Context::Present)
                    }
                    _ => None,
                };
            }
            if prompted.is_some() && context.is_some() {
                break;
            }
        }
        Ok(Self {
            // Not finding the step proves nothing, so the prompt counts.
            prompted: prompted.unwrap_or(true),
            context: context.unwrap_or(Context::Missing),
        })
    }
}

impl HarnessAdapter for Agy {
    type Error = HarnessError;
    type Hook = Hook;

    fn harness(&self) -> Harness {
        Harness::Agy
    }

    fn launch(&self, request: LaunchRequest<'_>) -> Result<Launch, HarnessError> {
        launch::chooses_own_id(&request)?;
        Ok(self
            .command(&request)?
            .option("--prompt-interactive", prompt(&request))
            .finish())
    }

    fn resume(
        &self,
        request: LaunchRequest<'_>,
        conversation: &Conversation,
    ) -> Result<Launch, HarnessError> {
        let id = launch::resumed(conversation)?;
        Ok(self
            .command(&request)?
            .option("--conversation", Some(id))
            .option("--prompt-interactive", prompt(&request))
            .finish())
    }

    fn parse_hook(&self, name: &str, payload: &[u8]) -> Result<Hook, HarnessError> {
        let common: Payload = hook::payload(name, payload)?;
        let foreign = common.root_conversation_id != common.conversation_id;
        let mut parsed = Hook::new(
            name,
            common.hook_event_name,
            common.conversation_id,
            common.transcript_path,
            Moment::Other,
        )?;
        if foreign {
            parsed.moment = Moment::Foreign {
                reason: format!("from a subagent of {}", common.root_conversation_id),
            };
            return Ok(parsed);
        }
        match name {
            // It carries the prompt too, but the PreInvocation that follows
            // is the one that confirms it.
            "SessionStart" => parsed.moment = Moment::Start,
            "PreInvocation" => {
                let call: PreInvocation = hook::payload(name, payload)?;
                (parsed.moment, parsed.prompt) =
                    before_invocation(call, parsed.transcript.as_deref());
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
        // Its PreToolUse hook runs before every tool and does not say whether agy
        // is about to ask, so its questions stay in the tab.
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
        // Any other key, such as `additionalContext`, voids the whole answer.
        Ok(json!({
            "injectSteps": [
                { "systemMessage": { "systemMessage": assignment_text(assignment) } }
            ]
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
        status::transition(Harness::Agy, previous, observation, turn, gate)
    }
}

/// The flag takes the next argument whatever it looks like.
fn prompt<'a>(request: &LaunchRequest<'a>) -> Option<&'a str> {
    request.prompt.filter(|prompt| !prompt.trim().is_empty())
}
