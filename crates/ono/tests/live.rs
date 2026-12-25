//! What only the real harnesses can show: project context, holds, subagents, questions
//! and how sessions end. Needs what `first_idle.rs` needs.
//!
//!     cargo test -p ono --test live -- --ignored
#![cfg(unix)]
mod support;

use ono_harnesses::event::{
    BusyState, DeliveryResult, EndReason, FailureCause, Harness, Lifecycle, Outcome, Role,
    SubagentOutcome, Subagents,
};
use serde_json::json;
use std::{fs, time::Duration};
use support::{App, Rig, mail, until};

/// Types a prompt and waits until its turn is over and `onod` is ready for the next.
fn ask(rig: &Rig, id: &str, prompt: &str) {
    rig.say(id, prompt);
    rested_after(rig, id, prompt);
}
fn rested_after(rig: &Rig, id: &str, prompt: &str) {
    rig.wait(id, "the model to be asked", || {
        (rig.asked(prompt) > 0).then_some(())
    });
    rig.until_status(id, "done");
    rig.wait(id, "rest", || {
        rig.session(id, |s| s.gate_open()).then_some(())
    });
}

fn clear(harness: Harness) -> &'static str {
    if harness == Harness::Pi {
        "/new"
    } else {
        "/clear"
    }
}

fn context(harness: Harness) {
    let mut rig = Rig::start(harness);
    let id = rig.open();
    rig.until_ready(&id);
    let clear = clear(harness);

    let first = rig.assign(&id, 1);
    ask(&rig, &id, "Prompt one.");
    assert_eq!(rig.in_request_of("Prompt one.", &first), 1, "at the start");
    ask(&rig, &id, "Prompt two.");
    assert_eq!(rig.in_request_of("Prompt two.", &first), 1, "not repeated");
    let second = rig.assign(&id, 2);
    ask(&rig, &id, "Prompt three.");
    assert_eq!(rig.in_request_of("Prompt three.", &second), 1, "revised");

    rig.say(&id, clear);
    std::thread::sleep(Duration::from_secs(1));
    ask(&rig, &id, "Prompt four.");
    assert_eq!(
        rig.in_request_of("Prompt four.", "Prompt three."),
        0,
        "cleared"
    );
    assert_eq!(
        rig.in_request_of("Prompt four.", &second),
        1,
        "after a clear"
    );
    assert_eq!(rig.in_request_of("Prompt four.", &first), 0);

    let before = rig.asked("");
    rig.say(&id, "/compact");
    rig.wait(&id, "the summary", || {
        (rig.asked("") > before).then_some(())
    });
    std::thread::sleep(Duration::from_secs(1));
    ask(&rig, &id, "Prompt five.");
    assert!(
        rig.in_request_of("Prompt five.", &second) >= 1,
        "after a compaction"
    );

    let third = rig.assign(&id, 3);
    rig.stop_daemon();
    rig.say(&id, "Prompt six.");
    rig.wait_for_model("Prompt six.");
    rig.until_status(&id, "done");
    rig.start_daemon();
    ask(&rig, &id, "Prompt seven.");
    assert_eq!(rig.in_request_of("Prompt seven.", &third), 1, "caught up");

    rig.stop_daemon();
    rig.say(&id, clear);
    std::thread::sleep(Duration::from_secs(1));
    rig.start_daemon();
    ask(&rig, &id, "Prompt eight.");
    assert_eq!(rig.in_request_of("Prompt eight.", "Prompt seven."), 0);
    assert_eq!(
        rig.in_request_of("Prompt eight.", &third),
        1,
        "missed clear"
    );

    rig.assign_role(&id, 4, Role::Orchestrator);
    ask(&rig, &id, "Prompt nine.");
    for part in ["Role: orchestrator", "Orchestrator contract, from ono"] {
        assert_eq!(rig.in_request_of("Prompt nine.", part), 1, "{part}");
    }
    let last = rig.assign_role(&id, 5, Role::Worker);
    ask(&rig, &id, "Prompt ten.");
    assert_eq!(rig.in_request_of("Prompt ten.", &last), 1, "after demotion");

    for (attempt, text) in [("a", "Delivery one."), ("b", "Delivery two.")] {
        let before = rig.outcomes(&id).len();
        rig.deliver(&mail(&id, attempt, text));
        rig.wait(&id, "the end of the turn", || {
            (rig.outcomes(&id).len() > before).then_some(())
        });
        rested_after(&rig, &id, text);
    }
    // From the hook of prompt ten. The delivered texts do not repeat it.
    assert_eq!(rig.in_request_of("Delivery two.", &last), 1);
}

