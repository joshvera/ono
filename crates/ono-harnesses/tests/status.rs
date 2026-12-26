//! The status table of RFD 0001, section 2, driven through the adapters.
use ono_harnesses::event::{EndReason, ExitEvidence, Harness, Lifecycle, Outcome, Subagents};
use ono_harnesses::{
    Agy, Claude, Codex, Doubt, GateInputs, HarnessAdapter, Observation, Pi, StatusState, TabState,
    Turn, TurnInputs, sets_hold,
};
use ono_rex::{Change, RecordId, Records, Removal, Report, Status};
use serde::Deserialize;
use std::{fs, path::Path};

type Transition =
    fn(StatusState, Observation, TurnInputs, GateInputs) -> (StatusState, Vec<Lifecycle>);

const ALL: [(Harness, Transition); 4] = [
    (Harness::Claude, Claude::transition),
    (Harness::Codex, Codex::transition),
    (Harness::Agy, Agy::transition),
    (Harness::Pi, Pi::transition),
];
const NO_HOLD: [(Harness, Transition); 3] = [ALL[1], ALL[2], ALL[3]];

/// Plays onod: it numbers the events, keeps the hold and passes the gate inputs.
struct Session {
    harness: Harness,
    transition: Transition,
    state: StatusState,
    gate: GateInputs,
    subagents: Subagents,
    asked: bool,
    steps: u32,
}

impl Session {
    fn new((harness, transition): (Harness, Transition)) -> Self {
        Self {
            harness,
            transition,
            state: StatusState {
                records: Records::new(),
                turn: Turn::Closed,
                tab: TabState::Open,
                gate_open: false,
                went_on: false,
                doubt: None,
            },
            gate: free(),
            subagents: Subagents::Count(0),
            asked: false,
            steps: 0,
        }
    }

    /// A session at rest, with its gate open.
    fn resting(which: (Harness, Transition)) -> Self {
        let mut session = Self::new(which);
        assert_eq!(session.main(Status::Idle, 1), [Lifecycle::Ready]);
        session
    }

    fn see(&mut self, observation: Observation) -> Vec<Lifecycle> {
        self.steps += 1;
        let inputs = TurnInputs {
            fresh_id: format!("e{}", self.steps),
            subagents: self.subagents,
            asked: self.asked,
        };
        let (state, events) =
            (self.transition)(self.state.clone(), observation, inputs, self.gate.clone());
        if sets_hold(self.harness, &state, &events) {
            let hold = events.iter().find_map(|event| match event {
                Lifecycle::TurnEnded { .. } => Some(format!("hold-{}", self.steps)),
                _ => None,
            });
            self.gate.hold = hold;
        }
        self.state = state;
        events
    }

    fn report(&mut self, record: RecordId, status: Status, updated_at: u64) -> Vec<Lifecycle> {
        self.see(Observation::Live(Change::Reported {
            record,
            report: Report { status, updated_at },
            reporter: None,
        }))
    }

    fn main(&mut self, status: Status, updated_at: u64) -> Vec<Lifecycle> {
        self.report(RecordId::Main, status, updated_at)
    }

    fn remove(&mut self, record: RecordId, why: Removal) -> Vec<Lifecycle> {
        self.see(Observation::Live(Change::Removed { record, why }))
    }

    fn read(&mut self, records: &[(RecordId, Status, u64)]) -> Vec<Lifecycle> {
        let records = records
            .iter()
            .map(|(record, status, updated_at)| {
                let report = Report {
                    status: status.clone(),
                    updated_at: *updated_at,
                };
                (record.clone(), report)
            })
            .collect();
        self.see(Observation::Reconnected(records))
    }

    fn read_main(&mut self, status: Status, updated_at: u64) -> Vec<Lifecycle> {
        self.read(&[(RecordId::Main, status, updated_at)])
    }

    fn lift_hold(&mut self) -> Vec<Lifecycle> {
        self.gate.hold = None;
        self.see(Observation::GateChanged)
    }
}

fn free() -> GateInputs {
    GateInputs {
        approval_pending: false,
        delivery_free: true,
        hold: None,
    }
}

fn blocked(kind: &str) -> Status {
    Status::Blocked { kind: kind.into() }
}

fn named(name: &str) -> RecordId {
    RecordId::Named(name.into())
}

fn is_blocked(on: &str, record: Option<&str>) -> Lifecycle {
    Lifecycle::Blocked {
        on: on.into(),
        record: record.map(Into::into),
    }
}

fn unblocked(record: Option<&str>) -> Lifecycle {
    Lifecycle::Unblocked {
        record: record.map(Into::into),
    }
}

fn turn_ended(turn: &str, outcome: Outcome) -> Lifecycle {
    Lifecycle::TurnEnded {
        turn: turn.into(),
        outcome,
        subagents: Subagents::Count(0),
        asked: false,
        cause: None,
    }
}

