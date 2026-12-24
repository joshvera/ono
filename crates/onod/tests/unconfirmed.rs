//! How a tab and its message recover from an attempt that nobody confirmed, and how a
//! draft of the person's keeps a prompt from being pasted.
mod common;
use common::*;
use ono_harnesses::event::*;
use ono_rex::*;
use onod::delivery::{Abandoned, Note, Receipt, Slot};

const ALL: [Harness; 4] = [Harness::Claude, Harness::Codex, Harness::Agy, Harness::Pi];

fn ready(harness: Harness) -> Host {
    let mut h = Host::new(harness);
    h.report(Status::Idle);
    h
}
/// A whole turn that onod has not started.
fn turn(h: &mut Host, end: Status) {
    h.report(Status::Working);
    h.report(end);
}
fn is_ready(h: &Host) -> bool {
    h.s().gate_open() && h.s().events().back().map(|e| &e.event) == Some(&Lifecycle::Ready)
}
fn pastes(h: &Host) -> usize {
    h.tab.pastes.len()
}
fn read(attempt: &str) -> Settle {
    Settle {
        attempt: attempt.into(),
        ..settle()
    }
}
fn reports(h: &mut Host) -> Vec<HostReport> {
    h.log.drain_reports()
}
fn freed_by(answer: HostReport, h: &mut Host) {
    assert!(reports(h).contains(&answer), "{answer:?}");
    assert_eq!(h.s().slot(), &Slot::Free);
}
fn settled(gate_open: bool) -> HostReport {
    HostReport::Settled {
        key: key(),
        gate_open,
    }
}

// Before the second Enter

#[test]
fn a_late_answer_before_the_second_enter_delays_it_and_none_at_all_prevents_it() {
    let mut h = typed(1);
    h.tab.timeout = true;
    h.tick(5000);
    h.seconds(2);
    assert_eq!(h.tab.enters, 0);
    h.tab.timeout = false;
    h.tick(1000);
    assert_eq!(h.tab.enters, 1);
    assert!(h.take());
    assert_eq!(pastes(&h), 1);

    let h = given_up();
    assert_eq!(h.tab.enters, 0);
    assert_eq!(h.tab.composer, typed_text("a"));
}
#[test]
fn a_text_waits_in_the_composer_until_the_agent_has_ended_its_own_turn() {
    for busy in [Status::Working, Status::Blocked { kind: "ask".into() }] {
        let mut h = typed(1);
        h.report(Status::Working);
        h.report(busy);
        h.seconds(600);
        assert_eq!(h.tab.enters, 0);
        assert!(matches!(h.s().slot(), Slot::Typing { .. }));
        h.report(Status::Done);
        h.tick(1);
        assert_eq!(h.tab.enters, 1);
        assert!(h.take());
        assert_eq!(pastes(&h), 1);
    }
}
#[test]
fn no_second_enter_is_pressed_on_anything_but_the_text_as_it_was_pasted() {
    for changed in [
        typed_text("a").replace("private", "public") + " and more",
        "a new draft, because the first Enter worked".into(),
    ] {
        for harness in ALL {
            let mut h = typed_in(harness, 1);
            h.tab.composer.clone_from(&changed);
            h.tick(5000);
            h.seconds(20);
            assert_eq!(h.tab.enters, 0, "{harness:?}");
            assert_eq!(h.tab.composer, changed);
            assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
        }
    }
}

// The look before the paste

