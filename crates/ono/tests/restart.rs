//! `ono restart` (RFD 0010) from the local socket to a new tab: the real ono-worker in
//! `workerd`, the real onod linked to it, and a Rex server of its own around a scripted agent.
//! The approval is written by the test, in place of `sudo`.
#![cfg(unix)]
mod support;

use ono_harnesses::event::{BusyState, Harness};
use onod::{
    decision::{RESTART_WITHIN_MS, RestartApproval},
    ipc::{self, Candidate, Holder, Outcome, Receiver, Request, Response, Targets},
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::net::UnixStream,
    path::Path,
    process::Command,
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
    approve_for(team, id, sessions, 60);
}

fn approve_for(team: &Team, id: &str, sessions: &[&str], wait_s: u64) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let approval = RestartApproval {
        id: id.into(),
        sessions: sessions.iter().map(|s| (*s).to_owned()).collect(),
        until: u64::try_from(now.as_millis()).unwrap() + RESTART_WITHIN_MS - 1000,
        wait_s,
    };
    let text = serde_json::to_string(&approval).unwrap();
    fs::write(team.rig.file("../restart.json"), text).unwrap();
}

fn restart(team: &Team, approval: &str) -> Vec<Response> {
    let approval = approval.into();
    ask(team, &Request::Restart { approval })
}

fn outcome(mut answers: Vec<Response>) -> Outcome {
    assert!(matches!(answers.pop(), Some(Response::Done)), "{answers:?}");
    match answers.pop() {
        Some(Response::Restarted { outcome }) => *outcome,
        other => panic!("{other:?}"),
    }
}

/// An `ono` that waits for its answer. Once it is dropped, onod sees what it sees of one that
/// was stopped.
fn caller(team: &Team, approval: &str) -> UnixStream {
    let stream = UnixStream::connect(ipc::socket(&team.rig.settings().state)).unwrap();
    let approval = approval.into();
    ipc::send(&stream, &Request::Restart { approval }).unwrap();
    stream
}

/// What onod notes of a restart that is over. Nobody else is told if `ono` is gone.
fn noted(team: &Team, id: &str) -> String {
    let start = format!("restart of {id}: ");
    until("the restart to be over", Duration::from_secs(90), || {
        let journal = team.rig.journal();
        let line = journal.lines().find(|line| line.contains(&start))?;
        Some(line.to_owned())
    })
}