fn ended(reason: EndReason, stranded: bool, evidence: Option<ExitEvidence>) -> Lifecycle {
    Lifecycle::Ended {
        reason,
        stranded,
        evidence,
    }
}

fn exit(exit_code: i32, error: Option<&str>) -> Observation {
    Observation::Live(Change::ChildExited {
        exit_code,
        error: error.map(Into::into),
    })
}

const HIDDEN: Observation = Observation::Live(Change::Hidden);
const RETURNED: Observation = Observation::Live(Change::Returned);
const BLOCK_CLOSED: Observation = Observation::Live(Change::BlockClosed);

#[test]
fn a_gate_change_while_closing_waits_for_the_read_after_undo() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.gate.delivery_free = false;
        assert_eq!(session.see(Observation::GateChanged), []);

        assert_eq!(session.see(HIDDEN), []);
        session.gate.delivery_free = true;
        assert_eq!(session.see(Observation::GateChanged), []);
        assert!(!session.state.gate_open);

        // The tab is back, but a report may have been missed.
        assert_eq!(session.see(RETURNED), []);
        assert_eq!(session.see(Observation::GateChanged), []);

        // The record is the one from before, and `Ready` still comes.
        assert_eq!(session.read_main(Status::Idle, 1), [Lifecycle::Ready]);
        assert_eq!(session.state.tab, TabState::Open);
        assert_eq!(session.see(Observation::GateChanged), []);
    }
}

#[test]
fn undo_says_ready_again_even_if_the_gate_was_open_before() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.see(HIDDEN);
        session.see(RETURNED);
        assert_eq!(session.read_main(Status::Idle, 1), [Lifecycle::Ready]);
    }
}

#[test]
fn undo_with_a_closed_gate_says_nothing() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.gate.approval_pending = true;
        session.see(HIDDEN);
        assert_eq!(session.read_main(Status::Idle, 1), []);
    }
}

#[test]
fn a_block_closed_before_any_read_after_a_reconnect_is_stranded() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.main(Status::Working, 2);
        session.main(Status::Done, 3);
        assert_eq!(session.state.turn, Turn::Closed);

        session.see(Observation::ConnectionGap);
        assert_eq!(
            session.see(BLOCK_CLOSED),
            [ended(EndReason::Normal, true, None)]
        );
    }
}

#[test]
fn hiding_an_unread_tab_does_not_make_it_read() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.see(Observation::ConnectionGap);
        session.see(HIDDEN);
        session.see(RETURNED);
        assert_eq!(
            session.see(BLOCK_CLOSED),
            [ended(EndReason::Normal, true, None)]
        );
    }
}

#[test]
fn an_exit_before_any_read_after_a_reconnect_is_stranded() {
    let mut session = Session::resting(ALL[0]);
    session.see(Observation::ConnectionGap);
    assert_eq!(
        session.see(exit(0, None)),
        [ended(
            EndReason::Normal,
            true,
            Some(ExitEvidence::ExitCode(0))
        )]
    );
}

#[test]
fn closing_a_read_tab_is_stranded_only_during_a_turn() {
    for which in ALL {
        for (gap, turn_open) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut session = Session::resting(which);
            if gap {
                session.see(Observation::ConnectionGap);
                session.read_main(Status::Idle, 1);
            }
            if turn_open {
                session.main(Status::Working, 2);
            }
            session.see(HIDDEN);
            assert_eq!(
                session.see(BLOCK_CLOSED),
                [ended(EndReason::Normal, turn_open, None)]
            );
        }
    }
}

#[test]
fn a_possibly_open_turn_is_stranded() {
    let mut session = Session::resting(ALL[1]);
    session.see(Observation::ConnectionGap);
    session.read_main(blocked("permission"), 2);
    assert_eq!(
        session.see(BLOCK_CLOSED),
        [ended(EndReason::Normal, true, None)]
    );
}

#[test]
fn an_idle_that_ends_a_turn_always_holds_claude_code() {
    // Also when /clear came just before. Its hook may still be running then, but
    // the table takes no hooks, so nothing can excuse the idle.
    let mut session = Session::resting(ALL[0]);
    session.main(Status::Working, 2);
    session.main(Status::Done, 3);
    assert_eq!(session.main(Status::Idle, 4), [], "/clear at rest");
    assert_eq!(session.gate.hold, None);

    assert_eq!(session.main(Status::Working, 5), [Lifecycle::Working]);
    assert_eq!(
        session.main(Status::Idle, 6),
        [turn_ended("e5", Outcome::Interrupted)]
    );
    assert!(session.gate.hold.is_some());
    assert!(!session.state.gate_open);

    assert_eq!(session.see(Observation::GateChanged), []);
    assert_eq!(session.main(Status::Idle, 7), []);
    assert_eq!(session.lift_hold(), [Lifecycle::Ready]);
}

