//! A hook payload after parsing. All four adapters produce the same type.
use crate::{Approval, Decision, Moment, event::FailureCause, failure::Report};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{fmt, path::PathBuf};

/// Where the conversation of a new agent comes from, if the hook at its start says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    New,
    /// It goes on from another one, under an ID of its own.
    Copy,
}

/// One accepted or foreign hook. Its fields are private so that only an
/// adapter's `parse_hook` can make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hook {
    pub(crate) event: String,
    pub(crate) conversation: String,
    pub(crate) transcript: Option<PathBuf>,
    pub(crate) moment: Moment,
    pub(crate) prompt: Option<String>,
    pub(crate) approval: Option<Approval>,
    pub(crate) resumed: bool,
    pub(crate) origin: Option<Origin>,
    pub(crate) native: Option<String>,
    pub(crate) failure: Option<Report>,
}

#[derive(Debug)]
pub enum HarnessError {
    /// The payload is not what this harness sends for the event.
    Payload {
        event: String,
        source: serde_json::Error,
    },
    /// The payload is for another event than the hook was installed for.
    WrongEvent {
        expected: String,
        found: String,
    },
    MissingConversation {
        event: String,
    },
    /// This hook cannot add project context.
    NoContext {
        event: String,
    },
    /// This hook asks for no approval that ono may answer.
    NoApproval {
        event: String,
    },
    /// The harness would cut the text off.
    ContextTooLong {
        length: usize,
        limit: usize,
    },
    ConfigDirNotAbsolute(PathBuf),
    InvalidConversationId(String),
    /// Only Claude Code takes an ID chosen by onod.
    ConversationIdNotSupported,
    /// Codex was given an effort for a conversation whose model cannot be read.
    UnknownModel,
}

impl fmt::Display for HarnessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Payload { event, source } => write!(f, "invalid {event} hook payload: {source}"),
            Self::WrongEvent { expected, found } => {
                write!(f, "expected a {expected} hook payload, found {found}")
            }
            Self::MissingConversation { event } => {
                write!(f, "the {event} hook payload has no conversation ID")
            }
            Self::NoContext { event } => write!(f, "the {event} hook cannot add project context"),
            Self::NoApproval { event } => write!(f, "the {event} hook asks for no approval"),
            Self::ContextTooLong { length, limit } => write!(
                f,
                "the project context has {length} characters, more than the limit of {limit}"
            ),
            Self::ConfigDirNotAbsolute(path) => write!(
                f,
                "the configuration directory {} is not absolute",
                path.display()
            ),
            Self::InvalidConversationId(id) => write!(f, "invalid conversation ID {id:?}"),
            Self::ConversationIdNotSupported => {
                write!(f, "this harness chooses its conversation ID itself")
            }
            Self::UnknownModel => write!(
                f,
                "the conversation's model is not known, and Codex would change it: give a model with the effort"
            ),
        }
    }
}

impl std::error::Error for HarnessError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Payload { source, .. } => Some(source),
            _ => None,
        }
    }
}

pub(crate) fn payload<'a, T: Deserialize<'a>>(
    event: &str,
    bytes: &'a [u8],
) -> Result<T, HarnessError> {
    serde_json::from_slice(bytes).map_err(|source| HarnessError::Payload {
        event: event.to_owned(),
        source,
    })
}

impl Hook {
    /// Checks what every payload has to say about itself.
    pub(crate) fn new(
        expected: &str,
        found: String,
        conversation: String,
        transcript: Option<PathBuf>,
        moment: Moment,
    ) -> Result<Self, HarnessError> {
        if found != expected {
            return Err(HarnessError::WrongEvent {
                expected: expected.to_owned(),
                found,
            });
        }
        if conversation.trim().is_empty() {
            return Err(HarnessError::MissingConversation { event: found });
        }
        Ok(Self {
            event: found,
            conversation,
            transcript: transcript.filter(|path| !path.as_os_str().is_empty()),
            moment,
            prompt: None,
            approval: None,
            resumed: false,
            origin: None,
            native: None,
            failure: None,
        })
    }

    /// Whether an older conversation goes on, perhaps in another tab than before.
    /// Only Codex's hooks are asked, since its tabs can share a daemon.
    pub fn resumed(&self) -> bool {
        self.resumed
    }

    /// Only Claude Code's hooks are asked, since it can move a session to another process.
    pub fn origin(&self) -> Option<Origin> {
        self.origin
    }

    /// The harness's own ID of the submitted prompt or its turn, which the transcript has
    /// too. Claude Code and Codex have one.
    pub fn native(&self) -> Option<&str> {
        self.native.as_deref()
    }

    /// Why the turn failed, if this hook says so. `now` is in seconds since 1970. Claude
    /// Code and Codex write it into the transcript instead.
    pub fn failure(&self, now: u64) -> Option<FailureCause> {
        self.failure.as_ref().map(|report| report.cause(now))
    }

    /// Start, clear and prompt hooks are the ones whose text reaches the model.
    pub(crate) fn takes_context(&self) -> Result<(), HarnessError> {
        match self.moment {
            Moment::Start | Moment::Clear | Moment::Prompt => Ok(()),
            _ => Err(HarnessError::NoContext {
                event: self.event.clone(),
            }),
        }
    }
}

/// `SessionStart` and `UserPromptSubmit` in Claude Code and Codex.
pub(crate) fn additional_context(hook: &Hook, text: String) -> Vec<u8> {
    json!({
        "hookSpecificOutput": {
            "hookEventName": hook.event,
            "additionalContext": text,
        }
    })
    .to_string()
    .into_bytes()
}

/// `PermissionRequest` in Claude Code and Codex.
pub(crate) fn permission_reply(hook: &Hook, decision: Decision) -> Result<Vec<u8>, HarnessError> {
    if hook.approval.is_none() {
        return Err(HarnessError::NoApproval {
            event: hook.event.clone(),
        });
    }
    let decision = match decision {
        Decision::Allow => json!({ "behavior": "allow" }),
        Decision::Deny => json!({ "behavior": "deny", "message": "Denied by the user in ono." }),
    };
    Ok(json!({
        "hookSpecificOutput": { "hookEventName": hook.event, "decision": decision }
    })
    .to_string()
    .into_bytes())
}

/// Every argument of the tool, so nothing is approved unseen. Continuation
/// lines are indented, so a value cannot pose as another argument.
pub(crate) fn describe(input: &Map<String, Value>) -> String {
    input
        .iter()
        .map(|(name, value)| {
            let value = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            format!("{name}: {}", value.replace('\n', "\n    "))
        })
        .collect::<Vec<_>>()
        .join("\n")
}
