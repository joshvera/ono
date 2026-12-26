use crate::delivery::{
    held::LOOK_AGAIN_MS,
    marker::{is_closed, markers, openings},
    *,
};
use ono_harnesses::{assignment_text, history::Markers};

pub(super) const READ_MS: u64 = 500;
/// How long a prompt hook may take after an Enter. Codex once needed 4.8 s.
pub(super) const HOOK_MS: u64 = 5000;
/// How long the second Enter waits for a check that tells whether it may be pressed.
const PATIENCE_MS: u64 = 10_000;
const CHECK_AGAIN_MS: u64 = 250;
/// How long an agent rests before its orchestrator hears of it. A guess.
pub(super) const REST_MS: u64 = 600_000;
/// Claude Code reports `idle` first and puts the text back after that: measured up to
/// 0.4 s later on a busy machine. A Ctrl+C before that would empty nothing.
const TEXT_IS_BACK_MS: u64 = 2000;

fn busy(state: BusyState) -> DeliveryResult {
    DeliveryResult::Busy { state }
}

/// How the second Enter turned out.
enum Check {
    /// The text waits in the composer as it was pasted.
    Unsent,
    /// The composer is empty, so the first Enter worked.
    Sent,
    Changed,
    Failed(Unread),
}

impl Session {
    /// What is known of this attempt, or of another one at the same message. An agent that
    /// has the message does not get it again.
    fn retry(&self, k: &Unresolved, now: u64) -> Option<DeliveryResult> {
        let known =
            |r: &&Entry| !matches!(r.result, Receipt::Confirmed { until, .. } if until <= now);
        let mut same = self.receipts.iter().filter(known);
        if same.any(|r| r.key.message == k.message && r.result.is_taken()) {
            return Some(DeliveryResult::Delivered);
        }
        let entry = self.entry(k).filter(known)?;
        Some(busy(match entry.result {
            Receipt::Typed => BusyState::Typing,
            Receipt::Taken | Receipt::Abandoned | Receipt::Confirmed { .. } => {
                BusyState::Unconfirmed
            }
        }))
    }
    /// Whether a turn may have taken an earlier attempt at this message since the person
    /// decided to send it again.
    fn is_outrun(&self, key: &Unresolved, seen: Option<u32>) -> bool {
        self.receipts.iter().any(|r| {
            r.key.message == key.message
                && r.result.is_given_up()
                && r.last_turn
                    .is_some_and(|turn| seen.is_none_or(|seen| turn > seen))
        })
    }
    /// The attempts whose whole text is in this prompt, as far as onod typed them here.
    pub(super) fn texts_in(&self, prompt: &str) -> Vec<Unresolved> {
        let mut found = vec![];
        for marker in openings(prompt).filter(|marker| is_closed(prompt, marker)) {
            let entry = self
                .receipts
                .iter()
                .find(|r| r.typed && marker.names(&r.key));
            if let Some(Entry { key, .. }) = entry
                && !found.contains(key)
            {
                found.push(key.clone());
            }
        }
        found
    }
    /// Those that this prompt settles: the one in progress and any that was given up on.
    fn credited_by(&self, prompt: &str) -> Vec<Unresolved> {
        let open = |key: &Unresolved| {
            self.receipt(key)
                .is_some_and(|r| r == Receipt::Typed || r.is_given_up())
        };
        let mut found = self.texts_in(prompt);
        found.retain(open);
        found
    }
    fn hidden(&self) -> Option<Unread> {
        if self.ended {
            return Some(Unread::Ended);
        }
        self.closing.then_some(Unread::Closing)
    }
    /// Whether this prompt has a text of onod's that nobody has seen taken yet.
    pub(super) fn is_being_sent(&self, prompt: &str) -> bool {
        !self.credited_by(prompt).is_empty()
    }
    /// The agent has this attempt's text.
    fn take(&mut self, key: &Unresolved) {
        let enters = match &self.slot {
            Slot::Typing { key: k, enters, .. } if k == key => Some(*enters),
            _ => None,
        };
        self.marked = true;
        let Some(r) = self.entry_mut(key) else {
            return;
        };
        let late = r.result != Receipt::Typed;
        r.result = Receipt::Taken;
        r.late = late;
        r.enters = enters.or(r.enters);
        if late {
            self.notes.push(Note::Late { key: key.clone() });
        }
    }
    /// The agent works in the open turn, but maybe for a prompt that has ended it: the hook
    /// is still to come, or one came while Rex did not answer.
    fn may_work_for_another(&self) -> bool {
        self.went_on || self.doubt == Some(Doubt::Any)
    }
    pub fn stop_answer(&self, turn: &str) -> Option<StopResult> {
        if self.lost.contains(turn) {
            return Some(self.stops.get(turn).copied().unwrap_or(StopResult::Lost));
        }
        if self.turn() != Some(turn) {
            return Some(StopResult::AlreadyOver);
        }
        self.stops.get(turn).copied()
    }
    fn confirmation(&mut self, report: Report, link: bool, now: u64) -> io::Result<()> {
        if let Slot::Submitted { key, after: None } = &self.slot {
            let key = key.clone();
            // It waits in Claude Code for the end of a turn that is not its own.
            let link = link && !self.queued;
            let has_run = std::mem::take(&mut self.ran_unexplained) && !self.queued;
            let is_over = matches!(
                report.status,
                Status::Idle
                    | Status::Resting
                    | Status::RestingBeside { .. }
                    | Status::Done
                    | Status::Error
            );
            if report.status == Status::Working {
                if link && let Some(turn) = self.turn().map(str::to_owned) {
                    let spot = self.spot.take();
                    self.link(key, turn, spot);
                }
                self.slot = Slot::Free;
            } else if has_run && is_over {
                // That was its turn. Its text goes back to the composer, but not at once.
                self.slot = Slot::Free;
                self.refused = true;
                self.refused_look_at = now.saturating_add(LOOK_AGAIN_MS);
            } else {
                if link && is_over {
                    self.expecting = Some((key.clone(), self.spot.take()))
                }
                self.slot = Slot::Submitted {
                    key,
                    after: Some(report.updated_at),
                };
            }
        }
        self.refresh()
    }
}