#[test]
fn an_interrupted_turn_leaves_the_other_harnesses_ready() {
    for which in NO_HOLD {
        let mut session = Session::resting(which);
        session.main(Status::Working, 2);
        assert_eq!(
            session.main(Status::Idle, 3),
            [turn_ended("e2", Outcome::Interrupted), Lifecycle::Ready]
        );
    }
}

#[test]
fn a_newer_idle_after_a_gap_holds_claude_code_without_a_known_turn() {
    let mut session = Session::resting(ALL[0]);
    session.see(Observation::ConnectionGap);
    assert_eq!(
        session.read_main(Status::Idle, 9),
        [turn_ended("e3", Outcome::Unknown)]
    );
    assert_eq!(session.lift_hold(), [Lifecycle::Ready]);

    for which in NO_HOLD {
        let mut session = Session::resting(which);
        session.see(Observation::ConnectionGap);
        assert_eq!(
            session.read_main(Status::Idle, 9),
            [turn_ended("e3", Outcome::Unknown), Lifecycle::Ready]
        );
    }
}

#[test]
fn a_removed_record_ends_the_turn_without_a_hold() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.main(Status::Working, 2);
        assert_eq!(
            session.remove(RecordId::Main, Removal::Cleared),
            [turn_ended("e2", Outcome::Unknown)]
        );
        assert_eq!(session.gate.hold, None);
        assert_eq!(session.see(Observation::GateChanged), []);
        assert_eq!(session.main(Status::Idle, 3), [Lifecycle::Ready]);
    }
}

#[test]
fn repeated_reports_change_nothing() {
    for which in ALL {
        let mut session = Session::resting(which);
        assert_eq!(session.main(Status::Idle, 2), []);
        assert_eq!(session.main(Status::Working, 3), [Lifecycle::Working]);
        assert_eq!(session.main(Status::Working, 4), []);
        assert_eq!(
            session.main(Status::Done, 5),
            [turn_ended("e3", Outcome::Completed), Lifecycle::Ready]
        );
        // agy repeats `done`, and a typed letter turns it into `idle`.
        assert_eq!(session.main(Status::Done, 6), []);
        assert_eq!(session.main(Status::Idle, 7), []);
        assert_eq!(session.gate.hold, None);
    }
}

#[test]
fn a_report_older_than_the_known_one_does_not_replay() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.see(Observation::ConnectionGap);
        session.read_main(Status::Done, 9);
        assert_eq!(session.main(Status::Working, 7), []);
        assert_eq!(session.main(Status::Done, 8), []);
        assert_eq!(session.state.turn, Turn::Closed);
    }
}

#[test]
fn a_startup_question_is_no_turn() {
    for which in ALL {
        let mut session = Session::new(which);
        assert_eq!(session.main(blocked("auth"), 1), [is_blocked("auth", None)]);
        // The next question replaces the first.
        assert_eq!(
            session.main(blocked("permission"), 2),
            [is_blocked("permission", None)]
        );
        assert_eq!(session.main(blocked("permission"), 3), []);
        assert_eq!(
            session.main(Status::Idle, 4),
            [unblocked(None), Lifecycle::Ready]
        );
        assert_eq!(session.gate.hold, None);
    }
}

#[test]
fn a_startup_question_on_another_record_leaves_the_session_starting() {
    let mut session = Session::new(ALL[1]);
    let hooks = named("startup/hooks");
    assert_eq!(
        session.report(hooks.clone(), blocked("permission"), 1),
        [is_blocked("permission", Some("startup/hooks"))]
    );
    assert_eq!(
        session.remove(hooks, Removal::Cleared),
        [unblocked(Some("startup/hooks"))]
    );
    assert_eq!(session.main(Status::Idle, 2), [Lifecycle::Ready]);
}

#[test]
fn a_blocked_record_that_is_cleared_reopens_the_gate() {
    for which in ALL {
        let mut session = Session::resting(which);
        let other = named("other");
        assert_eq!(
            session.report(other.clone(), blocked("question"), 2),
            [is_blocked("question", Some("other"))]
        );
        assert!(!session.state.gate_open);
        assert_eq!(
            session.remove(other.clone(), Removal::Cleared),
            [unblocked(Some("other")), Lifecycle::Ready]
        );

        session.report(other.clone(), blocked("question"), 3);
        assert_eq!(
            session.report(other, Status::Idle, 4),
            [unblocked(Some("other")), Lifecycle::Ready]
        );
    }
}

