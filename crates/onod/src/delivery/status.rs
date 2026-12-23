use super::*;
use ono_harnesses::Moment;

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
                        Status::Working => Value::Working,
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
impl Session {
    fn fresh(&mut self) -> io::Result<String> {
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| io::Error::other("id exhausted"))?;
        Ok(format!("{}:{}", self.id, self.next_id))
    }
    fn append(&mut self, id: String, event: Lifecycle) -> io::Result<()> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| io::Error::other("sequence exhausted"))?;
        self.events.push_back(Event {
            id,
            session: self.id.clone(),
            sequence: self.sequence,
            event,
        });
        Ok(())
    }
    pub(super) fn emit(&mut self, event: Lifecycle) -> io::Result<()> {
        let id = self.fresh()?;
        self.append(id, event)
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
    pub(crate) fn disconnect(&mut self) -> io::Result<()> {
        self.read_since_connect = false;
        self.hide()
    }
    fn hide(&mut self) -> io::Result<()> {
        self.closing = true;
        self.gate = false;
        self.absence = None;
        self.retry_at = 0;
        self.sent = None;
        self.wipe = None;
        self.expecting = None;
        self.abandon();
        if let Some(t) = &mut self.turn {
            t.unknown = true
        }
        self.settle_notices()
    }
    fn end(&mut self, reason: EndReason, evidence: Option<ExitEvidence>) -> io::Result<()> {
        let stranded = self.turn.is_some() || !self.read_since_connect;
        self.settle_notices()?;
        self.abandon();
        self.turn = None;
        self.slot = Slot::Free;
        self.hold = None;
        self.absence = None;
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
    fn finish(&mut self, outcome: Outcome, idle: bool, gap: bool) -> io::Result<()> {
        let id = self.fresh()?;
        let open = self.turn.take();
        let turn = open
            .as_ref()
            .filter(|t| t.published)
            .map_or_else(|| id.clone(), |t| t.id.clone());
        let asked = open.as_ref().is_some_and(|t| t.asked);
        let mut subagents = Subagents::Unknown;
        if let Some(t) = open.filter(|t| !gap && !t.unknown) {
            subagents = Subagents::Count(t.agents.len().try_into().map_err(io::Error::other)?);
            if !t.agents.is_empty() {
                self.owed.insert(turn.clone(), t.agents);
            }
        }
        if idle && self.harness == Harness::Claude {
            self.wipe = if !gap && self.hold.is_none() && self.sent.as_ref() == Some(&turn) {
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
        if !matches!(self.slot, Slot::Typing { .. } | Slot::Submitted { .. }) {
            self.pasted = None
        }
        self.append(
            id,
            Lifecycle::TurnEnded {
                turn,
                outcome,
                subagents,
                asked,
            },
        )
    }
    fn observe_main(&mut self, gap: bool) -> io::Result<()> {
        let report = main(&self.records).cloned();
        let status = report.as_ref().map(|r| &r.status);
        let proof = matches!(status, Some(Status::Working))
            || gap
                && matches!(
                    status,
                    Some(Status::Blocked { .. } | Status::Done | Status::Error)
                );
        if let Slot::Submitted {
            after: Some(after), ..
        } = self.slot
            && proof
            && report.as_ref().is_some_and(|r| r.updated_at > after)
        {
            self.slot = Slot::Free
        }
        if gap
            && matches!(status, Some(Status::Working | Status::Blocked { .. }))
            && let Some(t) = self.turn.take()
            && t.published
        {
            self.lost.insert(t.id);
        }
        match status {
            Some(Status::Working | Status::Blocked { .. }) => {
                let working = status == Some(&Status::Working);
                if working {
                    self.wipe = None
                }
                if self.turn.is_none() && (working || gap) {
                    self.turn = Some(Turn {
                        id: self.fresh()?,
                        published: false,
                        possible: gap,
                        unknown: gap,
                        asked: false,
                        agents: BTreeSet::new(),
                    })
                }
                if working
                    && let Some(t) = &mut self.turn
                    && !t.published
                {
                    t.published = true;
                    let id = t.id.clone();
                    self.append(id.clone(), Lifecycle::Working)?;
                    if let Some(k) = self.expecting.take() {
                        self.links.push((k, id))
                    }
                }
            }
            _ if gap || self.turn.is_some() => {
                let outcome = match status {
                    Some(Status::Done) => Outcome::Completed,
                    Some(Status::Error) => Outcome::Errored,
                    Some(Status::Idle)
                        if !gap && !self.turn.as_ref().is_some_and(|t| t.possible) =>
                    {
                        Outcome::Interrupted
                    }
                    _ => Outcome::Unknown,
                };
                self.finish(outcome, status == Some(&Status::Idle), gap)?;
            }
            _ => {}
        }
        Ok(())
    }
    fn apply(&mut self, next: Records, gap: bool) -> io::Result<()> {
        let old = std::mem::replace(&mut self.records, next);
        let ids: BTreeSet<_> = old.keys().chain(self.records.keys()).cloned().collect();
        for id in ids {
            let was = matches!(
                old.get(&id).map(|r| &r.status),
                Some(Status::Blocked { .. })
            );
            let record = match &id {
                RecordId::Main => None,
                RecordId::Named(n) => Some(n.clone()),
            };
            match self.records.get(&id).map(|r| &r.status) {
                Some(Status::Blocked { kind }) => {
                    if !was {
                        self.emit(Lifecycle::Blocked {
                            on: kind.clone(),
                            record,
                        })?
                    }
                }
                _ if was => self.emit(Lifecycle::Unblocked { record })?,
                _ => {}
            }
        }
        if main(&old) != main(&self.records) || gap && main(&self.records).is_none() {
            self.observe_main(gap)?;
        }
        self.refresh()
    }
    fn live(&mut self, change: Change) -> io::Result<()> {
        if self.ended {
            return Ok(());
        }
        match change {
            Change::Hidden | Change::Returned => self.hide(),
            Change::BlockClosed => self.end(EndReason::Normal, None),
            Change::ChildExited { exit_code, error } => {
                let signal = error.as_deref().and_then(|e| e.strip_prefix("signal: "));
                let normal = match signal {
                    Some(s) => matches!(s, "hangup" | "interrupt"),
                    None => matches!(exit_code, 0 | 129),
                };
                let evidence = signal.map_or(ExitEvidence::ExitCode(exit_code), |s| {
                    ExitEvidence::Signal(s.into())
                });
                self.end(
                    if normal {
                        EndReason::Normal
                    } else {
                        EndReason::Crashed
                    },
                    Some(evidence),
                )
            }
            Change::Reported { record, report } => {
                if self
                    .records
                    .get(&record)
                    .is_some_and(|r| r.updated_at >= report.updated_at)
                {
                    return Ok(());
                }
                let mut next = self.records.clone();
                next.insert(record, report);
                self.apply(next, false)
            }
            Change::Removed {
                record,
                child_exited,
            } => {
                if child_exited {
                    return Ok(());
                }
                let mut next = self.records.clone();
                next.remove(&record);
                self.apply(next, false)
            }
        }
    }
}

impl Log {
    pub fn gap(&mut self, id: &str) -> io::Result<()> {
        if self.session(id)?.ended {
            return Ok(());
        }
        self.update(id, Session::disconnect)
    }
    pub fn change(&mut self, id: &str, change: Change) -> io::Result<()> {
        self.update(id, |s| s.live(change))
    }
    /// Replay a buffered event after a snapshot. Untimed removals and records
    /// without a baseline require another read, never a blind replay.
    pub fn held_change(&mut self, id: &str, change: Change) -> io::Result<()> {
        match &change {
            Change::Removed {
                child_exited: false,
                ..
            } => self.change(id, Change::Hidden),
            Change::Reported { record, .. } if !self.session(id)?.records.contains_key(record) => {
                self.change(id, Change::Hidden)
            }
            _ => self.change(id, change),
        }
    }
    /// Call after subscribing and on the five-second retry timer. Expiry
    /// requires a *new* read started after the full awake interval.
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
        let now = clock.awake_ms();
        let read = tab.read(now.saturating_add(500));
        self.update(id, |s| {
            s.retry_at = clock.awake_ms().saturating_add(5000);
            match read {
                Some(TabRead::Found { mut records, .. }) => {
                    for (id, r) in &mut records {
                        if let Some(old) = s.records.get(id)
                            && old.updated_at >= r.updated_at
                        {
                            *r = old.clone()
                        }
                    }
                    s.closing = false;
                    s.read_since_connect = true;
                    s.absence = None;
                    s.unavailable = false;
                    s.boot = boot.into();
                    s.apply(records, true)
                }
                Some(TabRead::NotFound { seq })
                    if !s.read_since_connect && tab.processed_seq() >= seq =>
                {
                    if s.boot != boot {
                        return s.end(EndReason::HostRebooted, None);
                    }
                    let start = *s.absence.get_or_insert_with(|| clock.awake_ms());
                    if now.saturating_sub(start) >= 120_000 {
                        return s.end(EndReason::Crashed, None);
                    }
                    Ok(())
                }
                _ => Ok(()),
            }
        })
    }
    pub fn detail(&mut self, id: &str, moment: Moment) -> io::Result<()> {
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
