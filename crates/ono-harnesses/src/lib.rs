//! Harness-specific launch and hooks, with lifecycle derived only from Rex reports.
pub mod event;

use crate::event::{Assignment, Harness, Lifecycle};
use ono_rex::{Change, Launch, Records};
use std::path::{Path, PathBuf};

pub struct LaunchRequest<'a> {
    pub cwd: &'a Path,
    pub prompt: Option<&'a str>,
    pub model: Option<&'a str>,
    /// Preallocated for a fresh launch (e.g. Claude --session-id).
    /// On resume the existing Conversation supplies the ID instead.
    pub conversation_id: Option<&'a str>,
    pub config_dir: &'a Path,
}

pub struct Conversation {
    pub id: String,
    pub transcript: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Moment {
    /// Includes resume, clear and compaction. Reinject even at the same revision.
    /// Pi's first before_agent_start after session_start or session_compact
    /// returns Start and also carries the submitted prompt.
    Start,
    /// Includes subsequent Pi before_agent_start hooks and agy's PreInvocation
    /// at invocationNum 0, which carries the prompt in lastUserInput.
    Prompt,
    Approval,
    /// Log and ignore before handling approvals, confirmation or context.
    Foreign {
        reason: String,
    },
    Other,
}

pub struct Approval {
    pub tool: String,
    pub description: String,
}

pub enum Decision {
    Allow,
    Deny,
}

pub enum Turn {
    Closed,
    Open,
    PossiblyOpen,
}

pub struct StatusState {
    pub records: Records,
    pub turn: Turn,
    pub gate_open: bool,
}

/// Gate inputs are recomputed even if no program report changed.
pub struct GateInputs {
    pub approval_pending: bool,
    pub delivery_free: bool,
}

pub enum Observation {
    Live(Change),
    Reconnected(Records),
    GateChanged,
}

pub trait HarnessAdapter {
    type Error: std::error::Error + Send + Sync + 'static;
    type Hook;

    fn harness(&self) -> Harness;
    fn launch(&self, request: LaunchRequest<'_>) -> Result<Launch, Self::Error>;
    fn resume(
        &self,
        request: LaunchRequest<'_>,
        conversation: &Conversation,
    ) -> Result<Launch, Self::Error>;
    fn parse_hook(&self, name: &str, payload: &[u8]) -> Result<Self::Hook, Self::Error>;
    fn moment(&self, hook: &Self::Hook) -> Moment;
    fn approval(&self, hook: &Self::Hook) -> Option<Approval>;
    fn approval_reply(&self, hook: &Self::Hook, decision: Decision)
    -> Result<Vec<u8>, Self::Error>;
    fn project_context(
        &self,
        hook: &Self::Hook,
        assignment: &Assignment,
    ) -> Result<Vec<u8>, Self::Error>;
    fn conversation_id<'a>(&self, hook: &'a Self::Hook) -> &'a str;
    fn transcript_path(&self, hook: &Self::Hook) -> Option<PathBuf>;
    /// Check every accepted hook regardless of Moment, including Start.
    /// Ignore foreign hooks and agent-generated task notifications.
    fn submitted_prompt<'a>(&self, hook: &'a Self::Hook) -> Option<&'a str>;

    /// Pure status table. onod supplies the previous state and numbers the output in order.
    /// After Ended, onod stops feeding this session (including a trailing BlockClosed).
    fn transition(
        previous: StatusState,
        observation: Observation,
        gate: GateInputs,
    ) -> (StatusState, Vec<Lifecycle>);
}
