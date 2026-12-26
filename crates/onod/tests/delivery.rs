mod common;
use common::*;
use ono_harnesses::{Moment, event::*};
use ono_rex::*;
use onod::config::{Config, HarnessConfig};
use onod::decision::{Decisions, Restarts};
use onod::delivery::Place;
use onod::delivery::{Abandoned, Ignored, Note, Receipt, Refused, Slot, Unread, Unrest};
use onod::engine::{Engine, Settings};
use onod::log::Log;
use onod::names::Names;
use onod::process::ProcessIdentity;
use onod::restarted::{Closing, close_at_rest};
use onod::worker::link::Approvals;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

fn ready() -> Host {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    h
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
        matches!(&h.log.replay("host".into())[..],[HostReport::TabHolds{holds,..}, ..] if holds.len()==1)
    );
    h.read();
    h.report(Status::Working);
    h.report(Status::Idle);
    h.clear(Clear::Hold(HoldKey {
        session: "s".into(),
        hold: hold.clone(),
    }));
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
        matches!(&h.log.replay("host".into())[..],[HostReport::TabHolds{holds,..}, ..] if holds.is_empty())
    );
}
#[test]
fn one_more_enter_only_and_a_retry_never_types_again() {
    let mut h = ready();
    h.tab.swallows = true;
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    assert_eq!(h.tab.pastes, [typed_text("a")]);
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    assert_eq!(h.send("b"), busy(BusyState::Typing));
    h.tick(4999);
    assert_eq!(h.tab.enters, 0);
    h.tick(1);
    assert_eq!(h.tab.enters, 1);
    h.tick(4999);
    assert!(h.log.unresolved().next().is_none());
    h.tick(1);
    assert_eq!(h.tab.enters, 1);
    assert_eq!(h.log.unresolved().collect::<Vec<_>>(), [&key()]);
    assert_eq!(h.send("a"), busy(BusyState::Unconfirmed));
    assert_eq!(h.send("b"), busy(BusyState::Dirty));
    assert_eq!(h.tab.pastes.len(), 1);
}
#[test]
fn a_clear_works_only_after_the_message_is_settled() {
    let mut h = given_up();
    assert!(matches!(
        h.clear(clear("a")),
        Some(HostReport::Cleared {
            gate_open: false,
            ..
        })
    ));
    assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
    let mut wrong = release();
    wrong.message = "another".into();
    h.settle(wrong);
    assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
    for _ in 0..2 {
        assert!(matches!(
            h.settle(release()),
            Some(HostReport::Settled {
                gate_open: false,
                ..
            })
        ));
    }
    h.clear(clear("b"));
    assert_eq!(h.send("b"), busy(BusyState::Dirty));
    h.seconds(5);
    assert_eq!((h.tab.enters, h.tab.deletions), (0, 0));
    h.clear(clear("a"));
    h.seconds(3);
    assert!(h.s().gate_open());
    assert_eq!(h.send("a"), busy(BusyState::Unconfirmed));
    assert_eq!(h.tab.pastes.len(), 1);
}
#[test]
fn no_answer_a_persons_prompt_and_a_restart_all_abandon() {
    type Failure = fn(Host) -> Host;
    let failures: [(&str, Failure); 3] = [
        ("no answer", |mut h| {
            h.tab.timeout = true;
            h.seconds(20);
            h
        }),
        ("a person's prompt", |mut h| {
            h.hook("person");
            h
        }),
        ("a restart", |h| {
            let mut h = h.reopen();
            h.read();
            h
        }),
    ];
    for (what, fail) in failures {
        let mut h = fail(typed(1));
        h.tick(5000);
        assert_eq!(h.tab.enters, 0, "{what}");
        assert_eq!(h.send("a"), busy(BusyState::Unconfirmed), "{what}");
        assert!(h.log.acknowledge_unresolved(&key()).unwrap());
        let h = h.reopen();
        assert!(h.log.unresolved().next().is_none(), "{what}");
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
                h.clear(clear("a"));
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
        &Time::default(),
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
            &h.time,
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
    let both = |a: &str, h: &str| {
        Clear::Both(AttemptAndHold {
            session: "s".into(),
            attempt: a.into(),
            hold: h.into(),
            state: None,
        })
    };
    let mut h = given_up();
    h.settle(release());
    h.report(Status::Working);
    h.report(Status::Idle);
    let hold = h.s().hold().unwrap().to_owned();
    assert!(h.clear(both("other", &hold)).is_some());
    assert_eq!(h.s().hold(), None);
    assert_eq!(h.s().slot(), &Slot::Dirty(key()));
    h.report(Status::Working);
    h.report(Status::Idle);
    let hold = h.s().hold().unwrap().to_owned();
    assert_eq!(h.clear(both("a", "old")), None);
    h.seconds(3);
    assert_eq!(h.s().slot(), &Slot::Free);
    assert_eq!(h.s().hold(), Some(hold.as_str()));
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
#[test]
fn a_failed_check_before_enter_is_noted_with_what_failed() {
    let unread = |why| Abandoned::Unchecked { why, ms: 10_000 };
    let mut h = typed(1);
    h.tab.timeout = true;
    h.tick(5000);
    assert_eq!(h.log.drain_notes(), [], "it is tried again");
    h.tick(10_000);
    assert_eq!(abandoned(&mut h), (1, unread(Unread::NoAnswer)));

    let mut h = typed(1);
    h.queue(RecordId::Main, Status::Idle);
    h.tab.pending.clear();
    h.tick(5000);
    h.tick(10_000);
    assert_eq!(abandoned(&mut h), (1, unread(Unread::Behind)));

    let mut h = typed(1);
    h.queue(RecordId::Main, Status::Working);
    h.queue(RecordId::Main, Status::Idle);
    h.tick(5000);
    assert_eq!(abandoned(&mut h), (1, Abandoned::Held));

    let mut h = typed(2);
    h.tick(5000);
    assert_eq!(abandoned(&mut h), (2, Abandoned::Unanswered));

    let mut h = typed(1);
    h.tab.composer.clear();
    h.tick(5000);
    h.tick(4999);
    assert_eq!(h.log.drain_notes(), []);
    h.tick(1);
    assert_eq!(abandoned(&mut h), (1, Abandoned::Gone));
    h.tick(5000);
    assert_eq!(h.log.drain_notes(), []);
}
#[test]
fn another_prompt_and_a_lost_tab_are_noted_as_reasons() {
    let mut h = typed(1);
    h.hook("person");
    assert_eq!(abandoned(&mut h), (1, Abandoned::AnotherPrompt));

    let mut h = typed(1);
    h.tab.home = 1;
    h.tick(5000);
    h.tick(10_000);
    assert_eq!(abandoned(&mut h), (1, Abandoned::OutOfSight));

    let mut h = typed(1);
    h.log.gap("s").unwrap();
    assert_eq!(abandoned(&mut h), (1, Abandoned::LostRex));

    let mut h = typed(1).reopen();
    assert_eq!(abandoned(&mut h), (1, Abandoned::Restarted));
}
#[test]
fn an_attempt_that_was_never_pasted_is_noted_as_refused() {
    let mut h = ready();
    h.tab.home = 1;
    h.send("a");
    assert!(h.tab.pastes.is_empty());
    assert_eq!(h.s().receipt(&key()), None);
    let why = Refused::Unread(Unread::Moved);
    assert_eq!(h.log.drain_notes(), [Note::Refused { key: key(), why }]);
}
#[test]
fn a_late_prompt_is_noted_and_counts() {
    let mut h = given_up();
    assert!(h.take());
    assert_eq!(h.log.drain_notes(), [Note::Late { key: key() }]);
    let h = &mut given_up().reopen();
    h.log.drain_notes();
    assert!(h.take());
    assert_eq!(h.log.drain_notes(), [Note::Late { key: key() }]);
}
/// The tag of `typed_text(attempt)`.
fn tag(attempt: &str) -> String {
    let text = typed_text(attempt);
    let opening = text.lines().next().unwrap();
    opening["[ono ".len()..].trim_end_matches(']').into()
}
#[test]
fn a_text_that_an_older_onod_typed_counts_before_and_after_a_restart() {
    let mut h = typed(1);
    assert!(h.hook(&old_text("a")));
    assert_eq!(h.s().receipt(&key()), Some(Receipt::Taken));
    assert_eq!(h.log.drain_notes(), []);

    let mut h = typed(1).reopen();
    assert_eq!(abandoned(&mut h), (1, Abandoned::Restarted));
    let old = old_text("a");
    let opening = old.lines().next().unwrap();
    assert!(!h.hook(&format!("{opening} what is this?")));
    assert_eq!(h.s().receipt(&key()), Some(Receipt::Abandoned));
    assert_eq!(
        h.log.drain_notes(),
        [ignored("a", Some(1), Ignored::Quoted)]
    );
    assert!(h.hook(&format!("x{old}")));
    assert_eq!(h.s().receipt(&key()), Some(Receipt::Taken));
    assert_eq!(h.log.drain_notes(), [Note::Late { key: key() }]);
    h.hook(&old);
    assert_eq!(
        h.log.drain_notes(),
        [ignored("a", Some(1), Ignored::Repeated)]
    );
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
    h.hook(&old_text("z"));
    assert_eq!(h.log.drain_notes(), [ignored("z", None, Ignored::Unknown)]);
    h.hook(&typed_text("z"));
    let tagged = format!("tagged {}", tag("z"));
    assert_eq!(
        h.log.drain_notes(),
        [ignored(&tagged, None, Ignored::Unknown)]
    );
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
    for text in [old_text("z"), typed_text("z")] {
        h.hook(&format!("what is this? {text}"));
        assert_eq!(h.log.drain_notes(), []);
    }
}
#[test]
fn a_note_is_one_line_with_the_attempt_the_enters_and_the_reason() {
    let mut h = typed(1);
    h.tab.timeout = true;
    h.tick(5000);
    h.tick(10_000);
    h.take();
    h.hook(&old_text("\x1b\nz"));
    let lines: Vec<_> = h.log.drain_notes().iter().map(Note::to_string).collect();
    assert_eq!(
        lines,
        [
            "session s: abandoned attempt a (Enters: 1): the check before Enter failed after 10000 ms: Rex did not answer",
            "session s: abandoned attempt a was taken after all",
            "session s: ignored the marker of attempt z (Enters: unknown): this session has no such attempt",
        ]
    );
}

#[test]
fn a_refusal_is_noted_with_its_reason_and_without_the_prompt() {
    fn told(prepare: impl FnOnce(&mut Host)) -> Vec<String> {
        let mut h = ready();
        prepare(&mut h);
        h.log.drain_notes();
        h.send("a");
        let notes = h.log.drain_notes();
        assert_eq!(notes.is_empty(), !h.tab.pastes.is_empty());
        notes.iter().map(Note::to_string).collect()
    }
    let refused = |why: &str| vec![format!("session s: refused attempt a: {why}")];
    assert_eq!(
        told(|h| h.tab.timeout = true),
        refused("Rex did not answer")
    );
    assert_eq!(
        told(|h| h.tab.blind = true),
        refused("Rex did not show the composer")
    );
    assert_eq!(
        told(|h| h.report(Status::Working)),
        refused(&Unrest::Busy(BusyState::Working).to_string())
    );
    assert_eq!(
        told(|h| h.tab.composer = "a draft".into()),
        refused(&Unrest::Busy(BusyState::Composer).to_string())
    );
    assert_eq!(
        told(|h| h.log.hold_for_restart("s", true).unwrap()),
        refused("the tab is about to be restarted")
    );
    assert_eq!(told(|_| ()), Vec::<String>::new());
}

/// Through the engine, without a Rex: a restart, and then the hook that came too late.
#[test]
fn onod_log_tells_of_an_abandoned_attempt_and_of_its_late_hook() {
    let agent = ProcessIdentity::of(std::process::id()).unwrap();
    let mut h = Host::with_agent(Harness::Claude, Some(agent));
    h.tab.reporter = Some(agent.pid);
    h.report(Status::Idle);
    assert_eq!(h.send("a"), busy(BusyState::Typing));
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
        decisions: Decisions::at(state.0.join("settle.json"), u32::MAX),
        restarts: Restarts::at(state.0.join("restart.json"), u32::MAX),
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
        " session s: abandoned attempt a was taken after all\n",
    ] {
        assert_eq!(log.matches(line).count(), 1, "{line}{log}");
    }
    assert!(!log.contains("private prompt"), "{log}");
}

fn unrest(h: &mut Host) -> Option<Unrest> {
    h.log.unrest("s", &mut h.tab, &h.time).unwrap()
}

#[test]
fn a_hold_for_a_restart_keeps_mail_back_and_says_ready_when_it_is_lifted() {
    let mut h = ready();
    let readies = |h: &Host| {
        let ready = |e: &&Event| matches!(e.event, Lifecycle::Ready);
        h.s().events().iter().filter(ready).count()
    };
    let before = readies(&h);
    h.log.hold_for_restart("s", true).unwrap();
    assert_eq!(h.send("a"), busy(BusyState::Closing));
    assert!(h.tab.pastes.is_empty());
    h.log.hold_for_restart("s", false).unwrap();
    assert_eq!(readies(&h), before + 1);
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    assert_eq!(h.tab.pastes.len(), 1);
}

#[test]
fn a_tab_is_at_rest_only_without_a_draft_a_fresh_prompt_or_anything_that_runs() {
    let mut h = ready();
    assert_eq!(unrest(&mut h), None);
    h.tab.composer = "half a thought".into();
    assert_eq!(unrest(&mut h), Some(Unrest::Composer));
    h.tab.composer.clear();
    hook(&mut h, Moment::Prompt);
    assert_eq!(unrest(&mut h), Some(Unrest::JustPrompted));
    h.time.0 += 5000;
    assert_eq!(unrest(&mut h), None);
    // As Pi tells of a prompt that starts it.
    h.log
        .hook("s", Moment::Start, Some("go"), &mut h.tab, &h.time)
        .unwrap();
    assert_eq!(unrest(&mut h), Some(Unrest::JustPrompted));
    h.time.0 += 5000;
    assert_eq!(unrest(&mut h), None);
    h.queue(RecordId::Named("shell".into()), Status::Working);
    h.flush();
    assert_eq!(unrest(&mut h), Some(Unrest::Busy(BusyState::Working)));
}

#[test]
fn background_work_that_only_agy_or_codex_tells_of_keeps_a_tab_from_rest() {
    let mut h = Host::new(Harness::Agy);
    h.tab.harness = Some(Harness::Agy);
    h.report(Status::Done);
    hook(&mut h, Moment::Stopped { background: true });
    assert_eq!(unrest(&mut h), Some(Unrest::Background));
    hook(&mut h, Moment::Stopped { background: false });
    assert_eq!(unrest(&mut h), None);

    let mut h = Host::new(Harness::Codex);
    h.tab.harness = Some(Harness::Codex);
    h.report(Status::Done);
    assert_eq!(unrest(&mut h), None);
    h.tab.above = "1 background terminal running · /ps to view".into();
    assert_eq!(unrest(&mut h), Some(Unrest::Background));
}

#[test]
fn a_turn_that_the_agent_starts_itself_is_a_fresh_prompt() {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    assert_eq!(unrest(&mut h), None);
    hook(&mut h, Moment::AgentPrompt);
    assert_eq!(unrest(&mut h), Some(Unrest::JustPrompted));
}

#[test]
fn only_a_later_stop_says_that_agys_background_work_is_over() {
    for moment in [Moment::Prompt, Moment::Start, Moment::AgentPrompt] {
        let mut h = Host::new(Harness::Agy);
        h.tab.harness = Some(Harness::Agy);
        h.report(Status::Done);
        hook(&mut h, Moment::Stopped { background: true });
        hook(&mut h, moment.clone());
        h.time.0 += 5000;
        assert_eq!(unrest(&mut h), Some(Unrest::Background), "{moment:?}");
        hook(&mut h, Moment::Stopped { background: false });
        assert_eq!(unrest(&mut h), None);
    }
}

/// A session at rest, whose shell starts to work while the close looks at it.
struct Late(Host);

impl Closing for Late {
    type Done = ();

    fn look(&mut self) -> io::Result<Option<Unrest>> {
        Ok(unrest(&mut self.0))
    }

    fn hear(&mut self) -> io::Result<()> {
        self.0
            .queue(RecordId::Named("shell".into()), Status::Working);
        self.0.flush();
        Ok(())
    }

    fn known(&mut self) -> io::Result<Option<Unrest>> {
        self.0.log.unrest_known("s", &self.0.time)
    }

    fn close(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn what_comes_in_during_the_last_look_keeps_the_tab_open() {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    assert_eq!(
        close_at_rest(&mut Late(h)).unwrap(),
        Err(Unrest::Busy(BusyState::Working))
    );
}

#[test]
fn codex_with_an_effort_and_no_model_to_go_on_with_is_not_closed() {
    let dir = Directory::create();
    let mut log = Log::open(&dir.0).unwrap();
    let place = Place {
        tab: tab_in(0).0,
        cwd: dir.0.clone(),
        config_dir: Some(dir.0.clone()),
        resumed_from: None,
        by_hand: None,
        effort_only: true,
    };
    log.place("s", Harness::Codex, "boot", place, Names::default())
        .unwrap();
    let transcript = dir.0.join("rollout.jsonl");
    std::fs::write(
        &transcript,
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"c\"}}\n",
    )
    .unwrap();
    let conversation = serde_json::from_value(serde_json::json!({
        "id": "c", "transcript": transcript,
    }))
    .unwrap();
    log.converse("s", conversation, &Moment::Start, false)
        .unwrap();
    let hooks = dir.0.join("hooks.json");
    std::fs::write(&hooks, "ono hook --harness codex --event Stop").unwrap();
    let program = dir.0.join("codex");
    std::fs::write(&program, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let entry = HarnessConfig {
        config_dir: dir.0.clone(),
        hooks,
    };
    let config = Config {
        harnesses: [("codex".to_owned(), entry)].into(),
        path: Some(dir.0.display().to_string()),
        ..Config::default()
    };
    let why = log.session("s").unwrap().reopen_refusal(&config);
    assert!(
        why.as_ref().is_some_and(|w| w.contains("no model")),
        "{why:?}"
    );

    // Codex can start without naming a transcript, and then nothing names a model either.
    let conversation = serde_json::from_value(serde_json::json!({"id": "d"})).unwrap();
    log.converse("s", conversation, &Moment::Clear, false)
        .unwrap();
    let s = log.session("s").unwrap();
    assert_eq!(s.conversation().unwrap().transcript, None);
    let why = s.reopen_refusal(&config);
    assert!(
        why.as_ref().is_some_and(|w| w.contains("no model")),
        "{why:?}"
    );
}

#[test]
fn a_session_that_onod_follows_to_the_background_is_not_resumed() {
    let mut h = ready();
    assert_eq!(h.s().resume_refusal(), None);
    let agent = ProcessIdentity::of(std::process::id()).unwrap();
    h.log.goes_on_in("s", agent).unwrap();
    let why = h.s().resume_refusal();
    assert!(
        why.as_ref().is_some_and(|w| w.contains("background")),
        "{why:?}"
    );
    h.log.goes_on_in_its_tab("s").unwrap();
    assert_eq!(h.s().resume_refusal(), None);
}
