mod common;
use common::*;
use ono_harnesses::{Moment, event::*};
use ono_rex::*;
use onod::delivery::{Abandoned, Ignored, Note, Receipt, Slot, Unread};
use onod::engine::{Engine, Settings};
use onod::log::Log;
use onod::process::ProcessIdentity;
use onod::worker::link::Approvals;
use std::process::Command;

fn ready() -> Host {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    h
}
fn busy(state: BusyState) -> DeliveryResult {
    DeliveryResult::Busy { state }
}
fn working() -> (Host, String) {
    let mut h = ready();
    h.report(Status::Working);
    let t = h.s().turn().unwrap().to_owned();
    (h, t)
}
#[test]
fn gate_refuses_starting_working_approvals_named_blocks_and_unavailable_reads() {
    let mut h = Host::new(Harness::Pi);
    assert_eq!(h.send("a"), busy(BusyState::Starting));
    h.report(Status::Working);
    assert_eq!(h.send("a"), busy(BusyState::Working));
    h.report(Status::Done);
    h.log.approval("s", true).unwrap();
    assert_eq!(h.send("a"), busy(BusyState::Blocked));
    h.log.approval("s", false).unwrap();
    h.tab.timeout = true;
    assert_eq!(h.send("a"), busy(BusyState::RexUnavailable));
    assert!(!h.s().gate_open());
    h.tab.timeout = false;
    h.tick(1);
    assert!(h.s().gate_open());
    h.queue(
        RecordId::Named("startup".into()),
        Status::Blocked { kind: "ask".into() },
    );
    assert_eq!(h.send("a"), busy(BusyState::Blocked));
    assert!(h.tab.pastes.is_empty());
    assert_eq!(h.s().receipt(&key()), None);
    h.tab.records.remove(&RecordId::Named("startup".into()));
    h.tab.pending.push_back(Change::Removed {
        record: RecordId::Named("startup".into()),
        why: Removal::Cleared,
    });
    h.flush();
    h.block_closes();
    h.seconds(11);
    assert_eq!(h.send("a"), DeliveryResult::SessionEnded);
}
#[test]
fn catch_up_cancels_provisional_paste_and_interruption_holds_without_mail() {
    let mut h = ready();
    h.queue(RecordId::Main, Status::Working);
    h.queue(RecordId::Main, Status::Idle);
    assert_eq!(h.send("a"), busy(BusyState::Held));
    assert_eq!(h.s().slot(), &Slot::Free);
    assert_eq!(h.s().receipt(&key()), None);
    assert!(h.tab.pastes.is_empty());
    let hold = h.s().hold().unwrap().to_owned();
    assert!(
        matches!(&h.log.drain_reports()[..],[HostReport::TabHold{change:ClearState::Active(ActiveHold::Held{key})}] if key.hold==hold)
    );
    let mut h = h.reopen();
    assert!(
        matches!(&h.log.replay("host".into())[..],[HostReport::TabHolds{holds,..}] if holds.len()==1)
    );
    h.read();
    h.report(Status::Working);
    h.report(Status::Idle);
    h.log
        .clear(Clear::Hold(HoldKey {
            session: "s".into(),
            hold: hold.clone(),
        }))
        .unwrap();
    assert_ne!(h.s().hold().unwrap(), hold);
    h.log
        .hook("s", Moment::Clear, None, &mut h.tab, &h.time)
        .unwrap();
    h.log
        .hook("s", Moment::AgentPrompt, Some("task"), &mut h.tab, &h.time)
        .unwrap();
    h.hook("person");
    assert!(h.s().hold().is_some());
    h.report(Status::Working);
    h.hook("person");
    assert!(h.s().hold().is_none());
    assert!(h.log.drain_reports().iter().any(|r| matches!(
        r,
        HostReport::TabHold {
            change: ClearState::Freed { .. }
        }
    )));
    assert!(
        matches!(&h.log.replay("host".into())[..],[HostReport::TabHolds{holds,..}] if holds.is_empty())
    );
}
#[test]
fn two_enters_only_and_settling_never_clears() {
    let mut h = ready();
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    assert_eq!(h.send("b"), busy(BusyState::Typing));
    assert_eq!(h.tab.pastes.len(), 1);
    h.tick(199);
    assert_eq!(h.tab.enters, 0);
    h.tick(1);
    h.tick(4999);
    assert_eq!(h.tab.enters, 1);
    h.tick(1);
    h.tick(4999);
    assert_eq!(h.tab.enters, 2);
    assert!(h.log.unresolved().next().is_none());
    h.tick(1);
    assert_eq!(h.log.unresolved().collect::<Vec<_>>(), [&key()]);
    assert!(!h.take());
    assert_eq!(h.send("a"), busy(BusyState::Unconfirmed));
    h.log.clear(clear("a")).unwrap();
    assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
    let mut wrong = settle();
    wrong.message = "another".into();
    h.log.settle(wrong).unwrap();
    assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
    h.log.settle(settle()).unwrap();
    h.log.settle(settle()).unwrap();
    h.log.clear(clear("b")).unwrap();
    assert_eq!(h.send("b"), busy(BusyState::Dirty));
    assert_eq!(h.tab.enters, 2);
    h.log.clear(clear("a")).unwrap();
    assert!(h.s().gate_open());
    assert_eq!(h.send("a"), busy(BusyState::Unconfirmed));
    assert_eq!(h.tab.pastes.len(), 1);
}
#[test]
fn failed_enter_read_person_prompt_and_restart_all_abandon() {
    for case in 0..4 {
        let mut h = ready();
        h.send("a");
        match case {
            0 => {
                h.tab.timeout = true;
                h.tick(200)
            }
            1 => {
                h.hook("person");
            }
            2 => {
                h = h.reopen();
                h.read()
            }
            _ => {
                h.queue(
                    RecordId::Named("q".into()),
                    Status::Blocked { kind: "ask".into() },
                );
                h.tick(200)
            }
        }
        h.tick(5000);
        assert_eq!(h.tab.enters, 0);
        assert!(!h.take());
        assert_eq!(h.send("a"), busy(BusyState::Unconfirmed));
        assert!(h.log.acknowledge_unresolved(&key()).unwrap());
        let h = h.reopen();
        assert!(h.log.unresolved().next().is_none());
    }
}
#[test]
fn taken_receipt_and_link_survive_confirmation_gap_and_closing() {
    let mut h = ready();
    let mut assignment = Assignment {
        role: Role::Worker,
        project_id: None,
        project_name: None,
        instructions: "test".into(),
        revision: 1,
    };
    h.log.assign("s", assignment.clone()).unwrap();
    h.send("a");
    assignment.revision = 2;
    h.log.assign("s", assignment).unwrap();
    assert_eq!(h.s().revision(&key()), Some(1));
    assert!(!h.hook("[ono [\"m\",\"b\"]]\nlate"));
    assert_eq!(h.s().receipt(&key()), Some(Receipt::Typed));
    assert!(h.take());
    h.tick(10000);
    assert_eq!(h.tab.enters, 0);
    assert_eq!(h.send("b"), busy(BusyState::Submitted));
    h.log.confirm(key(), &h.time).unwrap();
    assert_eq!(h.s().pasted_assignment().unwrap().revision, 1);
    h.report(Status::Working);
    let turn = h.s().turn().unwrap().to_owned();
    let mut h = h.reopen();
    assert_eq!(h.send("a"), DeliveryResult::Delivered);
    assert_eq!(h.send("b"), busy(BusyState::Closing));
    assert_eq!(h.tab.pastes.len(), 1);
    assert!(
        h.log
            .replay("host".into())
            .contains(&HostReport::TurnLinked { key: key(), turn })
    );
    h.read();
    h.report(Status::Done);
    assert!(h.s().pasted_assignment().is_none());
    assert!(
        !std::fs::read_to_string(
            std::fs::read_dir(&h.dir.0)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path()
        )
        .unwrap()
        .contains("private prompt")
    );
    h.time.0 += 604_800_000;
    assert_eq!(h.send("a"), busy(BusyState::Typing));
}
#[test]
fn no_link_after_late_read_another_prompt_or_gap() {
    for case in 0..4 {
        let mut h = ready();
        h.send("a");
        h.tab.timeout = case == 0;
        assert!(h.take());
        match case {
            0 => {
                h.report(Status::Working);
                assert!(matches!(h.s().slot(), Slot::Submitted { after: None, .. }));
                h.tab.timeout = false;
                h.tick(1)
            }
            1 => {
                h.hook("other");
                h.report(Status::Working)
            }
            2 => {
                h = h.reopen();
                h.read();
                h.report(Status::Working)
            }
            _ => {
                h.log.clear(clear("a")).unwrap();
                h.report(Status::Working)
            }
        }
        assert!(h.s().links().next().is_none());
        assert_eq!(h.s().slot(), &Slot::Free);
    }
}
#[test]
fn confirming_read_catches_up_and_links_the_open_turn() {
    let mut h = ready();
    h.send("a");
    h.queue(RecordId::Main, Status::Working);
    assert!(h.take());
    assert_eq!(
        h.s().links().next(),
        Some(HostReport::TurnLinked {
            key: key(),
            turn: h.s().turn().unwrap().into()
        })
    );
    assert_eq!(h.s().slot(), &Slot::Free);
}
#[test]
fn after_gap_only_non_idle_proves_the_submitted_turn() {
    for status in [
        Status::Idle,
        Status::Working,
        Status::Blocked { kind: "ask".into() },
        Status::Done,
        Status::Error,
    ] {
        let mut h = ready();
        h.send("a");
        h.take();
        let mut h = h.reopen();
        h.queue(RecordId::Main, status.clone());
        h.read();
        assert_eq!(h.s().slot() == &Slot::Free, status != Status::Idle);
        assert!(h.s().links().next().is_none());
    }
}
#[test]
fn stop_checks_the_exact_turn_catches_up_and_withdraws_failed_checks() {
    let (mut h, t) = working();
    assert_eq!(h.stop("other"), StopResult::AlreadyOver);
    h.tab.timeout = true;
    assert_eq!(h.stop(&t), StopResult::Unavailable);
    h.tab.timeout = false;
    h.queue(
        RecordId::Named("q".into()),
        Status::Blocked { kind: "ask".into() },
    );
    assert_eq!(h.stop(&t), StopResult::Blocked);
    h.queue(RecordId::Named("q".into()), Status::Done);
    h.queue(RecordId::Main, Status::Done);
    h.queue(RecordId::Main, Status::Working);
    assert_eq!(h.stop(&t), StopResult::AlreadyOver);
    assert_eq!(h.tab.escapes, 0);
    let next = h.s().turn().unwrap().to_owned();
    assert_eq!(h.stop(&next), StopResult::Sent);
    assert_eq!(h.tab.escapes, 1);
}
#[test]
fn only_confirmed_recent_stop_wipes_once() {
    for case in 0..7 {
        let (mut h, t) = working();
        h.tab.lost = case == 1;
        let expected = if case == 1 {
            StopResult::Uncertain
        } else {
            StopResult::Sent
        };
        assert_eq!(h.stop(&t), expected);
        assert_eq!(h.stop(&t), expected);
        assert_eq!(h.tab.escapes, 1);
        if case == 2 {
            h = h.reopen();
            h.read();
            assert_eq!(h.stop(&t), expected)
        }
        h.report(Status::Idle);
        match case {
            3 => h.queue(RecordId::Main, Status::Working),
            4 => h.tab.lost = true,
            5 => h.queue(
                RecordId::Named("q".into()),
                Status::Blocked { kind: "ask".into() },
            ),
            6 => {
                h.log.gap("s").unwrap();
                h.read()
            }
            _ => {}
        }
        // The text comes back only some time after `idle`.
        h.tick(1);
        h.tick(1999);
        assert_eq!(h.tab.wipes, 0);
        assert!(h.s().hold().is_some());
        h.tick(1);
        h.tick(1);
        h.tick(2000);
        assert_eq!(h.tab.wipes, u32::from(case == 0 || case == 4));
        assert_eq!(h.s().hold().is_none(), case == 0);
    }
}
/// The permission to press Ctrl+C does not outlive `onod`, but the hold does.
#[test]
fn a_restart_before_the_text_is_back_keeps_the_hold_and_empties_nothing() {
    let (mut h, t) = working();
    assert_eq!(h.stop(&t), StopResult::Sent);
    h.report(Status::Idle);
    h.tick(1);
    h.tick(1000);
    let hold = h.s().hold().map(str::to_owned);
    assert!(hold.is_some());
    let mut h = h.reopen();
    h.read();
    for _ in 0..5 {
        h.tick(1000);
    }
    assert_eq!(h.tab.wipes, 0);
    assert_eq!(h.s().hold().map(str::to_owned), hold);
    assert!(!h.s().gate_open());
}
#[test]
fn previous_hold_prevents_wipe() {
    let (mut h, _) = working();
    h.report(Status::Idle);
    h.report(Status::Working);
    let t = h.s().turn().unwrap().to_owned();
    h.stop(&t);
    h.report(Status::Idle);
    h.tick(1);
    h.tick(2000);
    assert_eq!(h.tab.wipes, 0);
    assert!(h.s().hold().is_some());
}
#[test]
fn die_during_escape() {
    let Some(path) = std::env::var_os("ONOD_STOP_TEST") else {
        return;
    };
    let mut log = Log::open(path).unwrap();
    log.register("s", Harness::Claude, "boot").unwrap();
    let report = Report {
        status: Status::Working,
        updated_at: 1,
    };
    log.change(
        "s",
        Change::Reported {
            record: RecordId::Main,
            report: report.clone(),
            reporter: None,
        },
    )
    .unwrap();
    let mut rex = Rex {
        die: true,
        ..Default::default()
    };
    rex.records.insert(RecordId::Main, report);
    let t = log.session("s").unwrap().turn().unwrap().to_owned();
    log.stop(&stop(&t), &mut rex, &Time(0)).unwrap();
}
#[test]
fn reservation_recovers_as_uncertain() {
    let dir = Directory::create();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "die_during_escape"])
        .env("ONOD_STOP_TEST", &dir.0)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(17));
    let mut log = Log::open(&dir.0).unwrap();
    let mut tab = Rex {
        records: log.session("s").unwrap().records().clone(),
        ..Default::default()
    };
    log.reconcile("s", "boot", &mut tab, &Time(1)).unwrap();
    let t = log.session("s").unwrap().turn().unwrap().to_owned();
    assert_eq!(
        log.stop(&stop(&t), &mut tab, &Time(1)).unwrap(),
        StopResult::Uncertain
    );
    assert_eq!(tab.escapes, 0);
}

