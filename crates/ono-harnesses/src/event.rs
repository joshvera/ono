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
    // The agent stopped a while ago, and jobs of its own still run.
    Resting {
        turn: String,
    },
    // After a `ready` within this turn: a job has ended, and the agent goes on by itself.
    Continued {
        turn: String,
    },
    // None identifies the main record. Other IDs and kinds come from the program.
    Blocked {
        on: String,
        record: Option<String>,
    },
    Unblocked {
        record: Option<String>,
    },
    // Use the opening Working ID, or this ending's ID if no opening was seen.
    // A synthetic ID is never a stop target.
    TurnEnded {
        turn: String,
        outcome: Outcome,
        subagents: Subagents,
        asked: bool,
        // Only of a turn that ended with `errored`, and only if it is known by then.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        cause: Option<FailureCause>,
    },
    // Why the last turn failed, if that was not known when it ended. At most one for a
    // turn, and none once the next one has begun.
    FailureExplained {
        turn: String,
        cause: FailureCause,
    },
    SubagentsEnded {
        turn: String,
        outcome: SubagentOutcome,
    },
    // onod lost sight of a tab that may hold an unsent prompt. A turn may have come
    // and gone. It signals nothing to the orchestrator.
    Gap,
    Ended {
        reason: EndReason,
        stranded: bool,
        evidence: Option<ExitEvidence>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Subagents {
    Unknown,
    #[serde(untagged)]
    Count(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SubagentOutcome {
    Finished,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ExitEvidence {
    ExitCode(i32),
    Signal(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    Errored,
    Interrupted,
    Unknown,
}

/// Why a turn failed (RFD 0008). A closed set: no text of a provider is passed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FailureCause {
    UsageLimit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        resets_at: Option<ResetsAt>,
    },
    /// The provider rejected the login.
    Auth,
    /// Also a short rate limit: trying again soon helps with both.
    Overloaded,
    /// The provider was not reached, or the connection broke.
    Connection,
    Other,
}

/// When a usage limit ends, in whole seconds since 1970.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
pub struct ResetsAt(#[ts(type = "number")] u64);

impl ResetsAt {
    /// A month and a bit. No limit that is known lasts longer.
    const MAX_AHEAD: u64 = 32 * 24 * 60 * 60;

    /// None if it is not in the future, or too far in it to be believed.
    pub fn new(seconds: u64, now: u64) -> Option<Self> {
        let ahead = seconds.checked_sub(now)?;
        (1..=Self::MAX_AHEAD)
            .contains(&ahead)
            .then_some(Self(seconds))
    }
    pub fn seconds(self) -> u64 {
        self.0
    }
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
    /// The sequence number of the last event of this session that the person was shown
    /// when they decided to send the message again. Without it, nothing was shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub seen: Option<u32>,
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
    // Before paste only. Close the gate and reread until Rex answers.
    // Emit Ready when it reopens so the worker retries the same attempt.
    RexUnavailable,
    // Only new attempts. A retry still gets its recorded answer.
    Closing,
    Starting,
    Working,
    Blocked,
    Typing,
    Submitted,
    Dirty,
    Held,
    // The composer was not clearly empty, so nothing was typed. onod looks again by
    // itself and emits Ready once it is.
    Composer,
    // Final for this attempt only. A different attempt waiting on this tab is blocked.
    Unconfirmed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Unresolved {
    pub message: String,
    pub session: String,
    pub attempt: String,
}

/// Settles the message. `Read` also frees the tab once its composer is empty. Otherwise
/// it remains dirty until it frees itself or a matching clear.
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
#[serde(deny_unknown_fields)]
pub struct AttemptKey {
    pub session: String,
    pub attempt: String,
}

/// The turn is the event ID of the Working that opened it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
pub struct Stop {
    pub session: String,
    pub turn: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum StopResult {
    // Never repeat Esc for this turn ID after either outcome.
    Sent,
    Uncertain,
    AlreadyOver,
    // A gap retired the ID before Esc. Never retarget the request.
    Lost,
    Blocked,
    Unavailable,
}

/// A hold names the TurnEnded event, independent of the working ID and delivery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
pub struct HoldKey {
    pub session: String,
    pub hold: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
pub struct AttemptAndHold {
    pub session: String,
    pub attempt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub state: Option<AttemptState>,
    pub hold: String,
}

/// Which of the two an attempt was in when the person said to clear it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AttemptState {
    Submitted,
    Dirty,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
pub struct AttemptClear {
    pub session: String,
    pub attempt: String,
    /// The clear does nothing if the attempt is in the other state by now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub state: Option<AttemptState>,
}

/// Each named target clears only on a match. Omitting a hold leaves it intact.
/// The composer of a dirty tab is emptied first, which also deletes a person's draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(untagged)]
pub enum Clear {
    Attempt(#[ts(inline)] AttemptClear),
    Hold(HoldKey),
    Both(#[ts(inline)] AttemptAndHold),
}
impl Clear {
    pub fn session(&self) -> &str {
        match self {
            Self::Attempt(key) => &key.session,
            Self::Hold(key) => &key.session,
            Self::Both(key) => &key.session,
        }
    }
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
    Orchestrator,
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

/// How hard the agent thinks. Only the levels that all four harnesses know. None of them
/// refuses another one in an interactive tab, so nothing else may get that far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}
impl Effort {
    /// As every harness spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

/// The worker correlates host replies independently of mailbox membership.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostReport {
    Received {
        session: String,
        record: String,
    },
    Settled {
        key: Unresolved,
        #[serde(rename = "gateOpen")]
        gate_open: bool,
    },
    Cleared {
        key: Clear,
        #[serde(rename = "gateOpen")]
        gate_open: bool,
    },
    // The composer could not be emptied, or the agent did not rest. The tab stays dirty.
    ClearFailed {
        key: Clear,
    },
    // The prompt of an abandoned attempt has come after all. Repeated on every
    // connection until the worker confirms it.
    Taken {
        key: Unresolved,
    },
    // onod refuses to paste into this session because its composer is not clearly empty.
    ComposerRefusal {
        session: String,
        refused: bool,
    },
    // On restart or reconnect, every session that is refused. Replaces the host's list.
    ComposerRefusals {
        host: String,
        sessions: Vec<String>,
    },
    Confirmed {
        key: Unresolved,
        #[serde(rename = "gateOpen")]
        gate_open: bool,
    },
    // Only the read during the confirming prompt hook can establish a link.
    // Working selects the open turn after catching up to that read. Resting
    // selects the next Working. Never guess if the read missed the hook's
    // deadline, or a restart, stream break or another prompt intervened
    // before Working. Report once known and replay on every reconnect even
    // after receipt deletion. The worker deduplicates by attempt.
    TurnLinked {
        key: Unresolved,
        turn: String,
    },
    StopResult {
        stop: Stop,
        result: StopResult,
    },
    // On restart or reconnect, replace this host's entire list (even when
    // empty) before applying subsequent TabHold changes in stream order.
    TabHolds {
        host: String,
        holds: Vec<ActiveHold>,
    },
    // Report changes even without waiting mail.
    TabHold {
        #[serde(flatten)]
        change: ClearState,
    },
    HostResult {
        request: String,
        session: String,
        result: HostResult,
    },
    // A person gave the tab another label, or none. The count rises with each such
    // rename of the session. The last one is repeated on every connection until a
    // name says that it was taken.
    Renamed {
        session: String,
        count: u32,
        label: Option<String>,
    },
    // The agents that a person started and nobody has adopted. Replaces this host's
    // entire list, also when it is empty.
    Found {
        host: String,
        agents: Vec<FoundAgent>,
    },
    // Which agents have written to their transcript since the last report. A sign of life
    // and no event: it has no number, is not logged, and nobody acknowledges it.
    Activity {
        host: String,
        sessions: Vec<Written>,
    },
}

/// How long ago an agent last wrote to its transcript, by its machine's clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Written {
    pub session: String,
    #[serde(rename = "quietSeconds")]
    pub quiet_seconds: u32,
}

/// An agent that can be adopted. Its session stands for the agent's process, so the
/// next one in the same tab has another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FoundAgent {
    pub session: String,
    pub harness: Harness,
    /// `file://<host>/<path>`, or none if Rex does not tell the folder.
    pub workspace: Option<String>,
    /// What its tab is called.
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ActiveHold {
    Dirty { key: AttemptKey },
    Submitted { key: AttemptKey },
    Held { key: HoldKey },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ClearState {
    // Live stream only. Discard on disconnect because the next TabHolds
    // snapshot replaces all entries for this host, including lifted ones.
    Freed {
        key: Clear,
    },
    #[serde(untagged)]
    Active(ActiveHold),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostResult {
    Ok,
    Failed { reason: String },
}
