//! For how long a prompt can prove in which process a session goes on.
mod common;
use common::*;
use ono_harnesses::Moment;
use ono_harnesses::event::*;
use ono_rex::*;
use onod::{
    delivery::{Clock, Conversation, Moved, Slot},
    process::ProcessIdentity,
};

/// Whether a prompt with the text of this attempt would prove it now.
fn proves(h: &Host, attempt: &str) -> bool {
    let now = h.time.awake_ms();
    let awaiting = h.log.awaiting(Harness::Claude, &typed_text(attempt), now);
    !awaiting.is_empty()
}

#[test]
fn a_prompt_proves_nothing_five_seconds_after_the_enter_however_long_it_is_waited_for() {
    let mut h = Host::new(Harness::Claude);
    h.report(Status::Idle);
    assert!(!proves(&h, "a"), "nothing was typed");
    h.send("a");
    assert!(proves(&h, "a"));
    assert!(!proves(&h, "b"), "another attempt's marker");
    // The hook went missing, and the turn goes on.
    h.report(Status::Working);
    h.tick(5000);
    assert!(proves(&h, "a"));
    h.tick(1);
    assert!(!proves(&h, "a"));
    h.seconds(600);
    h.report(Status::Done);
    // onod sees that the text was sent, and waits for the hook once more. The agent has
    // had the text for ten minutes.
    h.tick(1);
    assert!(matches!(h.s().slot(), Slot::Typing { emptied: true, .. }));
    assert!(!proves(&h, "a"));
}

#[test]
fn a_second_enter_gives_a_prompt_the_time_again() {
    let mut h = typed(1);
    h.tick(5000);
    assert_eq!(h.tab.enters, 1);
    h.tick(4000);
    assert!(proves(&h, "a"));
    h.tick(1001);
    assert!(!proves(&h, "a"));
}

#[test]
fn checks_that_fail_give_it_no_more_time() {
    let mut h = typed(1);
    h.tab.blind = true;
    h.seconds(8);
    assert!(matches!(h.s().slot(), Slot::Typing { .. }));
    assert!(!proves(&h, "a"));
}

#[test]
fn an_attempt_that_was_taken_or_given_up_on_proves_nothing() {
    let mut h = typed(1);
    assert!(h.take());
    assert!(!proves(&h, "a"));

    let mut h = typed(1);
    // The person sends something else.
    h.hook("a draft");
    assert_eq!(h.s().slot(), &Slot::Unconfirmed(key()));
    assert!(!proves(&h, "a"));
}

#[test]
fn a_session_that_was_let_go_leaves_its_process_but_not_what_a_resume_opens() {
    let mut h = Host::new(Harness::Claude);
    let agent = ProcessIdentity::of(std::process::id()).unwrap();
    let conversation = |id: &str| Conversation {
        id: id.into(),
        transcript: None,
    };
    let log = &mut h.log;
    log.converse("s", conversation("old"), &Moment::Start, false)
        .unwrap();
    log.goes_on_in("s", agent).unwrap();
    let moved = Moved {
        from: "old".into(),
        copy: "copy".into(),
    };
    log.note_move("s", moved).unwrap();
    log.let_go("s").unwrap();
    assert_eq!(h.s().background(), None);
    assert_eq!(h.s().copy(), Some("copy"));
}
