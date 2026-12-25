//! Hooks from a session that Claude Code has moved to the background. They come from a
//! process of a daemon that all tabs share, so no tab's own process sent them
//! (docs/research/2026-12-24-claude-in-the-background.md, specs/background.spock).
//!
//! The engine asks this about every hook, and so does `drive/background.spock`.
use crate::{
    caller::{self, Refusal, Roots},
    delivery::{Moved, Session},
    log::{Log, replace},
    process::ProcessIdentity,
};
use ono_harnesses::{Moment, Origin, event::Harness};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

/// Claude Code's own record of a session is a few kilobytes.
const MOST_BYTES: u64 = 1 << 20;

/// A hook of Claude Code that no tab's own agent sent.
pub struct Heard<'a> {
    pub caller: Option<ProcessIdentity>,
    pub origin: Option<Origin>,
    pub conversation: &'a str,
    pub prompt: Option<&'a str>,
    /// When it came, on the awake clock.
    pub at: u64,
}

/// Why a hook counts for its session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sender {
    /// The tab's own agent sent it.
    Tab,
    /// The process in which the session goes on sent it.
    Known,
    /// This very prompt has to prove that the session goes on in this process.
    Proof {
        agent: ProcessIdentity,
        prompt: String,
        at: u64,
    },
}

#[derive(Debug, Default)]
pub struct Found {
    /// The session that the hook is about.
    pub sender: Option<(String, Sender)>,
    /// The session that this hook says was moved.
    pub moved: Option<String>,
}

/// `jobs/<start of the ID>/state.json` in Claude Code's directory. It says where a copy
/// comes from until the copy's first turn is over.
#[derive(Deserialize)]
struct Job {
    #[serde(rename = "sessionId")]
    session: String,
    #[serde(rename = "movedFromSessionId")]
    moved_from: String,
}

#[derive(Debug)]
pub struct Background {
    directory: File,
    file: PathBuf,
    /// The processes of the daemon that began a conversation of their own. They say so only
    /// once, so this is on file.
    begun: Vec<ProcessIdentity>,
}

impl Background {
    /// Open the log first: its lock makes this the only writer.
    pub fn open(state: &Path) -> io::Result<Self> {
        let file = state.join("background.json");
        let begun = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        Ok(Self {
            directory: File::open(state)?,
            file,
            begun,
        })
    }

    fn note_new(&mut self, agent: ProcessIdentity) -> io::Result<()> {
        if self.begun.contains(&agent) {
            return Ok(());
        }
        self.begun.retain(|begun| begun.is_running());
        self.begun.push(agent);
        let bytes = serde_json::to_vec(&self.begun)?;
        replace(&self.directory, &self.file, &bytes)
    }

    /// The session of a hook that is refused because of where it comes from. Only the
    /// marker of an attempt that was typed just now says so, and from then on the process
    /// that took it. A hook below that process is another agent's, as in a tab.
    pub fn find(&mut self, log: &mut Log, heard: &Heard) -> io::Result<Found> {
        let open = log.sessions().filter(|s| !s.ended());
        let known = open.filter_map(|s| Some((s.id().to_owned(), s.background()?)));
        let known: Roots = known.collect();
        let tied = match caller::session_of(heard.caller, &known) {
            Ok(id) => Some(id),
            // Also if it looks like a session of a daemon, which one below it can host.
            Err(Refusal::Nested) => return Ok(Found::default()),
            Err(_) => None,
        };
        let agent = caller::hosted_agent(heard.caller);
        let mut moved = None;
        if let (None, Some(agent)) = (tied, agent) {
            match heard.origin {
                Some(Origin::New) => self.note_new(agent)?,
                Some(Origin::Copy) => moved = note_move(log, heard.conversation)?,
                None => {}
            }
        }
        let sender = self.sender(log, heard, tied, agent);
        Ok(Found { sender, moved })
    }

    fn sender(
        &self,
        log: &Log,
        heard: &Heard,
        tied: Option<&str>,
        agent: Option<ProcessIdentity>,
    ) -> Option<(String, Sender)> {
        let known = |id: &str| Some((id.to_owned(), Sender::Known));
        let Some(prompt) = heard.prompt else {
            return known(tied?);
        };
        let awaiting = log.awaiting(Harness::Claude, prompt, heard.at);
        match (&awaiting[..], tied, agent) {
            ([id], Some(tied), _) if *id == tied => known(tied),
            // Whatever tab showed it before, this one does now.
            ([id], _, Some(agent)) if !self.begun.contains(&agent) => {
                let proof = Sender::Proof {
                    agent,
                    prompt: prompt.to_owned(),
                    at: heard.at,
                };
                Some(((*id).to_owned(), proof))
            }
            ([], Some(tied), _) if !log.is_anothers_prompt(tied, prompt) => known(tied),
            _ => None,
        }
    }
}

