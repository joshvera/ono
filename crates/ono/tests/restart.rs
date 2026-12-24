//! `ono restart` (RFD 0009) from the local socket to a new tab: the real ono-worker in
//! `workerd`, the real onod linked to it, and a Rex server of its own around a scripted agent.
//! The approval is written by the test, in place of `sudo`.
#![cfg(unix)]
mod support;

use ono_harnesses::event::Harness;
use onod::{
    decision::{RESTART_WITHIN_MS, RestartApproval},
    ipc::{self, Candidate, Holder, Outcome, Receiver, Request, Response, Targets},
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::net::UnixStream,
    path::Path,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use support::{
    Rig,
    team::{PATIENCE, Team, session},
    until,
};

/// Every answer to one request.
fn ask(team: &Team, request: &Request) -> Vec<Response> {
    ask_at(&team.rig.settings().state, request)
}

fn ask_at(state: &Path, request: &Request) -> Vec<Response> {
    let stream = UnixStream::connect(ipc::socket(state)).unwrap();
    ipc::send(&stream, request).unwrap();
    let mut replies = Receiver::new(stream);
    let mut answers = Vec::new();
    while let Some(answer) = replies.receive::<Response>().unwrap() {
        let is_last = !matches!(answer, Response::Restarted { .. });
        answers.push(answer);
        if is_last {
            break;
        }
    }
    answers
}

fn plan(team: &Team) -> Vec<Candidate> {
    let targets = Targets::Project("ono".into());
    match ask(team, &Request::RestartPlan { targets }).pop() {
        Some(Response::RestartPlan { sessions }) => sessions,
        other => panic!("{other:?}"),
    }
}

fn approve(team: &Team, id: &str, sessions: &[&str]) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let approval = RestartApproval {
        id: id.into(),
        sessions: sessions.iter().map(|s| (*s).to_owned()).collect(),
        until: u64::try_from(now.as_millis()).unwrap() + RESTART_WITHIN_MS - 1000,
    };
    let text = serde_json::to_string(&approval).unwrap();
    fs::write(team.rig.file("../restart.json"), text).unwrap();
}

fn restart(team: &Team, approval: &str, wait_s: u64) -> Vec<Response> {
    let approval = approval.into();
    ask(team, &Request::Restart { approval, wait_s })
}

fn outcome(mut answers: Vec<Response>) -> Outcome {
    assert!(matches!(answers.pop(), Some(Response::Done)), "{answers:?}");
    match answers.pop() {
        Some(Response::Restarted { outcome }) => *outcome,
        other => panic!("{other:?}"),
    }
}

