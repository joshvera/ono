use super::{input::REST_MS, *};
use ono_harnesses::{
    self as harness, Agy, Claude, Codex, GateInputs, HarnessAdapter, Pi, StatusState, TabState,
    TurnInputs, sets_hold, takes_back_ready,
};
use ono_rex::ExitReason;

/// Undo brings a closed tab back for about a minute.
const UNDO_MS: u64 = 120_000;
/// A tab that moves arrives in its next session long before that.
const MOVE_MS: u64 = 10_000;
/// How often to read a tab that may be moving, and any other missing one.
const POLL_MS: u64 = 1_000;
const RETRY_MS: u64 = 5_000;
/// How many events there are for `ono watch` of an agent that nobody has adopted. They
/// are never sent.
const RECENT: usize = 64;

// Rex's types deliberately have no storage format.
pub(super) mod records {
    use super::*;
    #[derive(Serialize, Deserialize)]
    enum Value {
        Idle,
        Working,
        Blocked(String),
        Done,
        Error,
    }
    pub fn serialize<S: serde::Serializer>(r: &Records, s: S) -> Result<S::Ok, S::Error> {
        r.iter()
            .map(|(id, r)| {
                (
                    match id {
                        RecordId::Main => None,
                        RecordId::Named(n) => Some(n),
                    },
                    r.updated_at,
                    match &r.status {
                        Status::Idle => Value::Idle,
                        // An older onod would not start over a new one. Rex is read anyway.
                        Status::Working | Status::Resting | Status::RestingBeside { .. } => {
                            Value::Working
                        }
                        Status::Blocked { kind } => Value::Blocked(kind.clone()),
                        Status::Done => Value::Done,
                        Status::Error => Value::Error,
                    },
                )
            })
            .collect::<Vec<_>>()
            .serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Records, D::Error> {
        Ok(Vec::<(Option<String>, u64, Value)>::deserialize(d)?
            .into_iter()
            .map(|(id, updated_at, v)| {
                (
                    id.map_or(RecordId::Main, RecordId::Named),
                    Report {
                        updated_at,
                        status: match v {
                            Value::Idle => Status::Idle,
                            Value::Working => Status::Working,
                            Value::Blocked(kind) => Status::Blocked { kind },
                            Value::Done => Status::Done,
                            Value::Error => Status::Error,
                        },
                    },
                )
            })
            .collect())
    }
}
pub(super) mod record_ids {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        ids: &BTreeSet<RecordId>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_seq(ids.iter().map(|id| match id {
            RecordId::Main => None,
            RecordId::Named(name) => Some(name),
        }))
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeSet<RecordId>, D::Error> {
        let ids = Vec::<Option<String>>::deserialize(d)?.into_iter();
        Ok(ids
            .map(|id| id.map_or(RecordId::Main, RecordId::Named))
            .collect())
    }
}
impl Session {
    fn next_event_id(&self) -> io::Result<String> {
        let next = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| io::Error::other("id exhausted"))?;
        Ok(format!("{}:{next}", self.id))
    }
    fn fresh(&mut self) -> io::Result<String> {
        let id = self.next_event_id()?;
        self.next_id += 1;
        Ok(id)
    }
    fn append(&mut self, id: String, event: Lifecycle) -> io::Result<()> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| io::Error::other("sequence exhausted"))?;
        let sequence = self.sequence;
        if matches!(
            event,
            Lifecycle::Working
                | Lifecycle::Continued { .. }
                | Lifecycle::TurnEnded { .. }
                | Lifecycle::Gap
        ) && let Some(key) = self.unsent().cloned()
            && let Some(entry) = self.entry_mut(&key)
        {
            entry.last_turn = Some(sequence);
        }
        self.events.push_back(Event {
            id,
            session: self.id.clone(),
            sequence,
            event,
        });
        self.forget_old_events();
        Ok(())
    }
    fn forget_old_events(&mut self) {
        if self.adoption() == Some(Adoption::Found) {
            let old = self.events.len().saturating_sub(RECENT);
            self.events.drain(..old);
        }
    }
    pub(super) fn emit(&mut self, event: Lifecycle) -> io::Result<()> {
        let id = self.fresh()?;
        self.append(id, event)
    }
    /// Somebody has adopted it. The log starts over with what is true now, and what was
    /// before is not reported. Every ID is new: the worker may know the old ones from an
    /// adoption that failed.
    pub(super) fn draw_line(&mut self, names: Names) -> io::Result<()> {
        self.fresh()?;
        self.line = self.next_id;
        self.adoption = Adoption::Adopted;
        self.names = names;
        self.sequence = 0;
        self.native = None;
        self.events.clear();
        self.owed.clear();
        self.links.clear();
        self.lost.clear();
        self.stops.clear();
        self.unexplained = None;
        self.expecting = None;
        self.begin_parts_here();
        self.assignment = None;
        self.forget_injected();
        // What another account has left in the tab. This one has never heard of the message.
        // It can only clear the tab, and nothing is said if a person sends the text later.
        // The sequence numbers of before mean nothing any more.
        self.abandon(Abandoned::Adopted);
        for entry in &mut self.receipts {
            entry.ack |= entry.result.is_given_up();
            entry.typed = false;
            entry.late = false;
            entry.last_turn = None;
        }
        self.drop_requests();
        if let Slot::Unconfirmed(key) = &self.slot {
            self.slot = Slot::Dirty(key.clone());
        }
        if let Some(mut turn) = self.turn.take() {
            let id = self.fresh()?;
            if self.sent.as_ref() == Some(&turn.id) {
                self.sent = Some(id.clone());
            }
            turn.id = id.clone();
            let (published, rests) = (turn.published, turn.rest_told);
            self.turn = Some(turn);
            if published {
                self.append(id.clone(), Lifecycle::Working)?;
                if rests {
                    self.emit(Lifecycle::Resting { turn: id })?;
                }
            }
        }
        for event in harness::open_blocks(&self.records) {
            self.emit(event)?;
        }
        if self.gate {
            self.emit(Lifecycle::Ready)?;
        }
        Ok(())
    }
    /// The worker has it although the file does not say so.
    pub(super) fn rejoin(&mut self) {
        self.adoption = Adoption::Adopted;
    }
    /// Forgets what another worker has asked for. The tab stays held.
    fn drop_requests(&mut self) {
        self.looks = Looks::default();
        self.emptying = None;
        self.answers.clear();
    }
    /// The worker does not have it. Whatever that one had to say about it is void.
    pub(super) fn let_go(&mut self) {
        self.drop_requests();
        self.adoption = match self.adoption {
            Adoption::Adopted | Adoption::LetGo => Adoption::LetGo,
            Adoption::Unsaid | Adoption::Found => {
                self.forget_parts();
                Adoption::Found
            }
        };
        self.assignment = None;
        self.marked = false;
        self.lose_background();
        self.forget_injected();
        self.forget_old_events();
    }
    fn settle_notices(&mut self) -> io::Result<()> {
        for turn in std::mem::take(&mut self.owed).into_keys() {
            self.emit(Lifecycle::SubagentsEnded {
                turn,
                outcome: SubagentOutcome::Unknown,
            })?;
        }
        Ok(())
    }
    /// onod has started again.
    pub(crate) fn restarted(&mut self) -> io::Result<()> {
        if self.harness == Harness::Codex && self.by_hand().is_some() {
            // Which conversation of Codex's shared daemon is its own is not on file, so onod
            // may not hear that it was compacted, or resumed in another tab.
            self.forget_injected();
        }
        self.disconnect(Abandoned::Restarted)
    }
    pub(crate) fn disconnect(&mut self, why: Abandoned) -> io::Result<()> {
        self.read_since_connect = false;
        // No hook waits for an answer from a daemon that has gone.
        self.approval = false;
        self.hide(why)
    }
    fn hide(&mut self, why: Abandoned) -> io::Result<()> {
        self.closing = true;
        self.gate = false;
        self.absence = None;
        self.closed = None;
        self.missing = None;
        self.retry_at = 0;
        // The next turn can come and go unseen, and a hook does not say of which one it is.
        self.unexplained = None;
        self.sent = None;
        self.wipe = None;
        self.expecting = None;
        self.abandon(why);
        self.lose_sight();
        if let Some(t) = &mut self.turn {
            t.unknown = true;
            t.cause = None;
        }
        self.settle_notices()
    }
    fn end(
        &mut self,
        reason: EndReason,
        stranded: bool,
        evidence: Option<ExitEvidence>,
    ) -> io::Result<()> {
        self.settle_notices()?;
        self.end_part(self.read_since_connect);
        self.abandon(Abandoned::Ended);
        self.stop_looking();
        self.turn = None;
        self.unexplained = None;
        self.native = None;
        self.slot = Slot::Free;
        self.refused = false;
        self.hold = None;
        self.absence = None;
        self.closed = None;
        self.missing = None;
        self.ended = true;
        self.closing = false;
        self.gate = false;
        self.wipe = None;
        self.sent = None;
        self.expecting = None;
        self.emit(Lifecycle::Ended {
            reason,
            stranded,
            evidence,
        })
    }
    /// The tab stayed missing over a gap, so nobody saw how it ended.
    fn end_unseen(&mut self, boot: &str) -> io::Result<()> {
        let reason = match ExitReason::missing(&self.boot, boot) {
            ExitReason::HostRebooted => EndReason::HostRebooted,
            ExitReason::Normal | ExitReason::Crashed => EndReason::Crashed,
        };
        self.end(reason, true, None)
    }
    /// Claude Code, Codex and Pi take back their status when they quit. Without having
    /// seen that, it counts as a crash.
    pub(super) fn leave(&mut self) -> io::Result<()> {
        if self.ended {
            return Ok(());
        }
        // agy leaves its status behind however it ends.
        let quit = self.records.is_empty() || self.harness == Harness::Agy && self.turn.is_none();
        let reason = if quit {
            EndReason::Normal
        } else {
            EndReason::Crashed
        };
        let stranded = self.turn.is_some() || !self.read_since_connect;
        self.end(reason, stranded, None)
    }
    /// Leaves only this agent's own records, and returns which the others were.
    pub(super) fn take_out_others(
        &self,
        records: &mut Records,
        reporters: &Reporters,
    ) -> BTreeSet<RecordId> {
        let reporter = |id: &RecordId| reporters.get(id).copied().flatten();
        let others = records.keys().filter(|id| self.is_anothers(reporter(id)));
        let others: BTreeSet<_> = others.cloned().collect();
        records.retain(|id, _| !others.contains(id));
        others
    }
    /// Whether a read says nothing of how this agent is, which is for its main record to
    /// say. Rex keeps the last status of one that rests, so that its absence means that
    /// the agent has quit. Of one that was at work it means nothing: Rex may have taken
    /// that away. One with an id can stay behind, or come before the first main one.
    fn loses_sight(&self, own: &Records, others: &BTreeSet<RecordId>) -> bool {
        let at_work = |r: &Report| {
            matches!(
                r.status,
                Status::Working
                    | Status::Resting
                    | Status::RestingBeside { .. }
                    | Status::Blocked { .. }
            )
        };
        let by_hand = self.by_hand().is_some();
        let main_is_hidden = || {
            self.displaced.contains(&RecordId::Main)
                || by_hand && main(&self.records).is_some_and(at_work)
        };
        let all_are_hidden = || {
            !others.is_empty()
                || self.out_of_sight()
                || by_hand && self.records.values().any(at_work)
        };
        others.contains(&RecordId::Main)
            || !own.contains_key(&RecordId::Main) && main_is_hidden()
            || own.is_empty() && all_are_hidden()
    }
    /// What the harness crate's status table needs to know about this session.
    fn status(&self) -> StatusState {
        StatusState {
            records: self.records.clone(),
            turn: match &self.turn {
                None => harness::Turn::Closed,
                Some(t) if t.possible || !t.published => harness::Turn::PossiblyOpen {
                    id: t.id.clone(),
                    published: t.published,
                },
                Some(t) => harness::Turn::Open { id: t.id.clone() },
            },
            tab: if self.closing {
                TabState::Closing {
                    read_since_connect: self.read_since_connect,
                }
            } else {
                TabState::Open
            },
            gate_open: self.gate,
            went_on: self.went_on,
            doubt: self.doubt,
        }
    }
    /// The table decides turns, blocks and exits. Here follows what they mean for
    /// deliveries, stops and holds. `refresh` asks the table about the gate
    /// afterwards, once those have changed.
    pub(super) fn observe(
        &mut self,
        observation: Observation,
        clock: &impl Clock,
    ) -> io::Result<()> {
        let gap = matches!(observation, Observation::Reconnected(_)) || !self.read_since_connect;
        let is_prompted = matches!(observation, Observation::Prompted { .. });
        let rested = self.rests();
        let reserved = self.next_event_id()?;
        let subagents = match &self.turn {
            Some(t) if !gap && !t.unknown => {
                Subagents::Count(t.agents.len().try_into().map_err(io::Error::other)?)
            }
            _ => Subagents::Unknown,
        };
        let inputs = TurnInputs {
            fresh_id: reserved.clone(),
            subagents,
            asked: self.turn.as_ref().is_some_and(|t| t.asked),
        };
        let shut = GateInputs {
            approval_pending: true,
            delivery_free: false,
            hold: None,
        };
        let (next, events) = transition(self.harness, self.status(), observation, inputs, shut);
        let held = sets_hold(self.harness, &next, &events);
        let had_rested = main(&self.records).is_some_and(|r| r.status.is_rest());
        if had_rested && main(&next.records).is_some_and(|r| r.status == Status::Working) {
            self.ran_unexplained |= matches!(self.slot, Slot::Typing { .. });
            if next.went_on || next.doubt == Some(Doubt::Any) {
                // The hook that says why has five seconds as well.
                self.doubt_due = Some(clock.awake_ms().saturating_add(input::HOOK_MS));
            }
        }
        (self.went_on, self.doubt) = (next.went_on, next.doubt);
        let current = match next.turn {
            harness::Turn::Closed => None,
            harness::Turn::Open { id } => Some((id, true, false)),
            harness::Turn::PossiblyOpen { id, published } => Some((id, published, true)),
        };
        let names_reserved = |id: &String| *id == reserved;
        if current.as_ref().is_some_and(|(id, ..)| names_reserved(id))
            || events
                .iter()
                .any(|e| matches!(e, Lifecycle::TurnEnded { turn, .. } if names_reserved(turn)))
        {
            self.fresh()?;
        }
        if !events.iter().any(|e| matches!(e, Lifecycle::Ended { .. })) {
            self.records = next.records;
        }
        self.see_turn(gap);

        let old = self.turn.take();
        let same = |id: &str| old.as_ref().is_some_and(|t| t.id == id);
        if let Some(t) = &old
            && t.published
            && current.as_ref().is_some_and(|(id, ..)| *id != t.id)
            && !events
                .iter()
                .any(|e| matches!(e, Lifecycle::TurnEnded { turn, .. } if *turn == t.id))
        {
            self.lost.insert(t.id.clone());
        }
        self.turn = current.map(|(id, published, possible)| {
            let kept = same(&id).then(|| old.clone()).flatten();
            Turn {
                rest_due: kept.as_ref().and_then(|t| t.rest_due),
                rest_told: kept.as_ref().is_some_and(|t| t.rest_told),
                published,
                possible,
                unknown: kept.as_ref().map_or(gap, |t| t.unknown),
                asked: kept.as_ref().is_some_and(|t| t.asked),
                native: kept.as_ref().and_then(|t| t.native.clone()),
                cause: kept.as_ref().and_then(|t| t.cause),
                agents: kept.map(|t| t.agents).unwrap_or_default(),
                id,
            }
        });
        if let Some(turn) = &mut self.turn {
            turn.native = self.native.take().or(turn.native.take());
            self.unexplained = None;
        }
        self.await_rest(rested, clock);
        // `refresh` says it again if the gate is open all the same.
        self.gate &= !takes_back_ready(&events);
        // The prompt that ends a turn is that of the next one, and its hook has put the
        // ID on the one that was open, if it has one.
        let ends = |e: &Lifecycle| matches!(e, Lifecycle::TurnEnded { .. });
        let native = (is_prompted && self.heard.is_some() && events.iter().any(ends))
            .then(|| old.as_ref()?.native.clone())
            .flatten();
        for mut event in events {
            if let Lifecycle::TurnEnded {
                turn,
                outcome,
                cause,
                ..
            } = &mut event
            {
                self.unexplained = None;
                if *outcome == Outcome::Errored {
                    *cause = self.cause_of(turn, old.as_ref(), clock);
                }
                // If nobody saw this turn begin, the prompt that waits for one was its own.
                self.native = None;
            }
            match event {
                Lifecycle::Working => {
                    let id = self
                        .turn
                        .as_ref()
                        .map(|t| t.id.clone())
                        .ok_or_else(|| io::Error::other("working without a turn"))?;
                    self.append(id.clone(), event)?;
                    self.sees_work();
                    if let Some((key, spot)) = self.expecting.take() {
                        self.link(key, id, spot)
                    }
                }
                Lifecycle::TurnEnded { ref turn, .. } => {
                    let id = if *turn == reserved {
                        reserved.clone()
                    } else {
                        self.fresh()?
                    };
                    let agents = old.as_ref().map(|t| t.agents.clone()).unwrap_or_default();
                    self.finish(id, event, agents, held, gap)?;
                }
                Lifecycle::Ended {
                    reason,
                    stranded,
                    evidence,
                } => return self.end(reason, stranded, evidence),
                Lifecycle::Continued { .. } => {
                    self.sees_work();
                    // Nobody would acknowledge it, and an onod from before this one does
                    // not start while it is on file.
                    if self.adoption() != Some(Adoption::Found) {
                        self.emit(event)?;
                    }
                }
                other => self.emit(other)?,
            }
        }
        if native.is_some() {
            match &mut self.turn {
                Some(turn) => turn.native = native,
                None => self.native = native,
            }
        }
        self.refresh()
    }
    /// The agent works. The end of that opens the gate as usual, and can free a held tab.
    fn sees_work(&mut self) {
        self.freeing.worked = self.is_held();
        self.refused = false;
    }
    /// An agent that has come to rest is reported as such after a while. Its `Stop` hook
    /// says when that began, unless it was lost or onod has started again since.
    fn await_rest(&mut self, rested: bool, clock: &impl Clock) {
        let rests = self.rests();
        let Some(turn) = &mut self.turn else {
            return;
        };
        if rests && !turn.rest_told {
            let due = clock.awake_ms().saturating_add(REST_MS);
            turn.rest_due.get_or_insert(due);
        } else if rested && !rests {
            turn.rest_due = None;
        }
    }
    fn finish(
        &mut self,
        id: String,
        event: Lifecycle,
        agents: BTreeSet<String>,
        held: bool,
        gap: bool,
    ) -> io::Result<()> {
        let Lifecycle::TurnEnded {
            turn,
            outcome,
            subagents,
            ..
        } = &event
        else {
            return Err(io::Error::other("not the end of a turn"));
        };
        if std::mem::take(&mut self.freeing.worked) && *outcome == Outcome::Completed {
            self.freeing.turned = true;
        }
        self.mark_end(turn, *outcome, gap);
        if matches!(subagents, Subagents::Count(n) if *n > 0) {
            self.owed.insert(turn.clone(), agents);
        }
        if held {
            self.wipe_due = None;
            self.wipe = if !gap && self.hold.is_none() && self.sent.as_ref() == Some(turn) {
                main(&self.records).map(|r| r.updated_at)
            } else {
                None
            };
            // A hold observed while draining reports before paste cancels
            // the provisional receipt in this very same checkpoint.
            if let Slot::Typing {
                key, due: u64::MAX, ..
            } = &self.slot
            {
                self.receipts.retain(|r| r.key != *key);
                self.slot = Slot::Free;
            }
            self.hold = Some(id.clone());
        }
        self.sent = None;
        if matches!(outcome, Outcome::Interrupted | Outcome::Unknown) {
            // Esc kills a running hook, and its text with it.
            self.forget_injected();
        }
        if !matches!(self.slot, Slot::Typing { .. } | Slot::Submitted { .. }) {
            self.pasted = None
        }
        self.append(id, event)
    }
    /// Whether the main record proves that the submitted prompt's turn has started.
    fn see_turn(&mut self, gap: bool) {
        let Some(report) = main(&self.records) else {
            return;
        };
        let working = report.status == Status::Working;
        let proof = working
            || gap
                && matches!(
                    report.status,
                    Status::Resting
                        | Status::RestingBeside { .. }
                        | Status::Blocked { .. }
                        | Status::Done
                        | Status::Error
                );
        if let Slot::Submitted {
            after: Some(after), ..
        } = self.slot
            && proof
            && report.updated_at > after
        {
            self.slot = Slot::Free
        }
        if working {
            self.wipe = None
        }
    }
    /// A read found the tab, so it is open whatever its records say.
    fn reopen(&mut self, records: Records, clock: &impl Clock) -> io::Result<()> {
        self.closing = false;
        self.read_since_connect = true;
        if self.is_held() {
            // A turn may have come and gone unseen, and taken the text.
            self.emit(Lifecycle::Gap)?;
        }
        self.observe(Observation::Reconnected(records), clock)
    }
    fn live(&mut self, change: Change, clock: &impl Clock) -> io::Result<()> {
        if self.ended {
            return Ok(());
        }
        if let Some(closed) = &mut self.closed {
            closed.quiet = None;
        }
        match &change {
            Change::Reported {
                record,
                reporter,
                report,
            } if self.is_anothers(*reporter) => {
                let known = self.records.get(record);
                if known.is_none_or(|known| report.updated_at > known.updated_at) {
                    self.displaced.insert(record.clone());
                }
                return Ok(());
            }
            Change::Removed { record, why }
                if self.displaced.contains(record)
                    || self.by_hand().is_some() && *why == Removal::ByRex =>
            {
                if self.records.contains_key(record) {
                    self.displaced.insert(record.clone());
                } else {
                    self.displaced.remove(record);
                }
                return Ok(());
            }
            _ => {}
        }
        // Of two reports with one time nothing tells which came first. The known
        // one may be from a read that already included this one.
        if let Change::Reported { record, report, .. } = &change {
            let known = self.records.get(record);
            if known.is_some_and(|known| report.updated_at <= known.updated_at) {
                return Ok(());
            }
            self.displaced.remove(record);
        }
        match change {
            Change::Hidden | Change::Returned => self.hide(Abandoned::OutOfSight),
            Change::BlockClosed => {
                // It has not come back, so the long wait goes on.
                let absence = self.absence;
                self.hide(Abandoned::OutOfSight)?;
                self.absence = absence;
                self.closed = Some(Closed::default());
                Ok(())
            }
            change => self.observe(Observation::Live(change), clock),
        }
    }
    /// Takes in a read that found no tab, once every event up to it is handled.
    pub(super) fn take_missing(
        &mut self,
        boot: &str,
        processed: u64,
        clock: &impl Clock,
    ) -> io::Result<()> {
        let now = clock.awake_ms();
        let Some(Missing { asked_ms, seq }) = self.missing else {
            return Ok(());
        };
        if processed < seq {
            return Ok(());
        }
        self.missing = None;
        if let Some(closed) = &mut self.closed {
            // It was due a second after the last read, and the next one a second later.
            let in_time = |quiet: &Quiet| now.saturating_sub(quiet.asked_ms) < 2 * POLL_MS;
            let since_ms = closed.quiet.filter(in_time).map_or(now, |q| q.since_ms);
            if asked_ms.saturating_sub(since_ms) >= MOVE_MS {
                return self.observe(Observation::Live(Change::BlockClosed), clock);
            }
            closed.quiet = Some(Quiet { since_ms, asked_ms });
        }
        if !self.read_since_connect {
            if self.boot != boot {
                return self.end_unseen(boot);
            }
            let since_ms = *self.absence.get_or_insert(now);
            if asked_ms.saturating_sub(since_ms) >= UNDO_MS {
                return self.end_unseen(boot);
            }
        }
        Ok(())
    }
    pub(super) fn refresh(&mut self) -> io::Result<()> {
        if self.ended {
            return Ok(());
        }
        let unused = TurnInputs {
            fresh_id: String::new(),
            subagents: Subagents::Unknown,
            asked: false,
        };
        let gate = GateInputs {
            approval_pending: self.approval,
            // Without an answer from Rex nothing can be typed either.
            delivery_free: self.slot == Slot::Free && !self.unavailable && !self.refused,
            hold: self.hold.clone(),
        };
        let (next, events) = transition(
            self.harness,
            self.status(),
            Observation::GateChanged,
            unused,
            gate,
        );
        self.gate = next.gate_open;
        events.into_iter().try_for_each(|event| self.emit(event))
    }
}

