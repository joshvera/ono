//! What one connection still has to say, in order. Everything is put in under the
//! engine's lock, so an answer never overtakes an event that came before it. The worker would
//! otherwise take an old `Busy` for the tab's present state.
use crate::{
    delivery::Session,
    engine::Engine,
    worker::{
        link::Link,
        wire::{HostMessage, Own, Refusal},
    },
};
use ono_harnesses::event::{ClearState, FoundAgent, HostReport};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Default)]
pub(super) struct Outgoing {
    queue: VecDeque<HostMessage>,
    /// The last event sent, by session.
    sent: BTreeMap<String, u32>,
    /// Attempts reported as unresolved, by session and attempt.
    unresolved: BTreeSet<(String, String)>,
    /// The same for those whose prompt came late.
    taken: BTreeSet<(String, String)>,
    /// Sessions that the worker does not have, or whose next event is gone. Their
    /// events stay in the log.
    mute: BTreeSet<String>,
    /// Where each session was last started over. Every event behind a gap is refused.
    restarted: BTreeMap<String, u32>,
    /// Whether the worker knows of renames. It says so in its `hello`.
    tells_renames: bool,
    /// The same for adoptions.
    tells_found: bool,
    /// The last list of agents that nobody has adopted.
    found: Option<Vec<FoundAgent>>,
    host: String,
    /// Where the log of each agent that a person started began when it was last sent.
    lines: BTreeMap<String, u64>,
}

impl Outgoing {
    /// What onod says first on every connection: the holds, also if there are none,
    /// then whatever nobody has acknowledged, then which turns took which message.
    pub(super) fn begin(engine: &mut Engine, link: &Link) -> Self {
        let mut outgoing = Self {
            host: link.host.to_string(),
            ..Self::default()
        };
        let (holds, links): (Vec<_>, Vec<_>) =
            engine.replay(link).into_iter().partition(|report| {
                matches!(
                    report,
                    HostReport::TabHolds { .. } | HostReport::ComposerRefusals { .. }
                )
            });
        outgoing.queue.extend(holds.into_iter().map(Into::into));
        let managed = engine.log().sessions().filter(|s| s.is_managed());
        let by_hand = managed.filter(|s| s.by_hand().is_some());
        outgoing
            .lines
            .extend(by_hand.map(|s| (s.id().to_owned(), s.line())));
        outgoing.add_news(engine);
        outgoing.queue.extend(links.into_iter().map(Into::into));
        outgoing
    }

    /// Adds what has happened since. A hold is lifted before the `ready` it allows.
    pub(super) fn add_news(&mut self, engine: &mut Engine) {
        let mut reports = engine.drain_reports();
        if !self.tells_renames {
            reports.retain(|report| !matches!(report, HostReport::Renamed { .. }));
        }
        self.queue.extend(reports.into_iter().map(Into::into));
        for session in engine.log().sessions().filter(|s| s.is_managed()) {
            let is_new = self.begins(session);
            if self.mute.contains(session.id()) {
                continue;
            }
            let last = self.sent.get(session.id()).copied().unwrap_or(0);
            let fresh = session.events().iter().filter(|e| e.sequence > last);
            let fresh = fresh.map(|event| {
                Own::Event {
                    event: event.clone(),
                }
                .into()
            });
            self.queue.extend(fresh);
            if let Some(event) = session.events().back().filter(|e| e.sequence > last) {
                self.sent.insert(session.id().to_owned(), event.sequence);
            }
            if is_new {
                let holds = session.holds().into_iter().map(|hold| HostReport::TabHold {
                    change: ClearState::Active(hold),
                });
                let refusal = session.is_refused().then(|| HostReport::ComposerRefusal {
                    session: session.id().to_owned(),
                    refused: true,
                });
                let news = holds.chain(refusal).chain(session.links());
                self.queue.extend(news.map(Into::into));
            }
        }
        for key in engine.log().unresolved() {
            let id = (key.session.clone(), key.attempt.clone());
            if self.unresolved.insert(id) {
                self.queue
                    .push_back(Own::Unresolved { key: key.clone() }.into());
            }
        }
        for key in engine.log().taken_late() {
            let id = (key.session.clone(), key.attempt.clone());
            if self.taken.insert(id) {
                self.queue
                    .push_back(HostReport::Taken { key: key.clone() }.into());
            }
        }
        if !self.tells_found {
            return;
        }
        let found = engine.found(&self.host);
        if self.found.as_ref() != Some(&found) {
            self.found = Some(found.clone());
            let report = HostReport::Found {
                host: self.host.clone(),
                agents: found,
            };
            self.queue.push_back(report.into());
        }
        for ask in engine.drain_asks() {
            let (request, session) = (ask.request, ask.session);
            let (name, emoji) = (ask.name, ask.emoji);
            let ask = Own::Adopt {
                request,
                session,
                name,
                emoji,
            };
            self.queue.push_back(ask.into());
        }
    }

    /// Whether the worker has this agent since the last time, or its log has started over.
    /// Then nothing counts that was said of it before on this connection.
    fn begins(&mut self, session: &Session) -> bool {
        let id = session.id();
        if session.by_hand().is_none() || self.lines.get(id) == Some(&session.line()) {
            return false;
        }
        self.lines.insert(id.to_owned(), session.line());
        self.sent.remove(id);
        self.mute.remove(id);
        self.restarted.remove(id);
        true
    }

    /// The whole list, now and after each change.
    pub(super) fn tell_found(&mut self, engine: &mut Engine) {
        self.tells_found = true;
        self.add_news(engine);
    }

    /// From now on, and those that the worker has not taken.
    pub(super) fn tell_renames(&mut self, engine: &mut Engine) {
        self.add_news(engine);
        self.tells_renames = true;
        self.queue
            .extend(engine.renames().into_iter().map(Into::into));
    }

    pub(super) fn add(&mut self, message: impl Into<HostMessage>) {
        self.queue.push_back(message.into());
    }

    pub(super) fn next(&mut self) -> Option<HostMessage> {
        self.queue.pop_front()
    }

    /// The worker did not store an event. Returns what onod's own log should say.
    pub(super) fn refused(
        &mut self,
        id: &str,
        error: &Refusal,
        session: Option<&Session>,
    ) -> Option<String> {
        let reason = match error {
            Refusal::SequenceGap { expected } => {
                let has = |s: &Session| s.events().iter().any(|e| e.sequence == *expected);
                if self.restarted.get(id) == Some(expected) {
                    return None;
                }
                if session.is_some_and(has) {
                    self.restarted.insert(id.into(), *expected);
                    self.sent.insert(id.into(), expected.saturating_sub(1));
                    return None;
                }
                format!("the worker misses event {expected} of session {id}, which is gone here")
            }
            Refusal::NotFound => format!("the worker has no session {id}"),
            Refusal::Other => format!("the worker does not take the events of session {id}"),
        };
        self.mute.insert(id.into()).then_some(reason)
    }
}