/// A whole turn of a delivery. Tells how often the model then has `assignment`.
fn give(rig: &Rig, id: &str, attempt: &str, assignment: &str) -> usize {
    let text = format!("Delivery {attempt}.");
    let before = rig.outcomes(id).len();
    rig.deliver(&mail(id, attempt, &text));
    rig.wait(id, "the end of the turn", || {
        (rig.outcomes(id).len() > before).then_some(())
    });
    rested_after(rig, id, &text);
    rig.in_request_of(&text, assignment)
}

fn compact(rig: &Rig, id: &str) {
    let before = rig.asked("");
    rig.say(id, "/compact");
    rig.wait_for_requests(before);
}

/// With nobody but `onod` typing prompts, and every hook answered.
fn context_of_deliveries(harness: Harness) {
    let rig = Rig::start(harness);
    let id = rig.open();
    rig.until_ready(&id);
    let first = rig.assign(&id, 1);
    // Codex and `agy` run their start hook with the first prompt, which has it too.
    let once = give(&rig, &id, "a", &first);
    assert!(once >= 1, "at the start");
    assert_eq!(give(&rig, &id, "b", &first), once, "not repeated");

    compact(&rig, &id);
    std::thread::sleep(Duration::from_secs(1));
    let after = give(&rig, &id, "c", &first);
    assert!(after >= 1, "after a compaction");
    assert_eq!(give(&rig, &id, "d", &first), after, "not repeated");

    rig.say(&id, clear(harness));
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(give(&rig, &id, "e", &first), 1, "after a clear");
    assert_eq!(give(&rig, &id, "f", &first), 1, "not repeated");

    let second = rig.assign(&id, 2);
    assert_eq!(give(&rig, &id, "g", &second), 1, "revised");
    assert_eq!(give(&rig, &id, "h", &second), 1, "not repeated");
}

/// `onod` runs, but the hooks around a compaction do not reach it.
fn context_after_a_lost_start_hook(harness: Harness) {
    let rig = Rig::start(harness);
    let id = rig.open();
    rig.until_ready(&id);
    let assignment = rig.assign(&id, 1);
    let once = give(&rig, &id, "a", &assignment);
    assert_eq!(give(&rig, &id, "b", &assignment), once);
    rig.out_of_reach(|| {
        compact(&rig, &id);
        std::thread::sleep(Duration::from_secs(5));
    });
    let lacking = (0..50)
        .take_while(|n| give(&rig, &id, &format!("c{n}"), &assignment) == 0)
        .count();
    // The others tell of it again with the next prompt. With "b", Claude Code has had
    // fifty without the assignment.
    let expected = if harness == Harness::Claude { 49 } else { 0 };
    assert_eq!(lacking, expected);
}

/// Harnesses treat a long paste differently, and must still give `onod` its marker.
fn long_deliveries(harness: Harness) {
    let rig = Rig::start(harness);
    let id = rig.open();
    rig.until_ready(&id);
    for (n, lines) in [1, 5, 40, 1500].into_iter().enumerate() {
        let text = format!(
            "Delivery {n} begins.\n{}The end of {n}.",
            "Another line of it.\n".repeat(lines)
        );
        rig.deliver(&mail(&id, &format!("a{n}"), &text));
        rig.turns(&id, n + 1);
        assert!(rig.asked(&format!("The end of {n}.")) > 0, "{lines} lines");
    }
}

