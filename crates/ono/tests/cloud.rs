//! From an MCP client to an agent's tab and back: the real ono-worker in `workerd`, the real
//! onod linked to it, and a Rex server of its own around a scripted agent.
//! Needs `rex`, Node and `pnpm install`. Nothing leaves this machine.
//!
//! The ignored ones have a real harness in the tab, with a stand-in for its model. They need the
//! harnesses on the `PATH`, as the programs themselves and not a version manager's shim:
//!
//!     cargo test -p ono --test cloud -- --ignored
#![cfg(unix)]
mod support;

use ono_harnesses::{
    Moment,
    event::{Harness, HostReport, Lifecycle, SettleAction},
};
use ono_rex::{MuxDriver, RexDriver, TabId};
use onod::decision::{Decision, Undecided};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    thread,
    time::{Duration, Instant},
};
use support::{
    Rig,
    team::{PATIENCE, Team, session},
    until,
};

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn agents_are_opened_prompted_supervised_stopped_and_deleted_over_mcp() {
    let team = Team::new();
    let boss = team.orchestrator();
    let worker = team.open("builder");
    // Both have been opened, and their `ready` is stored.
    team.until_acknowledged();
    // The project was assigned before the tab existed, so its first hook brings it.
    let started = fs::read_to_string(team.rig.file("started.txt")).unwrap();
    assert_eq!(started.matches("Keep builds green.").count(), 2);
    team.rig.until_told(session(&worker));

    team.prompt(&worker, "first", "build it");
    team.until_state(&worker, "first", "completed");
    team.until_given("[Supervision: completed] builder");
    team.until_acknowledged();
    assert_eq!(team.given("build it"), 1);
    // Only the orchestrator has to be told again, with the signal, of its new role.
    assert_eq!(team.given("Keep builds green."), 1);
    assert_eq!(team.given("Role: orchestrator"), 1);

    // The orchestrator is at rest again before the next signal, or it would only queue.
    team.until_status(&boss, "idle");
    team.prompt(&worker, "second", "HOLD on");
    team.until_status(&worker, "working");
    let args = json!({"agentId": worker, "submissionId": "prompt-second"});
    let stopped = team.cloud.tool("agents_cancel", &args);
    assert_eq!(stopped["stopped"], true, "{stopped}");
    team.finish();
    team.until_status(&worker, "idle");

    let args = json!({"agentId": boss, "mode": "archive"});
    let protected = team.cloud.refused("agents_delete", &args);
    assert_eq!(protected["code"], "forbidden", "{protected}");
    let other = team.open("other");
    for (agent, mode) in [(&worker, "archive"), (&other, "erase")] {
        let args = json!({"agentId": agent, "mode": mode});
        team.cloud.tool("agents_delete", &args);
    }
    until("both tabs to be gone", PATIENCE, || {
        let archived = team.rig.session(session(&worker), |s| s.ended());
        let known = |e: &mut onod::engine::Engine| Ok(e.log().session(session(&other)).is_ok());
        (archived && !team.rig.with(known)).then_some(())
    });
    team.until_status(&worker, "archived");
    until("the worker to forget the erased one", PATIENCE, || {
        let sessions = team.cloud.view()["sessions"].to_string();
        (!sessions.contains(session(&other))).then_some(())
    });

    // The conversation of the archived one goes on in another tab.
    let woken = team.cloud.tool("agents_wake", &json!({"agentId": worker}));
    let again = woken["agent"]["id"].as_str().unwrap();
    assert_ne!(again, worker);
    team.until_status(again, "idle");

    let mut nowhere = team.plan("nowhere");
    nowhere["workspace"] = json!("file://mac/no/such/directory");
    let error = team.cloud.refused("agents_create", &nowhere);
    assert!(error.to_string().contains("is not a directory"), "{error}");
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_prompt_whose_answer_is_lost_is_typed_once_and_its_events_come_again() {
    let mut team = Team::new();
    let boss = team.orchestrator();
    let worker = team.open("builder");
    team.until_acknowledged();

    // The prompt arrives and its whole turn is over, but the worker hears nothing of it.
    team.cloud.lose_answers();
    team.prompt(&worker, "lost", "build it");
    let id = session(&worker).to_owned();
    until("the turn to end", PATIENCE, || {
        let events = team.rig.events(&id);
        let ended =
            |e: &&ono_harnesses::event::Event| matches!(e.event, Lifecycle::TurnEnded { .. });
        events.iter().find(ended).map(drop)
    });
    assert_eq!(team.submission(&worker, "lost")["state"], "queued");
    assert_eq!(team.given(SIGNAL), 0);
    team.cloud.cut();
    team.cloud.mend();
    team.until_state(&worker, "lost", "completed");
    team.until_given("[Supervision: completed] builder");
    team.until_acknowledged();

    // With the host away a prompt waits, and a connection that breaks in mid-turn loses nothing.
    team.until_status(&boss, "idle");
    team.cloud.cut();
    team.prompt(&worker, "waiting", "HOLD on");
    assert_eq!(team.submission(&worker, "waiting")["state"], "queued");
    team.cloud.mend();
    team.until_given("HOLD on");
    team.cloud.cut();
    team.finish();
    until("the second turn to end", PATIENCE, || {
        team.rig.session(&id, |s| s.gate_open()).then_some(())
    });
    // onod starts again meanwhile, so all that it still has to say comes from its disk.
    team.rig.stop_daemon();
    team.rig.start_daemon();
    team.cloud.mend();
    team.until_state(&worker, "waiting", "completed");
    team.until_acknowledged();

    // The worker's own process can go as well.
    team.cloud.restart();
    team.cloud.until_online(true);
    team.prompt(&worker, "last", "and again");
    team.until_state(&worker, "last", "completed");
    until("all three signals", PATIENCE, || {
        (team.given("[Supervision: completed] builder") >= 3).then_some(())
    });
    team.until_acknowledged();
    for text in ["build it", "HOLD on", "and again"] {
        assert_eq!(team.given(text), 1, "{text}");
    }
    assert_eq!(team.given(SIGNAL), 3);
}

/// Of the window, as another client of Rex sees it.
fn tab_label(app: &RexDriver, rig: &Rig, id: &str) -> Option<String> {
    let tab = rig.session(id, |s| TabId(s.place().unwrap().tab.clone()));
    app.window(&tab).unwrap().unwrap().label
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_agent_and_its_tab_have_one_name_whoever_gives_it() {
    let team = Team::new();
    let app = RexDriver::new(team.rig.settings().rex);
    let _events = app.events().unwrap();
    let mut plan = team.plan("builder");
    plan["name"] = json!("Fix login");
    plan["emoji"] = json!("🔥");
    let made = team.cloud.tool("agents_create", &plan);
    let agent = made["agent"]["id"].as_str().unwrap().to_owned();
    let id = session(&agent);
    let until_label = |id: &str, label: &str| {
        until(label, PATIENCE, || {
            (tab_label(&app, &team.rig, id).as_deref() == Some(label)).then_some(())
        });
    };
    // It was there from the start, so there is nothing to wait for.
    assert_eq!(
        tab_label(&app, &team.rig, id).as_deref(),
        Some("🔥 Fix login")
    );
    team.until_status(&agent, "idle");

    let update = json!({"agentId": agent, "name": "Fix logout"});
    team.cloud.tool("agents_update", &update);
    until_label(id, "🔥 Fix logout");

    let at = team
        .rig
        .session(id, |s| TabId(s.place().unwrap().tab.clone()));
    let at = app.window(&at).unwrap().unwrap();
    app.label(&at.session, &at.window, Some("🧪 Test logout"))
        .unwrap();
    until("the agent's new name", PATIENCE, || {
        let found = team.cloud.tool("agents_get", &json!({"agentId": agent}))["agent"].clone();
        (found["name"] == "Test logout" && found["emoji"] == "🧪").then_some(())
    });
    until("the rename to be taken", PATIENCE, || {
        let is_taken = |s: &onod::delivery::Session| s.names().unwrap().untaken().is_none();
        team.rig.session(id, is_taken).then_some(())
    });
    assert_eq!(
        tab_label(&app, &team.rig, id).as_deref(),
        Some("🧪 Test logout")
    );

    // Without an emoji it is a new name for the same agent, which keeps its own.
    let revision = |tab: &TabId| app.window(tab).unwrap().unwrap().revision;
    let tab = team
        .rig
        .session(id, |s| TabId(s.place().unwrap().tab.clone()));
    let before = revision(&tab);
    app.label(&at.session, &at.window, Some("ono")).unwrap();
    until_label(id, "🧪 ono");
    let found = team.cloud.tool("agents_get", &json!({"agentId": agent}))["agent"].clone();
    assert_eq!(
        (&found["name"], &found["emoji"]),
        (&json!("ono"), &json!("🧪"))
    );
    until("the rename to be taken", PATIENCE, || {
        let is_done = |s: &onod::delivery::Session| {
            let names = s.names().unwrap();
            names.untaken().is_none() && names.stored().writing.is_none()
        };
        team.rig.session(id, is_done).then_some(())
    });
    assert_eq!(
        revision(&tab),
        before + 2,
        "the person's rename and one write"
    );

    // The next agent of the conversation goes on with that name.
    team.prompt(&agent, "first", "build it");
    team.until_state(&agent, "first", "completed");
    let args = json!({"agentId": agent, "mode": "archive"});
    team.cloud.tool("agents_delete", &args);
    // Until then the closed tab could come back.
    until("the end", PATIENCE, || {
        team.rig.session(id, |s| s.ended()).then_some(())
    });
    team.until_acknowledged();
    let woken = team.cloud.tool("agents_wake", &json!({"agentId": agent}));
    let woken = woken["agent"]["id"].as_str().unwrap().to_owned();
    assert_ne!(woken, agent);
    let label = tab_label(&app, &team.rig, session(&woken));
    assert_eq!(label.as_deref(), Some("🧪 ono"));
}

/// ono-otp has the limit, onod adds the frame and the contract, and Claude Code cuts off what is too long.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn the_longest_instructions_reach_an_orchestrator_with_the_contract() {
    const LIMIT: usize = 8_000;
    const END: &str = "The last line.";
    let team = Team::new();
    let boss = team.orchestrator();
    let update =
        |instructions: &str| json!({"projectId": team.project, "instructions": instructions});
    let empty = json!({"name": "Ono", "instructions": ""}).to_string();
    // The assignment escapes each of these.
    let mut longest = "</ono-assignment".repeat(400);
    longest += &"x".repeat(LIMIT - empty.len() - longest.len() - END.len());
    longest += END;
    let error = team
        .cloud
        .refused("projects_update", &update(&format!("x{longest}")));
    assert!(error.to_string().contains("8000 characters"), "{error}");
    team.cloud.tool("projects_update", &update(&longest));
    until("the assignment", PATIENCE, || {
        let has_it = |s: &onod::delivery::Session| {
            let assignment = s.context(&Moment::Start, false);
            assignment.is_some_and(|a| a.instructions == longest)
        };
        team.rig.session(session(&boss), has_it).then_some(())
    });

    // Only a prompt that a person types depends on the hook.
    team.rig.say(session(&boss), "by hand");
    team.until_given("by hand");
    let log = fs::read_to_string(team.rig.file("agent.jsonl")).unwrap();
    let seen: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(seen["prompt"], "by hand");
    for part in ["Orchestrator contract, from ono", END] {
        assert!(
            seen["context"].as_str().unwrap().contains(part),
            "{part}: {seen}"
        );
    }
}

/// ono-otp puts the texts together, so onod and the hooks need not know that there are several.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn instructions_for_a_role_reach_only_that_role_and_end_with_it() {
    const MERGE: &str = "Merge what is green.";
    const PUSH: &str = "Push to a branch.";
    let team = Team::new();
    let update = |field: &str, text: &str| {
        let args = json!({"projectId": team.project, field: text});
        team.cloud.tool("projects_update", &args);
    };
    let log = || fs::read_to_string(team.rig.file("agent.jsonl")).unwrap_or_default();
    let prompt = |agent: &str, request: &str| {
        team.prompt(agent, request, &format!("say {request}"));
        team.until_state(agent, request, "completed");
        let line = format!("say {request}");
        let log = log();
        log.lines()
            .find(|l| l.contains(&line))
            .unwrap_or_else(|| panic!("{line}: {log}"))
            .to_owned()
    };
    update("workerInstructions", PUSH);
    let boss = team.orchestrator();
    let worker = team.open("builder");
    let started = fs::read_to_string(team.rig.file("started.txt")).unwrap();
    assert_eq!(started.matches(PUSH).count(), 2, "both began as workers");
    team.rig.until_told(session(&worker));

    // The worker is not told again when only the orchestrator's text changes.
    update("orchestratorInstructions", MERGE);
    until("the orchestrator's text", PATIENCE, || {
        let has_it = |s: &onod::delivery::Session| {
            s.assignment()
                .is_some_and(|a| a.instructions.contains(MERGE))
        };
        team.rig.session(session(&boss), has_it).then_some(())
    });
    let bare = prompt(&worker, "first");
    assert!(!bare.contains("<ono-assignment"), "{bare}");
    team.until_given(MERGE);

    team.until_acknowledged();
    let before = log().lines().count();
    let role = json!({"projectId": team.project, "session": worker});
    team.cloud.tool("projects_orchestrate", &role);
    let demoted = prompt(&boss, "second");
    assert!(demoted.contains("Role: worker"), "{demoted}");
    assert!(demoted.contains(PUSH), "{demoted}");
    // The new orchestrator hears that this turn is over, and gets its assignment with that.
    let promoted = until("the first wake of the new orchestrator", PATIENCE, || {
        let log = log();
        let mut later = log.lines().skip(before);
        later
            .find(|l| l.contains("Role: orchestrator"))
            .map(str::to_owned)
    });
    assert!(promoted.contains(MERGE), "{promoted}");
    assert!(!promoted.contains(PUSH), "{promoted}");
    assert!(!demoted.contains(MERGE), "{demoted}");
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_prompt_whose_hook_comes_after_onod_gave_up_is_delivered_without_a_person() {
    let team = Team::new();
    let agent = team.open("builder");
    let unresolved = || team.cloud.view()["unresolved"].as_array().unwrap().len();
    team.prompt(&agent, "slow", "LATE build it");
    until("the question to a person", PATIENCE, || {
        (unresolved() == 1).then_some(())
    });
    fs::write(team.rig.file("go"), "").unwrap();
    until("the late prompt to count", PATIENCE, || {
        (unresolved() == 0).then_some(())
    });
    team.prompt(&agent, "next", "something else");
    team.until_state(&agent, "next", "completed");
    assert_eq!(
        (team.given("LATE build it"), team.given("something else")),
        (1, 1)
    );
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_draft_keeps_a_message_waiting_and_is_not_touched() {
    let team = Team::new();
    let agent = team.open("builder");
    let (session, block) = team.rig.pane(session(&agent));
    let typed = team
        .rig
        .rex(&["send", "-s", &session, "-b", &block, "my own draft"]);
    assert!(typed.status.success(), "{typed:?}");
    let shows_draft = || {
        let screen = team.rig.screen_of(&(session.clone(), block.clone()));
        screen.contains("my own draft").then_some(())
    };
    until("the draft", PATIENCE, shows_draft);
    let waits = || team.cloud.view()["waits"].as_array().unwrap().clone();
    team.prompt(&agent, "first", "build it");
    let wait = until("the wait to be shown", PATIENCE, || waits().pop());
    assert_eq!(wait["reason"], "composer", "{wait}");
    assert!(shows_draft().is_some());
    assert_eq!(team.given("build it"), 0);

    let pane = (session.clone(), block.clone());
    team.rig.press_in(&pane, "ctrl+u");
    team.until_state(&agent, "first", "completed");
    assert_eq!(team.given("build it"), 1);
    until("the wait to be over", PATIENCE, || {
        waits().is_empty().then_some(())
    });
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_unconfirmed_prompt_stays_in_the_way_until_a_person_settles_and_clears_it() {
    let mut team = Team::new();
    let agent = team.open("builder");
    let id = session(&agent).to_owned();
    team.rig.pane(&id);
    // The Enter goes nowhere, and onod is gone before it could press another.
    fs::write(team.rig.file("swallow"), "").unwrap();
    team.prompt(&agent, "stuck", "build it");
    until("the swallowed Enter", PATIENCE, || {
        team.rig.file("swallowed").exists().then_some(())
    });
    team.rig.stop_daemon();
    team.rig.start_daemon();
    let mut settle = until("the question to a person", PATIENCE, || {
        let view = team.cloud.view();
        Some(view["unresolved"].as_array().unwrap().first()?["key"].clone())
    });
    assert_eq!(settle["session"], id, "{settle}");
    settle["action"] = json!("read");
    team.cloud.decide("/api/settle", &settle);

    // The text is still in the composer. That survives every reconnect.
    let uncleared = || team.cloud.view()["uncleared"].as_array().unwrap().clone();
    until("the dirty tab", PATIENCE, || {
        (uncleared().len() == 1).then_some(())
    });
    team.cloud.cut();
    team.cloud.mend();
    team.prompt(&agent, "next", "something else");
    team.until_acknowledged();
    let [tab] = &uncleared()[..] else {
        panic!("{:?}", uncleared());
    };
    assert_eq!(team.submission(&agent, "next")["state"], "queued");
    assert_eq!(team.given("something else"), 0);

    // The clear deletes the text itself.
    team.cloud.decide("/api/clear", &tab["clear"]);
    team.until_state(&agent, "next", "completed");
    assert!(uncleared().is_empty());
    assert_eq!(
        (team.given("build it"), team.given("something else")),
        (0, 1)
    );
}

/// The real `ono`, onod, worker and Rex. Only the administrator is played, as no test can be one.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_person_settles_an_unconfirmed_prompt_with_ono_and_an_agent_cannot() {
    let mut team = Team::new();
    let agent = team.open("builder");
    let id = session(&agent).to_owned();
    team.rig.pane(&id);
    let ono = |rig: &Rig, args: &[&str]| {
        let output = rig.command(args).output().unwrap();
        let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        // 2 is for a decision that waits for an administrator.
        assert_eq!(
            output.status.code() == Some(2),
            text.contains("Nothing is settled yet")
        );
        (output.status.success(), text)
    };
    let (is_ok, text) = ono(&team.rig, &["settle", &id, "--read", "--no-sudo"]);
    assert!(!is_ok && text.contains("there is no prompt to"), "{text}");
    let (is_ok, text) = ono(&team.rig, &["settle", "nobody", "--read", "--no-sudo"]);
    assert!(!is_ok && text.contains("no such session"), "{text}");

    fs::write(team.rig.file("swallow"), "").unwrap();
    team.prompt(&agent, "stuck", "build it");
    until("the swallowed Enter", PATIENCE, || {
        team.rig.file("swallowed").exists().then_some(())
    });
    team.rig.stop_daemon();
    team.rig.start_daemon();
    let unresolved = || team.cloud.view()["unresolved"].as_array().unwrap().clone();
    let open = until("the question to a person", PATIENCE, || unresolved().pop());
    let attempt = open["key"]["attempt"].as_str().unwrap();

    let read = ["settle", &id, "--read", "--no-sudo"];
    let (is_ok, text) = ono(&team.rig, &read);
    for part in [
        "Nothing is settled yet",
        "sudo -k /bin/sh",
        "| build it",
        attempt,
    ] {
        assert!(!is_ok && text.contains(part), "{part}: {text}");
    }
    assert_eq!(
        unresolved().len(),
        1,
        "without an administrator nothing changes"
    );

    // What the printed command writes, but where this rig's onod looks for it.
    let approve = |action: SettleAction| {
        let prompt: Undecided = serde_json::from_value(open.clone()).unwrap();
        let file = team.rig.settings().decisions.file().to_owned();
        fs::write(&file, json!(Decision::new(&prompt, action)).to_string()).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    };
    approve(SettleAction::Release);
    let (_, text) = ono(&team.rig, &read);
    assert!(text.contains("Nothing is settled yet"), "{text}");
    assert_eq!(unresolved().len(), 1, "that approval is for another answer");
    approve(SettleAction::Read);
    let (is_ok, text) = ono(&team.rig, &read);
    assert!(
        is_ok && text.contains("settled: the agent has the prompt"),
        "{text}"
    );
    assert!(unresolved().is_empty());
    let (is_ok, text) = ono(&team.rig, &read);
    assert!(!is_ok && text.contains("there is no prompt to"), "{text}");
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_open_that_onod_did_not_see_the_end_of_is_answered_once_it_knows() {
    let mut team = Team::new();
    let plan = team.plan("late");
    let Team { rig, cloud, .. } = &mut team;
    let asked = Instant::now();
    let agent = thread::scope(|scope| {
        let created = scope.spawn(|| cloud.tool("agents_create", &plan));
        until("the open to be written down", PATIENCE, || {
            rig.requests().contains(r#""opening""#).then_some(())
        });
        // Rex has been asked, and onod is gone before it can store the answer.
        rig.stop_daemon();
        assert!(
            rig.requests().contains(r#""opening""#),
            "{}",
            rig.requests()
        );
        let view = cloud.view();
        assert_eq!(view["sessions"][0]["status"], "starting", "{view}");
        rig.start_daemon();
        let agent = created.join().unwrap()["agent"]["id"].clone();
        // The call gives up waiting for onod after 30 seconds, and then it works too.
        assert!(asked.elapsed() < Duration::from_secs(25), "no answer");
        agent
    });
    team.until_status(agent.as_str().unwrap(), "idle");
    let sessions = team.rig.with(|e| Ok(e.sessions()));
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert_eq!(team.cloud.view()["sessions"].as_array().unwrap().len(), 1);
}

const SIGNAL: &str = "[Supervision: completed] builder";

/// The orchestrator and its worker are both the real `agy`.
#[test]
#[ignore = "needs rex, node and agy"]
fn a_supervised_agy_reports_its_turns_and_takes_a_prompt_after_a_cancel() {
    let team = Team::of(Rig::start(Harness::Agy));
    let rig = &team.rig;
    let boss = team.orchestrator();
    let worker = team.open("builder");
    let look = || {
        let found = team.cloud.tool("agents_get", &json!({"agentId": worker}))["agent"].clone();
        assert_eq!(found["harness"], "agy", "{found}");
        found["status"].as_str().unwrap().to_owned()
    };
    let until_status = |status: &str| {
        until(&format!("agy to be {status}"), PATIENCE, || {
            let now = look();
            assert!(matches!(&*now, "idle" | "working"), "{now}");
            (now == status).then_some(())
        });
    };

    // The end of a turn reaches the orchestrator's own model. Its status is right all the while.
    rig.hold_model_for("Build it.");
    team.prompt(&worker, "first", "Build it.");
    until_status("working");
    rig.wait_for_model("Build it.");
    let looked = Instant::now();
    while looked.elapsed() < Duration::from_secs(5) {
        assert_eq!(look(), "working");
        thread::sleep(Duration::from_millis(100));
    }
    // agy can say `blocked` while it starts slowly, and that is a signal too.
    assert_eq!(rig.asked(SIGNAL), 0);
    rig.hold_model_for(SIGNAL);
    team.until_state(&worker, "first", "completed");
    until_status("idle");
    // Both agents ask the same model. The one that is busy with the signal is the orchestrator.
    rig.wait_for_model(SIGNAL);
    team.until_status(&boss, "working");
    let looked = Instant::now();
    while looked.elapsed() < Duration::from_secs(2) {
        assert_eq!(look(), "idle");
        thread::sleep(Duration::from_millis(100));
    }
    team.until_status(&boss, "working");
    rig.release_model();
    team.until_status(&boss, "idle");

    // The model still says nothing when the turn is over, so it was the cancel that ended it.
    rig.hold_model_for("Never finish this.");
    team.prompt(&worker, "second", "Never finish this.");
    until_status("working");
    rig.wait_for_model("Never finish this.");
    let args = json!({"agentId": worker, "submissionId": "prompt-second"});
    let stopped = team.cloud.tool("agents_cancel", &args);
    assert_eq!(stopped["stopped"], true, "{stopped}");
    until_status("idle");
    team.until_state(&worker, "second", "failed");
    let second = team.submission(&worker, "second");
    assert_eq!(second["error"]["code"], "interrupted", "{second}");
    rig.release_model();

    // `turn` is refused by an agent that cannot take it at once.
    let args = json!({
        "agentId": worker, "requestId": "prompt-third", "text": "Now this.", "delivery": "turn",
    });
    team.cloud.tool("agents_prompt", &args);
    team.until_state(&worker, "third", "completed");
    until_status("idle");
    assert!(rig.asked("Now this.") > 0);
    team.until_acknowledged();
}

impl Team {
    /// A person says who may read transcripts on this machine.
    fn export_history(&self, to: &Value) {
        let file = self.rig.settings().state.join("config.json");
        let text = fs::read_to_string(&file).unwrap();
        let mut config: Value = serde_json::from_str(&text).unwrap();
        config["history"] = to.clone();
        fs::write(file, config.to_string()).unwrap();
    }
    /// The turn that took this prompt, as a supervision message names it.
    fn turn(&self, agent: &str, request: &str) -> String {
        self.until_state(agent, request, "completed");
        let links = self.rig.session(session(agent), |s| {
            let links = s.links().filter_map(|report| match report {
                HostReport::TurnLinked { key, turn } => Some((key.message, turn)),
                _ => None,
            });
            links.collect::<Vec<_>>()
        });
        let is_its = |(message, _): &&(String, String)| message.contains(request);
        links.iter().find(is_its).unwrap().1.clone()
    }
    fn history(&self, agent: &str, more: &Value) -> Value {
        let mut args = json!({"agentId": agent});
        for (field, value) in more.as_object().unwrap() {
            args[field] = value.clone();
        }
        self.cloud.tool("agents_history", &args)
    }
}
/// What was said, without what only some harnesses write down.
fn said(page: &Value) -> Vec<(&str, &str)> {
    let items = page["items"].as_array().unwrap().iter();
    let text = |item: &'_ Value| item["text"].is_string();
    let items = items.filter(|item| text(item));
    items
        .map(|item| {
            (
                item["kind"].as_str().unwrap(),
                item["text"].as_str().unwrap(),
            )
        })
        .collect()
}

/// `onod` reads the file that the agent wrote, and the worker passes on what was asked for.
fn a_turn_is_read_over_mcp(team: &Team) {
    let agent = team.create("reader", &json!({}));
    team.until_rested(&agent);
    // Nobody has said anything about transcripts on this machine, so they can be read.
    until("the connection for transcripts", PATIENCE, || {
        let page = team
            .cloud
            .attempt("agents_history", &json!({"agentId": agent}));
        page["isError"].is_null().then_some(())
    });

    team.prompt(&agent, "first", "Say something.");
    let first = team.turn(&agent, "first");
    team.prompt(&agent, "second", "And something else.");
    let second = team.turn(&agent, "second");
    assert_ne!(first, second);
    let of = |prompt| vec![("user", prompt), ("assistant", "ok reply")];
    for (turn, request, prompt) in [
        (&first, "first", "Say something."),
        (&second, "second", "And something else."),
    ] {
        let page = team.history(&agent, &json!({"turnId": turn}));
        assert_eq!(said(&page), of(prompt), "{page}");
        assert!(page["partial"].is_null(), "{page}");
        let submission = format!("mac:prompt-{request}");
        assert_eq!(page["items"][0]["submissionId"], submission, "{page}");
        for item in page["items"].as_array().unwrap() {
            assert_eq!(item["turnId"], **turn, "{page}");
        }
        // A supervision message has only the number.
        let (_, number) = turn.rsplit_once(':').unwrap();
        assert_eq!(team.history(&agent, &json!({"turnId": number})), page);
    }

    // Page by page from the end it is the same text.
    let whole = team.history(&agent, &json!({"limit": 200}));
    let all = said(&whole);
    let end = [of("Say something."), of("And something else.")].concat();
    assert!(all.ends_with(&end), "{whole}");
    assert!(!whole.to_string().contains("a private thought"));
    let (mut items, mut cursor) = (vec![], json!({"limit": 1}));
    loop {
        let page = team.history(&agent, &cursor);
        items.extend(page["items"].as_array().unwrap().iter().rev().cloned());
        let Some(next) = page["nextCursor"].as_str() else {
            break;
        };
        cursor = json!({"limit": 1, "cursor": next});
    }
    items.reverse();
    assert_eq!(json!(items), whole["items"]);

    let args = json!({"agentId": agent, "turnId": "no-such-turn"});
    let error = team.cloud.refused("agents_history", &args);
    assert_eq!(error["code"], "turnUnmapped", "{error}");

    // An agent reads the same, until a person turns that off. Then the person still can.
    let args = json!({"agentId": agent, "limit": 200});
    let as_agent = || team.cloud.attempt_as_agent("agents_history", &args);
    let page = as_agent();
    assert_eq!(page["structuredContent"]["items"], whole["items"], "{page}");
    let is_refused = |answer: &Value| {
        let code = answer["structuredContent"]["error"]["code"].as_str();
        code.is_some_and(|code| ["forbidden", "agentUnavailable"].contains(&code))
    };
    team.export_history(&json!({"mcp": false}));
    let answer = as_agent();
    assert!(is_refused(&answer), "{answer}");
    assert_eq!(team.cloud.tool("agents_history", &args), whole);
    team.export_history(&json!({"viewer": false, "mcp": false}));
    for answer in [as_agent(), team.cloud.attempt("agents_history", &args)] {
        assert!(is_refused(&answer), "{answer}");
    }
    team.prompt(&agent, "third", "Go on.");
    team.until_state(&agent, "third", "completed");
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_transcript_is_read_when_asked_for_and_allowed() {
    a_turn_is_read_over_mcp(&Team::new());
}
#[test]
#[ignore = "needs rex, node and claude"]
fn a_transcript_of_claude_code_is_read() {
    a_turn_is_read_over_mcp(&Team::of(Rig::start(Harness::Claude)));
}
#[test]
#[ignore = "needs rex, node and codex"]
fn a_transcript_of_codex_is_read() {
    a_turn_is_read_over_mcp(&Team::of(Rig::start(Harness::Codex)));
}
#[test]
#[ignore = "needs rex, node and agy"]
fn a_transcript_of_agy_is_read() {
    a_turn_is_read_over_mcp(&Team::of(Rig::start(Harness::Agy)));
}
#[test]
#[ignore = "needs rex, node and pi"]
fn a_transcript_of_pi_is_read() {
    a_turn_is_read_over_mcp(&Team::of(Rig::start(Harness::Pi)));
}

/// The line of an adoption is one for transcripts too (RFD 0003).
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_transcript_of_an_adopted_agent_begins_with_the_adoption() {
    let team = Team::new();
    let pane = team.rig.shell();
    let id = team.rig.start_in(&pane, "");
    team.rig.say(&id, "my private words");
    team.rig.turns(&id, 1);
    let agent = format!("mac:{id}");
    until("the agent to be offered", PATIENCE, || {
        let args = json!({"agentId": agent});
        let adopted = team.cloud.attempt("agents_adopt", &args);
        adopted["isError"].is_null().then_some(())
    });
    team.until_status(&agent, "idle");
    team.prompt(&agent, "first", "Say something.");
    let turn = team.turn(&agent, "first");
    for asked in [json!({}), json!({"turnId": turn})] {
        let page = team.history(&agent, &asked);
        let expected = [("user", "Say something."), ("assistant", "ok reply")];
        assert_eq!(said(&page), expected, "{page}");
    }
}

/// The model and the effort in the agent's own request with this prompt.
fn thought(rig: &Rig, prompt: &str) -> (Value, Value) {
    // One for a title has the prompt as well, and can come first. It offers no tools.
    let request: Value = until(prompt, PATIENCE, || {
        let request = rig.request_of(prompt);
        let own = request.contains(r#""tools":[{"#);
        own.then(|| serde_json::from_str(&request).unwrap())
    });
    let effort = match rig.harness() {
        Harness::Claude => &request["output_config"]["effort"],
        Harness::Codex => &request["reasoning"]["effort"],
        Harness::Agy => &request["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        Harness::Pi => &request["thinking"]["budget_tokens"],
    };
    (request["model"].clone(), effort.clone())
}

impl Team {
    /// Codex asks a person about new hooks, in every new home.
    fn until_rested(&self, agent: &str) {
        self.rig.until_ready(session(agent));
        self.until_status(agent, "idle");
    }
    fn end(&self, agent: &str) {
        self.rig.signal(session(agent), "-HUP");
        self.until_status(agent, "unavailable");
    }
    /// Ends the agent and wakes it. Returns the new one.
    fn wake(&self, agent: &str) -> Value {
        self.end(agent);
        let woken = self.cloud.tool("agents_wake", &json!({"agentId": agent}))["agent"].clone();
        assert_ne!(woken["id"], agent);
        self.until_rested(woken["id"].as_str().unwrap());
        woken
    }
    fn create(&self, name: &str, asked: &Value) -> String {
        let mut plan = self.plan(name);
        plan["prompt"] = json!(format!("Start of {name}."));
        for (field, value) in asked.as_object().unwrap() {
            plan[field] = value.clone();
        }
        let made = self.cloud.tool("agents_create", &plan)["agent"].clone();
        made["id"].as_str().unwrap().to_owned()
    }
}

/// `given` is how the harness puts this effort in its request. It must not be the default.
fn effort_after_a_start_and_a_wake(harness: Harness, model: &str, effort: &str, given: &Value) {
    let team = Team::of(Rig::start(harness));
    let requested = json!({"model": model, "effort": effort});
    let agent = team.create("thinker", &requested);
    team.until_rested(&agent);
    let expected = (json!(model.rsplit('/').next()), given.clone());
    assert_eq!(thought(&team.rig, "Start of thinker."), expected);

    let woken = team.wake(&agent);
    assert_eq!(woken["requested"], requested);
    let woken = woken["id"].as_str().unwrap();
    team.prompt(woken, "again", "After the wake.");
    team.until_state(woken, "again", "completed");
    assert_eq!(thought(&team.rig, "After the wake."), expected);

    // Without an effort the harness decides, so the above was no accident.
    let plain = team.create("plain", &json!({"model": model}));
    team.until_rested(&plain);
    let (_, default) = thought(&team.rig, "Start of plain.");
    assert_ne!(&default, given, "{effort} is the default here");
}

#[test]
#[ignore = "needs rex, node and claude"]
fn claude_code_thinks_as_asked_after_a_start_and_a_wake() {
    effort_after_a_start_and_a_wake(Harness::Claude, "claude-opus-5-6", "low", &json!("low"));
}

#[test]
#[ignore = "needs rex, node and codex"]
fn codex_thinks_as_asked_after_a_start_and_a_wake() {
    effort_after_a_start_and_a_wake(Harness::Codex, "gpt-6.2-sol", "xhigh", &json!("xhigh"));
}

#[test]
#[ignore = "needs rex, node and agy"]
fn agy_thinks_as_asked_after_a_start_and_a_wake() {
    effort_after_a_start_and_a_wake(Harness::Agy, "gemini-4-neon", "low", &json!("LOW"));
}

#[test]
#[ignore = "needs rex, node and pi"]
fn pi_thinks_as_asked_after_a_start_and_a_wake() {
    effort_after_a_start_and_a_wake(Harness::Pi, "fake/thinker", "low", &json!(2048));
}

/// An effort alone would send Codex back to the model in its configuration.
#[test]
#[ignore = "needs rex, node and codex"]
fn codex_with_only_an_effort_keeps_the_model_of_its_conversation() {
    let team = Team::of(Rig::start(Harness::Codex));
    let agent = team.create("alone", &json!({"effort": "high"}));
    team.until_rested(&agent);
    let (model, effort) = thought(&team.rig, "Start of alone.");
    assert_eq!((&model, &effort), (&json!("e2e-model"), &json!("high")));
    // Since then the person has chosen another model for new conversations.
    let config = team.rig.config().join("config.toml");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(&config, text.replacen("e2e-model", "gpt-6.2-sol", 1)).unwrap();

    let woken = team.wake(&agent);
    assert_eq!(woken["requested"], json!({"model": null, "effort": "high"}));
    let woken = woken["id"].as_str().unwrap();
    team.prompt(woken, "again", "After the wake.");
    team.until_state(woken, "again", "completed");
    assert_eq!(
        thought(&team.rig, "After the wake."),
        (model.clone(), json!("high"))
    );

    // The same for a new agent that goes on with the conversation at another level.
    team.end(woken);
    let resumed = team.create("resumed", &json!({"effort": "low", "sessionId": woken}));
    team.until_rested(&resumed);
    assert_eq!(
        thought(&team.rig, "Start of resumed."),
        (model, json!("low"))
    );

    // A new conversation follows the configuration.
    let new = team.create("new", &json!({"effort": "low"}));
    team.until_rested(&new);
    assert_eq!(
        thought(&team.rig, "Start of new."),
        (json!("gpt-6.2-sol"), json!("low"))
    );
}

/// Each `ono` session on a conversation can change its model, and an older one must not bring its own back.
#[test]
#[ignore = "needs rex, node and codex"]
fn codex_with_only_an_effort_keeps_a_model_that_a_newer_session_chose() {
    let mut team = Team::of(Rig::start(Harness::Codex));
    let first = team.create("first", &json!({"effort": "high"}));
    team.until_rested(&first);
    assert_eq!(thought(&team.rig, "Start of first.").0, "e2e-model");
    team.end(&first);
    let newer = json!({"sessionId": first, "model": "gpt-6.2-sol"});
    let newer = team.create("newer", &newer);
    team.until_rested(&newer);
    assert_eq!(thought(&team.rig, "Start of newer.").0, "gpt-6.2-sol");
    team.end(&newer);

    for restarted in [false, true] {
        if restarted {
            team.rig.stop_daemon();
            team.rig.start_daemon();
        }
        let name = format!("resumed-{restarted}");
        let resumed = team.create(&name, &json!({"sessionId": first, "effort": "low"}));
        team.until_rested(&resumed);
        assert_eq!(
            thought(&team.rig, &format!("Start of {name}.")),
            (json!("gpt-6.2-sol"), json!("low"))
        );
        team.end(&resumed);

        let woken = team.cloud.tool("agents_wake", &json!({"agentId": first}))["agent"].clone();
        let id = woken["id"].as_str().unwrap();
        team.until_rested(id);
        let prompt = format!("Woken, restarted: {restarted}.");
        team.prompt(id, &name, &prompt);
        team.until_state(id, &name, "completed");
        assert_eq!(
            thought(&team.rig, &prompt),
            (json!("gpt-6.2-sol"), json!("high"))
        );
        team.end(id);
    }
}

/// Where the model was changed and no turn followed, Codex itself decides what the conversation goes on with.
#[test]
#[ignore = "needs rex, node and codex"]
fn codex_with_only_an_effort_uses_the_model_that_a_plain_resume_would() {
    let team = Team::of(Rig::start(Harness::Codex));
    let [plain, thinking] =
        [("plain", json!({})), ("thinking", json!({"effort": "low"}))].map(|(name, asked)| {
            let first = team.create(&format!("{name}-first"), &json!({}));
            team.until_rested(&first);
            thought(&team.rig, &format!("Start of {name}-first."));
            team.until_status(&first, "idle");
            team.end(&first);
            let mut silent = team.plan(&format!("{name}-silent"));
            silent["sessionId"] = json!(first);
            silent["model"] = json!("gpt-6.2-sol");
            let silent = team.cloud.tool("agents_create", &silent)["agent"].clone();
            let silent = silent["id"].as_str().unwrap();
            team.until_rested(silent);
            team.end(silent);

            let mut asked = asked;
            asked["sessionId"] = json!(first);
            let last = team.create(&format!("{name}-last"), &asked);
            team.until_rested(&last);
            thought(&team.rig, &format!("Start of {name}-last.")).0
        });
    assert_eq!(thinking, plain);
}
