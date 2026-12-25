//! What one connection still has to say, in order. Everything is put in under the
//! engine's lock, so an answer never overtakes an event that came before it. The worker would
//! otherwise take an old `Busy` for the tab's present state.
use crate::{
    delivery::{Session, Source},
    engine::{Engine, Question},
    log::Log,
    worker::{
        link::Link,
        wire::{HostMessage, Own, Refusal},
    },
};
use ono_harnesses::event::{
    BusyState, ClearState, DeliveryResult, Event, FoundAgent, HostReport, Lifecycle, Written,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    time::Instant,
};

/// Whether the worker knows of late prompts, refusals, failed clears and gaps. One that
/// does not closes the connection over a message, an event or a state of that kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Recovery {
    /// It has said nothing yet. Its `hello` would come first.
    #[default]
    Unsaid,
    Unknown,
    Known,
}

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
    /// The same for a cause that comes after its failure.
    tells_causes: bool,
    /// The same for a turn that goes on by itself.
    tells_continued: bool,
    /// The same for writes to a transcript.
    tells_activity: bool,
    /// The last list of agents that nobody has adopted.
    found: Option<Vec<FoundAgent>>,
    /// Where the log of each agent that a person started began when it was last sent.
    lines: BTreeMap<String, u64>,
    recovery: Recovery,
    /// What this machine is called there.
    host: String,
}

