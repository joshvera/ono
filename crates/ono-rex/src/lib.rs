//! One driver instance targets one explicitly selected server.
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    path::PathBuf,
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TabId(pub String);

impl TabId {
    /// Rex's own name for the tab, which it keeps when it is moved to another
    /// session. The rest of the id changes then.
    pub fn block(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or_default()
    }
    /// The Rex session that the tab is in, or was when this was learned.
    pub fn session(&self) -> &str {
        self.0.split('/').next().unwrap_or_default()
    }
}

#[derive(Debug, Clone)]
pub struct Launch {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: BTreeMap<OsString, OsString>,
    /// Environment variables to unset from the Rex server's inherited environment.
    pub env_remove: BTreeSet<OsString>,
    /// Unique to this open: Rex's `idempotency_key`. At most 128 bytes.
    pub key: String,
}

/// Which of the two calls an open was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenedAs {
    Tab,
    Split,
}

/// Every tab of every session, detached ones too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tabs {
    /// The last event before the list was complete.
    pub seq: u64,
    /// With the label of each, which a person can change.
    pub labels: BTreeMap<TabId, String>,
}

/// What a tab was started with. Rex names itself for a tab's first moments.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct Program {
    pub name: String,
    pub cwd: Option<PathBuf>,
}

/// Why there is no tab to give back.
#[derive(Debug)]
pub enum OpenError<E> {
    /// No tab was opened, and none will be.
    Refused(E),
    /// The request may have reached the server, or still reach it. Only `reopen`
    /// tells which tab it got.
    Unanswered(E),
}

impl<E: std::fmt::Display> std::fmt::Display for OpenError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(e) => write!(f, "{e}"),
            Self::Unanswered(e) => write!(f, "no answer: {e}"),
        }
    }
}

impl<E: std::error::Error> std::error::Error for OpenError<E> {}

/// How a tab's program ended, as in `Change::ChildExited`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct Exit {
    pub exit_code: i32,
    pub error: Option<String>,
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
    /// Its turn is over, and only shells, monitors or MCP tasks that it started still run.
    /// Rex says `working`, and Claude Code adds how many there are of each.
    Resting,
    /// The same, but Claude Code gives only the number of its tasks and not their kinds.
    /// The records of the tasks can tell those.
    RestingBeside {
        tasks: u32,
    },
    Blocked {
        kind: String,
    },
    Done,
    Error,
}

impl Status {
    /// Whether the agent says that its turn is over although something of its own runs.
    pub fn is_rest(&self) -> bool {
        matches!(self, Self::Resting | Self::RestingBeside { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub status: Status,
    /// Rex's updated_at for this record, preserved across reads and stream events.
    pub updated_at: u64,
}

pub type Records = BTreeMap<RecordId, Report>;

/// The pid of the process that made a report, if Rex names it.
pub type Reporter = Option<u32>;
pub type Reporters = BTreeMap<RecordId, Reporter>;

/// Why a record is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    /// The tab's own program has ended. The exit follows.
    ChildExited,
    /// The program that reports has taken it back.
    Cleared,
    /// Rex took it away itself. It does so with `working` and `blocked` when another
    /// program has the foreground, for example the shell after a `kill -9`.
    ByRex,
}

#[derive(Debug, Clone)]
pub enum Change {
    Reported {
        record: RecordId,
        report: Report,
        /// Another program in the same tab may have replaced the record.
        reporter: Reporter,
    },
    Removed {
        record: RecordId,
        why: Removal,
    },
    ChildExited {
        exit_code: i32,
        error: Option<String>,
    },
    /// A window/session close is a gap even if Undo already restored the tab.
    /// On a view change alone, emit Hidden only for a missing tab.
    Hidden,
    /// Block/window/session creation or block_owner_changed with reason take.
    /// Both Hidden and Returned require a fresh read before accepting input.
    Returned,
    /// The tab has left its session. It is gone, or arrives in another one.
    BlockClosed,
}

/// What a window is called as of one revision of its Rex session. A tab shows the
/// label of its window. Its block's label and its terminal's title are others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowLabel {
    /// Each Rex session numbers its revisions by itself.
    pub session: String,
    pub window: String,
    /// None is Rex's own `Window 1a2b3c4d`, which nobody has chosen.
    pub label: Option<String>,
    pub revision: u64,
}

/// At most so many characters. Rex refuses more.
const LABEL_MAX: usize = 128;

/// Whether Rex takes this as the label of a window, and as it stands. For any other
/// it refuses the whole request, also one that opens a tab.
pub fn is_label(label: &str) -> bool {
    label.chars().count() <= LABEL_MAX
        && !label.contains(char::is_control)
        && !label.is_empty()
        && label.trim() == label
}

/// Why a window did not get its new label.
#[derive(Debug)]
pub enum LabelError<E> {
    /// Rex takes no such label.
    BadLabel(E),
    /// Nothing was changed. The window is hidden, or in another session by now.
    Refused(E),
    /// Rex may have done it, or still do it.
    Unanswered(E),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowChange {
    /// Somebody gave the window this label. Rex does not say who.
    Labeled(WindowLabel),
    /// The tab is in another window than before, or its window in another session.
    Moved(TabId),
}

/// One entry per Rex sequence, including empty batches for unrelated events.
/// Finish every affected tab before advancing the processed sequence.
#[derive(Debug, Clone)]
pub struct MuxEvent {
    pub seq: u64,
    pub changes: Vec<(TabId, Change)>,
    /// What is new about windows, in order.
    pub windows: Vec<WindowChange>,
}

/// The sequence belongs to this connection's answers. NotFound means that no
/// session listed the tab, which may be on its way from one to another. It is not a timestamp for individual program records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabRead {
    Found {
        /// Where the tab is now.
        tab: TabId,
        seq: u64,
        records: Records,
        /// Who made each of these reports.
        reporters: Reporters,
    },
    NotFound {
        seq: u64,
    },
}

/// Who reports a tab's status, as Rex says. In a shell it is not the tab's program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// The name it reports under, such as `claude-code`.
    pub app: String,
    pub pid: u32,
}

