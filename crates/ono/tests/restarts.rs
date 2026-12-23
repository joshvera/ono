//! Turns of the real harnesses while `onod` stops and starts, and stops of them.
//! Needs what `first_idle.rs` needs.
//!
//!     cargo test -p ono --test restarts -- --ignored
mod support;

use ono_harnesses::event::{
    Delivery, DeliveryResult, Harness, Lifecycle, Outcome, Stop, StopResult,
};
use onod::delivery::Slot;
use support::Rig;

fn mail(session: &str, attempt: &str) -> Delivery {
    Delivery {
        message: format!("message of {attempt}"),
        session: session.into(),
        attempt: attempt.into(),
        text: format!("Text of {attempt}."),
        seen: None,
    }
}

/// The events of the turns, oldest first.
fn working(rig: &Rig, id: &str) -> Vec<String> {
    let events = rig.events(id).into_iter();
    let working = events.filter(|e| e.event == Lifecycle::Working);
    working.map(|e| e.id).collect()
}
fn ended(rig: &Rig, id: &str) -> Vec<(String, Outcome)> {
    let events = rig.events(id).into_iter();
    let ended = events.filter_map(|e| match e.event {
        Lifecycle::TurnEnded { turn, outcome, .. } => Some((turn, outcome)),
        _ => None,
    });
    ended.collect()
}
fn until_ended(rig: &Rig, id: &str, count: usize) -> Vec<(String, Outcome)> {
    rig.wait(id, "the end of the turn", || {
        Some(ended(rig, id)).filter(|e| e.len() >= count)
    })
}

/// A tab in the middle of a turn that `onod` delivered and has seen start.
fn in_a_turn(harness: Harness) -> (Rig, String, Delivery, String) {
    let rig = Rig::start(harness);
    let id = rig.open();
    rig.hold_model();
    let first = mail(&id, "first");
    rig.deliver(&first);
    rig.wait(&id, "the turn to be seen", || {
        rig.session(&id, |s| {
            matches!(s.slot(), Slot::Free) && s.turn().is_some()
        })
        .then_some(())
    });
    rig.wait(&id, "the model to be asked", || {
        (rig.asked("Text of first.") > 0).then_some(())
    });
    let turn = working(&rig, &id).pop().unwrap();
    (rig, id, first, turn)
}

/// The agent keeps running, and nothing is typed a second time.
fn restarted_during_a_turn(harness: Harness) {
    let (mut rig, id, first, turn) = in_a_turn(harness);
    rig.stop_daemon();
    rig.start_daemon();
    assert_eq!(rig.status(&id), "working");
    assert_eq!(ended(&rig, &id), []);
    rig.release_model();
    let ends = until_ended(&rig, &id, 1);
    assert_eq!(ends, [(turn, Outcome::Completed)], "{}", rig.explain(&id));
    let again = rig.with(|e| e.deliver(&first));
    assert_eq!(again, DeliveryResult::Delivered);
    rig.deliver(&mail(&id, "second"));
    until_ended(&rig, &id, 2);
    assert_eq!(working(&rig, &id).len(), 2, "{}", rig.explain(&id));
}

fn down_until_the_turn_is_over(harness: Harness) {
    let (mut rig, id, _, turn) = in_a_turn(harness);
    rig.stop_daemon();
    rig.release_model();
    rig.until_status(&id, "done");
    rig.start_daemon();
    let ends = until_ended(&rig, &id, 1);
    assert_eq!(ends, [(turn, Outcome::Completed)], "{}", rig.explain(&id));

    // Now a whole turn of the person's own.
    rig.stop_daemon();
    rig.hold_model();
    rig.say(&id, "Typed by hand.");
    rig.until_status(&id, "working");
    rig.release_model();
    rig.until_status(&id, "done");
    rig.start_daemon();
    let ends = until_ended(&rig, &id, 2);
    assert_eq!(ends[1].1, Outcome::Completed, "{}", rig.explain(&id));
    assert_eq!(ends.len(), 2);
}

fn interrupted_while_down(harness: Harness) {
    let (mut rig, id, _, turn) = in_a_turn(harness);
    rig.stop_daemon();
    rig.press(&id, "escape");
    rig.until_status(&id, "idle");
    rig.start_daemon();
    let ends = until_ended(&rig, &id, 1);
    assert_eq!(ends, [(turn, Outcome::Unknown)], "{}", rig.explain(&id));
}

fn stopped(harness: Harness) {
    let (mut rig, id, _, turn) = in_a_turn(harness);
    let stop = Stop {
        session: id.clone(),
        turn: turn.clone(),
    };
    assert_eq!(rig.with(|e| e.stop(&stop)), StopResult::Sent);
    let ends = until_ended(&rig, &id, 1);
    assert_eq!(ends, [(turn, Outcome::Interrupted)], "{}", rig.explain(&id));

    // A restart before onod has emptied Claude Code's composer would leave the hold.
    rig.wait(&id, "the composer to be empty", || {
        rig.session(&id, |s| s.gate_open()).then_some(())
    });
    // Repeating the request does not stop the next turn in its place.
    rig.stop_daemon();
    rig.start_daemon();
    rig.deliver(&mail(&id, "second"));
    rig.wait(&id, "the next turn", || {
        (working(&rig, &id).len() == 2).then_some(())
    });
    assert_eq!(rig.with(|e| e.stop(&stop)), StopResult::AlreadyOver);
    rig.release_model();
    let ends = until_ended(&rig, &id, 2);
    assert_eq!(ends[1].1, Outcome::Completed, "{}", rig.explain(&id));
}

macro_rules! for_each_harness {
    ($($scenario:ident)*) => {$(
        mod $scenario {
            use super::*;
            #[test]
            #[ignore = "needs rex, node and claude"]
            fn claude() {
                super::$scenario(Harness::Claude);
            }
            #[test]
            #[ignore = "needs rex, node and codex"]
            fn codex() {
                super::$scenario(Harness::Codex);
            }
            #[test]
            #[ignore = "needs rex, node and agy"]
            fn agy() {
                super::$scenario(Harness::Agy);
            }
            #[test]
            #[ignore = "needs rex, node and pi"]
            fn pi() {
                super::$scenario(Harness::Pi);
            }
        }
    )*};
}
for_each_harness! {
    restarted_during_a_turn
    down_until_the_turn_is_over
    interrupted_while_down
    stopped
}