#[test]
fn a_draft_or_a_menu_keeps_the_prompt_out_and_the_tab_free() {
    for harness in ALL {
        for draft in ["a", "two\nlines", "\nbelow", "\n\n", "menu", "no answer"] {
            let mut h = ready(harness);
            match draft {
                "menu" => h.tab.menu = true,
                "no answer" => h.tab.blind = true,
                draft => h.tab.composer = draft.into(),
            }
            let what = format!("{harness:?} {draft:?}");
            assert_eq!(h.send("a"), busy(BusyState::Composer), "{what}");
            assert_eq!(h.send("a"), busy(BusyState::Composer), "{what}");
            assert_eq!(pastes(&h), 0, "{what}");
            assert_eq!(h.s().receipt(&key()), None, "{what}");
            assert_eq!(h.s().slot(), &Slot::Free, "{what}");
            assert!(!h.s().gate_open(), "{what}");
            let refused = HostReport::ComposerRefusal {
                session: "s".into(),
                refused: true,
            };
            assert_eq!(reports(&mut h), [refused], "{what}");
        }
        let mut h = ready(harness);
        assert_eq!(h.send("a"), busy(BusyState::Typing), "{harness:?}");
    }
}
#[test]
fn a_prompt_is_typed_into_a_composer_that_shows_only_the_mode_of_agy() {
    let mut h = ready(Harness::Agy);
    h.tab.hint = true;
    // It is still there after a turn that nobody typed.
    turn(&mut h, Status::Done);
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    assert!(h.take());
    assert_eq!(pastes(&h), 1);
}
#[test]
fn a_prompt_is_typed_into_a_composer_that_shows_only_a_suggestion_of_claude_code() {
    let mut h = ready(Harness::Claude);
    turn(&mut h, Status::Done);
    h.tab.hint = true;
    // Typed, the same words are a draft.
    h.tab.composer = "check CI on PR #139".into();
    assert_eq!(h.send("a"), busy(BusyState::Composer));
    assert_eq!(pastes(&h), 0);

    h.tab.composer.clear();
    h.seconds(2);
    assert!(is_ready(&h));
    assert_eq!(h.send("a"), busy(BusyState::Typing));
    assert!(h.take());
    assert_eq!(pastes(&h), 1);
}
#[test]
fn a_refused_attempt_is_typed_once_after_the_draft_is_gone() {
    for restart in [false, true] {
        let mut h = ready(Harness::Claude);
        h.tab.composer = "a draft".into();
        h.send("a");
        if restart {
            h = h.reopen();
            h.read();
            let sessions = vec!["s".to_owned()];
            let host = "host".to_owned();
            let refusals = HostReport::ComposerRefusals { host, sessions };
            assert_eq!(h.log.refusals("host".into()), refusals);
        }
        h.seconds(100);
        assert!(!h.s().gate_open());
        reports(&mut h);
        h.tab.composer.clear();
        h.seconds(2);
        assert!(is_ready(&h), "restart: {restart}");
        let over = HostReport::ComposerRefusal {
            session: "s".into(),
            refused: false,
        };
        assert_eq!(reports(&mut h), [over]);
        assert_eq!(h.send("a"), busy(BusyState::Typing));
        assert!(h.take());
        assert_eq!(pastes(&h), 1);
    }
}
#[test]
fn a_refused_attempt_is_typed_after_the_turn_of_the_draft() {
    let mut h = ready(Harness::Claude);
    h.tab.composer = "a draft".into();
    h.send("a");
    h.tab.composer.clear();
    h.hook("a draft");
    h.report(Status::Working);
    assert_eq!(h.send("a"), busy(BusyState::Working));
    h.report(Status::Done);
    assert!(is_ready(&h));
    assert_eq!(h.send("a"), busy(BusyState::Typing));
}

// Late prompt hooks

