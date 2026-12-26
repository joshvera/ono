//! A real Claude Code whose turn is over while something that it started still runs
//! (RFD 0001, section 2), with the real onod and ono-worker. Needs what `first_idle.rs` needs.
//!
//!     cargo test -p ono --test resting -- --ignored
#![cfg(unix)]
mod support;

use ono_harnesses::event::{BusyState, Harness};
use onod::delivery::Slot;
use serde_json::{Value, json};
use std::{fs, thread, time::Duration};
use support::{
    Rig, mail,
    team::{Team, session},
};

/// A team with one worker, whose model has started this in its first turn.
fn worker_that_calls(call: &Value) -> (Team, String) {
    let team = Team::of(Rig::start(Harness::Claude));
    team.rig.allow_jobs();
    let agent = team.open("worker");
    team.rig.call_tool(call);
    team.prompt(&agent, "first", "Start something.");
    (team, agent)
}

fn shell(seconds: u32) -> Value {
    json!({"name": "Bash", "arguments": {
        "command": format!("sleep {seconds}"), "run_in_background": true, "description": "wait",
    }})
}

/// Lasts until `end_mcp_task`.
fn mcp_call() -> Value {
    json!({"name": "mcp__slow__wait", "arguments": {}})
}

fn until_shown(team: &Team, agent: &str, words: &str) {
    let agent = session(agent);
    team.rig.wait(agent, words, || {
        team.rig.screen(agent).contains(words).then_some(())
    });
}

fn until_beside(team: &Team, agent: &str, jobs: &str) {
    until_shown(team, agent, &format!("{jobs} still running"));
    team.until_status(agent, "idle");
}

fn until_beside_a_shell(team: &Team, agent: &str) {
    until_beside(team, agent, "1 shell");
}

fn status(team: &Team, agent: &str) -> Value {
    team.cloud.tool("agents_get", &json!({"agentId": agent}))["agent"]["status"].clone()
}

