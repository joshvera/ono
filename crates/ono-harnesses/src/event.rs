//! Host/worker JSON contract. Only onod assigns event IDs and per-session sequences.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Event {
    pub id: String,
    pub session: String,
    pub sequence: u32,
    pub event: Lifecycle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Lifecycle {
    Ready,
    Working,
    // None identifies the main record. Other IDs and kinds come from the program.
    Blocked { on: String, record: Option<String> },
    Unblocked { record: Option<String> },
    TurnEnded { outcome: Outcome },
    Ended { reason: EndReason, stranded: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    Errored,
    Interrupted,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    Normal,
    Crashed,
    HostRebooted,
}

/// Retry the same attempt until a final answer. Resend and release allocate fresh IDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Delivery {
    pub message: String,
    pub session: String,
    pub attempt: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DeliveryResult {
    Delivered,
    Busy { state: BusyState },
    SessionEnded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum BusyState {
    Starting,
    Working,
    Blocked,
    Typing,
    Submitted,
    Dirty,
    // Final for this attempt only. A different attempt waiting on this tab is blocked.
    Unconfirmed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Unresolved {
    pub message: String,
    pub session: String,
    pub attempt: String,
}

/// Settles the message. The tab remains dirty until a matching clear.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Settle {
    pub message: String,
    pub session: String,
    pub attempt: String,
    pub action: SettleAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SettleAction {
    Read,
    Resend,
    Release,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Clear {
    pub session: String,
    pub attempt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Assignment {
    pub role: Role,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub instructions: String,
    pub revision: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Coordinator,
    Worker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Harness {
    Claude,
    Codex,
    Agy,
    Pi,
}