/// Who the worker says has the role.
fn holder(team: &Team) -> String {
    let view = team.cloud.view();
    let projects = view["projects"].as_array().unwrap();
    let project = projects.iter().find(|p| p["id"] == team.project.as_str());
    project.unwrap()["orchestrator"].to_string()
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_approved_restart_resumes_the_conversation_with_the_role_once() {
    let team = Team::new();
    let boss = team.orchestrator();
    let old = session(&boss).to_owned();
    team.until_acknowledged();

    let candidates = plan(&team);
    assert_eq!(candidates.len(), 1, "{candidates:?}");
    assert_eq!(candidates[0].session, old);
    assert_eq!(candidates[0].refusal, None);

    // Nothing without an approval, and none but the one that it names.
    let refused = restart(&team, "none", 30);
    assert!(
        matches!(refused[..], [Response::NotApproved]),
        "{refused:?}"
    );
    approve(&team, "one", &[&old]);
    let refused = restart(&team, "two", 30);
    assert!(
        matches!(refused[..], [Response::NotApproved]),
        "{refused:?}"
    );

    let done = outcome(restart(&team, "one", 60));
    assert_eq!(done.error, None, "{done:?}\n{}", team.rig.journal());
    assert_eq!((done.role, done.closed), (Holder::New, true));
    let new = done.successor.unwrap();
    assert!(team.rig.session(&old, |s| s.ended()));
    assert!(holder(&team).contains(&new), "{}", holder(&team));
    let sessions = team.rig.with(|e| Ok(e.sessions()));
    let resumed = sessions.iter().find(|s| s.id == new).unwrap();
    assert_eq!(resumed.resumed_from.as_deref(), Some(old.as_str()));

    // The same approval, which the file still says, also after onod has started again.
    let again = restart(&team, "one", 30);
    assert!(matches!(again[..], [Response::NotApproved]), "{again:?}");
    let mut team = team;
    team.rig.stop_daemon();
    team.rig.start_daemon();
    let again = restart(&team, "one", 30);
    assert!(matches!(again[..], [Response::NotApproved]), "{again:?}");
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_prompt_sent_while_a_restart_waits_reaches_the_new_session() {
    let team = Team::new();
    let boss = team.orchestrator();
    let id = session(&boss).to_owned();
    team.until_status(&boss, "idle");
    team.prompt(&boss, "long", "HOLD on");
    team.until_status(&boss, "working");

    approve(&team, "queued", &[&id]);
    let state = team.rig.settings().state;
    let restarting = thread::spawn(move || {
        let (approval, wait_s) = ("queued".into(), 60);
        outcome(ask_at(&state, &Request::Restart { approval, wait_s }))
    });
    // onod holds its deliveries by now.
    thread::sleep(Duration::from_secs(2));
    team.prompt(&boss, "during", "build it");
    team.finish();
    let done = restarting.join().unwrap();
    assert_eq!(done.error, None, "{done:?}\n{}", team.rig.journal());
    // The role's mail, so the new session gets it.
    team.until_state(&boss, "during", "completed");
    assert_eq!(team.given("build it"), 1);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_draft_in_the_composer_keeps_the_tab_open_and_is_not_touched() {
    let team = Team::new();
    let boss = team.orchestrator();
    let id = session(&boss).to_owned();
    team.until_status(&boss, "idle");
    team.until_acknowledged();
    let (rex, block) = team.rig.pane(&id);
    let typed = team
        .rig
        .rex(&["send", "-s", &rex, "-b", &block, "half a thought"]);
    assert!(typed.status.success(), "{typed:?}");
    until("the draft to show", PATIENCE, || {
        team.rig
            .screen(&id)
            .contains("half a thought")
            .then_some(())
    });

    approve(&team, "draft", &[&id]);
    let left = outcome(restart(&team, "draft", 3));
    let why = left.error.clone().unwrap();
    assert!(why.contains("composer"), "{why}");
    assert!(!team.rig.session(&id, |s| s.ended()));
    assert!(team.rig.screen(&id).contains("half a thought"));
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_busy_orchestrator_is_left_alone_and_gets_what_waited() {
    let team = Team::new();
    let boss = team.orchestrator();
    let id = session(&boss).to_owned();
    team.until_status(&boss, "idle");
    team.prompt(&boss, "long", "HOLD on");
    team.until_status(&boss, "working");

    approve(&team, "busy", &[&id]);
    let left = outcome(restart(&team, "busy", 3));
    let why = left.error.clone().unwrap();
    assert!(why.contains("the agent is working"), "{why}");
    assert_eq!((left.role, left.closed), (Holder::Same, false));
    assert!(!team.rig.session(&id, |s| s.ended()));
    assert!(holder(&team).contains(&id));

    // The hold is lifted.
    team.finish();
    team.until_status(&boss, "idle");
    team.prompt(&boss, "after", "build it");
    team.until_state(&boss, "after", "completed");

    let args = json!({"agentId": boss});
    let found = team.cloud.tool("agents_get", &args);
    assert_eq!(found["agent"]["status"], "idle");
}

#[test]
#[ignore = "needs rex, node and claude"]
fn a_real_claude_keeps_its_conversation_and_is_left_alone_while_a_shell_runs() {
    let team = Team::of(Rig::start(Harness::Claude));
    // The stand-in model may start a shell without a question.
    let file = team.rig.config().join("settings.json");
    let mut settings: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    settings["permissions"] = json!({
        "defaultMode": "default", "disableAutoMode": "disable", "allow": ["Bash(sleep:*)"],
    });
    fs::write(&file, settings.to_string()).unwrap();

    let boss = team.orchestrator();
    let old = session(&boss).to_owned();
    team.prompt(&boss, "first", "build it");
    team.until_state(&boss, "first", "completed");
    team.until_acknowledged();
    let conversation = |id: &str| {
        team.rig
            .session(id, |s| s.conversation().unwrap().id.clone())
    };
    let before = conversation(&old);

    approve(&team, "idle", &[&old]);
    let done = outcome(restart(&team, "idle", 60));
    assert_eq!(done.error, None, "{done:?}\n{}", team.rig.explain(&old));
    assert_eq!(done.role, Holder::New);
    let new = done.successor.unwrap();
    let agent = format!("mac:{new}");
    team.prompt(&agent, "second", "and again");
    team.until_state(&agent, "second", "completed");
    assert_eq!(conversation(&new), before);

    let call =
        json!({"name": "Bash", "arguments": {"command": "sleep 120", "run_in_background": true}});
    team.rig.call_tool(&call);
    team.prompt(&agent, "shell", "start the server");
    // The turn does not end for the worker while the shell runs.
    until("the model to be done beside the shell", PATIENCE, || {
        team.rig
            .screen(&new)
            .contains("shell still running")
            .then_some(())
    });
    approve(&team, "shell", &[&new]);
    let left = outcome(restart(&team, "shell", 8));
    let why = left.error.clone().unwrap();
    assert!(
        why.contains("working") || why.contains("background"),
        "{why}"
    );
    assert_eq!((left.role, left.closed), (Holder::Same, false));
    assert!(!team.rig.session(&new, |s| s.ended()));
}