#[test]
fn a_late_prompt_counts_when_the_tab_is_unconfirmed_dirty_or_restarted() {
    for case in 0..4 {
        let mut h = given_up();
        if case % 2 == 1 {
            h.settle(release());
        }
        if case >= 2 {
            h = h.reopen();
            h.read();
        }
        assert!(h.take(), "case {case}");
        assert_eq!(h.s().receipt(&key()), Some(Receipt::Taken));
        assert!(matches!(h.s().slot(), Slot::Submitted { .. }));
        assert_eq!(h.log.taken_late().collect::<Vec<_>>(), [&key()]);
        h.log.confirm(key(), &h.time).unwrap();
        assert_eq!(h.log.taken_late().count(), 0);
        h.report(Status::Working);
        h.report(Status::Done);
        assert!(is_ready(&h));
        assert_eq!(h.send("a"), DeliveryResult::Delivered);
        assert_eq!(pastes(&h), 1);
    }
}
#[test]
fn an_agent_that_has_the_message_does_not_get_it_again() {
    // Before the next attempt is typed.
    let mut h = given_up();
    let first = h.tab.pastes[0].clone();
    h.settle(release());
    h.clear(clear("a"));
    h.seconds(3);
    assert!(h.hook(&first) || h.s().receipt(&key()) == Some(Receipt::Taken));
    assert_eq!(h.deliver(&again("b", None)), DeliveryResult::Delivered);
    assert_eq!(pastes(&h), 1);

    // Between its two Enters.
    let mut h = given_up();
    let first = h.tab.pastes[0].clone();
    h.settle(release());
    h.clear(clear("a"));
    h.seconds(3);
    h.log.drain_notes();
    assert_eq!(h.deliver(&again("b", None)), busy(BusyState::Typing));
    assert!(!h.hook(&first));
    h.tick(5000);
    assert_eq!(h.tab.enters, 0);
    assert_eq!(h.s().receipt(&key()), Some(Receipt::Taken));
    let earlier = Note::Abandoned {
        key: Unresolved {
            attempt: "b".into(),
            ..key()
        },
        enters: 1,
        why: Abandoned::EarlierTaken,
    };
    let notes = h.log.drain_notes();
    assert!(notes.contains(&earlier), "{notes:?}");
}
#[test]
fn a_replayed_attempt_is_not_typed_after_the_receipt_of_the_first_is_gone() {
    let mut h = given_up();
    assert!(h.take());
    h.log.confirm(key(), &h.time).unwrap();
    turn(&mut h, Status::Done);
    assert_eq!(h.deliver(&again("b", Some(0))), DeliveryResult::Delivered);
    h.time.0 += 604_800_000 - 1;
    assert_eq!(h.deliver(&again("b", Some(0))), DeliveryResult::Delivered);
    assert_eq!(pastes(&h), 1);
}
#[test]
fn every_text_in_a_prompt_counts_but_a_quoted_marker_does_not() {
    let mut h = given_up();
    let first = h.tab.pastes[0].clone();
    h.settle(release());
    h.clear(clear("a"));
    h.seconds(3);
    assert_eq!(h.send("b"), busy(BusyState::Typing));
    let both = format!("x{first} and {}y", h.tab.pastes[1]);
    assert!(h.hook(&both));
    for attempt in ["a", "b"] {
        assert_eq!(h.s().receipt(&key_of(attempt)), Some(Receipt::Taken));
    }

    let mut h = given_up();
    let opening = typed_text("a").lines().next().unwrap().to_owned();
    assert!(!h.hook(&format!("{opening} what is this?")));
    assert_eq!(h.s().receipt(&key()), Some(Receipt::Abandoned));
}

// Clearing a dirty tab

#[test]
fn a_clear_deletes_the_text_and_the_next_prompt_arrives_alone() {
    for harness in ALL {
        let mut h = given_up_in(harness);
        h.settle(release());
        reports(&mut h);
        h.tab.stubborn = 1;
        assert_eq!(h.clear(clear("a")), None);
        assert_eq!(h.clear(clear("a")), None, "repeated");
        for _ in 0..40 {
            h.tick(120);
        }
        assert_eq!(h.tab.deletions, 2, "{harness:?}");
        let cleared = HostReport::Cleared {
            key: clear("a"),
            gate_open: true,
        };
        let told = reports(&mut h);
        assert_eq!(told.iter().filter(|r| **r == cleared).count(), 1);
        assert!(is_ready(&h));
        h.tab.swallows = true;
        assert_eq!(h.send("b"), busy(BusyState::Typing));
        assert_eq!(h.tab.composer, typed_text("b"));
        assert_eq!(h.tab.enters, 0);
    }
}
#[test]
fn a_clear_that_cannot_empty_the_composer_fails_and_can_be_asked_for_again() {
    let mut h = given_up();
    h.settle(release());
    let failed = HostReport::ClearFailed { key: clear("a") };
    h.tab.stubborn = 1000;
    h.clear(clear("a"));
    h.seconds(60);
    assert_eq!(h.tab.deletions, 12);
    assert!(reports(&mut h).contains(&failed));
    assert_eq!(h.s().slot(), &Slot::Dirty(key()));

    // Nothing is deleted while the agent works or nobody can look.
    h.report(Status::Working);
    h.clear(clear("a"));
    h.tick(1);
    assert!(reports(&mut h).contains(&failed));
    h.report(Status::Error);
    h.log.gap("s").unwrap();
    assert_eq!(h.clear(clear("a")), Some(failed));
    assert_eq!(h.tab.deletions, 12);
    h.read();
    h.tab.stubborn = 0;
    h.clear(clear("a"));
    h.seconds(3);
    assert_eq!(h.s().slot(), &Slot::Free);
}
#[test]
fn a_clear_for_another_state_of_the_attempt_changes_nothing() {
    let clear_as = |state| {
        Clear::Attempt(AttemptClear {
            session: "s".into(),
            attempt: "a".into(),
            state: Some(state),
        })
    };
    let mut h = given_up();
    h.settle(release());
    assert!(h.clear(clear_as(AttemptState::Submitted)).is_some());
    h.seconds(5);
    assert_eq!(h.s().slot(), &Slot::Dirty(key()));
    assert!(h.take());
    assert!(h.clear(clear_as(AttemptState::Dirty)).is_some());
    assert!(matches!(h.s().slot(), Slot::Submitted { .. }));
    assert_eq!(h.tab.deletions, 0);
    h.clear(clear_as(AttemptState::Submitted));
    assert_eq!(h.s().slot(), &Slot::Free);
}

