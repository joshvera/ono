//! `agy`, the Antigravity CLI.
use crate::{
    Approval, Conversation, Decision, GateInputs, HarnessAdapter, LaunchRequest, Moment,
    Observation, StatusState, TurnInputs,
    context::{assignment_text, has_assignment},
    event::{Assignment, Harness, Lifecycle},
    failure::{self, Report},
    hook::{self, HarnessError, Hook},
    launch::{self, Command},
    status,
};
use ono_rex::Launch;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

/// `agy` has no setting for its configuration, so `config_dir` is a whole `HOME`.
///
/// Keep one adapter, or clones of it, for `resume` and for the hooks: no hook
/// says that a conversation was resumed, so the adapter remembers it. If `onod`
/// restarts in between, the next prompt gets the assignment anyway: a resume opens
/// a new session, and no revision counts as injected there yet.
#[derive(Debug, Clone)]
pub struct Agy {
    program: OsString,
    /// Conversations that have not had their first model call since a resume.
    resumed: Arc<Mutex<BTreeSet<String>>>,
}

impl Default for Agy {
    fn default() -> Self {
        Self::new("agy")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    fully_idle: Option<bool>,
    hook_event_name: String,
    conversation_id: String,
    /// Subagents run the same hooks in the same tab. Only this tells them apart.
    root_conversation_id: String,
    transcript_path: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stop {
    // Of any type. If agy changes one, the hook still says that the turn stopped.
    termination_reason: Option<Value>,
    error: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreInvocation {
    invocation_num: u64,
    initial_num_steps: u64,
    last_user_input: String,
}

impl PreInvocation {
    /// Whatever is added to this call is summarized away with the rest.
    fn compacts(&self) -> bool {
        self.invocation_num == 0 && self.last_user_input.trim() == "/compact"
    }
}

impl Agy {
    pub fn new(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
            resumed: Arc::default(),
        }
    }

    fn mark_resumed(&self, conversation: &str) {
        self.resumed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(conversation.to_owned());
    }

    /// True once after each resume.
    fn take_resumed(&self, conversation: &str) -> bool {
        self.resumed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(conversation)
    }

    fn command(&self, request: &LaunchRequest<'_>) -> Result<Command, HarnessError> {
        Ok(Command::new(&self.program, request)?
            .env("HOME", request.config_dir)
            .option("--model", request.model)
            .effort("--effort", request.effort))
    }
}

/// `agy` calls this hook before every model call and says neither that it
/// compacted the conversation nor that it started the turn by itself. The
/// transcript, which is up to date at this point, shows both.
fn before_invocation(call: PreInvocation, transcript: Option<&Path>) -> (Moment, Option<String>) {
    let first = call.invocation_num == 0;
    if call.compacts() {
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
        let launch = self
            .command(&request)?
            .option("--conversation", Some(id))
            .option("--prompt-interactive", prompt(&request))
            .finish();
        // If the tab never opens, the mark only adds the assignment once more.
        self.mark_resumed(id);
        Ok(launch)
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
            "Stop" => {
                parsed.moment = Moment::Stopped {
                    background: common.fully_idle == Some(false),
                };
                let stop: Stop = hook::payload(name, payload)?;
                if stop.termination_reason.as_ref().and_then(Value::as_str) == Some("ERROR") {
                    let error = stop.error.as_ref().and_then(Value::as_str);
                    parsed.failure = Some(Report::Known(failure::of_agy(error)));
                }
            }
            // It carries the prompt too, but the PreInvocation that follows
            // is the one that confirms it.
            "SessionStart" => parsed.moment = Moment::Start,
            "PreInvocation" => {
                let call: PreInvocation = hook::payload(name, payload)?;
                let compacts = call.compacts();
                (parsed.moment, parsed.prompt) =
                    before_invocation(call, parsed.transcript.as_deref());
                // `/compact` takes no context, so the mark waits for the next call.
                if !compacts && self.take_resumed(&parsed.conversation) {
                    parsed.moment = Moment::Start;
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