#[test]
fn same_attempt_in_another_message_or_session_has_no_receipt() {
    let mut h = ready();
    h.send("a");
    h.take();
    h.report(Status::Working);
    h.report(Status::Done);
    let mut other = mail("a");
    other.message = "other".into();
    assert_eq!(
        h.log.deliver(&other, &mut h.tab, &h.time).unwrap(),
        busy(BusyState::Typing)
    );
    h.log.register("second", Harness::Claude, "boot").unwrap();
    h.log
        .change(
            "second",
            Change::Reported {
                record: RecordId::Main,
                report: h.tab.records[&RecordId::Main].clone(),
                reporter: None,
            },
        )
        .unwrap();
    let mut second = mail("a");
    second.session = "second".into();
    assert_eq!(
        h.log.deliver(&second, &mut h.tab, &h.time).unwrap(),
        busy(BusyState::Typing)
    );
    assert_eq!(h.tab.pastes.len(), 3);
}
#[test]
fn a_gap_during_paste_check_never_claims_a_paste() {
    let mut h = ready();
    h.tab.missing = true;
    assert_eq!(h.send("a"), busy(BusyState::Closing));
    assert_eq!(h.s().receipt(&key()), None);
    assert!(h.log.unresolved().next().is_none());
    assert!(h.tab.pastes.is_empty());
}
#[test]
fn clear_both_matches_each_target_independently() {
    let mut h = ready();
    h.send("a");
    h.hook("person");
    h.log.settle(settle()).unwrap();
    h.report(Status::Working);
    h.report(Status::Idle);
    let hold = h.s().hold().unwrap().to_owned();
    let both = |a: &str, h: &str| {
        Clear::Both(AttemptAndHold {
            session: "s".into(),
            attempt: a.into(),
            hold: h.into(),
        })
    };
    h.log.clear(both("a", "old")).unwrap();
    assert_eq!(h.s().slot(), &Slot::Free);
    assert_eq!(h.s().hold(), Some(hold.as_str()));
    h.log.clear(both("other", &hold)).unwrap();
    assert!(h.s().gate_open());
}