// A held tab that frees itself

#[test]
fn a_turn_and_an_empty_composer_free_the_tab_and_leave_the_message_unresolved() {
    let mut h = given_up();
    h.tab.composer.clear();
    turn(&mut h, Status::Done);
    h.tick(1);
    assert!(!h.s().gate_open(), "one look is not enough");
    h.tick(999);
    assert!(!h.s().gate_open());
    h.tick(1);
    assert!(is_ready(&h));
    assert_eq!(h.log.unresolved().collect::<Vec<_>>(), [&key()]);
    assert_eq!(h.send("b"), busy(BusyState::Typing));
    assert_eq!(h.tab.deletions, 0);
}
#[test]
fn text_in_the_composer_keeps_the_tab_held_until_a_person_deletes_it() {
    for restart in [false, true] {
        for draft in [typed_text("a"), "the person's own".into()] {
            let mut h = given_up();
            h.tab.composer.clone_from(&draft);
            turn(&mut h, Status::Done);
            if restart {
                h = h.reopen();
                h.read();
            }
            h.seconds(100);
            assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
            assert_eq!((h.tab.composer.clone(), h.tab.deletions), (draft, 0));
            h.tab.composer.clear();
            h.seconds(4);
            assert!(is_ready(&h), "restart: {restart}");
        }
    }
}
#[test]
fn only_a_turn_that_ends_with_done_frees_the_tab() {
    for end in [Status::Error, Status::Idle] {
        let mut h = given_up();
        h.tab.composer.clear();
        turn(&mut h, end);
        h.seconds(100);
        assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
        turn(&mut h, Status::Done);
        h.seconds(3);
        assert_eq!(h.s().slot(), &Slot::Free);
    }
}

// Answering `read`

#[test]
fn read_frees_an_empty_tab_in_the_same_step() {
    let mut h = given_up();
    h.tab.composer.clear();
    assert_eq!(h.settle(settle()), None);
    assert_eq!(h.settle(settle()), None, "asked twice");
    h.tick(999);
    assert_eq!(reports(&mut h), []);
    h.tick(1);
    freed_by(settled(true), &mut h);
    assert!(is_ready(&h));
    assert_eq!(h.log.unresolved().count(), 0);
}
#[test]
fn read_with_text_left_or_a_turn_running_frees_the_tab_later() {
    let mut h = given_up();
    assert_eq!(h.settle(settle()), Some(settled(false)));
    assert_eq!(h.s().slot(), &Slot::Dirty(key()));
    h = h.reopen();
    h.read();
    h.seconds(10);
    assert_eq!(h.s().slot(), &Slot::Dirty(key()));
    h.tab.composer.clear();
    h.seconds(4);
    assert!(is_ready(&h));

    // The turn has begun, and onod hears of it only now.
    let mut h = given_up();
    h.tab.composer.clear();
    h.queue(RecordId::Main, Status::Working);
    assert_eq!(h.settle(settle()), Some(settled(false)));
    h.seconds(100);
    assert_eq!(h.s().slot(), &Slot::Dirty(key()));
    h.report(Status::Error);
    h.seconds(3);
    assert_eq!(h.s().slot(), &Slot::Free);
}
#[test]
fn a_second_look_that_finds_text_settles_the_message_and_keeps_the_tab() {
    let mut h = given_up();
    h.tab.composer.clear();
    assert_eq!(h.settle(settle()), None);
    h.tab.composer = "typed meanwhile".into();
    reports(&mut h);
    h.tick(1000);
    assert!(reports(&mut h).contains(&settled(false)));
    assert_eq!(h.s().slot(), &Slot::Dirty(key()));
    h.tab.composer.clear();
    h.seconds(4);
    assert!(is_ready(&h));
}
#[test]
fn a_waiting_read_is_answered_even_if_rex_goes_away() {
    let mut h = given_up();
    h.tab.composer.clear();
    assert_eq!(h.settle(settle()), None);
    h.log.gap("s").unwrap();
    assert!(reports(&mut h).contains(&settled(false)));
    assert_eq!(h.s().slot(), &Slot::Dirty(key()));
}
#[test]
fn read_for_an_older_attempt_leaves_the_tab_to_the_newer_one() {
    let mut h = given_up();
    h.settle(release());
    h.clear(clear("a"));
    h.seconds(3);
    h.tab.swallows = false;
    h.send("b");
    let typing = h.s().slot().clone();
    assert!(matches!(typing, Slot::Typing { .. }));
    assert_eq!(h.settle(read("a")), Some(settled(false)));
    assert_eq!(h.s().slot(), &typing);
    assert!(h.take());
    assert_eq!(h.settle(read("a")), Some(settled(false)));
    assert!(matches!(h.s().slot(), Slot::Submitted { .. }));
}