/// The table is an associated function of each adapter.
fn transition(
    harness: Harness,
    previous: StatusState,
    observation: Observation,
    turn: TurnInputs,
    gate: GateInputs,
) -> (StatusState, Vec<Lifecycle>) {
    let table = match harness {
        Harness::Claude => Claude::transition,
        Harness::Codex => Codex::transition,
        Harness::Agy => Agy::transition,
        Harness::Pi => Pi::transition,
    };
    table(previous, observation, turn, gate)
}

impl Log {
    /// One write: that it is adopted, and the log from there on.
    pub fn adopt(&mut self, id: &str, names: Names) -> io::Result<()> {
        self.update(id, |s| s.draw_line(names))
    }
    pub fn rejoin(&mut self, id: &str) -> io::Result<()> {
        self.update(id, |s| {
            s.rejoin();
            Ok(())
        })
    }
    pub fn let_go(&mut self, id: &str) -> io::Result<()> {
        self.update(id, |s| {
            s.let_go();
            Ok(())
        })
    }
    pub fn gap(&mut self, id: &str) -> io::Result<()> {
        if self.session(id)?.ended {
            return Ok(());
        }
        self.update(id, |s| s.disconnect(Abandoned::LostRex))
    }
    pub fn change(&mut self, id: &str, change: Change, clock: &impl Clock) -> io::Result<()> {
        self.update(id, |s| s.live(change, clock))
    }
    /// Replay a buffered event after a snapshot. Untimed removals and records
    /// without a baseline require another read, never a blind replay.
    pub fn held_change(&mut self, id: &str, change: Change, clock: &impl Clock) -> io::Result<()> {
        let s = self.session(id)?;
        match &change {
            Change::Reported { reporter, .. } if s.is_anothers(*reporter) => {
                self.change(id, change, clock)
            }
            Change::Removed { record, .. } if s.displaced.contains(record) => {
                self.change(id, change, clock)
            }
            Change::Removed {
                why: Removal::Cleared | Removal::ByRex,
                ..
            } => self.change(id, Change::Hidden, clock),
            Change::Reported { record, .. } if !s.records.contains_key(record) => {
                self.change(id, Change::Hidden, clock)
            }
            _ => self.change(id, change, clock),
        }
    }
    /// Call after subscribing. `tick` repeats it. A wait ends only with a read
    /// that began after it and whose events have been handled.
    pub fn reconcile(
        &mut self,
        id: &str,
        boot: &str,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> io::Result<()> {
        let s = self.session(id)?;
        if !s.closing || s.ended {
            return Ok(());
        }
        let asked_ms = clock.awake_ms();
        let read = tab.read(asked_ms.saturating_add(500));
        let processed = tab.processed_seq();
        self.update(id, |s| {
            let pause = if s.closed.is_some() {
                POLL_MS
            } else {
                RETRY_MS
            };
            s.retry_at = asked_ms.saturating_add(pause);
            // This read has no answer, or the one before never caught up.
            if (read.is_none() || s.missing.take().is_some())
                && let Some(closed) = &mut s.closed
            {
                closed.quiet = None;
            }
            match read {
                Some(TabRead::Found {
                    tab,
                    mut records,
                    reporters,
                    ..
                }) => {
                    let others = s.take_out_others(&mut records, &reporters);
                    for (id, r) in &mut records {
                        if let Some(old) = s.records.get(id)
                            && old.updated_at >= r.updated_at
                            && !harness::is_same(r, old)
                        {
                            *r = old.clone()
                        }
                    }
                    if let Some(place) = &mut s.place {
                        place.tab = tab.0;
                    }
                    s.absence = None;
                    s.closed = None;
                    if s.loses_sight(&records, &others) {
                        s.displaced.extend(others);
                        let known = s.records.keys();
                        let missing = known.filter(|id| !records.contains_key(id));
                        s.displaced.extend(missing.cloned());
                        return Ok(());
                    }
                    s.displaced = others;
                    s.unavailable = false;
                    s.boot = boot.into();
                    s.reopen(records, clock)
                }
                Some(TabRead::NotFound { seq }) => {
                    s.missing = Some(Missing { asked_ms, seq });
                    s.take_missing(boot, processed, clock)
                }
                None => Ok(()),
            }
        })
    }
    pub fn detail(&mut self, id: &str, moment: Moment) -> io::Result<()> {
        if !matches!(
            moment,
            Moment::QuestionAsked | Moment::SubagentStarted { .. } | Moment::SubagentStopped { .. }
        ) {
            return Ok(());
        }
        self.update(id, |s| {
            match moment {
                Moment::QuestionAsked => {
                    if let Some(t) = &mut s.turn {
                        t.asked = true
                    }
                }
                Moment::SubagentStarted { agent_id } => {
                    if let Some(t) = &mut s.turn {
                        t.agents.insert(agent_id);
                    }
                }
                Moment::SubagentStopped { agent_id } => {
                    if let Some(t) = &mut s.turn {
                        t.agents.remove(&agent_id);
                    }
                    let finished = s.owed.iter_mut().find_map(|(turn, set)| {
                        (set.remove(&agent_id) && set.is_empty()).then(|| turn.clone())
                    });
                    if let Some(turn) = finished {
                        s.owed.remove(&turn);
                        s.emit(Lifecycle::SubagentsEnded {
                            turn,
                            outcome: SubagentOutcome::Finished,
                        })?;
                    }
                }
                _ => {}
            }
            Ok(())
        })
    }
}