#[test]
fn a_block_cleared_during_a_gap_is_found_by_the_read() {
    for (main, ready) in [(Status::Done, true), (Status::Working, false)] {
        let mut session = Session::resting(ALL[1]);
        session.main(Status::Working, 2);
        session.main(main.clone(), 3);
        session.report(named("other"), blocked("question"), 4);
        session.see(Observation::ConnectionGap);

        let mut expected = vec![unblocked(Some("other"))];
        if ready {
            expected.push(Lifecycle::Ready);
        }
        assert_eq!(session.read_main(main, 3), expected);
    }
}

#[test]
fn another_records_done_neither_ends_nor_starts_a_turn() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.report(named("sub"), Status::Working, 2);
        assert_eq!(session.state.turn, Turn::Closed);

        session.main(Status::Working, 3);
        for status in [Status::Done, Status::Idle, Status::Error] {
            assert_eq!(session.report(named("sub"), status, 4), []);
        }
        assert_eq!(session.remove(named("sub"), Removal::Cleared), []);
        assert_eq!(session.state.turn, Turn::Open { id: "e3".into() });
    }
}

#[test]
fn a_turn_ends_at_once_while_another_record_blocks() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.main(Status::Working, 2);
        session.report(named("other"), blocked("permission"), 3);
        assert_eq!(
            session.main(Status::Done, 4),
            [turn_ended("e2", Outcome::Completed)]
        );
        assert_eq!(
            session.remove(named("other"), Removal::Cleared),
            [unblocked(Some("other")), Lifecycle::Ready]
        );
    }
}

#[test]
fn a_permission_question_keeps_its_turn() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.main(Status::Working, 2);
        assert_eq!(
            session.main(blocked("permission"), 3),
            [is_blocked("permission", None)]
        );
        assert_eq!(session.main(Status::Working, 4), [unblocked(None)]);
        assert_eq!(
            session.main(Status::Error, 5),
            [turn_ended("e2", Outcome::Errored), Lifecycle::Ready]
        );
    }
}

#[test]
fn a_codex_turn_says_what_it_left_behind() {
    let mut session = Session::resting(ALL[1]);
    session.main(Status::Working, 2);
    session.subagents = Subagents::Count(2);
    session.asked = true;
    // Neither closes the gate.
    assert_eq!(
        session.main(Status::Done, 3),
        [
            Lifecycle::TurnEnded {
                turn: "e2".into(),
                outcome: Outcome::Completed,
                subagents: Subagents::Count(2),
                asked: true,
                cause: None,
            },
            Lifecycle::Ready
        ]
    );

    session.main(Status::Working, 4);
    session.subagents = Subagents::Unknown;
    session.asked = false;
    let events = session.main(Status::Done, 5);
    assert!(matches!(
        events.first(),
        Some(Lifecycle::TurnEnded {
            subagents: Subagents::Unknown,
            asked: false,
            ..
        })
    ));
}

#[test]
fn a_read_after_a_gap_follows_the_start_table() {
    // (main record now, events, turn afterwards) with a turn open before.
    let cases = [
        (Status::Working, 2, vec![], Turn::Open { id: "e2".into() }),
        (
            Status::Working,
            3,
            vec![Lifecycle::Working],
            Turn::PossiblyOpen {
                id: "e4".into(),
                published: true,
            },
        ),
        (
            blocked("permission"),
            3,
            vec![is_blocked("permission", None)],
            Turn::PossiblyOpen {
                id: "e4".into(),
                published: false,
            },
        ),
        (
            Status::Done,
            3,
            vec![turn_ended("e2", Outcome::Completed), Lifecycle::Ready],
            Turn::Closed,
        ),
        (
            Status::Error,
            3,
            vec![turn_ended("e2", Outcome::Errored), Lifecycle::Ready],
            Turn::Closed,
        ),
    ];
    for which in ALL {
        for (status, updated_at, events, turn) in cases.clone() {
            let mut session = Session::resting(which);
            session.main(Status::Working, 2);
            session.see(Observation::ConnectionGap);
            assert_eq!(session.read_main(status, updated_at), events);
            assert_eq!(session.state.turn, turn);
        }
    }
}

#[test]
fn a_whole_turn_missed_in_a_gap_names_itself() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.see(Observation::ConnectionGap);
        assert_eq!(
            session.read_main(Status::Done, 5),
            [turn_ended("e3", Outcome::Completed), Lifecycle::Ready]
        );
    }
}

#[test]
fn a_main_record_missing_after_a_gap_keeps_the_gate_closed_until_it_returns() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.main(Status::Working, 2);
        session.see(Observation::ConnectionGap);
        assert_eq!(session.read(&[]), [turn_ended("e2", Outcome::Unknown)]);
        assert_eq!(session.gate.hold, None);
        assert_eq!(session.see(Observation::GateChanged), []);
        assert_eq!(session.main(Status::Idle, 5), [Lifecycle::Ready]);
    }
}

