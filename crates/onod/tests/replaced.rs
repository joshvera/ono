//! An agent that a person started, and another program that reports in its place.
mod common;
use common::*;
use ono_harnesses::event::*;
use ono_rex::*;
use onod::{delivery::Place, process::ProcessIdentity};

const AGENT: Reporter = Some(1);
const NEXT: Reporter = Some(2);

fn agent() -> Option<ProcessIdentity> {
    AGENT.map(|pid| ProcessIdentity { pid, started: 0 })
}
fn by_hand(status: Status) -> Host {
    let mut h = Host::with_agent(Harness::Codex, agent());
    h.tab.reporter = AGENT;
    h.report(Status::Idle);
    if status != Status::Idle {
        h.report(status);
    }
    h
}
fn replace(h: &mut Host, status: Status) {
    h.tab.reporter = NEXT;
    h.queue(RecordId::Main, status);
}
fn clear(h: &mut Host) {
    h.tab.records.clear();
    h.tab.pending.push_back(Change::Removed {
        record: RecordId::Main,
        child_exited: false,
    });
    h.flush();
}
fn events(h: &Host) -> Vec<Lifecycle> {
    h.s().events().iter().map(|e| e.event.clone()).collect()
}
fn end(h: &mut Host) -> (EndReason, bool) {
    h.log.leave("s").unwrap();
    match events(h).pop() {
        Some(Lifecycle::Ended {
            reason, stranded, ..
        }) => (reason, stranded),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_next_agents_turns_are_not_those_of_the_one_before() {
    for first in [Status::Idle, Status::Working] {
        let mut h = by_hand(first.clone());
        let before = events(&h);
        for next in [Status::Idle, Status::Working, Status::Done] {
            replace(&mut h, next);
            h.flush();
        }
        // The next one quits too, which says nothing of the first.
        clear(&mut h);
        assert_eq!(events(&h), before, "{first:?}");
        let stranded = first == Status::Working;
        assert_eq!(end(&mut h), (EndReason::Crashed, stranded));
    }
}

#[test]
fn an_agent_that_took_back_its_status_has_quit_whoever_comes_next() {
    let mut h = by_hand(Status::Idle);
    clear(&mut h);
    replace(&mut h, Status::Working);
    h.flush();
    assert_eq!(end(&mut h), (EndReason::Normal, false));
}

#[test]
fn a_read_of_the_next_agent_is_no_read_of_the_one_before() {
    for restart in [true, false] {
        for first in [Status::Idle, Status::Working] {
            for next in [Status::Idle, Status::Working, Status::Done] {
                let mut h = by_hand(first.clone());
                let before = events(&h);
                if restart {
                    h = h.reopen();
                } else {
                    h.log.gap("s").unwrap();
                }
                replace(&mut h, next);
                h.tab.pending.clear();
                h.read();
                assert_eq!(events(&h), before);
                assert!(h.s().replaced() && h.s().closing());
                assert!(!h.s().gate_open());
                assert_ne!(h.send("a"), DeliveryResult::Delivered);
                assert!(h.tab.pastes.is_empty());
                // Nobody saw how it went, nor whether a turn had begun.
                assert_eq!(end(&mut h), (EndReason::Crashed, true));
            }
        }
    }
}

/// After Ctrl+Z another agent can come and go, and `fg` brings the first one back.
#[test]
fn an_agent_that_comes_back_reports_for_itself_again() {
    let mut h = by_hand(Status::Working);
    replace(&mut h, Status::Working);
    h.flush();
    clear(&mut h);
    h.tab.reporter = AGENT;
    h.report(Status::Done);
    assert!(!h.s().replaced());
    let completed = events(&h)
        .iter()
        .filter(|e| {
            matches!(
                e,
                Lifecycle::TurnEnded {
                    outcome: Outcome::Completed,
                    ..
                }
            )
        })
        .count();
    assert_eq!(completed, 1);
    h.send("a");
    assert_eq!(h.tab.pastes.len(), 1);
}

#[test]
fn nothing_is_typed_on_the_next_agents_idle() {
    let mut h = by_hand(Status::Idle);
    // Its event has not come yet.
    replace(&mut h, Status::Idle);
    let late = std::mem::take(&mut h.tab.pending);
    assert_ne!(h.send("a"), DeliveryResult::Delivered);
    assert!(h.tab.pastes.is_empty());
    h.tab.pending = late;
    h.flush();
    h.send("a");
    assert!(h.tab.pastes.is_empty());
}

#[test]
fn a_marker_that_two_sessions_were_given_names_neither() {
    let mut h = by_hand(Status::Idle);
    let place = Place {
        by_hand: agent(),
        ..h.s().place().unwrap().clone()
    };
    h.log.place("t", Harness::Codex, "boot", place).unwrap();
    h.tab.stamp += 1;
    let report = h.tab.records[&RecordId::Main].clone();
    let change = Change::Reported {
        record: RecordId::Main,
        report,
        reporter: AGENT,
    };
    h.log.change("t", change).unwrap();
    h.send("a");
    let prompt = h.tab.pastes[0].clone();
    let sent = |h: &Host| h.log.sent_by_hand_to(Harness::Codex, &prompt).len();
    assert_eq!(sent(&h), 1);
    let mut same = mail("a");
    same.session = "t".into();
    h.log.deliver(&same, &mut h.tab, &h.time).unwrap();
    assert_eq!(h.tab.pastes, [prompt.clone(), prompt.clone()]);
    assert_eq!(sent(&h), 2);
}
