//! Why the last turn failed (RFD 0008, section 2). Program status alone ends a turn, and
//! the failure is logged at once. Its cause is there by then, or it comes later, from the
//! transcript or a hook. No later turn gets it.
use super::*;
use crate::history;
use ono_harnesses::failure;

/// When to read the transcript again, in ms after the end of the turn. In the
/// measurements the line came after 300 at most.
const AGAIN_MS: [u64; 4] = [50, 200, 1_000, 5_000];

/// A turn that failed, and nobody knows why yet. A restart forgets it.
#[derive(Debug, Clone)]
pub(super) struct Question {
    turn: String,
    /// None if a hook answers it.
    search: Option<Search>,
}
#[derive(Debug, Clone)]
struct Search {
    native: String,
    ended_ms: u64,
    tries: usize,
}
impl Search {
    fn due(&self) -> Option<u64> {
        let wait = AGAIN_MS.get(self.tries)?;
        Some(self.ended_ms.saturating_add(*wait))
    }
}

impl Session {
    /// Whether a hook brings the cause. For the others it is in the transcript.
    fn is_told_by_hooks(&self) -> bool {
        matches!(self.harness, Harness::Agy | Harness::Pi)
    }
    /// The cause of this failure, if it is known by now. Otherwise the question is open.
    pub(super) fn cause_of(
        &mut self,
        turn: &str,
        ended: Option<&Turn>,
        clock: &impl Clock,
    ) -> Option<FailureCause> {
        let noted = ended.and_then(|turn| turn.cause);
        let native = ended.and_then(|turn| turn.native.clone());
        // A turn that nobody saw begin has not taken the ID from the hook.
        let native = native.or_else(|| self.native.take());
        let has_hook = self.is_told_by_hooks();
        let cause = noted.or_else(|| self.look_for_cause(native.as_deref()?, clock));
        if cause.is_none() && (has_hook || native.is_some()) {
            let search = native.filter(|_| !has_hook).map(|native| Search {
                native,
                ended_ms: clock.awake_ms(),
                tries: 0,
            });
            self.unexplained = Some(Question {
                turn: turn.to_owned(),
                search,
            });
        }
        cause
    }
    /// Reads the end of the transcript, which is a local file, and waits for nothing. One
    /// that cannot be read says nothing.
    fn look_for_cause(&self, native: &str, clock: &impl Clock) -> Option<FailureCause> {
        let path = self.conversation.as_ref()?.transcript.as_ref()?;
        let mut file = history::open_file(path).ok()?;
        let now = clock.unix_ms() / 1000;
        failure::in_transcript(self.harness, &mut file, native, now).ok()?
    }
    /// Claude Code gives a prompt that it queues the ID of the one that runs. Codex can give
    /// several prompts one turn, and that is theirs.
    fn hears_prompt(&mut self, native: Option<&str>) {
        self.queued =
            self.harness == Harness::Claude && native.is_some() && self.heard.as_deref() == native;
        self.heard = native.map(str::to_owned);
    }
    fn explain(&mut self, cause: FailureCause) -> io::Result<()> {
        match self.unexplained.take() {
            // Nobody hears of its events or acknowledges them, and an onod from before this
            // one does not start while it is on file.
            Some(_) if self.adoption() == Some(Adoption::Found) => Ok(()),
            Some(Question { turn, .. }) => self.emit(Lifecycle::FailureExplained { turn, cause }),
            None => Ok(()),
        }
    }
    /// Whether the transcript is read again within a second or so.
    pub(super) fn looks_for_cause(&self) -> bool {
        let search = self.unexplained.as_ref().and_then(|q| q.search.as_ref());
        search.is_some_and(|search| search.tries < AGAIN_MS.len() - 1)
    }
}

impl Log {
    /// The harness's own ID of a prompt, from its hook: for the open turn, or else for the
    /// next one. If a turn takes several prompts, the last one counts.
    pub fn prompted(&mut self, id: &str, native: &str) -> io::Result<()> {
        self.remember(id, |s| {
            s.hears_prompt(Some(native));
            match &mut s.turn {
                Some(turn) => turn.native = Some(native.to_owned()),
                None => s.native = Some(native.to_owned()),
            }
        })
    }
    /// The next turn is not that of the last prompt with an ID, such as one that a
    /// background job starts. It gets no cause. `native` is the ID of what it was given.
    pub fn unprompted(&mut self, id: &str, native: Option<&str>) -> io::Result<()> {
        self.remember(id, |s| {
            s.hears_prompt(native);
            s.native = None;
        })
    }
    /// A hook says that a run begins. The hooks of agy and Pi name no turn, so what was
    /// known or asked before is about another one.
    pub fn begins(&mut self, id: &str) -> io::Result<()> {
        if !self.session(id)?.is_told_by_hooks() {
            return Ok(());
        }
        self.remember(id, |s| {
            s.unexplained = None;
            if let Some(turn) = &mut s.turn {
                turn.cause = None;
            }
        })
    }
    /// A hook that comes at the end of a turn says why it failed, or that it did not. It
    /// can come before the status or after it.
    pub fn stopped(&mut self, id: &str, cause: Option<FailureCause>) -> io::Result<()> {
        let session = self.session(id)?;
        // Out of sight a turn can have come and gone, so the hook may be about another one.
        if session.closing {
            return Ok(());
        }
        if session.turn.is_some() {
            return self.remember(id, |s| {
                if let Some(turn) = &mut s.turn {
                    turn.cause = cause;
                }
            });
        }
        match cause {
            Some(cause) if session.unexplained.is_some() => self.update(id, |s| s.explain(cause)),
            _ => Ok(()),
        }
    }
    /// Reads the transcript again if that is due.
    pub(super) fn search_cause(&mut self, id: &str, clock: &impl Clock) -> io::Result<()> {
        let session = self.session(id)?;
        let question = session.unexplained.as_ref();
        let Some(search) = question.and_then(|q| q.search.as_ref()) else {
            return Ok(());
        };
        if search.due().is_none_or(|due| clock.awake_ms() < due) {
            return Ok(());
        }
        if let Some(cause) = session.look_for_cause(&search.native, clock) {
            return self.update(id, |s| s.explain(cause));
        }
        self.remember(id, |s| {
            if let Some(search) = s.unexplained.as_mut().and_then(|q| q.search.as_mut()) {
                search.tries += 1;
                if search.due().is_none() {
                    s.unexplained = None;
                }
            }
        })
    }
}