#[test]
fn stale_read_with_missing_record_cannot_send_input() {
    let mut h = ready();
    h.queue(RecordId::Named("q".into()), Status::Done);
    h.flush();
    h.tab.records.remove(&RecordId::Named("q".into()));
    assert_eq!(h.send("a"), busy(BusyState::RexUnavailable));
    assert!(h.tab.pastes.is_empty());
    h.tab.pending.push_back(Change::Removed {
        record: RecordId::Named("q".into()),
        why: Removal::Cleared,
    });
    h.tick(1);
    assert!(h.s().gate_open());
}

fn hook(h: &mut Host, moment: Moment) {
    h.log.hook("s", moment, None, &mut h.tab, &h.time).unwrap();
}

fn rests(h: &Host, turn: &str) -> usize {
    h.s()
        .events()
        .iter()
        .filter(|e| matches!(&e.event, Lifecycle::Resting { turn: t } if t == turn))
        .count()
}

#[test]
fn resting_is_disarmed_by_a_stop_without_background_work() {
    let (mut h, turn) = working();
    hook(&mut h, Moment::Stopped { background: true });
    hook(&mut h, Moment::Stopped { background: false });
    h.tick(600_000);
    assert_eq!(rests(&h, &turn), 0);
}

#[test]
fn resting_is_disarmed_by_an_agy_model_call() {
    let mut h = Host::new(Harness::Agy);
    h.report(Status::Idle);
    h.report(Status::Working);
    let turn = h.s().turn().unwrap().to_owned();
    hook(&mut h, Moment::Stopped { background: true });
    hook(&mut h, Moment::Other);
    h.tick(600_000);
    assert_eq!(rests(&h, &turn), 0);
}

