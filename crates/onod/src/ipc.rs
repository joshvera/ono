//! What `ono` and onod say to each other: one JSON line per message over a Unix
//! socket that only its owner can open.
//!
//! There is no request to deliver, clear, stop or approve. Those come from the worker,
//! which knows the person. An agent can run `ono` too (RFD 0001, section 6). So `Settle`
//! does nothing unless an administrator has approved the same decision.
use crate::{decision::Undecided, worker::WorkerStatus};
use ono_harnesses::event::{BusyState, Effort, Event, Harness, HostResult, Settle};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
};

/// A prompt with everything pasted into it still has to fit.
pub const MAX_MESSAGE: u64 = 16 * 1024 * 1024;
/// Set in every tab that onod opens, so that its hooks find the right daemon.
pub const SOCKET_VARIABLE: &str = "ONO_SOCKET";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Hook {
        harness: Harness,
        event: String,
        /// The harness's own JSON, untouched.
        payload: String,
    },
    Open {
        request: String,
        open: Box<OpenTab>,
    },
    Focus {
        session: String,
    },
    List,
    /// The tabs of no session, for a person who settles this session's open.
    Strays {
        session: String,
    },
    /// The person says that the open has no tab, having been shown these.
    NoTab {
        session: String,
        shown: Vec<StrayTab>,
    },
    /// The prompts to this session that a person has to decide about.
    Undecided {
        session: String,
    },
    /// The person's decision about one of them.
    Settle {
        settle: Settle,
    },
    /// Events as they are logged, after the ones that nobody has acknowledged if
    /// `all` is set. The connection stays open.
    Watch {
        session: Option<String>,
        all: bool,
    },
    /// Registers an agent that a person started with the worker. It can name no project
    /// and no role, since an agent can send it.
    Adopt {
        /// None is the agent in whose tab the caller runs.
        session: Option<String>,
        name: Option<String>,
        emoji: Option<String>,
    },
    /// Which sessions `ono restart` means, and why any of them cannot be restarted.
    RestartPlan {
        targets: Targets,
    },
    /// Restarts the sessions of the approval with this ID (RFD 0010). The connection stays
    /// open, with one `Restarted` for each session and then `Done`.
    Restart {
        approval: String,
    },
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Targets {
    /// The orchestrator of the project with this name or ID.
    Project(String),
    AllOrchestrators,
}

/// An orchestrator that `ono restart` means.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub session: String,
    pub project_id: String,
    pub project_name: String,
    /// Why it cannot be restarted. None if it can.
    pub refusal: Option<String>,
}

/// Who has the project's role after a restart, or after one that did not happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Holder {
    /// The session that was to be restarted.
    Same,
    /// The one that resumes its conversation.
    New,
    Other,
    Vacant,
    Unknown,
}

/// How the restart of one session went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub session: String,
    pub project_id: String,
    pub project_name: String,
    /// The session that resumes the conversation, if the worker has made one.
    pub successor: Option<String>,
    /// Whether the tab was closed, or may have been.
    pub closed: bool,
    /// Whether the successor's tab is known to be open.
    #[serde(default)]
    pub opened: bool,
    pub role: Holder,
    /// None if all of it was done.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    RestartPlan {
        sessions: Vec<Candidate>,
    },
    Restarted {
        outcome: Box<Outcome>,
    },
    /// Another restart is running, so this one has done nothing.
    RestartUnderWay,
    /// What the hook prints for its harness, if anything.
    Hook {
        output: Option<String>,
    },
    Opened {
        session: String,
        result: HostResult,
    },
    Done,
    Adopted {
        session: String,
    },
    Sessions {
        sessions: Vec<SessionView>,
    },
    Strays {
        tabs: Vec<StrayTab>,
    },
    Undecided {
        prompts: Vec<Undecided>,
    },
    /// No administrator has approved this decision, so nothing was done.
    NotApproved,
    Event {
        event: Event,
    },
    Status {
        status: DaemonStatus,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenTab {
    pub harness: Harness,
    pub cwd: PathBuf,
    pub config_dir: PathBuf,
    pub placement: Placement,
    pub prompt: Option<String>,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    /// An ended session whose conversation goes on in the new one.
    pub resumed_from: Option<String>,
    /// What to call the tab.
    pub label: Option<String>,
    /// The harness's program, where Rex's own PATH does not lead to it.
    pub program: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    /// A Rex session by its label, created if missing.
    Group(String),
    /// A pane beside another session's.
    SplitWith(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionView {
    pub id: String,
    pub harness: Harness,
    pub tab: Option<String>,
    pub cwd: Option<PathBuf>,
    pub conversation: Option<String>,
    pub resumed_from: Option<String>,
    pub turn: Option<String>,
    pub hold: Option<String>,
    /// Why nothing can be typed now. None if the session is ready or has ended.
    pub waiting_for: Option<BusyState>,
    pub ended: bool,
    /// Rex never said whether its tab opened.
    pub unanswered: bool,
    /// A person started the agent, and onod found it.
    pub by_hand: bool,
    /// Somebody adopted it since. An older onod does not say.
    #[serde(default)]
    pub adopted: bool,
}

/// A tab in Rex that belongs to no session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrayTab {
    pub tab: String,
    pub label: String,
    /// None if it has ended.
    pub program: Option<String>,
    pub cwd: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub version: String,
    pub pid: u32,
    pub rex: PathBuf,
    /// None while connected.
    pub rex_error: Option<String>,
    pub sessions: usize,
    /// An older onod does not say.
    #[serde(default)]
    pub worker: WorkerStatus,
}

pub fn send(mut stream: &UnixStream, message: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    stream.write_all(&line)
}

pub struct Receiver<R>(BufReader<R>);

impl<R: Read> Receiver<R> {
    pub fn new(stream: R) -> Self {
        Self(BufReader::new(stream))
    }
    /// None at the end of the stream.
    pub fn receive<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        let mut line = Vec::new();
        self.0
            .by_ref()
            .take(MAX_MESSAGE)
            .read_until(b'\n', &mut line)?;
        if line.is_empty() {
            return Ok(None);
        }
        if line.last() != Some(&b'\n') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "message cut off or too long",
            ));
        }
        Ok(Some(serde_json::from_slice(&line)?))
    }
}

/// `~/Library/Application Support/ono`, or its equivalent elsewhere.
pub fn default_state(home: &Path) -> PathBuf {
    if cfg!(target_vendor = "apple") {
        home.join("Library/Application Support/ono")
    } else {
        home.join(".local/state/ono")
    }
}

pub fn socket(state: &Path) -> PathBuf {
    state.join("onod.sock")
}
