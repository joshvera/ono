//! The first integration gate of RFD 0001's Phase 2: a prompt pasted as soon as
//! Rex reports a new tab idle is received, and answered `Delivered`.
//!
//! Needs `rex`, `node` and the four harnesses on the `PATH`, as the programs
//! themselves: a version manager's shim does not work under a private `HOME`.
//!
//!     cargo test -p ono --test first_idle -- --ignored
mod support;

use ono_harnesses::event::{BusyState, Delivery, DeliveryResult, Harness, Lifecycle, Outcome};
use support::Rig;

fn first_idle(harness: Harness) {
    let rig = Rig::start(harness);
    let id = rig.open();
    let delivery = Delivery {
        message: "message-1".into(),
        session: id.clone(),
        attempt: "attempt-1".into(),
        text: "Say hello to the first idle.\nIn two lines.".into(),
    };
    let deliver = || rig.with(|e| e.deliver(&delivery));

    // The worker would wait for `ready`. Asking all the time is the harder case.
    let mut trusted = false;
    rig.wait(&id, "the paste", || match deliver() {
        DeliveryResult::Busy {
            state: BusyState::Typing,
        } => Some(()),
        // Codex asks the person about hooks that it has not seen before.
        DeliveryResult::Busy {
            state: BusyState::Blocked,
        } if harness == Harness::Codex && !trusted => {
            trusted = true;
            assert!(rig.screen(&id).contains("2. Trust all and continue"));
            rig.press(&id, "down");
            rig.press(&id, "enter");
            None
        }
        DeliveryResult::Busy { .. } => None,
        other => panic!("{other:?} before the paste"),
    });
    rig.wait(&id, "Delivered", || match deliver() {
        DeliveryResult::Delivered => Some(()),
        DeliveryResult::Busy {
            state: BusyState::Typing | BusyState::Submitted,
        } => None,
        other => panic!("{other:?} after the paste\n{}", rig.explain(&id)),
    });
    let ended = rig.wait(&id, "the end of the turn", || {
        rig.events(&id).into_iter().find_map(|e| match e.event {
            Lifecycle::TurnEnded { outcome, .. } => Some(outcome),
            _ => None,
        })
    });
    assert_eq!(ended, Outcome::Completed, "{}", rig.explain(&id));
    assert!(rig.asked("Say hello to the first idle.") > 0);
    assert_eq!(
        deliver(),
        DeliveryResult::Delivered,
        "a retry types nothing"
    );
    let turns = rig
        .events(&id)
        .iter()
        .filter(|e| e.event == Lifecycle::Working)
        .count();
    assert_eq!(turns, 1, "{}", rig.explain(&id));
}

#[test]
#[ignore = "needs rex, node and claude"]
fn claude_takes_a_paste_on_its_first_idle() {
    first_idle(Harness::Claude);
}
#[test]
#[ignore = "needs rex, node and codex"]
fn codex_takes_a_paste_on_its_first_idle() {
    first_idle(Harness::Codex);
}
#[test]
#[ignore = "needs rex, node and agy"]
fn agy_takes_a_paste_on_its_first_idle() {
    first_idle(Harness::Agy);
}
#[test]
#[ignore = "needs rex, node and pi"]
fn pi_takes_a_paste_on_its_first_idle() {
    first_idle(Harness::Pi);
}