#[test]
fn a_tab_that_has_not_started_yet_stays_so_over_a_gap() {
    for which in ALL {
        let mut session = Session::new(which);
        session.see(Observation::ConnectionGap);
        assert_eq!(session.read(&[]), []);
        assert_eq!(session.state.turn, Turn::Closed);
    }
}

#[test]
fn a_question_found_after_a_gap_publishes_its_turn_once() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.see(Observation::ConnectionGap);
        session.read_main(blocked("permission"), 2);
        assert_eq!(
            session.main(Status::Working, 3),
            [unblocked(None), Lifecycle::Working]
        );
        assert_eq!(
            session.state.turn,
            Turn::PossiblyOpen {
                id: "e3".into(),
                published: true
            }
        );
        assert_eq!(session.main(Status::Working, 4), []);
        assert_eq!(
            session.main(Status::Done, 5),
            [turn_ended("e3", Outcome::Completed), Lifecycle::Ready]
        );
    }
}

#[test]
fn a_question_dismissed_after_a_gap_ends_unknown_under_a_new_id() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.see(Observation::ConnectionGap);
        session.read_main(blocked("permission"), 2);
        // Nobody was told of e3, so the ending does not use it.
        let events = session.main(Status::Idle, 3);
        assert_eq!(
            events[..2],
            [unblocked(None), turn_ended("e4", Outcome::Unknown)]
        );
        let holds = which.0 == Harness::Claude;
        assert_eq!(session.gate.hold.is_some(), holds);
        assert_eq!(events.last() == Some(&Lifecycle::Ready), !holds);
    }
}

#[test]
fn reports_held_over_a_gap_count_while_the_tab_is_missing() {
    for which in ALL {
        // The open turn may be another one, so its ID is retired.
        let mut session = Session::resting(which);
        session.main(Status::Working, 2);
        session.see(Observation::ConnectionGap);
        assert_eq!(session.main(Status::Working, 3), [Lifecycle::Working]);
        assert_eq!(
            session.state.turn,
            Turn::PossiblyOpen {
                id: "e4".into(),
                published: true
            }
        );
        // The gate stays closed without a read.
        assert_eq!(
            session.main(Status::Done, 4),
            [turn_ended("e4", Outcome::Completed)]
        );
        assert_eq!(
            session.see(BLOCK_CLOSED),
            [ended(EndReason::Normal, true, None)]
        );
    }
}

#[test]
fn an_exit_is_classified_and_keeps_its_evidence() {
    use EndReason::{Crashed, Normal};
    for (code, error, reason) in [
        (0, None, Normal),
        (129, None, Normal),
        (-1, Some("signal: hangup"), Normal),
        (-1, Some("signal: interrupt"), Normal),
        (7, None, Crashed),
        (-1, Some("signal: killed"), Crashed),
        (-1, Some("something else"), Crashed),
    ] {
        let evidence = match error.and_then(|error| error.strip_prefix("signal: ")) {
            Some(signal) => ExitEvidence::Signal(signal.into()),
            None => ExitEvidence::ExitCode(code),
        };
        let mut session = Session::resting(ALL[0]);
        assert_eq!(
            session.see(exit(code, error)),
            [ended(reason, false, Some(evidence))]
        );
        assert!(!session.state.gate_open);
    }
}

#[test]
fn an_exit_during_a_turn_is_stranded_although_the_record_goes_first() {
    for which in ALL {
        let mut session = Session::resting(which);
        session.main(Status::Working, 2);
        assert_eq!(session.remove(RecordId::Main, Removal::ChildExited), []);
        assert_eq!(
            session.see(exit(-1, Some("signal: killed"))),
            [ended(
                EndReason::Crashed,
                true,
                Some(ExitEvidence::Signal("killed".into()))
            )]
        );
    }
}

#[test]
fn each_gate_input_closes_the_gate_by_itself() {
    let inputs = [
        GateInputs {
            approval_pending: true,
            ..free()
        },
        GateInputs {
            delivery_free: false,
            ..free()
        },
        GateInputs {
            hold: Some("h".into()),
            ..free()
        },
    ];
    for which in ALL {
        for gate in &inputs {
            let mut session = Session::resting(which);
            session.gate = gate.clone();
            assert_eq!(session.see(Observation::GateChanged), []);
            assert!(!session.state.gate_open);
            session.gate = free();
            assert_eq!(session.see(Observation::GateChanged), [Lifecycle::Ready]);
        }
    }
}

/// A line of a status sequence recorded from a real CLI in Rex 1.0.1.
#[derive(Deserialize)]
#[serde(untagged)]
enum Recorded {
    Reported {
        record: Option<String>,
        state: String,
        kind: Option<String>,
        updated_at: u64,
    },
    Removed {
        record: Option<String>,
        removed: String,
    },
}

fn record_id(record: Option<String>) -> RecordId {
    record.map_or(RecordId::Main, RecordId::Named)
}