impl Log {
    /// A lagging stream fails closed. The event loop can drain pending
    /// reports within the read budget before the last comparison.
    pub(super) fn checked_read(
        &mut self,
        id: &str,
        tab: &mut impl Tab,
        clock: &impl Clock,
        deadline: u64,
    ) -> io::Result<Result<Report, Unread>> {
        let s = self.session(id)?;
        if let Some(why) = s.hidden() {
            return Ok(Err(why));
        }
        if s.displaced.contains(&RecordId::Main) {
            return Ok(Err(Unread::Displaced));
        }
        let records = match tab.read(deadline) {
            Some(TabRead::Found {
                tab,
                mut records,
                reporters,
                ..
            }) if self.session(id)?.is_at(&tab) => {
                let others = self.session(id)?.take_out_others(&mut records, &reporters);
                if others.contains(&RecordId::Main) {
                    return Ok(Err(Unread::Another));
                }
                records
            }
            // Closed or moved, whether or not the events have said so yet.
            Some(_) => {
                self.change(id, Change::Hidden, clock)?;
                return Ok(Err(Unread::Moved));
            }
            None => return Ok(Err(Unread::NoAnswer)),
        };
        while clock.awake_ms() <= deadline {
            let s = self.session(id)?;
            if let Some(why) = s.hidden() {
                return Ok(Err(why));
            }
            if s.records == records {
                return Ok(main(&records).cloned().ok_or(Unread::NoStatus));
            }
            let Some(change) = tab.pending(deadline) else {
                break;
            };
            self.change(id, change, clock)?;
        }
        Ok(Err(Unread::Behind))
    }
    /// Busy(Typing) is provisional. A later retry reads the durable result.
    pub fn deliver(
        &mut self,
        d: &Delivery,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> io::Result<DeliveryResult> {
        let id = &d.session;
        let key = Unresolved {
            message: d.message.clone(),
            session: id.clone(),
            attempt: d.attempt.clone(),
        };
        let s = self.session(id)?;
        let now = clock.unix_ms();
        if let Some(answer) = s.retry(&key, now) {
            return Ok(answer);
        }
        let refusal = if s.ended {
            Some((DeliveryResult::SessionEnded, Refused::Ended))
        } else if s.held_for_restart {
            Some((busy(BusyState::Closing), Refused::Restarting))
        } else {
            s.busy().map(|state| (busy(state), Refused::Busy(state)))
        };
        if let Some((answer, why)) = refusal {
            self.note(vec![Note::Refused { key, why }]);
            return Ok(answer);
        }
        let entry = Entry {
            key: key.clone(),
            result: Receipt::Typed,
            revision: s.assignment.as_ref().map(|a| a.revision),
            ack: false,
            typed: true,
            last_turn: None,
            late: false,
            enters: None,
        };
        if s.is_outrun(&key, d.seen) {
            // It has no turn of its own, so the next decision is about the earlier ones.
            let why = Refused::Outrun;
            self.note(vec![Note::Refused { key, why }]);
            return self.update(id, |s| {
                s.receipts.push(Entry {
                    result: Receipt::Abandoned,
                    typed: false,
                    ..entry
                });
                Ok(busy(BusyState::Unconfirmed))
            });
        }
        let Markers { opening, closing } = markers(&key);
        let mut text = opening;
        text.push('\n');
        self.update(id, |s| {
            s.receipts
                .retain(|r| !matches!(r.result, Receipt::Confirmed { until, .. } if until <= now));
            s.receipts.push(entry);
            s.slot = Slot::Typing {
                key: key.clone(),
                enters: 0,
                due: u64::MAX,
                emptied: false,
                failing: None,
            };
            s.entered_at = None;
            s.pasted = s.assignment.clone();
            s.full = false;
            s.refresh()
        })?;
        let read = self.checked_read(id, tab, clock, clock.awake_ms().saturating_add(READ_MS))?;
        let s = self.session(id)?;
        let stays = read.is_ok()
            && s.program_busy().is_none()
            && s.hold.is_none()
            && !s.closing
            && !s.ended
            && matches!(s.slot, Slot::Typing { .. });
        let full = s.types_in_full();
        if full && let Some(a) = &s.pasted {
            text.push_str(&assignment_text(a));
            text.push('\n');
        }
        text.push_str(&d.text);
        text.push('\n');
        text.push_str(&closing);
        // Nothing may come between this look and the write.
        let is_empty = if stays {
            self.sees_empty_composer(id, tab, clock)
        } else {
            None
        };
        if is_empty != Some(true) {
            self.forget_notes_of(&key);
            let refused_look_at = clock.awake_ms().saturating_add(LOOK_AGAIN_MS);
            let answer = self.update(id, |s| {
                s.receipts.retain(|r| r.key != key);
                s.slot = Slot::Free;
                s.freeing = Freeing::default();
                s.pasted = None;
                s.refused = stays;
                s.refused_look_at = refused_look_at;
                s.unavailable = read.is_err() && !s.closing;
                s.refresh()?;
                if s.ended {
                    return Ok(DeliveryResult::SessionEnded);
                }
                Ok(busy(s.busy().unwrap_or(BusyState::RexUnavailable)))
            })?;
            let why = match (read, answer) {
                (Err(why), _) => Refused::Unread(why),
                (_, DeliveryResult::SessionEnded) => Refused::Ended,
                _ if stays && is_empty.is_none() => Refused::Unseen,
                (_, DeliveryResult::Busy { state }) => Refused::Busy(state),
                (_, DeliveryResult::Delivered) => return Ok(answer),
            };
            self.note(vec![Note::Refused { key, why }]);
            return Ok(answer);
        }
        tab.send(&text);
        self.update(id, |s| {
            s.full = full;
            s.text = Some(Typed::new(&text, &closing));
            let now = clock.awake_ms();
            s.entered_at = Some(now);
            s.ran_unexplained = false;
            if let Slot::Typing { due, enters, .. } = &mut s.slot {
                *enters = 1;
                *due = now.saturating_add(HOOK_MS);
            }
            Ok(busy(BusyState::Typing))
        })
    }

    /// Accepted adapter hooks only. A prompt can also arrive with Pi's Start.
    pub fn hook(
        &mut self,
        id: &str,
        moment: Moment,
        prompt: Option<&str>,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> io::Result<bool> {
        let session = self.session(id)?;
        if !session.ended
            && let Some(turn) = &session.turn
            && !turn.rest_told
        {
            let due = match moment {
                Moment::Stopped { background: true } => {
                    Some(clock.awake_ms().saturating_add(REST_MS))
                }
                Moment::Stopped { background: false }
                | Moment::Prompt
                | Moment::AgentPrompt
                | Moment::Clear
                | Moment::Start => None,
                Moment::Other if session.harness == Harness::Agy => None,
                _ => turn.rest_due,
            };
            if due != turn.rest_due {
                self.update(id, |s| {
                    if let Some(t) = &mut s.turn {
                        t.rest_due = due;
                    }
                    Ok(())
                })?;
            }
        }
        let mut read = None;
        let by_itself = moment == Moment::AgentPrompt;
        let s = self.session(id)?;
        if !s.ended && (prompt.is_some() || by_itself) {
            // What runs from now on is not the turn of an earlier prompt. In a turn, Claude
            // Code keeps a job's prompt, and the others have hooks for their own steps.
            if !by_itself || s.harness == Harness::Claude && !s.queued {
                self.remember(id, |s| {
                    s.expecting = None;
                    s.ran_unexplained &= !by_itself;
                })?;
            }
            read = self.takes_prompt(id, by_itself, tab, clock)?;
        }
        // It begins a turn too, before Rex says that the agent works.
        if by_itself && !self.session(id)?.ended {
            self.hears_of_rest(id, &moment, prompt.is_some(), clock)?;
        }
        if self.session(id)?.ended
            || matches!(
                moment,
                Moment::Foreign { .. } | Moment::AgentPrompt | Moment::Clear
            )
        {
            if let Some(text) = prompt {
                let ignored = self.session(id)?.ignored(text, &[]);
                self.note(ignored);
            }
            return Ok(false);
        }
        self.hears_of_rest(id, &moment, prompt.is_some(), clock)?;
        let Some(text) = prompt else {
            self.detail(id, moment)?;
            return Ok(false);
        };
        let deadline = clock.awake_ms().saturating_add(READ_MS);
        let s = self.session(id)?;
        let is_persons = s.texts_in(text).is_empty();
        let credited = s.credited_by(text);
        let current = s.unsent().filter(|key| credited.contains(key)).cloned();
        let confirmed = current.is_some();
        let ignored = s.ignored(text, &credited);
        self.note(ignored);
        self.update(id, |s| {
            s.ran_unexplained &= confirmed;
            for key in &credited {
                s.take(key);
            }
            if let Some(key) = current {
                s.stop_looking();
                if s.full {
                    s.injected = s.pasted.as_ref().map(|a| a.revision);
                    s.bare = 0;
                } else if s.pasted.is_some() {
                    s.bare = s.bare.saturating_add(1);
                }
                s.slot = Slot::Submitted { key, after: None };
            } else if let Slot::Typing { key, .. } = &s.slot {
                // The agent has this message already, or the person sent something else.
                let earlier = credited.iter().any(|taken| taken.message == key.message);
                if earlier || is_persons {
                    s.abandon(if earlier {
                        Abandoned::EarlierTaken
                    } else {
                        Abandoned::AnotherPrompt
                    });
                    s.pasted = None;
                }
            }
            Ok(())
        })?;
        if confirmed || is_persons && self.session(id)?.hold.is_some() {
            let prior = self.session(id)?.hold.clone();
            // The turn can be over by a second look, if another hook refuses the prompt.
            let read = match read {
                Some(read) => read,
                None => self.checked_read(id, tab, clock, deadline)?,
            };
            if let Ok(report) = read {
                self.update(id, |s| {
                    if confirmed {
                        return s.confirmation(report, true, clock.awake_ms());
                    }
                    if s.hold == prior
                        && report.status == Status::Working
                        && clock.awake_ms() <= deadline
                    {
                        s.hold = None;
                        s.wipe = None;
                    }
                    s.refresh()
                })?;
            }
        }
        Ok(confirmed)
    }

    /// Claude Code can be prompted while its turn is open, if it rests beside its jobs.
    /// The others never report that. Returns what the tab said, if this has read it.
    fn takes_prompt(
        &mut self,
        id: &str,
        by_itself: bool,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> io::Result<Option<Result<Report, Unread>>> {
        let s = self.session(id)?;
        if s.harness != Harness::Claude || s.queued {
            return Ok(None);
        }
        // The end of the turn before can still be on its way.
        let deadline = clock.awake_ms().saturating_add(READ_MS);
        let read = self.checked_read(id, tab, clock, deadline)?;
        let is_read = read.is_ok();
        let s = self.session(id)?;
        let is_resting = main(&s.records).is_some_and(|r| r.status.is_rest());
        if s.ended || is_read && s.turn.is_none() && !is_resting {
            return Ok(Some(read));
        }
        self.update(id, |s| {
            s.doubt_due = Some(clock.awake_ms().saturating_add(HOOK_MS));
            s.observe(Observation::Prompted { by_itself, is_read }, clock)
        })?;
        Ok(Some(read))
    }
    /// The read at the hook can have failed, or nothing came after the prompt. Its turn
    /// would show by now, so whatever Rex says holds.
    fn settle_doubt(&mut self, id: &str, tab: &mut impl Tab, clock: &impl Clock) -> io::Result<()> {
        let now = clock.awake_ms();
        let s = self.session(id)?;
        if s.doubt_due.is_none_or(|due| now < due) {
            return Ok(());
        }
        let is_resting = main(&s.records).is_some_and(|r| r.status.is_rest());
        if s.doubt != Some(Doubt::Any) && (!is_resting || has_stopped(&s.records, s.doubt)) {
            return self.remember(id, |s| (s.doubt_due, s.went_on) = (None, false));
        }
        let read = self.checked_read(id, tab, clock, now.saturating_add(READ_MS))?;
        let now = clock.awake_ms();
        if read.is_err() {
            return self.remember(id, |s| s.doubt_due = Some(now.saturating_add(HOOK_MS)));
        }
        // The read can have told that the agent goes on. That hook has its time too.
        if self.session(id)?.doubt_due.is_some_and(|due| now < due) {
            return Ok(());
        }
        self.update(id, |s| {
            s.doubt_due = None;
            s.observe(Observation::Checked, clock)
        })
    }

    pub fn tick(
        &mut self,
        id: &str,
        boot: &str,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> io::Result<()> {
        let now = clock.awake_ms();
        let s = self.session(id)?;
        if s.ended {
            return Ok(());
        }
        if s.closing {
            let retry_at = s.retry_at;
            let processed = tab.processed_seq();
            if s.missing.is_some_and(|missing| processed >= missing.seq) {
                self.update(id, |s| s.take_missing(boot, processed, clock))?;
            }
            if now >= retry_at {
                return self.reconcile(id, boot, tab, clock);
            }
            return Ok(());
        }
        self.search_cause(id, clock)?;
        self.settle_doubt(id, tab, clock)?;
        let s = self.session(id)?;
        if s.closing || s.ended {
            return Ok(());
        }
        if s.turn
            .as_ref()
            .is_some_and(|t| t.published && t.rest_due.is_some_and(|due| now >= due))
        {
            self.update(id, |s| {
                if let Some(t) = &mut s.turn {
                    t.rest_due = None;
                    t.rest_told = true;
                    let turn = t.id.clone();
                    s.emit(Lifecycle::Resting { turn })?;
                }
                Ok(())
            })?;
        }
        let s = self.session(id)?;
        let deadline = now.saturating_add(READ_MS);
        if let Some(at) = s.wipe {
            let Some(due) = s.wipe_due else {
                return self.update(id, |s| {
                    s.wipe_due = Some(now.saturating_add(TEXT_IS_BACK_MS));
                    Ok(())
                });
            };
            if now < due {
                return Ok(());
            }
            let read = self.checked_read(id, tab, clock, deadline)?;
            let s = self.session(id)?;
            let wiped = s.wipe == Some(at)
                && read
                    == Ok(Report {
                        status: Status::Idle,
                        updated_at: at,
                    })
                && !blocked(&s.records)
                && !s.approval
                && tab.ctrl_c();
            return self.update(id, |s| {
                s.wipe = None;
                if wiped {
                    s.hold = None
                }
                s.refresh()
            });
        }
        if s.unavailable || matches!(s.slot, Slot::Submitted { after: None, .. }) {
            if let Ok(report) = self.checked_read(id, tab, clock, deadline)? {
                self.update(id, |s| {
                    s.unavailable = false;
                    s.confirmation(report, false, clock.awake_ms())
                })?;
            }
            return Ok(());
        }
        match s.slot {
            Slot::Typing { .. } => self.tend_typing(id, tab, clock),
            Slot::Unconfirmed(_) | Slot::Dirty(_) => self.tend_held(id, tab, clock),
            Slot::Free => self.tend_refusal(id, tab, clock),
            Slot::Submitted { .. } => Ok(()),
        }
    }

    /// Waits for the hook, and presses Enter once more if the agent swallowed the first.
    fn tend_typing(&mut self, id: &str, tab: &mut impl Tab, clock: &impl Clock) -> io::Result<()> {
        let now = clock.awake_ms();
        let s = self.session(id)?;
        let Slot::Typing {
            enters,
            due,
            emptied,
            failing,
            ..
        } = s.slot
        else {
            return Ok(());
        };
        if s.hold.is_some() {
            return self.give_up(id, Abandoned::Held);
        }
        if now < due {
            return Ok(());
        }
        if emptied {
            return self.give_up(id, Abandoned::Gone);
        }
        if enters >= 2 {
            return self.give_up(id, Abandoned::Unanswered);
        }
        // The text stays where it is while the agent works or asks, however long that is.
        if s.program_busy().is_some() {
            return match failing {
                Some(_) => self.wait(id, None, due),
                None => Ok(()),
            };
        }
        let check = self.check_text(id, tab, clock)?;
        let s = self.session(id)?;
        if !matches!(s.slot, Slot::Typing { .. }) {
            return self.update(id, Session::refresh);
        }
        if s.hold.is_some() {
            return self.give_up(id, Abandoned::Held);
        }
        if s.program_busy().is_some() {
            return self.wait(id, None, due);
        }
        let later = clock.awake_ms();
        match check {
            Check::Failed(why) => {
                let since = failing.unwrap_or(now);
                let ms = later.saturating_sub(since);
                if ms >= PATIENCE_MS {
                    return self.give_up(id, Abandoned::Unchecked { why, ms });
                }
                self.wait(id, Some(since), later.saturating_add(CHECK_AGAIN_MS))
            }
            Check::Changed => self.give_up(id, Abandoned::Changed),
            check @ (Check::Sent | Check::Unsent) => {
                let presses = matches!(check, Check::Unsent);
                if presses {
                    tab.enter();
                }
                self.update(id, |s| {
                    if presses {
                        s.entered_at = Some(clock.awake_ms());
                        s.ran_unexplained = false;
                    }
                    if let Slot::Typing {
                        due,
                        enters,
                        emptied,
                        ..
                    } = &mut s.slot
                    {
                        *enters += u8::from(presses);
                        *emptied = !presses;
                        *due = clock.awake_ms().saturating_add(HOOK_MS);
                    }
                    Ok(())
                })
            }
        }
    }
    fn check_text(
        &mut self,
        id: &str,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> io::Result<Check> {
        let deadline = clock.awake_ms().saturating_add(READ_MS);
        if let Err(why) = self.checked_read(id, tab, clock, deadline)? {
            return Ok(Check::Failed(why));
        }
        let s = self.session(id)?;
        let deadline = clock.awake_ms().saturating_add(READ_MS);
        let Some(screen) = tab.screen(deadline) else {
            return Ok(Check::Failed(Unread::NoAnswer));
        };
        let is_ours = |text| screen.ends_with(text, s.harness);
        Ok(if screen.is_empty_composer(s.harness) {
            Check::Sent
        } else if s.text.as_ref().is_some_and(is_ours) {
            Check::Unsent
        } else {
            Check::Changed
        })
    }
    fn give_up(&mut self, id: &str, why: Abandoned) -> io::Result<()> {
        self.update(id, |s| {
            s.abandon(why);
            s.refresh()
        })
    }
    /// An attempt in progress is given up on after a restart, so this is not on disk.
    fn wait(&mut self, id: &str, since: Option<u64>, until: u64) -> io::Result<()> {
        self.remember(id, |s| {
            if let Slot::Typing { due, failing, .. } = &mut s.slot {
                *failing = since;
                *due = until;
            }
        })
    }

    pub fn stop(
        &mut self,
        stop: &Stop,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> io::Result<StopResult> {
        let id = &stop.session;
        let turn = &stop.turn;
        let s = self.session(id)?;
        if let Some(result) = s.stop_answer(turn) {
            return Ok(result);
        }
        // A reserved stop already has its only safe crash-recovery answer.
        self.update(id, |s| {
            s.stops.insert(turn.clone(), StopResult::Uncertain);
            Ok(())
        })?;
        let read = self.checked_read(id, tab, clock, clock.awake_ms().saturating_add(READ_MS))?;
        let s = self.session(id)?;
        let refusal = if s.lost.contains(turn) {
            Some(StopResult::Lost)
        } else if s.turn() != Some(turn) {
            Some(StopResult::AlreadyOver)
        } else if read.is_err() {
            Some(StopResult::Unavailable)
        } else if blocked(&s.records) || s.approval {
            Some(StopResult::Blocked)
        } else if s.may_work_for_another()
            || !matches!(
                read,
                Ok(Report {
                    status: Status::Working,
                    ..
                })
            )
        {
            Some(StopResult::Unavailable)
        } else {
            None
        };
        if let Some(result) = refusal {
            return self.update(id, |s| {
                s.stops.remove(turn);
                Ok(result)
            });
        }
        if !tab.escape() {
            return Ok(StopResult::Uncertain);
        }
        self.update(id, |s| {
            s.stops.insert(turn.clone(), StopResult::Sent);
            if s.hold.is_none() {
                s.sent = Some(turn.clone())
            }
            Ok(StopResult::Sent)
        })
    }
}