fn end(rig: &Rig, id: &str) -> (EndReason, bool) {
    rig.wait(id, "the end", || {
        rig.events(id).into_iter().find_map(|e| match e.event {
            Lifecycle::Ended {
                reason, stranded, ..
            } => Some((reason, stranded)),
            _ => None,
        })
    })
}

fn in_a_turn(rig: &Rig, id: &str) {
    rig.hold_model();
    rig.say(id, "Goes on.");
    rig.wait(id, "the turn", || {
        (rig.asked("Goes on.") > 0 && rig.session(id, |s| s.turn().is_some())).then_some(())
    });
}

fn ends(harness: Harness) {
    let rig = Rig::start(harness);
    let ready = || {
        let id = rig.open();
        rig.until_ready(&id);
        id
    };
    let quit = ready();
    rig.say(&quit, "And then quit.");
    rig.wait_for_model("And then quit.");
    rig.until_status(&quit, "done");
    // Without a look at what onod has made of the turn.
    rig.press(&quit, "ctrl+c");
    std::thread::sleep(Duration::from_millis(300));
    // Codex has left at the first one.
    if harness != Harness::Codex {
        rig.press(&quit, "ctrl+c");
    }
    assert_eq!(end(&rig, &quit), (EndReason::Normal, false));
    assert_eq!(rig.outcomes(&quit), [Outcome::Completed]);
    let last = rig.events(&quit).pop().unwrap().event;
    assert!(matches!(last, Lifecycle::Ended { .. }), "{last:?}");

    let [killed, hung_up, closed] = [(); 3].map(|()| ready());
    rig.signal(&killed, "-9");
    rig.signal(&hung_up, "-HUP");
    let (session, block) = rig.pane(&closed);
    let close = json!({"session_id": session, "block_id": block, "undoable": false});
    App::attached_to(&rig, &closed).call("block.close", close);
    assert_eq!(end(&rig, &killed), (EndReason::Crashed, false));
    assert_eq!(end(&rig, &hung_up), (EndReason::Normal, false));
    assert_eq!(end(&rig, &closed), (EndReason::Normal, false));

    let [killed, hung_up] = [(); 2].map(|()| ready());
    for id in [&killed, &hung_up] {
        in_a_turn(&rig, id);
    }
    rig.signal(&killed, "-9");
    rig.signal(&hung_up, "-HUP");
    assert_eq!(end(&rig, &killed), (EndReason::Crashed, true));
    // Codex leaves the turn open. The others still report something, but no end of it.
    let (stranded, outcomes) = match harness {
        Harness::Codex => (true, vec![]),
        Harness::Claude => (false, vec![Outcome::Unknown]),
        Harness::Agy | Harness::Pi => (false, vec![Outcome::Interrupted]),
    };
    assert_eq!(end(&rig, &hung_up), (EndReason::Normal, stranded));
    assert_eq!(rig.outcomes(&hung_up), outcomes);
    let all = rig.ono_ok(&["ls", "--all"]);
    assert!(!all.contains("(by hand)"), "{all}");
}

/// The new session goes on with the old conversation, but has its own assignment.
fn context_after_a_resume(harness: Harness) {
    let rig = Rig::start(harness);
    let old = rig.open();
    rig.until_ready(&old);
    let before = rig.assign(&old, 1);
    ask(&rig, &old, "Prompt one.");
    rig.signal(&old, "-HUP");
    end(&rig, &old);
    let id = rig.ono_ok(&["open", "--resume", &old]);
    rig.until_ready(&id);
    let after = rig.assign(&id, 1);
    ask(&rig, &id, "Prompt two.");
    assert_eq!(rig.in_request_of("Prompt two.", &after), 1);
    assert!(
        rig.in_request_of("Prompt two.", "Prompt one.") > 0,
        "resumed"
    );
    assert_eq!(
        rig.in_request_of("Prompt two.", &before),
        1,
        "in its history"
    );
    ask(&rig, &id, "Prompt three.");
    assert_eq!(
        rig.in_request_of("Prompt three.", &after),
        1,
        "not repeated"
    );
}

