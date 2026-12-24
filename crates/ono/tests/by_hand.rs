//! Agents that a person starts in a shell, and what onod makes of them. The tests of
//! the real harnesses need what `first_idle.rs` needs.
//!
//!     cargo test -p ono --test by_hand -- --include-ignored
#![cfg(unix)]
mod support;

use ono_harnesses::event::{DeliveryResult, EndReason, Harness, Lifecycle};
use onod::{
    delivery::{Receipt, Slot},
    process::ProcessIdentity,
};
use std::time::{Duration, Instant};
use support::{Pane, Rig, mail};

/// How the session ended, and whether a turn was open.
fn end(rig: &Rig, id: &str) -> (EndReason, bool) {
    rig.wait(id, "the end", || {
        rig.events(id).into_iter().find_map(|e| match e.event {
            Lifecycle::Ended {
                reason,
                stranded,
                evidence,
            } => {
                assert_eq!(evidence, None, "only the shell knows the exit code");
                Some((reason, stranded))
            }
            _ => None,
        })
    })
}

/// Ctrl+C as often as this agent wants it, until its process has ended. Whether `onod`
/// notices that is another question.
fn quit(rig: &Rig, pane: &Pane, id: &str) {
    quit_agent(rig, pane, rig.session(id, |s| s.by_hand()).unwrap());
}
fn quit_agent(rig: &Rig, pane: &Pane, agent: ProcessIdentity) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while agent.is_running() {
        let screen = || rig.screen_of(pane);
        assert!(Instant::now() < deadline, "it does not quit:\n{}", screen());
        rig.press_in(pane, "ctrl+c");
        let next = Instant::now() + Duration::from_millis(300);
        while agent.is_running() && Instant::now() < next {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn kill(agent: ProcessIdentity) {
    let kill = std::process::Command::new("/bin/kill")
        .args(["-9", &agent.pid.to_string()])
        .status();
    assert!(kill.unwrap().success());
}

fn never_run_by_the_shell(rig: &Rig, pane: &Pane) {
    let screen = rig.screen_of(pane);
    // An agent can leave its own transcript there, but no prompt of the shell in it.
    let typed = screen.contains("$ [ono") || screen.contains("command not found");
    assert!(!typed, "typed into the shell:\n{screen}");
}

/// Found with its harness, followed like any other, but left to the person until it
/// has taken a prompt from onod. Its session ends when it does.
fn found_and_left_alone_until_a_marker(harness: Option<Harness>) {
    let rig = harness.map_or_else(Rig::scripted, Rig::start);
    let pane = rig.shell();
    let id = rig.start_in(&pane, "");
    assert_eq!(rig.session(&id, |s| s.harness()), rig.harness());
    let list = rig.ono_ok(&["ls"]);
    assert!(list.contains(&id) && list.contains("(by hand)"), "{list}");
    rig.until_ready(&id);

    // Adopted or not, its tab is the person's until then.
    rig.adopt(&id);
    let first = rig.assign(&id, 1);
    rig.say(&id, "Typed first.");
    rig.turns(&id, 1);
    assert!(rig.received("Typed first."), "{}", rig.explain(&id));
    assert!(!rig.received(&first), "context for an untied tab");
    assert!(!rig.session(&id, |s| s.tied()));

    rig.deliver(&mail(&id, "a", "Sent by onod."));
    rig.turns(&id, 2);
    assert!(rig.session(&id, |s| s.tied()));
    assert!(rig.received(&first), "the delivered text carries it");
    let second = rig.assign(&id, 2);
    rig.say(&id, "Typed after that.");
    rig.turns(&id, 3);
    assert!(rig.received(&second), "{}", rig.explain(&id));

    // It quits, and the shell goes on.
    quit(&rig, &pane, &id);
    assert_eq!(end(&rig, &id), (EndReason::Normal, false));
    let late = rig.with(|e| e.deliver(&mail(&id, "b", "Too late.")));
    assert_eq!(late, DeliveryResult::SessionEnded);
    never_run_by_the_shell(&rig, &pane);

    // Another one in the same shell is another session.
    let next = rig.start_in(&pane, "");
    assert_ne!(next, id);
    rig.until_ready(&next);
    assert!(!rig.session(&next, |s| s.tied()));
    rig.deliver(&mail(&next, "c", "To the next one."));
    rig.turns(&next, 1);
}

/// Rex goes on saying `idle` for an agent that was killed. What onod typed then would
/// be a command for the shell.
fn nothing_is_typed_into_the_shell_of_a_killed_agent(harness: Option<Harness>) {
    let rig = harness.map_or_else(Rig::scripted, Rig::start);
    let pane = rig.shell();
    let id = rig.start_in(&pane, "");
    rig.until_ready(&id);
    let agent = rig.session(&id, |s| s.by_hand()).unwrap();
    kill(agent);
    rig.wait(&id, "the agent to be gone", || {
        (!agent.is_running()).then_some(())
    });
    assert_eq!(rig.status(&id), "idle", "Rex keeps the old report");
    let mut answers = 0;
    let reason = rig.wait(&id, "the end", || {
        match rig.with(|e| e.deliver(&mail(&id, "a", "Not for a shell."))) {
            DeliveryResult::SessionEnded => Some(end(&rig, &id)),
            DeliveryResult::Busy { .. } => {
                answers += 1;
                None
            }
            DeliveryResult::Delivered => panic!("{}", rig.explain(&id)),
        }
    });
    assert!(answers > 0, "it ended before anything was tried");
    if rig.harness() != Harness::Agy {
        assert_eq!(reason, (EndReason::Crashed, false));
    }
    never_run_by_the_shell(&rig, &pane);
}

/// After Ctrl+Z the shell has the keyboard, though the agent is still there.
fn nothing_is_typed_while_the_agent_is_suspended(harness: Harness) {
    let rig = Rig::start(harness);
    let pane = rig.shell();
    let id = rig.start_in(&pane, "");
    rig.until_ready(&id);
    rig.press(&id, "ctrl+z");
    rig.wait(&id, "the shell", || {
        rig.screen(&id).contains("Stopped").then_some(())
    });
    let delivery = mail(&id, "a", "Wait for me.");
    for _ in 0..20 {
        let answer = rig.with(|e| e.deliver(&delivery));
        assert!(matches!(answer, DeliveryResult::Busy { .. }), "{answer:?}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!rig.session(&id, |s| s.ended()));
    never_run_by_the_shell(&rig, &pane);
    rig.say_in(&pane, "fg");
    rig.deliver(&delivery);
    rig.turns(&id, 1);
}

/// The same agent keeps its session, and one that quit meanwhile has ended.
fn known_again_after_a_restart(harness: Option<Harness>) {
    let mut rig = harness.map_or_else(Rig::scripted, Rig::start);
    let (stays, quits) = (rig.shell(), rig.shell());
    let first = rig.start_in(&stays, "");
    rig.until_ready(&first);
    let second = rig.start_in(&quits, "");
    rig.until_ready(&second);
    rig.deliver(&mail(&first, "a", "Before."));
    rig.turns(&first, 1);
    let agent = rig.session(&second, |s| s.by_hand()).unwrap();
    rig.stop_daemon();
    quit_agent(&rig, &quits, agent);
    rig.start_daemon();
    end(&rig, &second);
    assert_eq!(rig.session_in(&stays).as_deref(), Some(first.as_str()));
    assert_eq!(rig.session_in(&quits), None);
    let before = rig.outcomes(&first).len();
    // agy repeats its last `done`, which looks like another turn after a gap.
    assert!(before == 1 || rig.harness() == Harness::Agy && before == 2);
    rig.deliver(&mail(&first, "b", "After."));
    rig.turns(&first, before + 1);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_scripted_agent_is_found_and_left_alone_until_a_marker() {
    found_and_left_alone_until_a_marker(None);
}
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn nothing_is_typed_into_the_shell_of_a_killed_scripted_agent() {
    nothing_is_typed_into_the_shell_of_a_killed_agent(None);
}
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_scripted_agent_is_known_again_after_a_restart() {
    known_again_after_a_restart(None);
}

/// The first agent is killed in a turn. If the shell starts the next one at once, its
/// reports replace the first one's while that session is still open. If it takes a
/// moment, Rex removes the first one's `working` before that.
fn the_next_agent_in_the_shell_is_another_session(pause: &str, restart: bool) {
    let mut rig = Rig::scripted();
    let pane = rig.shell();
    let first = rig.start_in(&pane, &format!("; {pause} start"));
    rig.until_ready(&first);
    rig.say(&first, "HOLD one");
    rig.wait(&first, "its turn", || {
        rig.session(&first, |s| s.turn().is_some()).then_some(())
    });
    let before = rig.events(&first).len();
    let agent = rig.session(&first, |s| s.by_hand()).unwrap();
    if restart {
        rig.stop_daemon();
    }
    kill(agent);
    let deadline = Instant::now() + Duration::from_secs(10);
    while rig.status_in(&pane) != "idle" {
        assert!(Instant::now() < deadline, "{}", rig.screen_of(&pane));
        std::thread::sleep(Duration::from_millis(10));
    }
    rig.say_in(&pane, "HOLD two");
    while rig.status_in(&pane) != "working" {
        assert!(Instant::now() < deadline, "{}", rig.screen_of(&pane));
        std::thread::sleep(Duration::from_millis(10));
    }
    if restart {
        rig.start_daemon();
    }
    let ended = end(&rig, &first);
    assert_eq!(ended, (EndReason::Crashed, true), "{}", rig.explain(&first));
    let events = rig.events(&first);
    assert_eq!(events.len(), before + 1, "{events:#?}");

    let next = rig.wait(&first, "the next one", || rig.session_in(&pane));
    assert_ne!(next, first);
    rig.wait(&next, "its turn", || {
        rig.session(&next, |s| s.turn().is_some()).then_some(())
    });
    assert!(rig.outcomes(&next).is_empty());
    std::fs::write(rig.file("finish"), "").unwrap();
    rig.turns(&next, 1);
    assert_eq!(rig.events(&first).len(), before + 1);
}
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn the_next_agent_in_the_shell_is_another_session_at_once() {
    the_next_agent_in_the_shell_is_another_session("", false);
}
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn the_next_agent_in_the_shell_is_another_session_after_a_restart() {
    the_next_agent_in_the_shell_is_another_session("", true);
}
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn the_next_agent_in_the_shell_is_another_session_after_a_pause() {
    the_next_agent_in_the_shell_is_another_session("sleep 0.6;", false);
}
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn the_next_agent_in_the_shell_is_another_session_after_a_pause_and_a_restart() {
    the_next_agent_in_the_shell_is_another_session("sleep 0.6;", true);
}

/// Two tabs in one folder whose turns run in one daemon. Its hooks descend from the
/// first tab, or from none, whichever tab they are about.
fn two_codex_tabs() -> (Rig, [(Pane, String); 2]) {
    let rig = Rig::start(Harness::Codex);
    let tab = || {
        let pane = rig.shell();
        let id = rig.start_in(&pane, "");
        rig.until_ready(&id);
        rig.adopt(&id);
        (pane, id)
    };
    let tabs = [tab(), tab()];
    (rig, tabs)
}

#[test]
#[ignore = "needs rex, node and codex"]
fn each_delivery_confirms_its_own_tab_of_a_shared_codex_daemon() {
    let (rig, [(_, a), (_, b)]) = two_codex_tabs();
    let secrets = [rig.assign(&a, 1), rig.assign(&b, 1)];
    // The first tab's own prompt and then the same words in the other. Neither
    // belongs to anybody yet, whatever it descends from.
    rig.say(&a, "same words");
    rig.turns(&a, 1);
    rig.say(&b, "same words");
    rig.turns(&b, 1);
    for (id, secret) in [&a, &b].into_iter().zip(&secrets) {
        assert!(!rig.session(id, |s| s.tied()));
        assert_eq!(rig.session(id, |s| s.conversation().cloned()), None);
        assert!(!rig.received(secret));
    }
    let journal = rig.journal();
    assert!(
        journal.contains("no tab is tied to its conversation"),
        "{journal}"
    );

    let (to_a, to_b) = (mail(&a, "one", "same words"), mail(&b, "two", "same words"));
    rig.wait(&b, "both", || {
        let answers = [&to_b, &to_a].map(|d| rig.with(|e| e.deliver(d)));
        (answers == [DeliveryResult::Delivered; 2]).then_some(())
    });
    rig.turns(&a, 2);
    rig.turns(&b, 2);
    let conversations = [&a, &b].map(|id| rig.session(id, |s| s.conversation().cloned()));
    assert!(conversations.iter().all(Option::is_some));
    assert_ne!(conversations[0], conversations[1]);

    // Each one is told what is its own from now on.
    let news = [rig.assign(&a, 2), rig.assign(&b, 2)];
    rig.say(&b, "Only in the second tab.");
    rig.turns(&b, 3);
    assert!(rig.received(&news[1]), "{}", rig.explain(&b));
    assert!(!rig.received(&news[0]), "{}", rig.explain(&a));
}

/// The worker makes a new attempt for each session. If it ever did not, the marker
/// would not say which of the two tabs a hook is about.
#[test]
#[ignore = "needs rex, node and codex"]
fn one_attempt_sent_to_two_codex_tabs_ties_neither() {
    let (rig, [(_, a), (_, b)]) = two_codex_tabs();
    let deliveries = [&a, &b].map(|id| mail(id, "same", "To both."));
    rig.wait(&a, "both to be typing", || {
        let answers = deliveries.each_ref().map(|d| rig.with(|e| e.deliver(d)));
        assert!(!answers.contains(&DeliveryResult::Delivered));
        let typing = |id: &str| rig.session(id, |s| matches!(s.slot(), Slot::Typing { .. }));
        (typing(&a) && typing(&b)).then_some(())
    });
    for id in [&a, &b] {
        rig.wait(id, "the attempt to be given up", || {
            rig.session(id, |s| matches!(s.slot(), Slot::Unconfirmed(_)))
                .then_some(())
        });
        assert!(!rig.session(id, |s| s.tied()));
        assert_eq!(rig.session(id, |s| s.conversation().cloned()), None);
    }
}

/// The person's prompt has no marker, so it could be from any tab.
#[test]
#[ignore = "needs rex, node and codex"]
fn a_typed_prompt_in_one_codex_tab_abandons_no_attempt_in_another() {
    let (rig, [(_, a), (_, b)]) = two_codex_tabs();
    let delivery = mail(&b, "one", "For the second tab.");
    rig.say(&a, "Typed in the first tab.");
    let mut said = false;
    rig.wait(&b, "Delivered", || {
        let answer = rig.with(|e| e.deliver(&delivery));
        if !said && rig.session(&b, |s| matches!(s.slot(), Slot::Typing { .. })) {
            said = true;
            rig.say(&a, "And typed again.");
        }
        assert!(!rig.session(&b, |s| matches!(s.slot(), Slot::Unconfirmed(_))));
        (answer == DeliveryResult::Delivered).then_some(())
    });
    assert!(said);
    rig.turns(&b, 1);
}

#[test]
#[ignore = "needs rex, node and codex"]
fn a_codex_conversation_resumed_in_another_tab_belongs_to_neither_until_a_marker() {
    let (rig, [(_, a), (pane, b)]) = two_codex_tabs();
    rig.deliver(&mail(&a, "one", "Starts it."));
    rig.turns(&a, 1);
    let conversation = rig.session(&a, |s| s.conversation().unwrap().id.clone());
    rig.say(&a, "/new");
    quit(&rig, &pane, &b);
    end(&rig, &b);
    let b = rig.start_in(&pane, &format!("resume {conversation}"));
    rig.until_ready(&b);
    rig.adopt(&b);

    let secrets = [rig.assign(&a, 2), rig.assign(&b, 2)];
    rig.say(&b, "Goes on here.");
    rig.turns(&b, 1);
    rig.say(&a, "Another one here.");
    rig.turns(&a, 2);
    for (id, secret) in [&a, &b].into_iter().zip(&secrets) {
        assert!(!rig.session(id, |s| s.tied()), "{}", rig.explain(id));
        assert!(!rig.received(secret));
    }

    let delivery = mail(&b, "two", "Decides it.");
    rig.deliver(&delivery);
    rig.turns(&b, 2);
    let key = ono_harnesses::event::Unresolved {
        message: delivery.message,
        session: b.clone(),
        attempt: delivery.attempt,
    };
    assert_eq!(rig.session(&b, |s| s.receipt(&key)), Some(Receipt::Taken));
    assert_eq!(
        rig.session(&b, |s| s.conversation().unwrap().id.clone()),
        conversation
    );
    assert!(rig.session(&b, |s| s.tied()) && !rig.session(&a, |s| s.tied()));
}

macro_rules! with_real_harnesses {
    ($($scenario:ident($($harness:ident)*))*) => {$(
        mod $scenario {
            use super::*;
            $(
                #[test]
                #[ignore = "needs rex, node and the harness"]
                #[allow(non_snake_case)]
                fn $harness() {
                    super::$scenario(Harness::$harness.into());
                }
            )*
        }
    )*};
}
with_real_harnesses! {
    found_and_left_alone_until_a_marker(Claude Codex Agy Pi)
    nothing_is_typed_into_the_shell_of_a_killed_agent(Claude Codex Agy Pi)
    nothing_is_typed_while_the_agent_is_suspended(Claude)
    known_again_after_a_restart(Claude Codex Agy Pi)
}