/// Replays a recording and writes each event as a word. A hold is lifted right
/// after it is set, as onod does when the person sends again.
fn replay(which: (Harness, Transition), file: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(file);
    let mut session = Session::new(which);
    let mut words = Vec::new();
    for line in fs::read_to_string(path).unwrap().lines() {
        let mut events = match serde_json::from_str(line).unwrap() {
            Recorded::Reported {
                record,
                state,
                kind,
                updated_at,
            } => {
                let status = match state.as_str() {
                    "idle" => Status::Idle,
                    "working" => Status::Working,
                    "done" => Status::Done,
                    "error" => Status::Error,
                    "blocked" => blocked(&kind.unwrap()),
                    other => panic!("unexpected state {other}"),
                };
                session.report(record_id(record), status, updated_at)
            }
            Recorded::Removed { record, removed } => {
                let why = match removed.as_str() {
                    "child_exited" => Removal::ChildExited,
                    "clear" => Removal::Cleared,
                    other => panic!("unexpected reason {other}"),
                };
                session.remove(record_id(record), why)
            }
        };
        let held = session.gate.hold.is_some();
        if held {
            events.extend(session.lift_hold());
        }
        for event in events {
            words.push(match event {
                Lifecycle::Working => "working".to_owned(),
                Lifecycle::Ready if held => "held-ready".to_owned(),
                Lifecycle::Ready => "ready".to_owned(),
                Lifecycle::Blocked { on, .. } => format!("blocked:{on}"),
                Lifecycle::Unblocked { .. } => "unblocked".to_owned(),
                Lifecycle::TurnEnded { outcome, .. } => format!("{outcome:?}").to_lowercase(),
                other => panic!("unexpected event {other:?}"),
            });
        }
    }
    words.join(" ")
}

#[test]
fn claudes_recorded_statuses_give_the_expected_events() {
    // Launch prompt, Esc, error, two tool turns, a dismissed question, a prompt.
    assert_eq!(
        replay(ALL[0], "status-claude-turns.jsonl"),
        "working completed ready working interrupted held-ready working errored ready \
         working completed ready working completed ready \
         working blocked:question unblocked interrupted held-ready working completed ready"
    );
}

#[test]
fn claudes_startup_dialog_and_clear_give_the_expected_events() {
    // The dialog has no kind. Near the end, /clear at rest reports working and
    // then idle because a SessionEnd hook is installed, which looks like Esc.
    assert_eq!(
        replay(ALL[0], "status-claude-startup-dialog.jsonl"),
        "blocked: unblocked ready working completed ready \
         working blocked:permission unblocked completed ready \
         working blocked:permission unblocked completed ready \
         working completed ready working completed ready \
         working interrupted held-ready working completed ready"
    );
}

#[test]
fn claudes_recorded_subagent_does_not_end_the_turn() {
    assert_eq!(
        replay(ALL[0], "status-claude-subagent.jsonl"),
        "ready working completed ready"
    );
}

#[test]
fn codexs_recorded_statuses_give_the_expected_events() {
    // It asks about the hooks first, on another record. `idle` after `done` is
    // the next letter typed.
    assert_eq!(
        replay(ALL[1], "status-codex-turns.jsonl"),
        "blocked:permission unblocked ready working completed ready \
         working interrupted ready working errored ready working completed ready \
         working completed ready working completed ready working completed ready \
         working completed ready"
    );
}

#[test]
fn agys_recorded_statuses_give_the_expected_events() {
    assert_eq!(
        replay(ALL[2], "status-agy-turns.jsonl"),
        "working completed ready working interrupted ready working errored ready \
         working blocked:permission unblocked interrupted ready \
         working completed ready working completed ready"
    );
    // Its first run asks two questions before there is any turn.
    let first_run = replay(ALL[2], "status-agy-first-run.jsonl");
    assert!(
        first_run.starts_with(
            "blocked:question blocked:permission unblocked ready working completed ready"
        ),
        "{first_run}"
    );
}

#[test]
fn pis_recorded_statuses_give_the_expected_events() {
    assert_eq!(
        replay(ALL[3], "status-pi-turns.jsonl"),
        "ready working completed ready working interrupted ready working errored ready \
         working completed ready"
    );
}

/// Claude Code in its first turn, which is over but for a shell.
fn beside_a_shell() -> (Session, String) {
    let mut session = Session::resting(ALL[0]);
    assert_eq!(session.main(Status::Working, 2), [Lifecycle::Working]);
    let Turn::Open { id } = session.state.turn.clone() else {
        panic!("no turn is open");
    };
    assert_eq!(session.main(Status::Resting, 3), [Lifecycle::Ready]);
    (session, id)
}

fn prompt(by_itself: bool) -> Observation {
    Observation::Prompted {
        by_itself,
        is_read: true,
    }
}

