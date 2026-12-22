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
    BlockClosed,
}

#[derive(Debug, Clone)]
pub struct MuxEvent {
    pub tab: TabId,
    pub change: Change,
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
    fn events(&self) -> Result<Self::Events, Self::Error>;

    /// Read all current records directly from Rex before paste, each Enter,
    /// Esc, Ctrl+C and on hook confirmation. A missing reply is an error,
    /// never cached or empty data.
    /// Before typing, process reports through each read timestamp or newer.
    /// If a stored record is missing from the read, resolve its removal first.
    /// On error, withhold input. For confirmation, keep the tab submitted and retry.
    fn program_status_records(&self, tab: &TabId) -> Result<Records, Self::Error>;
    fn reconcile(&self) -> Result<Snapshot, Self::Error>;
}