impl Sender {
    /// Why a hook of this session is refused after all. Ask once the tab's events have
    /// been handled.
    pub fn refusal(&self, session: &Session, moment: &Moment) -> Option<&'static str> {
        match self {
            // The end of an old job, for example. The session is the other process's.
            Self::Tab if !goes_on(moment) && session.goes_on_elsewhere() => {
                Some("its session goes on in the background")
            }
            Self::Proof { prompt, at, .. } if !session.awaits(prompt, *at) => {
                Some("nobody waits for its prompt any more")
            }
            _ => None,
        }
    }

    /// Says where the session goes on, once its log has the hook. `typed` is whether that
    /// confirmed an attempt. Returns the process that has just proved itself.
    pub fn settle(
        &self,
        log: &mut Log,
        id: &str,
        moment: &Moment,
        typed: bool,
    ) -> io::Result<Option<ProcessIdentity>> {
        match self {
            Self::Proof { agent, .. } if typed => {
                log.goes_on_in(id, *agent)?;
                return Ok(Some(*agent));
            }
            Self::Tab if goes_on(moment) => log.goes_on_in_its_tab(id)?,
            _ => {}
        }
        Ok(None)
    }
}

/// Whether the agent goes on with its conversation, and does not only end something.
fn goes_on(moment: &Moment) -> bool {
    matches!(moment, Moment::Start | Moment::Clear | Moment::Prompt)
}

/// Finds the session whose conversation was moved to this copy, and notes that for a
/// resume. It can have ended already, since `/background` closes the tab.
fn note_move(log: &mut Log, copy: &str) -> io::Result<Option<String>> {
    if !is_uuid(copy) {
        return Ok(None);
    }
    let mut origins = BTreeMap::new();
    let claude = log.sessions().filter(|s| s.harness() == Harness::Claude);
    let moved = claude.filter(|s| {
        let origin = config_dir(s).and_then(|dir| {
            let origin = origins.entry(dir);
            origin
                .or_insert_with_key(|dir| moved_from(dir, copy))
                .as_ref()
        });
        origin.is_some() && origin == s.conversation().map(|c| &c.id)
    });
    let places = log.sessions().filter_map(Session::place);
    let resumed: BTreeSet<_> = places.filter_map(|p| p.resumed_from.as_deref()).collect();
    // An ended one counts as much as an open one, since it can be the one that was moved.
    let candidates: Vec<_> = moved
        .filter(|s| !s.ended() || !resumed.contains(s.id()))
        .collect();
    let [session] = candidates[..] else {
        return Ok(None);
    };
    let Some(from) = session.conversation().map(|c| c.id.clone()) else {
        return Ok(None);
    };
    let id = session.id().to_owned();
    let copy = copy.to_owned();
    log.note_move(&id, Moved { from, copy })?;
    Ok(Some(id))
}

/// The conversation that a resume of this session opens. A copy that nothing was added to
/// has no transcript, and the one on file holds the same.
pub fn latest(session: &Session) -> Option<ono_harnesses::Conversation> {
    let filed = session.conversation()?;
    let copy = session.copy().and_then(|copy| {
        let transcript = filed.transcript.as_ref()?;
        let transcript = transcript.with_file_name(format!("{copy}.jsonl"));
        let is_saved = std::fs::metadata(&transcript).is_ok_and(|m| m.is_file() && m.len() > 0);
        is_saved.then(|| ono_harnesses::Conversation {
            id: copy.into(),
            transcript: Some(transcript),
        })
    });
    Some(copy.unwrap_or_else(|| ono_harnesses::Conversation {
        id: filed.id.clone(),
        transcript: filed.transcript.clone(),
    }))
}

/// Claude Code's directory, from `projects/<project>/<conversation>.jsonl` in it.
fn config_dir(session: &Session) -> Option<&Path> {
    let transcript = session.conversation()?.transcript.as_deref()?;
    transcript.ancestors().nth(3)
}

fn moved_from(config_dir: &Path, copy: &str) -> Option<String> {
    let path = config_dir.join("jobs").join(copy.get(..8)?);
    let file = File::open(path.join("state.json")).ok()?;
    let mut text = Vec::new();
    file.take(MOST_BYTES).read_to_end(&mut text).ok()?;
    let job: Job = serde_json::from_slice(&text).ok()?;
    (job.session == copy).then_some(job.moved_from)
}

/// It becomes part of a path.
fn is_uuid(id: &str) -> bool {
    let is_right = |(at, byte): (usize, u8)| match at {
        8 | 13 | 18 | 23 => byte == b'-',
        _ => byte.is_ascii_hexdigit(),
    };
    id.len() == 36 && id.bytes().enumerate().all(is_right)
}
