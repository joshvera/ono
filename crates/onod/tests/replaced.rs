//! An agent that a person started, and another program that reports in its place.
mod common;
use common::*;
use ono_harnesses::event::*;
use ono_rex::*;
use onod::{delivery::Place, names::Names, process::ProcessIdentity};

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
        why: Removal::Cleared,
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
                assert!(h.s().out_of_sight() && h.s().closing());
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
    assert!(!h.s().out_of_sight());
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
        effort_only: false,
        ..h.s().place().unwrap().clone()
    };
    h.log
        .place("t", Harness::Codex, "boot", place, Names::default())
        .unwrap();
    h.tab.stamp += 1;
    let report = h.tab.records[&RecordId::Main].clone();
    let change = Change::Reported {
        record: RecordId::Main,
        report,
        reporter: AGENT,
    };
    h.log.change("t", change, &h.time).unwrap();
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

fn removed_by_rex(h: &mut Host) {
    h.tab.records.clear();
    h.tab.pending.push_back(Change::Removed {
        record: RecordId::Main,
        why: Removal::ByRex,
    });
    h.flush();
}

/// The next agent has quit too by the time of a later read, which finds nothing.
#[test]
fn an_empty_read_does_not_undo_that_an_agent_was_replaced() {
    for first in [Status::Idle, Status::Working] {
        for restart_again in [false, true] {
            let mut h = by_hand(first.clone());
            let before = events(&h);
            h = h.reopen();
            replace(&mut h, Status::Idle);
            h.tab.pending.clear();
            h.read();
            clear(&mut h);
            if restart_again {
                h = h.reopen();
            }
            for _ in 0..3 {
                h.seconds(5);
                h.read();
            }
            assert!(h.s().out_of_sight());
            assert_eq!(events(&h), before, "{first:?}");
            assert_eq!(end(&mut h), (EndReason::Crashed, true));
        }
    }
}

/// Rex does that to `working` and `blocked` when the shell has the foreground again.
#[test]
fn a_status_that_rex_took_away_is_not_one_that_the_agent_took_back() {
    let blocked = Status::Blocked { kind: "ask".into() };
    for (status, stranded) in [(Status::Working, true), (blocked, false)] {
        for gap in [false, true] {
            let mut h = by_hand(status.clone());
            let before = events(&h);
            if gap {
                // The removal comes while `onod` is down.
                h = h.reopen();
                h.tab.records.clear();
                h.read();
            } else {
                removed_by_rex(&mut h);
            }
            assert_eq!(events(&h), before);
            assert_eq!(end(&mut h), (EndReason::Crashed, stranded || gap));
        }
    }
}

#[test]
fn a_suspended_agents_turn_goes_on_when_it_comes_back() {
    let mut h = by_hand(Status::Working);
    let turn = h.s().turn().unwrap().to_owned();
    removed_by_rex(&mut h);
    assert_eq!(h.s().turn(), Some(turn.as_str()));
    assert_ne!(h.send("a"), DeliveryResult::Delivered);
    assert!(h.tab.pastes.is_empty());
    h.report(Status::Done);
    assert!(!h.s().out_of_sight());
    let ended = events(&h).into_iter().find_map(|e| match e {
        Lifecycle::TurnEnded { turn, outcome, .. } => Some((turn, outcome)),
        _ => None,
    });
    assert_eq!(ended, Some((turn, Outcome::Completed)));
}

#[test]
fn an_agent_that_rested_and_left_no_status_has_quit() {
    let mut h = by_hand(Status::Idle).reopen();
    h.tab.records.clear();
    h.read();
    assert!(!h.s().out_of_sight());
    assert_eq!(end(&mut h).0, EndReason::Normal);
}

/// Another record of the agent that Rex still has says nothing of its turn.
#[test]
fn a_named_record_does_not_stand_in_for_a_main_one_that_is_hidden() {
    #[derive(Debug, Clone, Copy)]
    enum Hidden {
        Removed,
        RemovedWhileDown,
        Replaced,
    }
    let named = || RecordId::Named("other".into());
    for hidden in [Hidden::Removed, Hidden::RemovedWhileDown, Hidden::Replaced] {
        for comes_back in [false, true] {
            let mut h = by_hand(Status::Working);
            h.queue(named(), Status::Done);
            h.flush();
            let before = events(&h);
            let why = match hidden {
                Hidden::Replaced => {
                    replace(&mut h, Status::Idle);
                    h.flush();
                    Removal::Cleared
                }
                Hidden::Removed | Hidden::RemovedWhileDown => Removal::ByRex,
            };
            h.tab.records.remove(&RecordId::Main);
            if !matches!(hidden, Hidden::RemovedWhileDown) {
                h.tab.pending.push_back(Change::Removed {
                    record: RecordId::Main,
                    why,
                });
                h.flush();
                assert!(h.s().out_of_sight());
            }
            for _ in 0..2 {
                h = h.reopen();
                h.read();
            }
            assert_eq!(events(&h), before, "{hidden:?}");
            assert!(h.s().closing() && h.s().out_of_sight());
            if comes_back {
                h.tab.reporter = AGENT;
                h.queue(RecordId::Main, Status::Done);
                h.tab.pending.clear();
                h.read();
                assert!(!h.s().closing() && !h.s().out_of_sight());
                assert!(h.s().turn().is_none());
                assert_eq!(h.s().records(), &h.tab.records);
            } else {
                assert_eq!(end(&mut h), (EndReason::Crashed, true), "{hidden:?}");
            }
        }
    }
}

/// Codex asks about its hooks before it has a main record.
#[test]
fn an_agent_without_a_main_record_yet_is_not_out_of_sight() {
    let mut h = Host::with_agent(Harness::Codex, agent());
    h.tab.reporter = AGENT;
    let ask = Status::Blocked { kind: "ask".into() };
    h.queue(RecordId::Named("startup/hooks".into()), ask);
    h.flush();
    let before = events(&h);
    let mut h = h.reopen();
    h.read();
    assert!(!h.s().closing() && !h.s().out_of_sight());
    assert_eq!(events(&h), before);
}

/// It never had a main record to take back.
#[test]
fn an_agent_killed_at_its_first_question_has_not_quit() {
    let mut h = Host::with_agent(Harness::Codex, agent());
    h.tab.reporter = AGENT;
    let ask = Status::Blocked { kind: "ask".into() };
    h.queue(RecordId::Named("startup/hooks".into()), ask);
    h.flush();
    assert_eq!(end(&mut h).0, EndReason::Crashed);
}