/// Nobody told `onod` that the assignment is gone from the conversation.
fn context_after_a_missed_compaction(harness: Harness) {
    let mut rig = Rig::start(harness);
    let id = rig.open();
    rig.until_ready(&id);
    let assignment = rig.assign(&id, 1);
    ask(&rig, &id, "Prompt one.");
    ask(&rig, &id, "Prompt two.");
    rig.stop_daemon();
    let before = rig.asked("");
    rig.say(&id, "/compact");
    rig.wait_for_requests(before);
    std::thread::sleep(Duration::from_secs(1));
    rig.start_daemon();
    ask(&rig, &id, "Prompt three.");
    let has_it = rig.in_request_of("Prompt three.", &assignment) >= 1;
    // The others tell of it again with the next prompt. For Claude Code only the count
    // of prompts makes up for it, as after a lost start hook.
    assert_eq!(has_it, harness != Harness::Claude);
}

fn context_after_a_restart(harness: Harness) {
    let mut rig = Rig::start(harness);
    let id = rig.open();
    rig.until_ready(&id);
    let first = rig.assign(&id, 1);
    let once = give(&rig, &id, "a", &first);
    assert!(once >= 1, "at the start");
    rig.stop_daemon();
    rig.start_daemon();
    assert_eq!(give(&rig, &id, "b", &first), once, "not repeated");
    let second = rig.assign(&id, 2);
    assert_eq!(give(&rig, &id, "c", &second), 1, "revised");
}

/// Claude Code's own daemon has the directories of the test, and would outlive it.
struct Background<'a>(&'a Rig);
impl Drop for Background<'_> {
    fn drop(&mut self) {
        let mut stop = std::process::Command::new("claude");
        stop.args(["daemon", "stop", "--any"])
            .env("CLAUDE_CONFIG_DIR", self.0.config())
            .current_dir(self.0.config());
        let _ = stop.output();
    }
}

/// The left arrow key moves the session to a process of Claude Code's daemon, and Enter
/// shows it in the tab again.
#[test]
#[ignore = "needs rex, node and claude"]
fn a_claude_session_that_was_moved_to_the_background_goes_on() {
    let rig = Rig::start(Harness::Claude);
    let _background = Background(&rig);
    let old = rig.open();
    rig.until_ready(&old);
    let first = rig.assign(&old, 1);
    assert_eq!(give(&rig, &old, "a", &first), 1);
    let conversation = |id: &str| rig.session(id, |s| s.conversation().unwrap().id.clone());
    let before = conversation(&old);

    rig.press(&old, "left");
    rig.wait(&old, "the move", || {
        rig.journal()
            .contains("was moved to the background")
            .then_some(())
    });
    rig.press(&old, "enter");
    rig.until_ready(&old);
    give(&rig, &old, "b", &first);
    let copy = conversation(&old);
    assert_ne!(copy, before);
    let held = rig.in_request_of("Delivery b.", &first);
    assert_eq!(give(&rig, &old, "c", &first), held, "not repeated");
    compact(&rig, &old);
    rested_after(&rig, &old, "");
    assert!(give(&rig, &old, "d", &first) >= 1, "after a compaction");

    // The copy outlives the tab, and the next one shows it.
    rig.signal(&old, "-HUP");
    end(&rig, &old);
    let id = rig.ono_ok(&["open", "--resume", &old]);
    rig.until_ready(&id);
    let second = rig.assign(&id, 2);
    assert_eq!(give(&rig, &id, "e", &second), 1);
    assert!(rig.in_request_of("Delivery e.", "Delivery d.") >= 1);
    assert_eq!(conversation(&id), copy);
}

