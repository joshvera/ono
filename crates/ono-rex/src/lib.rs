//! One driver instance targets one explicitly selected server.
use std::{collections::BTreeMap, ffi::OsString, path::PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TabId(pub String);

#[derive(Debug, Clone)]
pub struct Launch {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: BTreeMap<OsString, OsString>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum RecordId {
    Main,
    Named(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Idle,
    Working,
    Blocked { kind: String },
    Done,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub status: Status,
    /// Rex's updated_at for this record, preserved across reads and stream events.
    pub updated_at: u64,
}

pub type Records = BTreeMap<RecordId, Report>;

#[derive(Debug, Clone)]
pub enum Change {
    Reported {
        record: RecordId,
        report: Report,
    },
    Removed {
        record: RecordId,
        child_exited: bool,
    },
    ChildExited {
        exit_code: i32,
        error: Option<String>,
    },
    /// A window/session close is a gap even if Undo already restored the tab.
    /// On a view change alone, emit Hidden only for a missing tab.
    Hidden,
    /// Window/session creation or block_owner_changed with reason take.
    /// Both Hidden and Returned require a fresh read before accepting input.
    Returned,
    /// Definitive close, distinct from a tab hidden during the Undo interval.
    BlockClosed,
}

/// One entry per Rex sequence, including empty batches for unrelated events.
/// Finish every affected tab before advancing the processed sequence.
#[derive(Debug, Clone)]
pub struct MuxEvent {
    pub seq: u64,
    pub changes: Vec<(TabId, Change)>,
}

/// The sequence belongs to this connection's attach (or attach_all for a
/// missing session). It is not a timestamp for individual program records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabRead {
    Found { seq: u64, records: Records },
    NotFound { seq: u64 },
}

#[derive(Debug, Clone)]
pub struct TabSnapshot {
    pub group: String,
    pub root_pid: Option<u32>,
    pub records: Records,
}

/// Each tab is read independently while subscribed. For a held Reported,
/// apply only updated_at newer than the same record in that tab's snapshot
/// (and any already applied report). A missing record has no time to compare.
/// Re-read the tab for that case and for untimed removals instead of replaying
/// them blindly. Keep child_exited removals paired with the ordered exit.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// Sequence included in the session list read on the events connection.
    /// Process events through this seq before relying on a tab's absence.
    /// Individual status reads still use per-record updated_at for replay.
    pub seq: u64,
    pub tabs: BTreeMap<TabId, TabSnapshot>,
}

pub trait MuxDriver {
    type Error: std::error::Error + Send + Sync + 'static;
    type Events: Iterator<Item = Result<MuxEvent, Self::Error>> + Send + 'static;

    fn open(&self, group: &str, launch: &Launch) -> Result<TabId, Self::Error>;
    fn split(&self, beside: &TabId, launch: &Launch) -> Result<TabId, Self::Error>;
    fn close(&self, tab: &TabId) -> Result<(), Self::Error>;
    fn focus(&self, tab: &TabId) -> Result<(), Self::Error>;
    fn paste(&self, tab: &TabId, text: &str) -> Result<(), Self::Error>;
    fn enter(&self, tab: &TabId) -> Result<(), Self::Error>;
    /// Ok confirms the Esc key only. On error it may have been sent.
    /// Never repeat the key for this turn ID, even after a lost reply.
    fn escape(&self, tab: &TabId) -> Result<(), Self::Error>;
    /// Ok confirms Ctrl+C. On error it may have been sent. Retain the hold
    /// and never retry since a second Ctrl+C can quit the harness.
    fn ctrl_c(&self, tab: &TabId) -> Result<(), Self::Error>;

    /// Subscribe before reconciling. Preserve report and exit order across the stream.
    /// A disconnect or sequence gap invalidates outstanding reads and absence timers.
    fn events(&self) -> Result<Self::Events, Self::Error>;

    /// Read all current records directly from Rex before paste, each Enter,
    /// Esc, Ctrl+C and on hook confirmation. A missing reply is an error,
    /// never cached or empty data.
    /// Before typing, process reports through each read timestamp or newer.
    /// If a stored record is missing from the read, resolve its removal first.
    /// On error, withhold input. For confirmation, keep the tab submitted and retry.
    /// Read on the events connection. NotFound keeps a hidden tab closing.
    /// After a reconnect, expiry requires a fresh NotFound and processing
    /// through its seq without a return or stream break. Silence never suffices.
    fn program_status_records(&self, tab: &TabId) -> Result<TabRead, Self::Error>;
    fn reconcile(&self) -> Result<Snapshot, Self::Error>;
}

/// Classification is separate from evidence. Keep the original child event
/// even for signals that are conventional ways to end a terminal program.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExitReason {
    Normal,
    Crashed,
    HostRebooted,
}

impl ExitReason {
    /// Use the first terminal event. BlockClosed after ChildExited cannot
    /// override an observed crash.
    pub fn observed(change: &Change) -> Option<Self> {
        match change {
            Change::BlockClosed
            | Change::ChildExited {
                exit_code: 0 | 129, ..
            } => Some(Self::Normal),
            Change::ChildExited { error, .. }
                if matches!(
                    error.as_deref(),
                    Some("signal: hangup" | "signal: interrupt")
                ) =>
            {
                Some(Self::Normal)
            }
            Change::ChildExited { .. } => Some(Self::Crashed),
            _ => None,
        }
    }

    /// Only after onod has established absence across reconnect. With
    /// the same boot ID, record "exit not observed" and no exit evidence.
    pub fn missing(previous_boot: &str, current_boot: &str) -> Self {
        if previous_boot == current_boot {
            Self::Crashed
        } else {
            Self::HostRebooted
        }
    }
}

mod control;
mod driver;
mod events;
mod wire;

pub use driver::{RexDriver, RexEvents};

#[cfg(test)]
mod isolated;
