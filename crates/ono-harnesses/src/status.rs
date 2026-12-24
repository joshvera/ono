//! The status table from RFD 0001, section 2, as a pure function.
use crate::{
    GateInputs, Observation, StatusState, TabState, Turn, TurnInputs,
    event::{EndReason, ExitEvidence, Harness, Lifecycle, Outcome},
};
use ono_rex::{Change, RecordId, Records, Removal, Report, Status};

pub(crate) fn transition(
    harness: Harness,
    previous: StatusState,
    observation: Observation,
    inputs: TurnInputs,
    gate: GateInputs,
) -> (StatusState, Vec<Lifecycle>) {
    let gate_was_open = previous.gate_open;
    let before = previous.records.clone();
    let mut state = previous;

    let turn_event = match observation {
        Observation::Live(Change::ChildExited { exit_code, error }) => {
            let (reason, evidence) = exit(exit_code, error.as_deref());
            return end(state, reason, Some(evidence));
        }
        Observation::Live(Change::BlockClosed) => return end(state, EndReason::Normal, None),
        Observation::Live(Change::Hidden | Change::Returned) => {
            state.tab = TabState::Closing {
                read_since_connect: was_read(state.tab),
            };
            None
        }
        Observation::ConnectionGap => {
            state.tab = TabState::Closing {
                read_since_connect: false,
            };
            None
        }
        Observation::GateChanged => None,
        Observation::Reconnected(records) => {
            state.records = records;
            state.tab = TabState::Open;
            after_gap(&mut state, before.get(&RecordId::Main), inputs)
        }
        Observation::Live(Change::Reported { record, report, .. }) => {
            // A report queued before a read must not replay after it.
            let stale = before
                .get(&record)
                .is_some_and(|known| report.updated_at < known.updated_at);
            if stale {
                None
            } else {
                let status = report.status.clone();
                let main = record == RecordId::Main;
                state.records.insert(record, report);
                match (main, was_read(state.tab)) {
                    (false, _) => None,
                    (true, true) => reported(&mut state, &status, inputs),
                    // Held back over a gap, and the read found no tab. The open
                    // turn may be another one, so its ID must not survive.
                    (true, false) => after_gap(&mut state, before.get(&RecordId::Main), inputs),
                }
            }
        }
        // The exit follows, and it has to see the turn as it was.
        Observation::Live(Change::Removed {
            why: Removal::ChildExited,
            ..
        }) => None,
        Observation::Live(Change::Removed { record, .. }) => {
            state.records.remove(&record);
            if record == RecordId::Main && !matches!(state.turn, Turn::Closed) {
                Some(end_turn(&mut state, Outcome::Unknown, inputs))
            } else {
                None
            }
        }
    };

    let mut events = Vec::new();
    for (record, _) in blocks(&before) {
        if block(&state.records, record).is_none() {
            events.push(Lifecycle::Unblocked {
                record: record_name(record),
            });
        }
    }
    events.extend(turn_event);
    for (record, kind) in blocks(&state.records) {
        if block(&before, record) != Some(kind) {
            events.push(Lifecycle::Blocked {
                on: kind.to_owned(),
                record: record_name(record),
            });
        }
    }

    // onod learns the hold's ID only from the event returned here, so the gate
    // inputs of this very call cannot name it yet.
    let holds = sets_hold(harness, &state, &events);
    state.gate_open = !holds && gate_opens(&state, &gate);
    if state.gate_open && !gate_was_open {
        events.push(Lifecycle::Ready);
    }
    (state, events)
}

/// Whether the turn ending in `events` sets a hold, named by that event's ID.
/// Pass the state and events that one `transition` returned together.
/// `unknown` alone does not tell: a removed record gives it too, and only an
/// `idle` can mean that Claude Code put the prompt back in its composer.
pub fn sets_hold(harness: Harness, state: &StatusState, events: &[Lifecycle]) -> bool {
    harness == Harness::Claude
        && events
            .iter()
            .any(|event| matches!(event, Lifecycle::TurnEnded { .. }))
        && state
            .records
            .get(&RecordId::Main)
            .is_some_and(|report| report.status == Status::Idle)
}

/// A report on the main record, with nothing missed since the one before.
fn reported(state: &mut StatusState, status: &Status, inputs: TurnInputs) -> Option<Lifecycle> {
    match (status, &state.turn) {
        (Status::Working, Turn::Closed) => {
            state.turn = Turn::Open {
                id: inputs.fresh_id,
            };
            Some(Lifecycle::Working)
        }
        (
            Status::Working,
            Turn::PossiblyOpen {
                id,
                published: false,
            },
        ) => {
            state.turn = Turn::PossiblyOpen {
                id: id.clone(),
                published: true,
            };
            Some(Lifecycle::Working)
        }
        (Status::Working | Status::Blocked { .. }, _) | (_, Turn::Closed) => None,
        (Status::Done, _) => Some(end_turn(state, Outcome::Completed, inputs)),
        (Status::Error, _) => Some(end_turn(state, Outcome::Errored, inputs)),
        (Status::Idle, Turn::Open { .. }) => Some(end_turn(state, Outcome::Interrupted, inputs)),
        // It may have been only a startup question.
        (Status::Idle, Turn::PossiblyOpen { .. }) => {
            Some(end_turn(state, Outcome::Unknown, inputs))
        }
    }
}