/// The session is as it was: open, with the role, and it gets its mail.
fn is_left_alone(team: &Team, boss: &str) {
    let id = session(boss);
    assert!(!team.rig.session(id, |s| s.ended()));
    assert!(holder(team).contains(id), "{}", holder(team));
    team.prompt(boss, "after", "still here");
    team.until_state(boss, "after", "completed");
    assert_eq!(team.given("still here"), 1);
    assert!(!team.rig.session(id, |s| s.ended()));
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
    team.prompt(&boss, "first", "build it");
    team.until_state(&boss, "first", "completed");
    team.until_acknowledged();

    let started = || fs::read_to_string(team.rig.file("started.txt")).unwrap();
    let before = started().len();

    let candidates = plan(&team);
    assert_eq!(candidates.len(), 1, "{candidates:?}");
    assert_eq!(candidates[0].session, old);
    assert_eq!(candidates[0].refusal, None);

    // Nothing without an approval, and none but the one that it names.
    let refused = restart(&team, "none");
    assert!(
        matches!(refused[..], [Response::NotApproved]),
        "{refused:?}"
    );
    approve(&team, "one", &[&old]);
    let refused = restart(&team, "two");
    assert!(
        matches!(refused[..], [Response::NotApproved]),
        "{refused:?}"
    );

    let done = outcome(restart(&team, "one"));
    assert_eq!(done.error, None, "{done:?}\n{}", team.rig.journal());
    assert_eq!((done.role, done.closed), (Holder::New, true));
    let new = done.successor.unwrap();
    assert!(team.rig.session(&old, |s| s.ended()));
    assert!(holder(&team).contains(&new), "{}", holder(&team));
    let sessions = team.rig.with(|e| Ok(e.sessions()));
    let resumed = sessions.iter().find(|s| s.id == new).unwrap();
    assert_eq!(resumed.resumed_from.as_deref(), Some(old.as_str()));
    // It has the role from its first hook on, and is never told that it is a worker.
    let told = until("the first hook of the new tab", PATIENCE, || {
        let told = started()[before..].to_owned();
        told.contains("</ono-assignment>").then_some(told)
    });
    assert!(told.contains("Role: orchestrator"), "{told}");
    assert!(!told.contains("Role: worker"), "{told}");

    // The same approval, which the file still says, also after onod has started again.
    let again = restart(&team, "one");
    assert!(matches!(again[..], [Response::NotApproved]), "{again:?}");
    let mut team = team;
    team.rig.stop_daemon();
    team.rig.start_daemon();
    let again = restart(&team, "one");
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
        let approval = "queued".into();
        outcome(ask_at(&state, &Request::Restart { approval }))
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
    // Typed once, and into the new tab.
    let new = done.successor.unwrap();
    let conversation = team
        .rig
        .session(&new, |s| s.conversation().unwrap().id.clone());
    let transcript = format!("projects/work/{conversation}.jsonl");
    let written = fs::read_to_string(team.rig.config().join(transcript)).unwrap();
    assert!(written.contains("build it"), "{written}");
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_draft_in_the_composer_keeps_the_tab_open_and_is_not_touched() {
    let team = Team::new();
    let boss = team.orchestrator();
    let id = session(&boss).to_owned();
    team.until_status(&boss, "idle");
    team.prompt(&boss, "first", "build it");
    team.until_state(&boss, "first", "completed");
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

    // Past the five seconds after a prompt.
    approve_for(&team, "draft", &[&id], 8);
    let left = outcome(restart(&team, "draft"));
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

    approve_for(&team, "busy", &[&id], 3);
    let left = outcome(restart(&team, "busy"));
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

/// Runs `body` while a restart of the working orchestrator waits for it.
fn while_it_waits(team: &Team, boss: &str, body: impl FnOnce()) -> Outcome {
    team.until_status(boss, "idle");
    team.prompt(boss, "long", "HOLD on");
    team.until_status(boss, "working");
    approve(team, "waits", &[session(boss)]);
    let state = team.rig.settings().state;
    let restarting = thread::spawn(move || {
        let approval = "waits".into();
        outcome(ask_at(&state, &Request::Restart { approval }))
    });
    thread::sleep(Duration::from_secs(2));
    body();
    team.finish();
    restarting.join().unwrap()
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_role_that_is_given_away_during_the_wait_keeps_the_tab_open() {
    let team = Team::new();
    let boss = team.orchestrator();
    let other = team.open("other");
    let left = while_it_waits(&team, &boss, || {
        let role = json!({"projectId": team.project, "session": other});
        team.cloud.tool("projects_orchestrate", &role);
    });
    assert!(left.error.is_some(), "{left:?}");
    assert_eq!((left.role, left.closed), (Holder::Other, false));
    assert!(!team.rig.session(session(&boss), |s| s.ended()));
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_reopen_that_fails_is_told_as_a_vacant_role() {
    let team = Team::new();
    let boss = team.orchestrator();
    let done = while_it_waits(&team, &boss, || {
        // The running agent has read its program. No other can start from it.
        fs::write(team.rig.agent(), "#!/no/such/interpreter\n").unwrap();
    });
    assert_eq!(
        (done.role, done.closed),
        (Holder::Vacant, true),
        "{done:?}\n{}",
        team.rig.journal()
    );
    assert!(done.error.is_some() && done.successor.is_none(), "{done:?}");
    assert_eq!(holder(&team), "null");
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_agent_cannot_restart_the_session_that_it_runs_in() {
    let team = Team::new();
    let boss = team.orchestrator();
    team.until_status(&boss, "idle");
    let state = team.rig.settings().state;
    let ono = env!("CARGO_BIN_EXE_ono");
    let run = format!(
        "RUN {ono} restart Ono --state {} >inside.txt 2>&1",
        state.display()
    );
    team.prompt(&boss, "inside", &run);
    until("the command to be refused", PATIENCE, || {
        let said = fs::read_to_string(team.rig.file("inside.txt")).ok()?;
        said.contains("nothing was restarted").then_some(said)
    });
    let said = fs::read_to_string(team.rig.file("inside.txt")).unwrap();
    assert!(said.contains("run this from outside the session"), "{said}");
}

#[test]
#[ignore = "needs rex, node and claude"]
fn a_real_claude_keeps_its_conversation_and_is_left_alone_while_a_shell_runs() {
    let team = Team::of(Rig::start(Harness::Claude));
    team.rig.allow_jobs();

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

    approve_for(&team, "idle", &[&old], 60);
    let done = outcome(restart(&team, "idle"));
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
    until("the model to be done beside the shell", PATIENCE, || {
        team.rig
            .screen(&new)
            .contains("shell still running")
            .then_some(())
    });
    approve_for(&team, "shell", &[&new], 8);
    let left = outcome(restart(&team, "shell"));
    let why = left.error.clone().unwrap();
    assert!(
        why.contains("working") || why.contains("background"),
        "{why}"
    );
    assert_eq!((left.role, left.closed), (Holder::Same, false));
    assert!(!team.rig.session(&new, |s| s.ended()));
}

/// Writes what Claude Code writes of a process that moved its conversation away. Any running
/// process will do for the number.
fn park(team: &Team, id: &str) {
    let conversation = team
        .rig
        .session(id, |s| s.conversation().unwrap().id.clone());
    let records = team.rig.config().join("sessions");
    fs::create_dir_all(&records).unwrap();
    let pid = std::process::id();
    let record = json!({"pid": pid, "sessionId": conversation, "parkedJobId": "3342c65f"});
    fs::write(records.join(format!("{pid}.json")), record.to_string()).unwrap();
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_conversation_parked_in_a_background_session_is_not_restarted() {
    let team = Team::new();
    let boss = team.orchestrator();
    let id = session(&boss).to_owned();
    team.until_status(&boss, "idle");
    team.until_acknowledged();
    park(&team, &id);

    let candidates = plan(&team);
    let why = candidates[0].refusal.clone().unwrap();
    assert!(why.contains("claude stop 3342c65f"), "{why}");
    approve_for(&team, "parked", &[&id], 3);
    let left = outcome(restart(&team, "parked"));
    assert_eq!(left.error, Some(why));
    assert_eq!((left.role, left.closed), (Holder::Same, false));
    assert!(!team.rig.session(&id, |s| s.ended()));
}

/// Stops the background service that a test's own Claude Code has started.
struct BackgroundService<'a>(&'a Rig);

impl Drop for BackgroundService<'_> {
    fn drop(&mut self) {
        let config = self.0.config();
        let _ = Command::new("claude")
            .args(["daemon", "stop", "--any"])
            .env("CLAUDE_CONFIG_DIR", &config)
            .env("HOME", config.with_file_name("rex"))
            .output();
    }
}

#[test]
#[ignore = "needs rex, node and claude"]
fn a_real_claude_that_was_sent_to_the_background_is_not_restarted() {
    let team = Team::of(Rig::start(Harness::Claude));
    let _service = BackgroundService(&team.rig);
    let boss = team.orchestrator();
    let id = session(&boss).to_owned();
    team.prompt(&boss, "first", "build it");
    team.until_state(&boss, "first", "completed");
    team.until_acknowledged();

    // The left arrow on an empty composer.
    let (rex, block) = team.rig.pane(&id);
    let sent = team.rig.rex(&["send", "-s", &rex, "-b", &block, "\x1b[D"]);
    assert!(sent.status.success(), "{sent:?}");
    until("the conversation to move", PATIENCE, || {
        let screen = team.rig.screen(&id);
        screen.contains("moved to the background").then_some(())
    });
    // Back in the conversation, the tab looks as it did before.
    let back = team.rig.rex(&["send", "-s", &rex, "-b", &block, "\x1b[C"]);
    assert!(back.status.success(), "{back:?}");
    until("the composer to be back", PATIENCE, || {
        let screen = team.rig.screen(&id);
        (!screen.contains("moved to the background")).then_some(())
    });

    approve_for(&team, "moved", &[&id], 10);
    let left = outcome(restart(&team, "moved"));
    let why = left.error.clone().unwrap_or_default();
    assert!(why.contains("claude stop"), "{left:?}");
    assert_eq!((left.role, left.closed), (Holder::Same, false));
    assert!(!team.rig.session(&id, |s| s.ended()));

    // A prompt from onod shows it where the conversation went, and it follows.
    team.prompt(&boss, "moved", "go on");
    team.until_state(&boss, "moved", "completed");
    until("onod to follow the conversation", PATIENCE, || {
        let followed = team.rig.session(&id, |s| s.goes_on_elsewhere());
        followed.then_some(())
    });
    team.until_acknowledged();
    approve_for(&team, "followed", &[&id], 10);
    let left = outcome(restart(&team, "followed"));
    let why = left.error.clone().unwrap_or_default();
    assert!(
        why.contains("background"),
        "{left:?}\n{}",
        team.rig.journal()
    );
    assert_eq!((left.role, left.closed), (Holder::Same, false));
    assert!(!team.rig.session(&id, |s| s.ended()));
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_conversation_that_moves_during_the_wait_keeps_the_tab_open() {
    let team = Team::new();
    let boss = team.orchestrator();
    let left = while_it_waits(&team, &boss, || park(&team, session(&boss)));
    let why = left.error.clone().unwrap();
    assert!(why.contains("claude stop 3342c65f"), "{why}");
    assert_eq!((left.role, left.closed), (Holder::Same, false));
    assert!(!team.rig.session(session(&boss), |s| s.ended()));
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn what_would_make_the_reopen_fail_is_refused_before_the_close() {
    let team = Team::new();
    let boss = team.orchestrator();
    let id = session(&boss).to_owned();
    team.until_status(&boss, "idle");
    let why = || plan(&team)[0].refusal.clone().unwrap_or_default();
    let file = team.rig.settings().state.join("config.json");
    let good = fs::read_to_string(&file).unwrap();
    let mut config: Value = serde_json::from_str(&good).unwrap();

    config["path"] = json!("/no/such/directory");
    fs::write(&file, config.to_string()).unwrap();
    assert!(why().contains("not on the PATH"), "{}", why());

    let mut config: Value = serde_json::from_str(&good).unwrap();
    let name = config["harnesses"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    config["harnesses"][&name]["config_dir"] = json!("/another");
    fs::write(&file, config.to_string()).unwrap();
    assert!(why().contains("its conversation is in"), "{}", why());

    let mut config: Value = serde_json::from_str(&good).unwrap();
    let hooks = team.rig.file("../other.json");
    fs::write(&hooks, "{}").unwrap();
    config["harnesses"][&name]["hooks"] = json!(hooks);
    fs::write(&file, config.to_string()).unwrap();
    assert!(why().contains("hooks for"), "{}", why());

    approve_for(&team, "preflight", &[&id], 3);
    let left = outcome(restart(&team, "preflight"));
    assert!(left.error.is_some(), "{left:?}");
    assert_eq!((left.role, left.closed), (Holder::Same, false));
    assert!(!team.rig.session(&id, |s| s.ended()));
    fs::write(&file, good).unwrap();
}

#[test]
#[ignore = "needs rex, node and claude"]
fn a_real_claude_that_has_no_transcript_yet_is_not_restarted() {
    let team = Team::of(Rig::start(Harness::Claude));
    let boss = team.orchestrator();
    let id = session(&boss).to_owned();
    team.until_status(&boss, "idle");
    team.until_acknowledged();
    approve_for(&team, "fresh", &[&id], 10);
    let left = outcome(restart(&team, "fresh"));
    let why = left.error.clone().unwrap_or_default();
    assert!(why.contains("no transcript"), "{left:?}");
    assert_eq!((left.role, left.closed), (Holder::Same, false));
    assert!(!team.rig.session(&id, |s| s.ended()));
}

#[test]
#[ignore = "needs rex, node and claude; takes two minutes"]
fn a_new_claude_whose_hooks_do_not_run_is_no_success() {
    let team = Team::of(Rig::start(Harness::Claude));
    let boss = team.orchestrator();
    let id = session(&boss).to_owned();
    team.prompt(&boss, "first", "build it");
    team.until_state(&boss, "first", "completed");
    team.until_acknowledged();
    // In the project's own settings, which onod does not read. The running agent has
    // taken its hooks already.
    let settings = team.rig.file(".claude");
    fs::create_dir_all(&settings).unwrap();
    fs::write(
        settings.join("settings.json"),
        r#"{"disableAllHooks":true}"#,
    )
    .unwrap();

    approve_for(&team, "unheard", &[&id], 30);
    let done = outcome(restart(&team, "unheard"));
    let why = done.error.clone().unwrap_or_default();
    assert!(why.contains("heard nothing"), "{done:?}");
    assert_eq!((done.role, done.closed), (Holder::New, true));
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_wait_of_no_time_still_looks_at_the_tab() {
    let team = Team::new();
    let boss = team.orchestrator();
    let id = session(&boss).to_owned();
    team.prompt(&boss, "first", "build it");
    team.until_state(&boss, "first", "completed");
    team.until_status(&boss, "idle");
    team.until_acknowledged();
    thread::sleep(Duration::from_secs(6));

    approve_for(&team, "at-once", &[&id], 0);
    let done = outcome(restart(&team, "at-once"));
    assert_eq!((done.role, done.error.as_deref()), (Holder::New, None));
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_caller_that_leaves_during_the_wait_stops_the_restart() {
    let team = Team::new();
    let boss = team.orchestrator();
    let id = session(&boss).to_owned();
    team.until_status(&boss, "idle");
    team.prompt(&boss, "long", "HOLD on");
    team.until_status(&boss, "working");

    approve(&team, "left", &[&id]);
    let ono = caller(&team, "left");
    // onod waits for the turn to end by now.
    thread::sleep(Duration::from_secs(2));
    drop(ono);
    // Nothing else keeps the tab open from here on.
    team.finish();

    let noted = noted(&team, &id);
    assert!(noted.contains("ono went away"), "{noted}");
    is_left_alone(&team, &boss);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_caller_that_leaves_while_the_worker_is_asked_stops_the_restart() {
    let team = Team::new();
    let boss = team.orchestrator();
    let id = session(&boss).to_owned();
    team.until_status(&boss, "idle");
    team.prompt(&boss, "long", "HOLD on");
    team.until_status(&boss, "working");

    approve(&team, "asked", &[&id]);
    let ono = caller(&team, "asked");
    thread::sleep(Duration::from_secs(2));
    // The last question before the close stays on its way.
    team.cloud.hold_answers();
    team.finish();
    team.rig.until_status(&id, "done");
    // By then onod has looked twice and has asked. It waits ten seconds for the answer.
    thread::sleep(Duration::from_secs(4));
    drop(ono);
    team.cloud.let_answers_through();

    let noted = noted(&team, &id);
    assert!(noted.contains("ono went away"), "{noted}");
    is_left_alone(&team, &boss);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn a_closed_tab_is_followed_up_after_its_caller_has_left() {
    let team = Team::new();
    let boss = team.orchestrator();
    let id = session(&boss).to_owned();
    team.prompt(&boss, "first", "build it");
    team.until_state(&boss, "first", "completed");
    team.until_acknowledged();

    approve(&team, "closed", &[&id]);
    let ono = caller(&team, "closed");
    until("the tab to be closed", PATIENCE, || {
        let is_closed =
            |s: &onod::delivery::Session| s.ended() || s.waiting_for() == Some(BusyState::Closing);
        team.rig.session(&id, is_closed).then_some(())
    });
    // The worker is not to hear of the end while `ono` is still there.
    team.cloud.hold_answers();
    assert!(holder(&team).contains(&id), "{}", holder(&team));
    drop(ono);
    // Time for onod to see that, if it looked.
    thread::sleep(Duration::from_secs(1));
    assert!(holder(&team).contains(&id), "{}", holder(&team));
    team.cloud.let_answers_through();

    let noted = noted(&team, &id);
    assert!(noted.contains("done (role: New)"), "{noted}");
    let sessions = team.rig.with(|e| Ok(e.sessions()));
    let mut resumed = sessions
        .iter()
        .filter(|s| s.resumed_from.as_deref() == Some(id.as_str()));
    let new = resumed.next().unwrap();
    assert!(resumed.next().is_none() && !new.ended, "{sessions:?}");
    assert!(holder(&team).contains(&new.id), "{}", holder(&team));

    // It is over, so another one can start.
    let agent = format!("mac:{}", new.id);
    team.prompt(&agent, "second", "and again");
    team.until_state(&agent, "second", "completed");
    team.until_acknowledged();
    approve(&team, "next", &[&new.id]);
    let done = outcome(restart(&team, "next"));
    assert_eq!((done.role, done.error.as_deref()), (Holder::New, None));
}