#[test]
fn resting_is_reported_only_once_per_turn_across_restart() {
    let (mut h, turn) = working();
    hook(&mut h, Moment::Stopped { background: true });
    h.tick(600_000);
    assert_eq!(rests(&h, &turn), 1);
    let mut h = h.reopen();
    h.read();
    assert_eq!(h.s().turn(), Some(turn.as_str()));
    hook(&mut h, Moment::Stopped { background: true });
    h.tick(600_000);
    assert_eq!(rests(&h, &turn), 1);
}

#[test]
fn resting_needs_ten_minutes_of_silence_in_one_process_and_keeps_the_turn_open() {
    let (mut h, turn) = working();
    let stop = Moment::Stopped { background: true };
    hook(&mut h, stop.clone());
    h.tick(599_999);
    hook(&mut h, Moment::AgentPrompt);
    h.tick(600_000);
    hook(&mut h, stop.clone());
    let mut h = h.reopen();
    h.read();
    h.tick(600_000);
    assert_eq!(rests(&h, &turn), 0);
    hook(&mut h, stop.clone());
    h.tick(600_000);
    assert_eq!(rests(&h, &turn), 1);
    hook(&mut h, stop);
    h.tick(600_000);
    assert_eq!(rests(&h, &turn), 1);
    assert_eq!(h.s().turn(), Some(turn.as_str()));
    assert!(!h.s().gate_open());
}