fn completed(turn: &str) -> Lifecycle {
    Lifecycle::TurnEnded {
        turn: turn.into(),
        outcome: Outcome::Completed,
        subagents: Subagents::Count(0),
        asked: false,
        cause: None,
    }
}

#[test]
fn a_rest_beside_shells_opens_the_gate_and_keeps_the_turn() {
    let (session, id) = beside_a_shell();
    assert!(session.state.gate_open);
    assert_eq!(session.state.turn, Turn::Open { id });
}

#[test]
fn a_prompt_at_rest_has_a_turn_of_its_own_whichever_report_comes_first() {
    let (mut session, first) = beside_a_shell();
    assert_eq!(session.see(prompt(false)), [completed(&first)]);
    assert!(!session.state.gate_open);
    assert_eq!(session.main(Status::Working, 4), [Lifecycle::Working]);
    assert!(matches!(&session.state.turn, Turn::Open { id } if *id != first));

    let (mut session, first) = beside_a_shell();
    let goes_on = Lifecycle::Continued {
        turn: first.clone(),
    };
    assert_eq!(session.main(Status::Working, 4), [goes_on]);
    assert_eq!(
        session.see(prompt(false)),
        [completed(&first), Lifecycle::Working]
    );
    assert!(matches!(&session.state.turn, Turn::Open { id } if *id != first));
    assert_eq!(session.main(Status::Done, 5).len(), 2);
}

#[test]
fn an_agent_that_goes_on_by_itself_stays_in_its_turn() {
    for hook_first in [true, false] {
        let (mut session, id) = beside_a_shell();
        let goes_on = Lifecycle::Continued { turn: id.clone() };
        if hook_first {
            assert_eq!(session.see(prompt(true)), []);
            assert!(!session.state.gate_open);
            assert_eq!(session.main(Status::Working, 4), [goes_on]);
        } else {
            assert_eq!(session.main(Status::Working, 4), [goes_on]);
            assert_eq!(session.see(prompt(true)), []);
        }
        // Whatever comes now is not the reason why it went on.
        assert_eq!(session.see(prompt(false)), []);
        assert_eq!(session.main(Status::Resting, 5), [Lifecycle::Ready]);
        assert_eq!(session.state.turn, Turn::Open { id: id.clone() });
        assert_eq!(session.main(Status::Working, 6).len(), 1);
        assert_eq!(
            session.main(Status::Done, 7),
            [completed(&id), Lifecycle::Ready]
        );
    }
}

#[test]
fn a_rest_from_before_a_prompt_does_not_open_the_gate_again() {
    let (mut session, _) = beside_a_shell();
    session.see(prompt(false));
    assert_eq!(session.state.doubt, Some(Doubt::UpTo(3)));
    // The stream is lost before `working` is out, and the read shows the old report.
    session.see(Observation::ConnectionGap);
    assert_eq!(session.read_main(Status::Resting, 3), []);
    assert!(!session.state.gate_open);
    assert_eq!(session.main(Status::Working, 4), [Lifecycle::Working]);
    assert_eq!(session.main(Status::Resting, 5), [Lifecycle::Ready]);
}

#[test]
fn a_prompt_without_a_read_leaves_every_rest_in_doubt_until_there_is_one() {
    let mut session = Session::resting(ALL[0]);
    session.main(Status::Working, 2);
    let unread = Observation::Prompted {
        by_itself: false,
        is_read: false,
    };
    assert_eq!(session.see(unread), []);
    // The end of the turn before, late.
    assert_eq!(session.main(Status::Resting, 3), []);
    assert_eq!(session.main(Status::Working, 4).len(), 1);
    // It is not known what this one ends, so it ends nothing.
    assert!(!session.state.went_on);
    assert_eq!(session.main(Status::Resting, 5), []);
    assert_eq!(session.see(Observation::Checked), [Lifecycle::Ready]);
}

#[test]
fn a_clear_at_rest_ends_the_turn_without_a_hold() {
    let (mut session, id) = beside_a_shell();
    assert_eq!(
        session.main(Status::Idle, 4),
        [completed(&id), Lifecycle::Ready]
    );
    assert_eq!(session.gate.hold, None);
    assert!(session.state.gate_open);

    // Esc in a turn that has just begun is an interruption all the same.
    let (mut session, _) = beside_a_shell();
    session.see(prompt(false));
    session.main(Status::Working, 4);
    session.main(Status::Idle, 5);
    assert!(session.gate.hold.is_some());
}

#[test]
fn a_rest_on_file_as_working_is_the_same_turn_and_a_newer_one_is_another() {
    let mut session = Session::resting(ALL[0]);
    session.main(Status::Working, 3);
    let turn = session.state.turn.clone();
    session.see(Observation::ConnectionGap);
    assert_eq!(session.read_main(Status::Resting, 3), [Lifecycle::Ready]);
    assert_eq!(session.state.turn, turn);

    session.see(Observation::ConnectionGap);
    assert_eq!(
        session.read_main(Status::Resting, 9),
        [Lifecycle::Working, Lifecycle::Ready]
    );
    assert_ne!(session.state.turn, turn);
}