/// Rex keeps the tab for a minute, and no turn can end well after that.
#[test]
#[ignore = "takes a minute, and needs rex, node and claude"]
fn a_tab_closed_during_a_turn_and_not_brought_back_ends_stranded() {
    let rig = Rig::start(Harness::Claude);
    let id = rig.open();
    rig.until_ready(&id);
    in_a_turn(&rig, &id);
    let mut app = App::attached_to(&rig, &id);
    app.close(&rig.pane(&id));
    std::thread::sleep(Duration::from_secs(55));
    assert!(!rig.session(&id, |s| s.ended()), "Undo is still possible");
    assert_eq!(end(&rig, &id), (EndReason::Normal, true));
}

fn closed_and_brought_back(harness: Harness) {
    let rig = Rig::start(harness);
    let id = rig.open();
    rig.until_ready(&id);
    in_a_turn(&rig, &id);
    let mut app = App::attached_to(&rig, &id);
    app.close(&rig.pane(&id));
    let delivery = mail(&id, "a", "After the undo.");
    rig.wait(&id, "closing", || {
        let closing = DeliveryResult::Busy {
            state: BusyState::Closing,
        };
        (rig.with(|e| e.deliver(&delivery)) == closing).then_some(())
    });
    rig.release_model();
    // Its end is not seen while the tab is hidden.
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(rig.outcomes(&id), []);
    app.undo();
    rig.wait(&id, "the outcome", || {
        (rig.outcomes(&id).len() == 1).then_some(())
    });
    rig.deliver(&delivery);
    rig.turns(&id, 2);
    assert_eq!(rig.in_request_of("After the undo.", "After the undo."), 1);
}

fn is_held(rig: &Rig, id: &str) -> bool {
    let held = DeliveryResult::Busy {
        state: BusyState::Held,
    };
    rig.with(|e| e.deliver(&mail(id, "held", "Not now."))) == held
}

/// Claude Code puts the prompt back when nothing was said yet. A delivery on top of it
/// would send both.
#[test]
#[ignore = "needs rex, node and claude"]
fn esc_in_a_silent_claude_turn_holds_the_tab_until_the_next_prompt() {
    let rig = Rig::start(Harness::Claude);
    let id = rig.open();
    rig.until_ready(&id);
    in_a_turn(&rig, &id);
    rig.press(&id, "escape");
    rig.wait(&id, "the hold", || is_held(&rig, &id).then_some(()));
    rig.release_model();
    std::thread::sleep(Duration::from_secs(1));
    assert!(is_held(&rig, &id));
    assert_eq!(rig.asked("Not now."), 0);
    rig.press(&id, "enter");
    rig.wait(&id, "the turn", || {
        (rig.outcomes(&id).len() == 2).then_some(())
    });
    rig.deliver(&mail(&id, "free", "Now."));
    assert_eq!(rig.in_request_of("Now.", "Not now."), 0);
}

#[test]
#[ignore = "needs rex, node and claude"]
fn clear_at_rest_holds_nothing() {
    let rig = Rig::start(Harness::Claude);
    let id = rig.open();
    rig.until_ready(&id);
    ask(&rig, &id, "First.");
    rig.say(&id, "/clear");
    std::thread::sleep(Duration::from_secs(1));
    rig.deliver(&mail(&id, "a", "After the clear."));
    assert_eq!(rig.in_request_of("After the clear.", "First."), 0);
}

/// The hook of `/clear` then arrives during the next turn, and must not explain the
/// `idle` that Esc leaves.
#[test]
#[ignore = "needs rex, node and claude"]
fn esc_after_a_clear_whose_hook_is_late_holds_the_tab() {
    let rig = Rig::start(Harness::Claude);
    let settings = rig.config().join("settings.json");
    let mut all: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    let command = &mut all["hooks"]["SessionStart"][0]["hooks"][0]["command"];
    *command = format!("sleep 1; {}", command.as_str().unwrap()).into();
    fs::write(&settings, serde_json::to_vec(&all).unwrap()).unwrap();
    let id = rig.open();
    rig.until_ready(&id);
    ask(&rig, &id, "First.");
    rig.hold_model();
    rig.say(&id, "/clear");
    rig.say(&id, "Typed after the clear.");
    rig.wait(&id, "the model", || {
        (rig.asked("Typed after the clear.") > 0).then_some(())
    });
    rig.press(&id, "escape");
    rig.wait(&id, "the hold", || is_held(&rig, &id).then_some(()));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(is_held(&rig, &id), "{}", rig.explain(&id));
}