/// The one abandon that the log has to tell of, with its Enters.
fn abandoned(h: &mut Host) -> (u8, Abandoned) {
    let notes = h.log.drain_notes();
    let [
        Note::Abandoned {
            key: k,
            enters,
            why,
        },
    ] = &notes[..]
    else {
        panic!("not one abandon: {notes:?}");
    };
    assert_eq!(k, &key());
    assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
    (*enters, *why)
}
fn ignored(attempt: &str, enters: Option<u8>, why: Ignored) -> Note {
    Note::Ignored {
        session: "s".into(),
        attempt: Some(attempt.into()),
        enters,
        why,
    }
}
/// Pasted, with this many Enters.
fn typed(enters: u32) -> Host {
    let mut h = ready();
    h.send("a");
    for ms in [200, 5000].into_iter().take(enters as usize) {
        h.tick(ms);
    }
    assert_eq!(h.tab.enters, enters);
    assert_eq!(h.log.drain_notes(), []);
    h
}
#[test]
fn a_failed_check_before_enter_is_noted_with_what_failed() {
    let unread = |why| Abandoned::Unchecked { why, ms: 0 };
    let mut h = typed(0);
    h.tab.timeout = true;
    h.tick(200);
    assert_eq!(abandoned(&mut h), (0, unread(Unread::NoAnswer)));

    let mut h = typed(1);
    h.queue(RecordId::Main, Status::Idle);
    h.tab.pending.clear();
    h.tick(5000);
    assert_eq!(abandoned(&mut h), (1, unread(Unread::Behind)));

    let mut h = typed(0);
    h.report(Status::Working);
    h.tick(200);
    assert_eq!(abandoned(&mut h), (0, Abandoned::Busy(BusyState::Working)));

    let mut h = typed(0);
    h.queue(RecordId::Main, Status::Working);
    h.queue(RecordId::Main, Status::Idle);
    h.tick(200);
    assert_eq!(abandoned(&mut h), (0, Abandoned::Held));

    let mut h = typed(2);
    h.tick(5000);
    assert_eq!(abandoned(&mut h), (2, Abandoned::Unanswered));
    h.tick(5000);
    assert_eq!(h.log.drain_notes(), []);
}
#[test]
fn another_prompt_and_a_lost_tab_are_noted_as_reasons() {
    let mut h = typed(1);
    h.hook("person");
    assert_eq!(abandoned(&mut h), (1, Abandoned::AnotherPrompt));

    let mut h = typed(1);
    let draft = format!("half a wor{}d", h.tab.pastes[0]);
    h.hook(&draft);
    assert_eq!(abandoned(&mut h), (1, Abandoned::MarkerNotFirst));

    let mut h = typed(1);
    h.tab.home = 1;
    h.tick(5000);
    assert_eq!(abandoned(&mut h), (1, Abandoned::OutOfSight));

    let mut h = typed(1);
    h.log.gap("s").unwrap();
    assert_eq!(abandoned(&mut h), (1, Abandoned::LostRex));

    let mut h = typed(1).reopen();
    assert_eq!(abandoned(&mut h), (1, Abandoned::Restarted));
}
#[test]
fn an_attempt_that_was_never_pasted_is_not_noted() {
    let mut h = ready();
    h.tab.home = 1;
    h.send("a");
    assert!(h.tab.pastes.is_empty());
    assert_eq!(h.s().receipt(&key()), None);
    assert_eq!(h.log.drain_notes(), []);
}
#[test]
fn a_confirmation_that_comes_too_late_is_noted() {
    let mut h = typed(0);
    h.tab.timeout = true;
    h.tick(200);
    h.log.drain_notes();
    assert!(!h.take());
    assert_eq!(h.log.drain_notes(), [ignored("a", Some(0), Ignored::Late)]);
    assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));

    let mut h = h.reopen();
    assert!(!h.take());
    assert_eq!(h.log.drain_notes(), [ignored("a", None, Ignored::Late)]);
}
#[test]
fn both_markers_of_a_prompt_with_two_pastes_are_noted() {
    let mut h = typed(0);
    h.tab.timeout = true;
    h.tick(200);
    h.tab.timeout = false;
    h.log.settle(settle()).unwrap();
    h.log.clear(clear("a")).unwrap();
    h.send("b");
    h.tick(200);
    h.log.drain_notes();
    let both = h.tab.pastes.concat();
    assert!(!h.hook(&both));
    let expected = [
        ignored("a", Some(0), Ignored::Late),
        ignored("b", Some(1), Ignored::NotFirst),
    ];
    assert_eq!(h.log.drain_notes(), expected);
    assert!(matches!(h.s().slot(), Slot::Typing { .. }));
}
fn marked(attempt: &str) -> String {
    let ids = serde_json::to_string(&("m", attempt)).unwrap();
    format!("[ono {ids}]\nprivate prompt")
}
#[test]
fn only_markers_that_change_nothing_are_noted() {
    let mut h = typed(1);
    assert!(h.take());
    assert_eq!(h.log.drain_notes(), []);
    h.take();
    assert_eq!(
        h.log.drain_notes(),
        [ignored("a", Some(1), Ignored::Repeated)]
    );
    h.hook(&marked("z"));
    assert_eq!(h.log.drain_notes(), [ignored("z", None, Ignored::Unknown)]);
    h.hook("[ono private");
    let notes = h.log.drain_notes();
    assert!(
        matches!(
            &notes[..],
            [Note::Ignored {
                attempt: None,
                why: Ignored::Unreadable,
                ..
            }]
        ),
        "{notes:?}"
    );
    h.hook(&format!("what is this? {}", marked("z")));
    assert_eq!(h.log.drain_notes(), []);
}
#[test]
fn a_note_is_one_line_with_the_attempt_the_enters_and_the_reason() {
    let mut h = typed(1);
    h.tab.timeout = true;
    h.tick(5000);
    h.take();
    h.hook(&marked("\x1b\nz"));
    let lines: Vec<_> = h.log.drain_notes().iter().map(Note::to_string).collect();
    assert_eq!(
        lines,
        [
            "session s: abandoned attempt a (Enters: 1): the check before Enter failed after 0 ms: Rex did not answer",
            "session s: ignored the marker of attempt a (Enters: 1): the attempt was abandoned before",
            "session s: ignored the marker of attempt z (Enters: unknown): this session has no such attempt",
        ]
    );
}