/// Records that Claude Code 2.1.358 had for its tasks.
const SHELL: &str = "b71sqdh6s";
const MCP_TASK: &str = "k4g2knq6r";
const NOT_JOBS: [&str; 5] = [
    // A subagent, a workflow and a teammate.
    "a0e955207acd75bfe",
    "w8r5yvcwx",
    "tgev6222v",
    // Kinds that nobody has measured.
    "r8r5yvcwx",
    "build",
];

#[test]
fn tasks_that_are_only_counted_are_a_rest_if_each_is_a_known_job() {
    let mut session = Session::resting(ALL[0]);
    session.main(Status::Working, 2);
    let turn = session.state.turn.clone();
    session.report(named(MCP_TASK), Status::Working, 3);
    let beside_two = Status::RestingBeside { tasks: 2 };
    // One of the two has no record, so nobody can say what it is.
    assert_eq!(session.main(beside_two, 4), []);
    assert!(!session.state.gate_open);
    assert_eq!(
        session.report(named(SHELL), Status::Working, 5),
        [Lifecycle::Ready]
    );
    assert_eq!(session.state.turn, turn);
    assert_eq!(session.see(prompt(false)).len(), 1);
    assert!(!session.state.gate_open);
}

#[test]
fn a_task_of_another_kind_shuts_the_gate_for_as_long_as_it_runs() {
    for other in NOT_JOBS {
        let mut session = Session::resting(ALL[0]);
        session.main(Status::Working, 2);
        for (at, record) in [(3, SHELL), (4, MCP_TASK), (5, other)] {
            session.report(named(record), Status::Working, at);
        }
        let beside_two = Status::RestingBeside { tasks: 2 };
        assert_eq!(session.main(beside_two, 6), [], "{other}");
        assert!(!session.state.gate_open, "{other}");
        let ends = session.remove(named(other), Removal::Cleared);
        assert_eq!(ends, [Lifecycle::Ready], "{other}");
        session.report(named(other), Status::Working, 7);
        assert!(!session.state.gate_open, "{other}");
    }
}

#[test]
fn a_rest_beside_counted_tasks_that_is_on_file_as_working_is_the_same_turn() {
    let mut session = Session::resting(ALL[0]);
    session.main(Status::Working, 3);
    let turn = session.state.turn.clone();
    session.see(Observation::ConnectionGap);
    let found = [
        (RecordId::Main, Status::RestingBeside { tasks: 2 }, 3),
        (named(SHELL), Status::Working, 1),
        (named(MCP_TASK), Status::Working, 2),
    ];
    assert_eq!(session.read(&found), [Lifecycle::Ready]);
    assert_eq!(session.state.turn, turn);
}

#[test]
fn a_task_that_has_ended_counts_as_none() {
    let beside = |other: &str, of_other: Status| {
        let mut session = Session::resting(ALL[0]);
        session.main(Status::Working, 2);
        session.report(named(SHELL), Status::Working, 3);
        session.report(named(MCP_TASK), Status::Working, 4);
        session.report(named(other), of_other, 5);
        session.main(Status::RestingBeside { tasks: 2 }, 6);
        session.state.gate_open
    };
    for ended in [Status::Idle, Status::Done, Status::Error] {
        assert!(!beside(MCP_TASK, ended.clone()), "{ended:?}");
        assert!(beside(NOT_JOBS[0], ended.clone()), "{ended:?}");
    }
}

#[test]
fn a_turn_is_over_beside_a_task_of_an_unknown_kind_too() {
    let beside_an_unknown_one = || {
        let mut session = Session::resting(ALL[0]);
        session.main(Status::Working, 2);
        let Turn::Open { id } = session.state.turn.clone() else {
            panic!("no turn is open");
        };
        assert_eq!(session.main(Status::RestingBeside { tasks: 2 }, 3), []);
        (session, id)
    };
    let (mut session, first) = beside_an_unknown_one();
    let goes_on = Lifecycle::Continued {
        turn: first.clone(),
    };
    assert_eq!(session.main(Status::Working, 4), [goes_on]);
    // The hook that says why is still to come, so a stop waits.
    assert!(session.state.went_on);
    assert_eq!(
        session.see(prompt(false)),
        [completed(&first), Lifecycle::Working]
    );

    let (mut session, first) = beside_an_unknown_one();
    assert_eq!(
        session.main(Status::Idle, 4),
        [completed(&first), Lifecycle::Ready]
    );
    assert_eq!(session.gate.hold, None);
}
