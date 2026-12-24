//! Which parts of which transcripts are a session's, and where in them its turns begin.
//! Here only the lengths of the files are taken. They are read when somebody asks.
use crate::delivery::{
    marker::{closing, opening},
    *,
};
use ono_harnesses::history::{Ending, HistoryRefusal, Linked};
use std::{
    fs::{self, Metadata},
    os::unix::fs::MetadataExt,
    time::{Duration, Instant},
};

/// How long after its end a turn can still miss lines on disk.
const FRESH: Duration = Duration::from_secs(5);

/// A file, whatever its path leads to later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileId {
    pub device: u64,
    pub inode: u64,
}
impl From<&Metadata> for FileId {
    fn from(found: &Metadata) -> Self {
        Self {
            device: found.dev(),
            inode: found.ino(),
        }
    }
}

/// The file and its length. None if there is none yet.
fn look(path: &Path) -> Option<(FileId, u64)> {
    let found = fs::symlink_metadata(path).ok()?;
    Some((FileId::from(&found), found.len()))
}

/// The transcript while a hook waits for its answer. Later the prompt can be in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sighting {
    path: PathBuf,
    conversation: String,
    native: Option<String>,
    file: Option<(FileId, u64)>,
    behind_prompt: bool,
}
impl Sighting {
    /// `native` is the harness's own ID of the prompt. None if the harness has no file.
    pub fn new(
        harness: Harness,
        conversation: &Conversation,
        moment: &Moment,
        native: Option<&str>,
    ) -> Option<Self> {
        let path = conversation.transcript.clone()?;
        Some(Self {
            file: look(&path),
            path,
            conversation: conversation.id.clone(),
            native: native.map(str::to_owned),
            behind_prompt: harness == Harness::Agy
                && matches!(moment, Moment::Start | Moment::Prompt),
        })
    }
    fn length(&self) -> u64 {
        self.file.map_or(0, |(_, length)| length)
    }
}

/// Lines of one file that this session wrote, and no other. Text from before an adoption
/// or a resume is not in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub path: PathBuf,
    pub conversation: String,
    /// None if there was no file when the part began, and nobody has seen it since.
    pub file: Option<FileId>,
    pub begin: u64,
    /// The prompt right before `begin` belongs to it too. `agy` writes it before its hook.
    pub behind_prompt: bool,
    /// None as long as the session writes there.
    pub end: Option<u64>,
    /// How long the file was when onod last looked.
    seen: u64,
}
impl Part {
    fn new(sighting: &Sighting) -> Self {
        Self {
            path: sighting.path.clone(),
            conversation: sighting.conversation.clone(),
            file: sighting.file.map(|(id, _)| id),
            begin: sighting.length(),
            behind_prompt: sighting.behind_prompt,
            end: None,
            seen: sighting.length(),
        }
    }
    /// Whether the session still writes there. A file is never rewritten, so a shorter
    /// one is another.
    fn goes_on(&self, sighting: &Sighting) -> bool {
        self.end.is_none()
            && self.path == sighting.path
            && self.conversation == sighting.conversation
            && (self.file.is_none() || self.file == sighting.file.map(|(id, _)| id))
            && sighting.length() >= self.seen
    }
    /// How long the file is now, if it is still the same one.
    fn measure(&mut self) -> Option<u64> {
        let (id, length) = look(&self.path)?;
        if *self.file.get_or_insert(id) != id || length < self.seen {
            return None;
        }
        self.seen = length;
        Some(length)
    }
}

/// Where the prompt of a linked turn has to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Spot {
    part: usize,
    hooked: u64,
    native: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Located {
    message: String,
    attempt: String,
    part: usize,
    hooked: u64,
    native: Option<String>,
    /// The length at the end of the turn, if onod saw that end.
    until: Option<u64>,
    interrupted: bool,
    #[serde(skip)]
    ended: Option<Instant>,
}

/// What a read needs to know. Nobody holds the engine's lock while it runs.
#[derive(Debug, Clone)]
pub struct Source {
    pub harness: Harness,
    pub config_dir: Option<PathBuf>,
    pub part: Part,
    pub number: usize,
    /// The part's, in the order of their hooks.
    pub linked: Vec<Linked>,
    /// The one that was asked for, by its place in `linked`.
    pub turn: Option<(usize, Ending)>,
}