/// Through the engine, without a Rex: a restart, and then the hook that came too late.
#[test]
fn onod_log_tells_of_an_abandoned_attempt_and_of_its_late_hook() {
    let agent = ProcessIdentity::of(std::process::id()).unwrap();
    let mut h = Host::with_agent(Harness::Claude, Some(agent));
    h.tab.reporter = Some(agent.pid);
    h.report(Status::Idle);
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    h.tick(200);
    let state = Directory::create();
    let sessions = state.0.join("sessions");
    std::fs::create_dir(&sessions).unwrap();
    for file in std::fs::read_dir(&h.dir.0).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), sessions.join(file.file_name())).unwrap();
    }
    let mut engine = Engine::open(Settings {
        state: state.0.clone(),
        rex: state.0.join("no-rex"),
        placeholder: vec!["onod".into()],
        approvals: Approvals::at(state.0.join("approval.json"), u32::MAX),
    })
    .unwrap();
    let hook = serde_json::json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": "conversation",
        "transcript_path": null,
        "prompt": h.tab.pastes[0],
    });
    let hook = serde_json::to_vec(&hook).unwrap();
    engine
        .hook(Some(agent), Harness::Claude, "UserPromptSubmit", &hook)
        .unwrap();
    let log = std::fs::read_to_string(state.0.join("onod.log")).unwrap();
    for line in [
        " session s: abandoned attempt a (Enters: 1): onod restarted\n",
        " session s: ignored the marker of attempt a (Enters: 1): the attempt was abandoned before\n",
    ] {
        assert_eq!(log.matches(line).count(), 1, "{line}{log}");
    }
    assert!(!log.contains("private prompt"), "{log}");
}
