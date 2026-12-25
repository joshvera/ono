//! A real Claude Code whose turn is over while something that it started still runs
//! (RFD 0001, section 2), with the real onod and ono-worker. Needs what `first_idle.rs` needs.
//!
//!     cargo test -p ono --test resting -- --ignored
#![cfg(unix)]
mod support;

use ono_harnesses::event::Harness;
use serde_json::{Value, json};
use std::{thread, time::Duration};
use support::{
    Rig,
    team::{PATIENCE, Team, session},
    until,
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

fn until_beside_a_shell(team: &Team, agent: &str) {
    until("the turn to end beside the shell", PATIENCE, || {
        let shown = team.rig.screen(session(agent));
        shown.contains("shell still running").then_some(())
    });
    team.until_status(agent, "idle");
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