impl Session {
    /// Of an agent that nobody has adopted, nothing is kept.
    fn keeps_parts(&self) -> bool {
        !self.ended && self.adoption() != Some(Adoption::Found)
    }
    fn begin_part(&mut self, sighting: &Sighting) {
        self.end_part(true);
        self.parts.push(Part::new(sighting));
    }
    /// If nobody saw the session end, another one can have gone on in the file.
    pub(super) fn end_part(&mut self, is_seen: bool) {
        if let Some(part) = self.parts.last_mut().filter(|part| part.end.is_none()) {
            let length = is_seen.then(|| part.measure()).flatten();
            part.end = Some(length.unwrap_or(part.seen));
        }
    }
    fn note_sighting(&mut self, sighting: &Sighting) {
        let Some(last) = self.parts.len().checked_sub(1) else {
            return;
        };
        let part = &mut self.parts[last];
        part.seen = sighting.length();
        part.file = part.file.or(sighting.file.map(|(id, _)| id));
        self.spot = Some(Spot {
            part: last,
            hooked: sighting.length(),
            native: sighting.native.clone(),
        });
    }
    pub(super) fn link(&mut self, key: Unresolved, turn: String, spot: Option<Spot>) {
        if let Some(spot) = spot {
            self.located.entry(turn.clone()).or_insert(Located {
                message: key.message.clone(),
                attempt: key.attempt.clone(),
                part: spot.part,
                hooked: spot.hooked,
                native: spot.native,
                until: None,
                interrupted: false,
                ended: None,
            });
        }
        self.links.push((key, turn));
    }
    /// A prompt that is in the file by now came during the turn.
    pub(super) fn mark_end(&mut self, turn: &str, outcome: Outcome, gap: bool) {
        let Some(located) = self.located.get_mut(turn) else {
            return;
        };
        located.interrupted = outcome == Outcome::Interrupted;
        if gap || outcome == Outcome::Unknown {
            return;
        }
        located.ended = Some(Instant::now());
        located.until = self.parts.get_mut(located.part).and_then(Part::measure);
    }
    pub(super) fn forget_parts(&mut self) {
        self.parts.clear();
        self.located.clear();
        self.spot = None;
    }
    /// From here on the transcript is the account's that adopts the agent.
    pub(super) fn begin_parts_here(&mut self) {
        self.forget_parts();
        let transcript = self.conversation.as_ref();
        let sighting = transcript.and_then(|conversation| {
            Sighting::new(self.harness, conversation, &Moment::Other, None)
        });
        if let Some(sighting) = sighting {
            self.begin_part(&sighting);
        }
    }

    /// Whether anybody may read its transcript at all.
    pub fn is_readable(&self) -> bool {
        self.is_managed() && !self.erased
    }
    /// `part` is what a cursor names, so it can be anything.
    pub fn source(
        &self,
        turn: Option<&str>,
        part: Option<usize>,
        now: Instant,
    ) -> Result<Source, HistoryRefusal> {
        if !self.is_readable() {
            return Err(HistoryRefusal::Unsupported);
        }
        let asked = match turn {
            Some(turn) => {
                let located = self.located.get(turn);
                Some(located.ok_or(HistoryRefusal::TurnUnmapped)?)
            }
            None => None,
        };
        let own = asked.map(|located| located.part);
        if own.is_some() && part.is_some() && own != part {
            return Err(HistoryRefusal::StaleCursor);
        }
        let last = self.parts.len().checked_sub(1);
        let number = own.or(part).or(last).ok_or(HistoryRefusal::Unsupported)?;
        let found = self.parts.get(number).ok_or(HistoryRefusal::StaleCursor)?;

        let linked = self.located.iter().filter(|(_, l)| l.part == number);
        let linked: io::Result<Vec<_>> = linked.map(|(id, l)| l.linked(&self.id, id)).collect();
        let mut linked = linked.map_err(|_| HistoryRefusal::Unsupported)?;
        linked.sort_by_key(|linked| linked.hooked);
        let place = turn.and_then(|turn| linked.iter().position(|linked| linked.turn == turn));
        Ok(Source {
            harness: self.harness,
            config_dir: self.place.as_ref().and_then(|p| p.config_dir.clone()),
            part: found.clone(),
            number,
            turn: place.zip(asked.map(|located| self.ending(located, turn, now))),
            linked,
        })
    }
    fn ending(&self, located: &Located, turn: Option<&str>, now: Instant) -> Ending {
        let runs = self.turn.as_ref().map(|t| t.id.as_str()) == turn;
        let is_fresh = |ended| now.saturating_duration_since(ended) < FRESH;
        if runs {
            Ending::Fresh
        } else if located.interrupted {
            Ending::Interrupted
        } else if located.ended.is_some_and(is_fresh) {
            Ending::Fresh
        } else {
            Ending::Over
        }
    }
}

impl Located {
    fn linked(&self, session: &str, turn: &str) -> io::Result<Linked> {
        let key = Unresolved {
            message: self.message.clone(),
            session: session.into(),
            attempt: self.attempt.clone(),
        };
        Ok(Linked {
            turn: turn.into(),
            opening: opening(&key)?,
            closing: closing(&key)?,
            message: key.message,
            native: self.native.clone(),
            hooked: self.hooked,
            until: self.until,
        })
    }
}

impl Log {
    /// Call before `hook`, with what was there when the hook arrived. The link that
    /// `hook` makes, now or with the next `working`, takes it along.
    pub fn see(&mut self, id: &str, sighting: Option<&Sighting>) -> io::Result<()> {
        let session = self.session(id)?;
        let last = session.parts.last();
        match sighting.filter(|_| session.keeps_parts()) {
            None => self.remember(id, |s| s.spot = None),
            Some(sighting) if last.is_some_and(|part| part.goes_on(sighting)) => {
                self.remember(id, |s| s.note_sighting(sighting))
            }
            Some(sighting) => self.update(id, |s| {
                s.begin_part(sighting);
                s.note_sighting(sighting);
                Ok(())
            }),
        }
    }
}