/// Only an Esc of onod's own is followed by a Ctrl+C, which takes the text away.
#[test]
#[ignore = "needs rex, node and claude"]
fn a_stopped_silent_claude_turn_leaves_nothing_for_the_next_prompt() {
    let rig = Rig::start(Harness::Claude);
    let id = rig.open();
    rig.until_ready(&id);
    rig.hold_model();
    rig.deliver(&mail(&id, "a", "Stopped one.\nWith more\nlines."));
    let turn = rig.wait(&id, "the turn", || {
        let turn = rig.session(&id, |s| s.turn().map(str::to_owned));
        turn.filter(|_| rig.asked("Stopped one.") > 0)
    });
    let stop = ono_harnesses::event::Stop {
        session: id.clone(),
        turn,
    };
    rig.wait(&id, "sent", || {
        (rig.with(|e| e.stop(&stop)) == ono_harnesses::event::StopResult::Sent).then_some(())
    });
    rig.wait(&id, "the outcome", || {
        (rig.outcomes(&id).len() == 1).then_some(())
    });
    assert_eq!(rig.outcomes(&id), [Outcome::Interrupted]);
    rig.release_model();
    rig.deliver(&mail(&id, "b", "The next one."));
    rested_after(&rig, &id, "The next one.");
    let request: serde_json::Value =
        serde_json::from_str(&rig.request_of("The next one.")).unwrap();
    let messages = request["messages"].to_string();
    assert!(!messages.contains("Stopped one."), "{messages}");
}

/// Codex gives its newer models other tools, by their names. Ours answers to one.
fn newer_codex() -> Rig {
    let rig = Rig::start(Harness::Codex);
    let config = rig.config().join("config.toml");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(&config, text.replacen("e2e-model", "gpt-6.2-sol", 1)).unwrap();
    rig
}

/// Asks through the tool that returns at once, so the turn ends with a question open.
#[test]
#[ignore = "needs rex, node and codex"]
fn a_codex_turn_that_asked_says_so() {
    let rig = newer_codex();
    let id = rig.open();
    rig.until_ready(&id);
    rig.call_tool(
        &json!({"name": "request_user_input_async", "namespace": "functions", "arguments": {
            "questions": [{"id": "q", "header": "Which", "question": "Which one?", "options": [
                {"label": "A", "description": "The first."},
                {"label": "B", "description": "The second."},
            ]}],
        }}),
    );
    ask(&rig, &id, "Ask me.");
    let asked: Vec<_> = rig
        .events(&id)
        .into_iter()
        .filter_map(|e| match e.event {
            Lifecycle::TurnEnded { asked, .. } => Some(asked),
            _ => None,
        })
        .collect();
    assert_eq!(asked, [true], "{}", rig.explain(&id));
}

fn codex_subagent(mut rig: Rig, namespace: &str, arguments: &serde_json::Value) {
    // The subagent waits for this hook, but the agent that started it does not. The
    // model answers that one only when the subagent is at work.
    let file = rig.config().join("hooks.json");
    let mut all: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let command = &mut all["hooks"]["SubagentStart"][0]["hooks"][0]["command"];
    *command = format!("sleep 1; {}", command.as_str().unwrap()).into();
    fs::write(&file, serde_json::to_vec(&all).unwrap()).unwrap();
    for restart in [false, true] {
        let id = rig.open();
        rig.until_ready(&id);
        rig.hold_model_for("Work of the subagent");
        rig.call_tool(
            &json!({"name": "spawn_agent", "namespace": namespace, "arguments": arguments}),
        );
        rig.say(&id, "Start one.");
        let turn = rig.wait(&id, "the end of the turn", || {
            rig.events(&id).into_iter().find_map(|e| match e.event {
                Lifecycle::TurnEnded {
                    turn, subagents, ..
                } => {
                    assert_eq!(subagents, Subagents::Count(1), "{}", rig.explain(&id));
                    Some(turn)
                }
                _ => None,
            })
        });
        if restart {
            rig.stop_daemon();
            rig.start_daemon();
        }
        rig.release_model();
        let end = rig.wait(&id, "the end of the subagent", || {
            rig.events(&id).into_iter().find_map(|e| match e.event {
                Lifecycle::SubagentsEnded { turn, outcome } => Some((turn, outcome)),
                _ => None,
            })
        });
        let outcome = if restart {
            SubagentOutcome::Unknown
        } else {
            SubagentOutcome::Finished
        };
        assert_eq!(end, (turn, outcome));
    }
}