/// Compares the main record with the last one known before a gap.
fn after_gap(
    state: &mut StatusState,
    before: Option<&Report>,
    inputs: TurnInputs,
) -> Option<Lifecycle> {
    let now = state.records.get(&RecordId::Main);
    if now == before {
        return None;
    }
    match now.map(|report| &report.status) {
        Some(Status::Working) => {
            state.turn = Turn::PossiblyOpen {
                id: inputs.fresh_id,
                published: true,
            };
            Some(Lifecycle::Working)
        }
        Some(Status::Blocked { .. }) => {
            state.turn = Turn::PossiblyOpen {
                id: inputs.fresh_id,
                published: false,
            };
            None
        }
        Some(Status::Done) => Some(end_turn(state, Outcome::Completed, inputs)),
        Some(Status::Error) => Some(end_turn(state, Outcome::Errored, inputs)),
        Some(Status::Idle) | None => Some(end_turn(state, Outcome::Unknown, inputs)),
    }
}

fn end_turn(state: &mut StatusState, outcome: Outcome, inputs: TurnInputs) -> Lifecycle {
    let turn = match std::mem::replace(&mut state.turn, Turn::Closed) {
        Turn::Open { id }
        | Turn::PossiblyOpen {
            id,
            published: true,
        } => id,
        // Nobody was told of an opening, so the ending names itself.
        Turn::Closed
        | Turn::PossiblyOpen {
            published: false, ..
        } => inputs.fresh_id,
    };
    Lifecycle::TurnEnded {
        turn,
        outcome,
        subagents: inputs.subagents,
        asked: inputs.asked,
        // onod adds it. The status does not say.
        cause: None,
    }
}

fn end(
    mut state: StatusState,
    reason: EndReason,
    evidence: Option<ExitEvidence>,
) -> (StatusState, Vec<Lifecycle>) {
    // Without a read since the last gap, a turn may have started unseen.
    let stranded = !matches!(state.turn, Turn::Closed) || !was_read(state.tab);
    state.records.clear();
    state.turn = Turn::Closed;
    state.gate_open = false;
    let ended = Lifecycle::Ended {
        reason,
        stranded,
        evidence,
    };
    (state, vec![ended])
}

fn exit(code: i32, error: Option<&str>) -> (EndReason, ExitEvidence) {
    match error.and_then(|error| error.strip_prefix("signal: ")) {
        Some(signal) => {
            let reason = match signal {
                "hangup" | "interrupt" => EndReason::Normal,
                _ => EndReason::Crashed,
            };
            (reason, ExitEvidence::Signal(signal.to_owned()))
        }
        None => {
            // 129 is Claude Code's answer to a hangup.
            let reason = match code {
                0 | 129 => EndReason::Normal,
                _ => EndReason::Crashed,
            };
            (reason, ExitEvidence::ExitCode(code))
        }
    }
}

fn gate_opens(state: &StatusState, gate: &GateInputs) -> bool {
    let rests = state
        .records
        .get(&RecordId::Main)
        .is_some_and(|report| matches!(report.status, Status::Idle | Status::Done | Status::Error));
    state.tab == TabState::Open
        && rests
        && blocks(&state.records).next().is_none()
        && !gate.approval_pending
        && gate.delivery_free
        && gate.hold.is_none()
}

fn was_read(tab: TabState) -> bool {
    match tab {
        TabState::Open => true,
        TabState::Closing { read_since_connect } => read_since_connect,
    }
}

fn block<'a>(records: &'a Records, record: &RecordId) -> Option<&'a str> {
    match &records.get(record)?.status {
        Status::Blocked { kind } => Some(kind),
        _ => None,
    }
}

fn blocks(records: &Records) -> impl Iterator<Item = (&RecordId, &str)> {
    records
        .keys()
        .filter_map(|record| Some((record, block(records, record)?)))
}

/// What stands open now, as if it had just begun.
pub fn open_blocks(records: &Records) -> Vec<Lifecycle> {
    let blocked = |(record, kind): (&RecordId, &str)| Lifecycle::Blocked {
        on: kind.to_owned(),
        record: record_name(record),
    };
    blocks(records).map(blocked).collect()
}

fn record_name(record: &RecordId) -> Option<String> {
    match record {
        RecordId::Main => None,
        RecordId::Named(name) => Some(name.clone()),
    }
}