impl Outgoing {
    /// What onod says first on every connection: the holds, also if there are none,
    /// then whatever nobody has acknowledged, then which turns took which message.
    pub(super) fn begin(engine: &mut Engine, link: &Link) -> Self {
        let mut outgoing = Self {
            host: link.host.to_string(),
            ..Self::default()
        };
        let (holds, links): (Vec<_>, Vec<_>) = engine
            .replay(link)
            .into_iter()
            .partition(|report| matches!(report, HostReport::TabHolds { .. }));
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
        for report in engine.drain_reports() {
            self.report(engine.log(), report);
        }
        for session in engine.log().sessions().filter(|s| s.is_managed()) {
            let is_new = self.begins(session);
            if self.mute.contains(session.id()) {
                continue;
            }
            let last = self.sent.get(session.id()).copied().unwrap_or(0);
            let fresh = session.events().iter().filter(|e| e.sequence > last);
            for event in fresh {
                let stand_in = match &event.event {
                    Lifecycle::Gap if self.recovery != Recovery::Known => Some("onod/gap"),
                    Lifecycle::FailureExplained { .. } if !self.tells_causes => Some("onod/cause"),
                    // To that worker the agent looks idle until its next turn. A prompt gets
                    // `busy` meanwhile.
                    Lifecycle::Continued { .. } if !self.tells_continued => Some("onod/continued"),
                    _ => None,
                };
                let event = match stand_in {
                    // The worker refuses whatever comes behind a missing number.
                    Some(_) if self.awaits_hello() => break,
                    Some(record) => without_meaning(event, record),
                    None => event.clone(),
                };
                self.sent.insert(session.id().to_owned(), event.sequence);
                self.queue.push_back(Own::Event { event }.into());
            }
            if is_new {
                let holds = session.holds().into_iter().map(|hold| HostReport::TabHold {
                    change: ClearState::Active(hold),
                });
                let refusal = session.is_refused().then(|| HostReport::ComposerRefusal {
                    session: session.id().to_owned(),
                    refused: true,
                });
                for report in holds.chain(refusal).chain(session.links()) {
                    self.report(engine.log(), report);
                }
            }
        }
        for key in engine.log().unresolved() {
            let id = (key.session.clone(), key.attempt.clone());
            if self.unresolved.insert(id) {
                self.queue
                    .push_back(Own::Unresolved { key: key.clone() }.into());
            }
        }
        if self.recovery == Recovery::Known {
            for key in engine.log().taken_late() {
                let id = (key.session.clone(), key.attempt.clone());
                if self.taken.insert(id) {
                    self.queue
                        .push_back(HostReport::Taken { key: key.clone() }.into());
                }
            }
        }
        for (request, question) in engine.drain_questions() {
            let asked = match question {
                Question::Prompts { session } => Own::AskUnresolved { request, session },
                Question::Decide(decision) => Own::Decide { request, decision },
                Question::Restart { session, apply } => Own::Restart {
                    request,
                    session,
                    apply,
                },
            };
            self.queue.push_back(asked.into());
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

    /// The worker's `hello`. What it knows of is told from now on, and as it stands.
    pub(super) fn greeted(&mut self, engine: &mut Engine, features: &[String]) {
        self.add_news(engine);
        let knows = |name: &str| features.iter().any(|feature| feature == name);
        self.tells_causes = knows("causes");
        self.tells_continued = knows("continued");
        self.tells_activity = knows("activity");
        if knows("recovery") {
            self.recovery = Recovery::Known;
            let refusals = engine.log().refusals(self.host.clone());
            self.queue.push_back(refusals.into());
        } else {
            self.recovery = Recovery::Unknown;
        }
        if knows("adopt") {
            // The whole list, now and after each change.
            self.tells_found = true;
            self.add_news(engine);
        }
        if knows("names") {
            self.tells_renames = true;
            self.queue
                .extend(engine.renames().into_iter().map(Into::into));
        }
    }

    pub(super) fn tells_activity(&self) -> bool {
        self.tells_activity
    }

    /// The agents whose silence the worker counts, with where they write. One that waits for
    /// a person is not silent, and of a mute one the worker has an old turn or none. One that
    /// is closing counts: after a restart all of them are, until Rex has answered.
    pub(super) fn at_work(&self, log: &Log) -> Vec<(String, Source)> {
        let is_at_work = |s: &&Session| {
            s.is_managed()
                && !s.ended()
                && s.turn().is_some()
                && !s.is_blocked()
                && !self.mute.contains(s.id())
        };
        let found = log.sessions().filter(is_at_work).filter_map(|session| {
            let source = session.source(None, None, Instant::now()).ok()?;
            Some((session.id().to_owned(), source))
        });
        found.collect()
    }

    /// Behind the events that are already in the queue. One can have been refused since
    /// `at_work`.
    pub(super) fn add_activity(&mut self, mut sessions: Vec<Written>) {
        sessions.retain(|written| !self.mute.contains(&written.session));
        if sessions.is_empty() {
            return;
        }
        let host = self.host.clone();
        self.queue
            .push_back(HostReport::Activity { host, sessions }.into());
    }

    /// Whether the worker has yet to say what it knows.
    pub(super) fn awaits_hello(&self) -> bool {
        self.recovery == Recovery::Unsaid
    }

    /// Something else came first, so there will be no `hello`.
    pub(super) fn not_greeted(&mut self, engine: &mut Engine) {
        self.recovery = Recovery::Unknown;
        self.add_news(engine);
    }

    pub(super) fn add(&mut self, log: &Log, message: HostMessage) {
        match message {
            HostMessage::Report(report) => self.report(log, report),
            HostMessage::Own(Own::Reply { key, result }) if self.recovery != Recovery::Known => {
                let result = without_composer(result);
                self.queue.push_back(Own::Reply { key, result }.into());
            }
            own => self.queue.push_back(own),
        }
    }

    /// Leaves out what the worker does not know. It is all said again after a `hello` from
    /// one that does, and a clear without an answer is asked for again.
    fn report(&mut self, log: &Log, report: HostReport) {
        match report {
            HostReport::Renamed { .. } if !self.tells_renames => {}
            HostReport::ComposerRefusal { .. }
            | HostReport::ComposerRefusals { .. }
            | HostReport::Taken { .. }
            | HostReport::ClearFailed { .. }
                if self.recovery == Recovery::Unsaid => {}
            HostReport::ComposerRefusal { .. }
            | HostReport::ComposerRefusals { .. }
            | HostReport::Taken { .. }
                if self.recovery == Recovery::Unknown => {}
            // It would wait for its answer until the next connection. So it hears that the
            // clear is done, and that the tab is in the way again.
            HostReport::ClearFailed { key } if self.recovery == Recovery::Unknown => {
                let holds = log.session(key.session()).map(Session::holds);
                let gate_open = false;
                self.queue
                    .push_back(HostReport::Cleared { key, gate_open }.into());
                let holds = holds.unwrap_or_default().into_iter();
                self.queue.extend(holds.map(|hold| {
                    let change = ClearState::Active(hold);
                    HostReport::TabHold { change }.into()
                }));
            }
            known => self.queue.push_back(known.into()),
        }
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

/// An event with this one's place in the order that means nothing to a worker that does not
/// know this one. No program has a record of this name, so it lifts no block. The number has
/// to be used, and `onod` still counts a gap itself when a message is sent again.
fn without_meaning(event: &Event, record: &str) -> Event {
    Event {
        event: Lifecycle::Unblocked {
            record: Some(record.into()),
        },
        ..event.clone()
    }
}

/// `working` has the same effect there: a message that has to go now is refused, and any
/// other waits for `ready`.
fn without_composer(result: DeliveryResult) -> DeliveryResult {
    match result {
        DeliveryResult::Busy {
            state: BusyState::Composer,
        } => DeliveryResult::Busy {
            state: BusyState::Working,
        },
        known => known,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ono_harnesses::event::Unresolved;

    #[test]
    fn only_a_worker_that_knows_of_composers_hears_that_one_was_not_empty() {
        let path = std::env::temp_dir().join(format!("onod-outgoing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let log = Log::open(&path).unwrap();
        let busy = |state| DeliveryResult::Busy { state };
        for (recovery, told) in [
            (Recovery::Unsaid, BusyState::Working),
            (Recovery::Unknown, BusyState::Working),
            (Recovery::Known, BusyState::Composer),
        ] {
            let mut outgoing = Outgoing {
                recovery,
                ..Outgoing::default()
            };
            for (state, expected) in [
                (BusyState::Composer, told),
                (BusyState::Typing, BusyState::Typing),
            ] {
                let key = Unresolved {
                    message: "m".into(),
                    session: "s".into(),
                    attempt: "a".into(),
                };
                let result = busy(state);
                outgoing.add(&log, Own::Reply { key, result }.into());
                let Some(HostMessage::Own(Own::Reply { result, .. })) = outgoing.next() else {
                    panic!("no reply")
                };
                assert_eq!(result, busy(expected), "{recovery:?}");
            }
        }
        drop(log);
        std::fs::remove_dir_all(path).unwrap();
    }
}