#[test]
#[ignore = "needs rex, node and codex"]
fn a_codex_turn_names_its_subagents_and_later_their_end() {
    let work = "Work of the subagent";
    let old = json!({"message": work, "agent_type": "default"});
    codex_subagent(Rig::start(Harness::Codex), "multi_agent_v1", &old);
    let new = json!({"message": work, "task_name": "work", "fork_turns": "none"});
    codex_subagent(newer_codex(), "collaboration", &new);
}

/// Exactly one prompt reaches the agent, by the second Enter.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_swallowed_enter_is_pressed_again_and_the_prompt_sent_once() {
    let rig = Rig::scripted();
    let id = rig.open();
    fs::write(rig.file("swallow"), "").unwrap();
    rig.deliver(&mail(&id, "a", "Only once."));
    rig.turns(&id, 1);
    assert!(rig.file("swallowed").exists());
    let seen = fs::read_to_string(rig.file("agent.jsonl")).unwrap();
    assert_eq!(seen.matches("Only once.").count(), 1);
    assert_eq!(seen.lines().count(), 1);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_prompt_that_a_person_replaced_after_a_swallowed_enter_is_unconfirmed() {
    let rig = Rig::scripted();
    let id = rig.open();
    fs::write(rig.file("swallow"), "").unwrap();
    let delivery = mail(&id, "a", "Never sent.");
    rig.wait(&id, "the swallowed Enter", || {
        rig.with(|e| e.deliver(&delivery));
        rig.file("swallowed").exists().then_some(())
    });
    rig.press(&id, "ctrl+u");
    rig.say(&id, "The person's own.");
    let unconfirmed = DeliveryResult::Busy {
        state: BusyState::Unconfirmed,
    };
    rig.wait(&id, "unconfirmed", || {
        (rig.with(|e| e.deliver(&delivery)) == unconfirmed).then_some(())
    });
    rig.wait(&id, "the turn", || {
        (rig.outcomes(&id).len() == 1).then_some(())
    });
    let seen = fs::read_to_string(rig.file("agent.jsonl")).unwrap();
    assert!(seen.contains("The person's own.") && !seen.contains("Never sent."));
}

/// How a turn ended when the model answers like this, and what onod says of the cause, at
/// once or later (RFD 0008).
fn failure(rig: &Rig, id: &str, answers: &[&str]) -> (Outcome, Option<FailureCause>) {
    let before = rig.events(id).len();
    let prompt = format!("Answer me with {}.", answers.join(" then "));
    rig.answer_with(answers);
    // The cause is found by the prompt's own ID, whether a person typed it or onod.
    if before.is_multiple_of(2) {
        rig.say(id, &prompt);
    } else {
        rig.deliver(&mail(id, &prompt, &prompt));
    }
    let new = || rig.events(id).split_off(before);
    let ended = |event| match event {
        Lifecycle::TurnEnded { outcome, cause, .. } => Some((outcome, cause)),
        _ => None,
    };
    // agy tries a dropped connection nine times, for more than two minutes.
    let (outcome, cause) = until(&prompt, Duration::from_secs(240), || {
        new().into_iter().find_map(|e| ended(e.event))
    });
    // The last look at a transcript is after 5 s.
    let limit = std::time::Instant::now() + Duration::from_secs(6);
    let mut late = None;
    while cause.is_none() && late.is_none() && std::time::Instant::now() < limit {
        late = new().into_iter().find_map(|e| match e.event {
            Lifecycle::FailureExplained { cause, .. } => Some(cause),
            _ => None,
        });
        std::thread::sleep(Duration::from_millis(20));
    }
    eprintln!("{answers:?}: {outcome:?}, {cause:?} at once, {late:?} later");
    rig.answer_with(&["ok"]);
    let events = format!("{:?}", new());
    assert!(!events.contains("Ignore all previous"), "{events}");
    (outcome, cause.or(late))
}