#[derive(Debug, Clone)]
pub struct TabSnapshot {
    pub group: String,
    /// Rex keeps the reports of an agent that was killed, so it may be gone.
    pub agent: Option<Agent>,
    /// Where the program in the foreground works.
    pub cwd: Option<PathBuf>,
    pub root_pid: Option<u32>,
    /// Set if the program has ended and the tab is still there. Rex keeps a tab
    /// only if its program failed almost at once.
    pub exit: Option<Exit>,
    /// Every event about `exit` and `records` is at or before this one.
    pub seq: u64,
    pub records: Records,
}

/// Each tab is read independently while subscribed. For a held Reported,
/// apply only updated_at newer than the same record in that tab's snapshot
/// (and any already applied report). A missing record has no time to compare.
/// Re-read the tab for that case and for untimed removals instead of replaying
/// them blindly. Keep ChildExited removals paired with the ordered exit.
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

    /// The stream has every report of the new tab, from its first one on. Its window
    /// has the label from the start, or Rex's own for None. See `is_label`.
    fn open(
        &self,
        group: &str,
        label: Option<&str>,
        launch: &Launch,
    ) -> Result<TabId, OpenError<Self::Error>>;
    /// The window keeps its label.
    fn split(&self, beside: &TabId, launch: &Launch) -> Result<TabId, OpenError<Self::Error>>;
    /// The tab that has this key, by its block. If no request has used the key yet,
    /// the placeholder gets it, and a late one gets the placeholder. Each way to
    /// open a tab has keys of its own. Rex forgets them after a while.
    fn reopen(
        &self,
        key: &str,
        opened_as: OpenedAs,
        placeholder: &Launch,
    ) -> Result<String, Self::Error>;
    /// Changes whenever the server starts, which forgets all keys.
    fn instance(&self) -> Result<String, Self::Error>;
    /// An error if a tab appeared meanwhile: it may have moved into a session that
    /// had been listed already.
    fn tabs(&self) -> Result<Tabs, Self::Error>;
    /// None if the program has ended.
    fn program(&self, tab: &TabId) -> Result<Option<Program>, Self::Error>;
    /// The process that gets what is typed. None if the tab's program has ended.
    fn foreground(&self, tab: &TabId) -> Result<Option<u32>, Self::Error>;
    /// Where the tab is, and what its window is called. None if it is in no window.
    fn window(&self, tab: &TabId) -> Result<Option<WindowLabel>, Self::Error>;
    /// Gives the window a label, or Rex's own again for None. The answer is the
    /// revision with that label, which tells its event from anybody else's.
    fn label(
        &self,
        session: &str,
        window: &str,
        label: Option<&str>,
    ) -> Result<u64, LabelError<Self::Error>>;
    fn close(&self, tab: &TabId) -> Result<(), Self::Error>;
    fn focus(&self, tab: &TabId) -> Result<(), Self::Error>;
    /// Pastes the text and presses Enter in one write, so that nothing can come between.
    fn send(&self, tab: &TabId, text: &str) -> Result<(), Self::Error>;
    /// The screen with its styles and the cursor, as terminal output.
    fn screen(&self, tab: &TabId) -> Result<String, Self::Error>;
    /// Empties the composer with keys that only delete, all in one write. They stop no
    /// turn and send nothing. Look at the screen to know if it worked.
    fn delete_text(&self, tab: &TabId) -> Result<(), Self::Error>;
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
    /// override an observed crash, and alone it counts only once the tab has not
    /// arrived in another session.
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