/// Longer than it takes to type a prompt that may be typed.
fn stays_queued(team: &Team, agent: &str, request: &str) {
    for _ in 0..30 {
        let found = team.submission(agent, request);
        assert_eq!(
            found["state"],
            "queued",
            "{found}\n{}",
            team.rig.explain(session(agent))
        );
        assert_eq!(status(team, agent), "working");
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "needs rex, node and claude"]
fn a_prompt_is_taken_beside_a_shell_and_ends_the_turn_before() {
    let (team, agent) = worker_that_calls(&shell(317));
    until_beside_a_shell(&team, &agent);
    // Its turn waits for the shell, as RFD 0002 has it.
    assert_ne!(team.submission(&agent, "first")["state"], "completed");

    team.prompt(&agent, "second", "And now this.");
    team.until_state(&agent, "second", "completed");
    team.until_state(&agent, "first", "completed");
    // The shell has outlived both.
    let shells = std::process::Command::new("/usr/bin/pgrep")
        .args(["-f", "sleep 317"])
        .output()
        .unwrap();
    assert!(shells.status.success());
}

#[test]
#[ignore = "needs rex, node and claude"]
fn a_worker_that_goes_on_when_its_shell_ends_is_given_nothing_until_it_has_stopped() {
    let (team, agent) = worker_that_calls(&shell(8));
    until_beside_a_shell(&team, &agent);
    team.rig.hold_model();
    team.until_status(&agent, "working");
    team.prompt(&agent, "second", "And now this.");
    stays_queued(&team, &agent, "second");
    team.rig.release_model();
    team.until_state(&agent, "second", "completed");
    team.until_state(&agent, "first", "completed");
}

#[test]
#[ignore = "needs rex, node and claude"]
fn a_worker_that_waits_for_its_subagent_is_given_nothing() {
    let team = Team::of(Rig::start(Harness::Claude));
    team.rig.allow_jobs();
    let agent = team.open("worker");
    team.rig.hold_model_for("Work of the subagent");
    team.rig.call_tool(&json!({"name": "Agent", "arguments": {
        "description": "side job", "prompt": "Work of the subagent.",
        "subagent_type": "general-purpose", "run_in_background": true,
    }}));
    team.prompt(&agent, "first", "Start one.");
    team.rig.wait_for_model("tool_result");
    // Its own turn is over by then, and nobody but the subagent asks the model anything.
    thread::sleep(Duration::from_secs(3));
    team.prompt(&agent, "second", "And now this.");
    stays_queued(&team, &agent, "second");
    team.rig.release_model();
    team.until_state(&agent, "second", "completed");
}

#[test]
#[ignore = "needs rex, node and claude"]
fn a_prompt_is_taken_beside_a_monitor_and_a_shell() {
    // Claude Code offers this tool only once it has been looked up.
    let find =
        json!({"name": "ToolSearch", "arguments": {"query": "select:Monitor", "max_results": 5}});
    let monitor = json!({"name": "Monitor", "arguments": {
        "command": "sleep 318", "description": "watch", "timeout_ms": 600_000, "persistent": false,
    }});
    let (team, agent) = worker_that_calls(&json!([[find], [monitor, shell(319)]]));
    until_beside(&team, &agent, "1 shell, 1 monitor");

    // Claude Code counts the monitor in later turns too, so each of them ends with the next prompt.
    for (before, next) in [("first", "second"), ("second", "third")] {
        team.prompt(&agent, next, &format!("This is the {next}."));
        team.until_state(&agent, before, "completed");
        team.rig.wait_for_model(&format!("This is the {next}."));
        team.until_status(&agent, "idle");
        assert_eq!(team.submission(&agent, next)["state"], "running");
    }
}

#[test]
#[ignore = "needs rex, node and claude"]
fn a_prompt_is_taken_beside_tasks_that_are_only_counted() {
    let team = Team::of(Rig::start(Harness::Claude));
    team.rig.allow_jobs();
    team.rig.add_mcp_server();
    let agent = team.open("worker");
    team.rig.until_mcp_server(session(&agent));
    team.rig.call_tool(&json!([[shell(321), mcp_call()]]));
    team.prompt(&agent, "first", "Start both.");
    until_beside(&team, &agent, "2 background tasks");

    team.prompt(&agent, "second", "And now this.");
    team.until_state(&agent, "first", "completed");
    team.rig.wait_for_model("And now this.");
    team.until_status(&agent, "idle");
    // Its result gives the agent a turn, and the next prompt waits for that.
    team.rig.hold_model();
    team.rig.end_mcp_task();
    team.until_status(&agent, "working");
    team.prompt(&agent, "third", "And this.");
    stays_queued(&team, &agent, "third");
    team.rig.release_model();
    team.until_state(&agent, "third", "completed");
}

#[test]
#[ignore = "needs rex, node and claude"]
fn a_worker_whose_subagent_works_beside_other_tasks_is_given_nothing() {
    let team = Team::of(Rig::start(Harness::Claude));
    team.rig.allow_jobs();
    team.rig.add_mcp_server();
    let agent = team.open("worker");
    team.rig.until_mcp_server(session(&agent));
    team.rig.hold_model_for("Work of the subagent");
    let subagent = json!({"name": "Agent", "arguments": {
        "description": "side job", "prompt": "Work of the subagent.",
        "subagent_type": "general-purpose", "run_in_background": true,
    }});
    team.rig
        .call_tool(&json!([[shell(322), mcp_call(), subagent]]));
    team.prompt(&agent, "first", "Start all three.");
    // Its own turn is over by then.
    until_shown(&team, &agent, "Waiting for 1 background agent");
    team.prompt(&agent, "second", "And now this.");
    stays_queued(&team, &agent, "second");
    team.rig.release_model();
    // The turn of the second one does not end either, beside the MCP task.
    team.until_state(&agent, "first", "completed");
    team.rig.wait_for_model("And now this.");
}

/// Claude Code waits for no other hook once one has refused, so onod's can come after the end.
fn refuses_beside_a_shell(rig: &Rig, late_by: &str) {
    let file = rig.config().join("settings.json");
    let mut settings: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let refuse = rig.file("refuse");
    let hooks = settings["hooks"]["UserPromptSubmit"]
        .as_array_mut()
        .unwrap();
    let own = hooks[0]["hooks"][0]["command"].as_str().unwrap().to_owned();
    hooks[0]["hooks"][0]["command"] = json!(format!("sleep {late_by}; exec {own}"));
    hooks.push(json!({"hooks": [{
        "type": "command", "command": format!("test ! -e {} || exit 2", refuse.display()),
    }]}));
    fs::write(&file, settings.to_string()).unwrap();

    rig.allow_jobs();
    let id = rig.open();
    rig.until_ready(&id);
    rig.call_tool(&shell(60));
    rig.say(&id, "Start something.");
    rig.wait(&id, "a rest beside the shell", || {
        let is_resting = rig.screen(&id).contains("shell still running");
        (is_resting && rig.session(&id, |s| s.gate_open())).then_some(())
    });
    fs::write(&refuse, "").unwrap();
    rig.deliver(&mail(&id, "a", "This is refused."));
    rig.wait(&id, "the refused prompt to let go of the tab", || {
        rig.session(&id, |s| matches!(s.slot(), Slot::Free))
            .then_some(())
    });
    // Its text is in the composer again, and nothing is typed behind it, however often onod looks.
    for _ in 0..50 {
        let waits_for = rig.session(&id, |s| s.waiting_for());
        assert_eq!(waits_for, Some(BusyState::Composer), "{}", rig.explain(&id));
        thread::sleep(Duration::from_millis(100));
    }
    fs::remove_file(&refuse).unwrap();
    // All of its lines, unlike Ctrl+U.
    rig.press(&id, "ctrl+c");
    rig.until_ready(&id);
    rig.deliver(&mail(&id, "b", "And now this."));
    rig.wait_for_model("And now this.");
    assert!(!rig.received("This is refused."));
}

#[test]
#[ignore = "needs rex, node and claude"]
fn a_prompt_that_another_hook_refuses_beside_a_shell_does_not_hold_the_tab() {
    for late_by in ["0", "0.3"] {
        refuses_beside_a_shell(&Rig::start(Harness::Claude), late_by);
    }
}
