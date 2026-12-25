//! A session that Claude Code has moved to the background: its conversation goes on in a
//! process of a daemon, and the tab's own process only shows it (specs/background.spock).
use super::{input::HOOK_MS, *};

/// Claude Code made `copy` from `from` when it moved the session. Only a resume goes by
/// this. The copy's hooks count once a prompt from onod has proved where it is.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Moved {
    pub from: String,
    pub copy: String,
}

impl Session {
    /// The process in which the conversation goes on, if that is not the tab's own.
    pub fn background(&self) -> Option<ProcessIdentity> {
        self.background
    }
    /// Whether the conversation on file is no longer the one of the tab's own agent. It can
    /// be in another session's process by now.
    pub fn goes_on_elsewhere(&self) -> bool {
        self.elsewhere || self.background.is_some()
    }
    /// It is no longer known where the conversation goes on, only that it is not in the tab.
    pub(super) fn lose_background(&mut self) {
        self.elsewhere |= self.background.take().is_some();
    }
    /// The copy of the conversation on file that may have gone on since.
    pub fn copy(&self) -> Option<&str> {
        let moved = self.moved.as_ref()?;
        let is_current = self.conversation.as_ref()?.id == moved.from;
        is_current.then_some(&moved.copy)
    }
    /// Whether a prompt can be the one that onod has just typed here. An attempt can stay
    /// in `Slot::Typing` for a whole turn, in which the agent can give the text to others.
    pub fn awaits(&self, prompt: &str, now: u64) -> bool {
        let Slot::Typing { key, .. } = &self.slot else {
            return false;
        };
        let is_recent = |at: u64| now <= at.saturating_add(HOOK_MS);
        !self.ended && self.entered_at.is_some_and(is_recent) && self.texts_in(prompt).contains(key)
    }
}

impl Log {
    /// The sessions of this harness that wait for this prompt.
    pub fn awaiting(&self, harness: Harness, prompt: &str, now: u64) -> Vec<&str> {
        self.sessions()
            .filter(|s| s.harness == harness && s.awaits(prompt, now))
            .map(Session::id)
            .collect()
    }
    /// Whether onod typed this prompt in the tab of another open session.
    pub fn is_anothers_prompt(&self, id: &str, prompt: &str) -> bool {
        let mut others = self.sessions().filter(|s| s.id != id && !s.ended);
        others.any(|s| !s.texts_in(prompt).is_empty())
    }
    /// This process has just taken the prompt that onod typed. It is no other session's
    /// from now on. What the conversation lost before went unheard.
    pub fn goes_on_in(&mut self, id: &str, agent: ProcessIdentity) -> io::Result<()> {
        let others = self.sessions().filter(|s| s.id != id && !s.ended);
        let others = others.filter(|s| s.background == Some(agent));
        let others: Vec<_> = others.map(|s| s.id.clone()).collect();
        for other in others {
            self.update(&other, |s| {
                s.lose_background();
                s.forget_injected();
                Ok(())
            })?;
        }
        self.update(id, |s| {
            s.background = Some(agent);
            if !s.full {
                s.forget_injected();
            }
            Ok(())
        })
    }
    /// The tab's own agent goes on with a conversation of its own.
    pub fn goes_on_in_its_tab(&mut self, id: &str) -> io::Result<()> {
        let s = self.session(id)?;
        if !s.goes_on_elsewhere() && s.moved.is_none() {
            return Ok(());
        }
        self.update(id, |s| {
            s.background = None;
            s.elsewhere = false;
            s.moved = None;
            Ok(())
        })
    }
    pub fn note_move(&mut self, id: &str, moved: Moved) -> io::Result<()> {
        self.update(id, |s| {
            s.moved = Some(moved);
            Ok(())
        })
    }
}