// Sending again

/// The agent has taken the text, and its hook is held back.
fn sent_by_hand() -> Host {
    let mut h = given_up();
    h.tab.composer.clear();
    turn(&mut h, Status::Done);
    h.seconds(3);
    assert_eq!(h.s().slot(), &Slot::Free);
    h
}
#[test]
fn a_turn_that_nobody_saw_before_resend_makes_onod_ask_again() {
    for seen in [None, Some(1)] {
        let mut h = sent_by_hand();
        let last = h.s().last_turn(&key()).unwrap();
        assert!(last > 1);
        let answer = busy(BusyState::Unconfirmed);
        let b = again("b", seen);
        assert_eq!(h.deliver(&b), answer);
        assert_eq!(h.deliver(&b), answer);
        assert_eq!(pastes(&h), 1);
        let b = Unresolved {
            attempt: "b".into(),
            ..key()
        };
        assert!(h.log.unresolved().any(|key| *key == b));
        assert_eq!(h.s().last_turn(&b), None, "it was never typed");

        // The person has seen that turn now. No clear is needed.
        assert!(h.log.acknowledge_unresolved(&b).unwrap());
        assert!(is_ready(&h));
        h.tab.swallows = false;
        assert_eq!(h.deliver(&again("c", Some(last))), busy(BusyState::Typing));
        assert_eq!(pastes(&h), 2);
    }
}
#[test]
fn the_hook_that_comes_instead_of_a_second_answer_delivers_the_message() {
    let mut h = sent_by_hand();
    let text = h.tab.pastes[0].clone();
    h.deliver(&again("b", Some(0)));
    h.hook(&text);
    assert_eq!(h.log.taken_late().collect::<Vec<_>>(), [&key()]);
    assert_eq!(h.deliver(&again("b", Some(0))), DeliveryResult::Delivered);
    assert_eq!(pastes(&h), 1);
}
#[test]
fn a_gap_counts_as_a_turn_that_nobody_saw() {
    let mut h = given_up();
    let before = h.s().last_turn(&key());
    h.log.gap("s").unwrap();
    h.read();
    let gap = h.s().events().back().unwrap().clone();
    assert_eq!(gap.event, Lifecycle::Gap);
    assert_eq!(h.s().last_turn(&key()), Some(gap.sequence));
    assert!(before < Some(gap.sequence));

    let mut h = ready(Harness::Claude);
    h.log.gap("s").unwrap();
    h.read();
    let events = h.s().events();
    assert!(events.iter().all(|e| e.event != Lifecycle::Gap), "no text");
}
#[test]
fn a_turn_after_the_text_was_deleted_does_not_count() {
    let mut h = given_up();
    h.settle(release());
    h.clear(clear("a"));
    h.seconds(3);
    turn(&mut h, Status::Done);
    assert_eq!(h.s().last_turn(&key()), None);
    assert_eq!(h.deliver(&again("b", Some(0))), busy(BusyState::Typing));
}