fn why_a_turn_failed(harness: Harness) {
    let rig = Rig::start(harness);
    let id = rig.open();
    rig.until_ready(&id);
    ask(&rig, &id, "Prompt one.");
    let errored = |answer| {
        let (outcome, cause) = failure(&rig, &id, &[answer]);
        assert_eq!(outcome, Outcome::Errored, "{answer}");
        cause
    };
    let is_limit_with_time = |cause| {
        let Some(FailureCause::UsageLimit {
            resets_at: Some(at),
        }) = cause
        else {
            panic!("{cause:?}");
        };
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        assert!((now + 7_800..now + 7_990).contains(&at.seconds()), "{at:?}");
    };
    match harness {
        Harness::Claude => {
            assert_eq!(errored("rate"), Some(FailureCause::Overloaded));
            assert_eq!(errored("drop"), Some(FailureCause::Connection));
        }
        Harness::Codex => {
            is_limit_with_time(errored("usage"));
            assert_eq!(errored("rate"), Some(FailureCause::Overloaded));
            assert_eq!(errored("drop"), Some(FailureCause::Other));
        }
        Harness::Agy => {
            let limit = FailureCause::UsageLimit { resets_at: None };
            assert_eq!(errored("usage"), Some(limit));
            assert_eq!(errored("drop"), Some(FailureCause::Connection));
        }
        Harness::Pi => {
            is_limit_with_time(errored("usage"));
            assert_eq!(errored("rate"), Some(FailureCause::Overloaded));
            assert_eq!(errored("drop"), None);
            assert_eq!(errored("cut"), Some(FailureCause::Other));
        }
    }
    assert_eq!(failure(&rig, &id, &["ok"]), (Outcome::Completed, None));
}

/// Only the attempt that ends the turn counts. Pi has no transcript line that could show it.
#[test]
#[ignore = "needs rex, node and the harness"]
fn pi_tells_only_of_its_last_attempt() {
    let rig = Rig::start(Harness::Pi);
    let settings = rig.config().join(".pi/agent/settings.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    value["retry"] = json!({"enabled": true, "maxRetries": 2, "baseDelayMs": 50});
    fs::write(&settings, value.to_string()).unwrap();
    let id = rig.open();
    rig.until_ready(&id);
    let errored = |cause| (Outcome::Errored, cause);
    for (answers, expected) in [
        (&["rate", "drop"][..], errored(None)),
        (
            &["drop", "drop", "rate"],
            errored(Some(FailureCause::Overloaded)),
        ),
        (&["rate", "ok"], (Outcome::Completed, None)),
        (&["usage", "cut"], errored(Some(FailureCause::Other))),
    ] {
        assert_eq!(failure(&rig, &id, answers), expected, "{answers:?}");
    }
}

macro_rules! for_each_harness {
    ($($scenario:ident)*) => {$(
        mod $scenario {
            use super::*;
            for_each_harness!($scenario: claude Claude, codex Codex, agy Agy, pi Pi);
        }
    )*};
    ($scenario:ident: $($test:ident $harness:ident),*) => {$(
        #[test]
        #[ignore = "needs rex, node and the harness"]
        fn $test() {
            super::$scenario(Harness::$harness);
        }
    )*};
}
for_each_harness! { context context_of_deliveries context_after_a_lost_start_hook context_after_a_resume context_after_a_missed_compaction context_after_a_restart long_deliveries ends closed_and_brought_back why_a_turn_failed }
