//! Adopting an agent that a person started (RFD 0003, section 1), from an MCP client or
//! `ono adopt` to its tab and back: the real ono-worker in `workerd`, the real onod, and
//! a Rex server of its own. Nothing leaves this machine.
//!
//! The ignored ones have a real harness in the tab, with a stand-in for its model:
//!
//!     cargo test -p ono --test adoption -- --include-ignored
#![cfg(unix)]
mod support;

use ono_harnesses::event::{Harness, Lifecycle};
use ono_rex::{MuxDriver, RexDriver, RexEvents, TabId};
use serde_json::{Value, json};
use std::{
    fs,
    process::{Child, Output, Stdio},
    thread,
    time::Duration,
};
use support::{
    App, Pane, Rig,
    team::{PATIENCE, Team},
    until,
};

/// An agent in a shell, as a person starts one.
struct ByHand {
    pane: Pane,
    id: String,
}
impl ByHand {
    fn in_a_new_tab_of(rig: &Rig) -> Self {
        let pane = rig.shell();
        let id = rig.start_in(&pane, "");
        rig.until_ready(&id);
        Self { pane, id }
    }
    fn agent(&self) -> String {
        format!("mac:{}", self.id)
    }
}

/// Another client of Rex, such as its app.
struct Person {
    driver: RexDriver,
    _events: RexEvents,
}
impl Person {
    fn at(rig: &Rig) -> Self {
        let driver = RexDriver::new(rig.settings().rex);
        let _events = driver.events().unwrap();
        Self { driver, _events }
    }
    fn tab(rig: &Rig, id: &str) -> TabId {
        rig.session(id, |s| TabId(s.place().unwrap().tab.clone()))
    }
    fn label(&self, rig: &Rig, id: &str) -> Option<String> {
        self.driver
            .window(&Self::tab(rig, id))
            .unwrap()
            .unwrap()
            .label
    }
    fn rename(&self, rig: &Rig, id: &str, label: &str) {
        let at = self.driver.window(&Self::tab(rig, id)).unwrap().unwrap();
        self.driver
            .label(&at.session, &at.window, Some(label))
            .unwrap();
    }
}

fn adoptable(team: &Team) -> Vec<Value> {
    let hosts = team.cloud.tool("agents_adoptable", &json!({}));
    let hosts = hosts["hosts"].as_array().unwrap().clone();
    let agents = hosts.iter().flat_map(|host| {
        assert_eq!(host["host"], "mac");
        host["agents"].as_array().unwrap().clone()
    });
    agents.collect()
}
fn until_adoptable(team: &Team, agent: &str) -> Value {
    until("the agent to be on the list", PATIENCE, || {
        adoptable(team).into_iter().find(|a| a["id"] == agent)
    })
}
fn get(team: &Team, agent: &str) -> Value {
    team.cloud.tool("agents_get", &json!({"agentId": agent}))["agent"].clone()
}
/// The agent with the role, if there is one.
fn orchestrator(team: &Team) -> Option<String> {
    let args = json!({"projectId": team.project});
    let role = team.cloud.tool("projects_get", &args)["project"]["orchestrator"].clone();
    if role == "vacant" {
        return None;
    }
    Some(role["id"].as_str().unwrap().to_owned())
}
fn is_lead(team: &Team, agent: &str) -> bool {
    orchestrator(team).as_deref() == Some(agent)
}
fn signals(team: &Team, kind: &str) -> usize {
    team.given(&format!("[Supervision: {kind}]"))
}
fn until_signals(team: &Team, kind: &str, count: usize) {
    until(kind, PATIENCE, || {
        (signals(team, kind) >= count).then_some(())
    });
}
/// Long enough for a signal that must not come: the others took far less.
fn settle(team: &Team) {
    team.until_acknowledged();
    thread::sleep(Duration::from_secs(1));
}
fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}
fn failed(output: &Output) -> String {
    assert!(!output.status.success(), "{output:?}");
    text(&output.stderr)
}
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_agent_started_by_hand_becomes_the_orchestrator_in_its_own_tab() {
    let team = Team::new();
    let person = Person::at(&team.rig);
    let lead = ByHand::in_a_new_tab_of(&team.rig);
    person.rename(&team.rig, &lead.id, "🔥 Old name");
    // Turns from before are nobody's business.
    team.rig.say(&lead.id, "typed before");
    team.rig.turns(&lead.id, 1);

    let found = until("the new label on the list", PATIENCE, || {
        let found = until_adoptable(&team, &lead.agent());
        (found["name"] == "Old name").then_some(found)
    });
    let folder = format!("file://mac{}", team.rig.file("").display());
    let folder = folder.trim_end_matches('/');
    let expected = json!({"id": lead.agent(), "harness": "claude-code", "name": "Old name",
        "emoji": "🔥", "workspace": folder});
    assert_eq!(found, expected);
    assert!(team.rig.ono_ok(&["ls"]).contains("(by hand)"));

    let screen = team.rig.screen_of(&lead.pane);
    let args = json!({"agentId": lead.agent(), "name": "Lead", "projectId": team.project, "orchestrator": true});
    let made = team.cloud.tool("agents_adopt", &args);
    assert_eq!(made["adopted"], true, "{made}");
    // The answer comes after the line, so there is nothing to wait for.
    assert_eq!(made["agent"]["status"], "idle", "{made}");
    assert!(is_lead(&team, &lead.agent()));
    assert_eq!(adoptable(&team), Vec::<Value>::new());
    assert!(team.rig.ono_ok(&["ls"]).contains("(adopted)"));
    until("the tab's new name", PATIENCE, || {
        let label = person.label(&team.rig, &lead.id);
        (label.as_deref() == Some("🔥 Lead")).then_some(())
    });
    settle(&team);
    assert_eq!(team.rig.screen_of(&lead.pane), screen, "nothing is typed");
    assert!(!team.rig.session(&lead.id, |s| s.tied()));

    // SECOND_ADOPTION_CHANGES_NOTHING
    let again = team.cloud.tool("agents_adopt", &args);
    assert_eq!(again["adopted"], false, "{again}");
    let other = json!({"name": "Other", "instructions": ""});
    let other = team.cloud.tool("projects_create", &other)["project"]["id"].clone();
    let elsewhere = json!({"agentId": lead.agent(), "projectId": other});
    let refused = team.cloud.refused("agents_adopt", &elsewhere);
    assert_eq!(refused["code"], "already_managed", "{refused}");
    assert!(is_lead(&team, &lead.agent()));

    // It works like any other orchestrator, and learns its role with the first signal.
    let worker = team.open("builder");
    team.prompt(&worker, "first", "build it");
    team.until_given("[Supervision: completed] builder");
    until("the role in its prompt", PATIENCE, || {
        (team.given("Role: orchestrator") == 1).then_some(())
    });
    team.rig.wait(&lead.id, "the first marker", || {
        team.rig.session(&lead.id, |s| s.tied()).then_some(())
    });
    assert_eq!(team.given("typed before"), 1);

    // Either side can name it from now on.
    person.rename(&team.rig, &lead.id, "🧭 Boss");
    until("the agent's new name", PATIENCE, || {
        let agent = get(&team, &lead.agent());
        (agent["name"] == "Boss" && agent["emoji"] == "🧭").then_some(())
    });

    // The tab is a person's, and so is its end.
    let role = json!({"projectId": team.project, "session": worker});
    team.cloud.tool("projects_orchestrate", &role);
    let delete = json!({"agentId": lead.agent(), "mode": "erase"});
    let refused = team.cloud.refused("agents_delete", &delete);
    assert!(refused.to_string().contains("person"), "{refused}");
    team.rig.press(&lead.id, "ctrl+c");
    team.until_status(&lead.agent(), "unavailable");
    team.cloud.tool("agents_delete", &delete);
    let next = team.rig.start_in(&lead.pane, "");
    assert_ne!(next, lead.id);
    until_adoptable(&team, &format!("mac:{next}"));
}

/// What the agent does when somebody adopts it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Doing {
    Nothing,
    Turn,
    Approval,
    Suspended,
}

fn adopted_while(doing: Doing, has_role: bool) {
    let team = Team::new();
    let rig = &team.rig;
    if !has_role {
        team.orchestrator();
    }
    let hand = ByHand::in_a_new_tab_of(rig);
    rig.say(&hand.id, "typed before");
    rig.turns(&hand.id, 1);
    let expected = match doing {
        Doing::Nothing => "idle",
        Doing::Turn => {
            rig.say(&hand.id, "HOLD on");
            rig.until_status(&hand.id, "working");
            "working"
        }
        Doing::Approval => {
            rig.say(&hand.id, "APPROVE this");
            rig.until_status(&hand.id, "blocked");
            "input_required"
        }
        Doing::Suspended => {
            rig.signal_agent(&hand.id, "-STOP");
            rig.wait(&hand.id, "the shell", || {
                rig.screen(&hand.id).contains("Stopped").then_some(())
            });
            "idle"
        }
    };
    until_adoptable(&team, &hand.agent());
    let args =
        json!({"agentId": hand.agent(), "projectId": team.project, "orchestrator": has_role});
    let made = team.cloud.tool("agents_adopt", &args);
    assert_eq!(made["agent"]["status"], expected, "{made}");
    settle(&team);
    if has_role {
        assert!(is_lead(&team, &hand.agent()));
    }

    let supervised = usize::from(!has_role);
    let has_turn = matches!(doing, Doing::Turn | Doing::Approval);
    let is_blocked = usize::from(doing == Doing::Approval);
    assert_eq!(signals(&team, "blocked"), supervised * is_blocked);
    assert_eq!(signals(&team, "completed"), 0);
    if has_turn {
        team.finish();
        team.until_status(&hand.agent(), "idle");
        until_signals(&team, "completed", supervised);
        settle(&team);
        assert_eq!(signals(&team, "completed"), supervised);
    }
    // A prompt reaches it, once it can take one.
    team.prompt(&hand.agent(), "next", "SENT BY ONO");
    if doing == Doing::Suspended {
        settle(&team);
        assert_eq!(team.given("SENT BY ONO"), 0);
        assert_eq!(team.submission(&hand.agent(), "next")["state"], "queued");
        rig.say_in(&hand.pane, "fg");
    }
    team.until_state(&hand.agent(), "next", "completed");
    assert_eq!(team.given("SENT BY ONO"), 1);
    let role = if has_role {
        "Role: orchestrator"
    } else {
        "Role: worker"
    };
    let log = fs::read_to_string(rig.file("agent.jsonl")).unwrap();
    let prompt = log
        .lines()
        .find(|line| line.contains("SENT BY ONO"))
        .unwrap();
    assert!(prompt.contains(role), "{prompt}");
}

macro_rules! while_doing {
    ($($name:ident: $doing:ident, $is_lead:expr;)*) => {$(
        #[test]
        #[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
        fn $name() {
            adopted_while(Doing::$doing, $is_lead);
        }
    )*};
}
while_doing! {
    a_worker_is_adopted_at_rest: Nothing, false;
    a_worker_is_adopted_in_a_turn: Turn, false;
    a_worker_is_adopted_while_it_waits_for_an_approval: Approval, false;
    a_worker_is_adopted_while_it_is_suspended: Suspended, false;
    an_orchestrator_is_adopted_at_rest: Nothing, true;
    an_orchestrator_is_adopted_in_a_turn: Turn, true;
    an_orchestrator_is_adopted_while_it_waits_for_an_approval: Approval, true;
    an_orchestrator_is_adopted_while_it_is_suspended: Suspended, true;
}

/// GONE_IS_SAID, NAMES_THE_AGENT
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_agent_that_quit_before_the_command_came_leaves_the_role_vacant() {
    let team = Team::new();
    let hand = ByHand::in_a_new_tab_of(&team.rig);
    until_adoptable(&team, &hand.agent());
    // The worker goes on with an old list, and the next agent is in the same tab.
    team.cloud.lose_answers();
    team.rig.press(&hand.id, "ctrl+c");
    team.rig.wait(&hand.id, "its end", || {
        team.rig.session(&hand.id, |s| s.ended()).then_some(())
    });
    let next = team.rig.start_in(&hand.pane, "");
    assert_ne!(next, hand.id);
    thread::scope(|scope| {
        let args =
            json!({"agentId": hand.agent(), "projectId": team.project, "orchestrator": true});
        let cloud = &team.cloud;
        let call = scope.spawn(move || cloud.attempt("agents_adopt", &args));
        until("the role to be taken", PATIENCE, || {
            is_lead(&team, &hand.agent()).then_some(())
        });
        team.cloud.cut();
        team.cloud.mend();
        let result = call.join().unwrap();
        assert_eq!(result["isError"], true, "{result}");
    });
    assert_eq!(orchestrator(&team), None);
    let gone = team
        .cloud
        .refused("agents_get", &json!({"agentId": hand.agent()}));
    assert_eq!(gone["code"], "unknownAgent", "{gone}");
    let list = adoptable(&team);
    assert!(list.iter().all(|a| a["id"] != hand.agent()), "{list:?}");
    until_adoptable(&team, &format!("mac:{next}"));
    assert!(!team.rig.session(&next, |s| s.is_managed()));
}

/// LINE_IS_DRAWN_ONCE, STARTS_AT_THE_LINE
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_answer_that_is_lost_costs_no_turn_after_the_line_and_brings_none_from_before() {
    let mut team = Team::new();
    team.orchestrator();
    let hand = ByHand::in_a_new_tab_of(&team.rig);
    team.rig.say(&hand.id, "typed before");
    team.rig.turns(&hand.id, 1);
    team.rig.say(&hand.id, "HOLD on");
    team.rig.until_status(&hand.id, "working");
    until_adoptable(&team, &hand.agent());

    team.cloud.lose_answers();
    let args = json!({"agentId": hand.agent(), "projectId": team.project});
    thread::scope(|scope| {
        let cloud = &team.cloud;
        let call = scope.spawn(move || cloud.attempt("agents_adopt", &args));
        until("the line", PATIENCE, || {
            team.rig.session(&hand.id, |s| s.is_managed()).then_some(())
        });
        // The turn ends where the worker cannot hear it, and another one follows.
        team.finish();
        team.rig.wait(&hand.id, "the end of the turn", || {
            team.rig.session(&hand.id, |s| s.gate_open()).then_some(())
        });
        team.rig.say(&hand.id, "typed after");
        team.rig.turns(&hand.id, 2);
        team.cloud.cut();
        let result = call.join().unwrap();
        assert_eq!(
            result["structuredContent"]["agent"]["status"], "starting",
            "{result}"
        );
    });
    team.rig.stop_daemon();
    team.rig.start_daemon();
    team.cloud.mend();
    team.until_status(&hand.agent(), "idle");
    until_signals(&team, "completed", 2);
    settle(&team);
    assert_eq!(signals(&team, "completed"), 2);
    team.prompt(&hand.agent(), "next", "SENT BY ONO");
    team.until_state(&hand.agent(), "next", "completed");
}

/// HIDDEN_IS_NOT_GONE
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn an_agent_in_a_hidden_tab_is_adopted_once_the_tab_is_back() {
    let team = Team::new();
    let hand = ByHand::in_a_new_tab_of(&team.rig);
    until_adoptable(&team, &hand.agent());
    let mut app = App::attached_to(&team.rig, &hand.id);
    // The worker does not hear that the tab is off the list.
    team.cloud.lose_answers();
    app.close(&hand.pane);
    until("onod to miss the tab", PATIENCE, || {
        team.rig.session(&hand.id, |s| s.closing()).then_some(())
    });
    thread::scope(|scope| {
        let args =
            json!({"agentId": hand.agent(), "projectId": team.project, "orchestrator": true});
        let cloud = &team.cloud;
        let call = scope.spawn(move || cloud.attempt("agents_adopt", &args));
        until("the role to be taken", PATIENCE, || {
            is_lead(&team, &hand.agent()).then_some(())
        });
        team.cloud.cut();
        team.cloud.mend();
        thread::sleep(Duration::from_secs(2));
        assert_eq!(get(&team, &hand.agent())["status"], "starting");
        assert!(!team.rig.session(&hand.id, |s| s.is_managed()));
        app.undo();
        let result = call.join().unwrap();
        assert!(result["isError"].is_null(), "{result}");
    });
    team.until_status(&hand.agent(), "idle");
    assert!(is_lead(&team, &hand.agent()));
}

// ─── ono adopt ───────────────────────────────────────────────────────────────

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn ono_adopt_gives_an_agent_a_name_but_no_project_and_no_role() {
    let team = Team::new();
    let rig = &team.rig;
    let person = Person::at(rig);
    let hand = ByHand::in_a_new_tab_of(rig);
    until_adoptable(&team, &hand.agent());

    for (args, reason) in [
        (
            vec!["adopt", &hand.id, "--project", &team.project],
            "--project",
        ),
        (vec!["adopt", &hand.id, "--orchestrator"], "--orchestrator"),
        (vec!["adopt"], "in no agent's tab"),
        (vec!["adopt", "nobody"], "no agent nobody"),
        (vec!["adopt", &hand.id, "--name", " "], "name"),
        (
            vec!["adopt", &hand.id, "--emoji", "far too long for an emoji"],
            "emoji",
        ),
    ] {
        let error = failed(&rig.ono(&args));
        assert!(error.contains(reason), "{args:?}: {error}");
        assert!(!rig.session(&hand.id, |s| s.is_managed()), "{args:?}");
    }
    let long = "x".repeat(81);
    failed(&rig.ono(&["adopt", &hand.id, "--name", &long]));
    // None of that has cost the connection.
    let connected = rig.journal().matches("connected to").count();

    let args = ["adopt", &hand.id, "--name", "Lead", "--emoji", "🧭"];
    assert_eq!(rig.ono_ok(&args), hand.id);
    let agent = get(&team, &hand.agent());
    assert_eq!(
        (&agent["name"], &agent["emoji"]),
        (&json!("Lead"), &json!("🧭"))
    );
    assert_eq!(agent["status"], "idle", "{agent}");
    assert!(agent["projectId"].is_null(), "{agent}");
    assert_eq!(orchestrator(&team), None);
    until("the tab's name", PATIENCE, || {
        (person.label(rig, &hand.id).as_deref() == Some("🧭 Lead")).then_some(())
    });

    // The second one has no line to wait for.
    assert_eq!(rig.ono_ok(&args), hand.id);
    assert_eq!(rig.ono_ok(&["adopt", &hand.id]), hand.id);
    let error = failed(&rig.ono(&["adopt", &hand.id, "--name", "Another"]));
    assert!(error.contains("already, as \"🧭 Lead\""), "{error}");
    assert_eq!(rig.journal().matches("connected to").count(), connected);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn ono_adopt_without_a_session_takes_the_agent_that_runs_it() {
    let team = Team::new();
    let rig = &team.rig;
    let [other, hand] = [(); 2].map(|()| ByHand::in_a_new_tab_of(rig));
    until_adoptable(&team, &hand.agent());
    let run = format!("RUN {} adopt --name Mine > adopted.txt 2>&1", support::ONO);
    rig.say(&hand.id, &run);
    let said = until("ono adopt to end", PATIENCE, || {
        let said = fs::read_to_string(rig.file("adopted.txt")).unwrap_or_default();
        said.ends_with('\n').then_some(said)
    });
    assert_eq!(said.trim(), hand.id);
    assert_eq!(get(&team, &hand.agent())["name"], "Mine");
    until_adoptable(&team, &other.agent());
    team.until_status(&hand.agent(), "idle");
}

fn adopting(rig: &Rig, id: &str) -> Child {
    let mut command = rig.command(&["adopt", id]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    command.spawn().unwrap()
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires Rex CLI")]
fn ono_adopt_does_not_guess_when_the_connection_breaks() {
    let team = Team::new();
    let hand = ByHand::in_a_new_tab_of(&team.rig);
    until_adoptable(&team, &hand.agent());
    // The question is lost on its way, so no answer comes.
    team.cloud.lose_answers();
    let mut waiting = adopting(&team.rig, &hand.id);
    thread::sleep(Duration::from_secs(1));
    assert!(waiting.try_wait().unwrap().is_none(), "it waits");
    team.cloud.cut();
    let error = failed(&waiting.wait_with_output().unwrap());
    assert!(
        error.contains("not known") && error.contains("ono ls"),
        "{error}"
    );
    let error = failed(&team.rig.ono(&["adopt", &hand.id]));
    assert!(error.contains("not connected to a worker"), "{error}");
    // Nothing is kept for later.
    team.cloud.mend();
    until_adoptable(&team, &hand.agent());
    settle(&team);
    assert!(!team.rig.session(&hand.id, |s| s.is_managed()));
    team.rig.ono_ok(&["adopt", &hand.id]);
}

/// Of the turns that ended after an adoption, by outcome.
fn ended_turns(rig: &Rig, id: &str) -> usize {
    let events = rig.events(id).into_iter();
    let is_end = |e: &ono_harnesses::event::Event| matches!(e.event, Lifecycle::TurnEnded { .. });
    events.filter(is_end).count()
}

/// The person's own prompt runs while the agent gets the role. Its end is told to nobody,
/// and the first prompt from ono brings the role.
fn adopted_as_orchestrator_in_a_turn(harness: Harness) {
    let team = Team::of(Rig::start(harness));
    let rig = &team.rig;
    let hand = ByHand::in_a_new_tab_of(rig);
    rig.say(&hand.id, "Typed before.");
    rig.turns(&hand.id, 1);
    rig.hold_model_for("Typed now.");
    rig.say(&hand.id, "Typed now.");
    rig.wait_for_model("Typed now.");
    until_adoptable(&team, &hand.agent());
    let args = json!({"agentId": hand.agent(), "projectId": team.project, "orchestrator": true});
    let made = team.cloud.tool("agents_adopt", &args);
    assert_eq!(made["agent"]["status"], "working", "{made}");
    assert_eq!(ended_turns(rig, &hand.id), 0, "{}", rig.explain(&hand.id));
    rig.release_model();
    team.until_status(&hand.agent(), "idle");
    settle(&team);
    assert_eq!(rig.asked("[Supervision:"), 0);
    assert_eq!(rig.asked("Role: orchestrator"), 0);

    team.prompt(&hand.agent(), "first", "Sent by ono.");
    team.until_state(&hand.agent(), "first", "completed");
    let request = rig.request_of("Sent by ono.");
    assert!(request.contains("Role: orchestrator"), "{request}");
}
#[test]
#[ignore = "needs rex, node and claude"]
fn claude_code_is_adopted_as_orchestrator_in_a_turn() {
    adopted_as_orchestrator_in_a_turn(Harness::Claude);
}
#[test]
#[ignore = "needs rex, node and codex"]
fn codex_is_adopted_as_orchestrator_in_a_turn() {
    adopted_as_orchestrator_in_a_turn(Harness::Codex);
}
#[test]
#[ignore = "needs rex, node and agy"]
fn agy_is_adopted_as_orchestrator_in_a_turn() {
    adopted_as_orchestrator_in_a_turn(Harness::Agy);
}
#[test]
#[ignore = "needs rex, node and pi"]
fn pi_is_adopted_as_orchestrator_in_a_turn() {
    adopted_as_orchestrator_in_a_turn(Harness::Pi);
}

#[test]
#[ignore = "needs rex, node and codex"]
fn one_of_two_codex_tabs_on_a_shared_daemon_is_adopted_and_the_other_gets_nothing() {
    let team = Team::of(Rig::start(Harness::Codex));
    let rig = &team.rig;
    let [lead, other] = [(); 2].map(|()| ByHand::in_a_new_tab_of(rig));
    until_adoptable(&team, &lead.agent());
    rig.hold_model_for("Typed now.");
    rig.say(&lead.id, "Typed now.");
    rig.wait_for_model("Typed now.");
    let args = json!({"agentId": lead.agent(), "projectId": team.project, "orchestrator": true});
    let made = team.cloud.tool("agents_adopt", &args);
    assert_eq!(made["agent"]["status"], "working", "{made}");
    rig.release_model();
    team.until_status(&lead.agent(), "idle");
    team.prompt(&lead.agent(), "first", "Sent by ono.");
    team.until_state(&lead.agent(), "first", "completed");
    rig.say(&other.id, "Typed in the other one.");
    rig.turns(&other.id, 1);
    assert_eq!(
        rig.in_request_of("Typed in the other one.", "Role: orchestrator"),
        0
    );
    assert!(!rig.session(&other.id, |s| s.is_managed() || s.tied()));
    until_adoptable(&team, &other.agent());
}

/// Codex's own model has it run `ono adopt`, in the folder and with the environment that its
/// tools have. Returns what that printed.
fn ono_adopt_in_codex(rig: &Rig, hand: &ByHand) -> String {
    let command = format!("{} adopt --name Mine > adopted.txt 2>&1", support::ONO);
    rig.call_tool(&json!({"name": "exec_command", "arguments": {"cmd": command}}));
    rig.say(&hand.id, "Adopt yourself.");
    until("ono adopt to end", PATIENCE, || {
        let said = fs::read_to_string(rig.file("adopted.txt")).unwrap_or_default();
        said.ends_with('\n').then_some(said)
    })
}
fn codex_by_hand(rig: &Rig, args: &str) -> ByHand {
    let pane = rig.shell();
    // The command only goes to this test's own onod.
    let id = rig.start_in(&pane, &format!("{args} -s danger-full-access -a never"));
    rig.until_ready(&id);
    ByHand { pane, id }
}

#[test]
#[ignore = "needs rex, node and codex"]
fn codex_with_a_daemon_of_its_own_can_adopt_itself() {
    let team = Team::of(Rig::start(Harness::Codex));
    let hand = codex_by_hand(&team.rig, "--no-daemon");
    until_adoptable(&team, &hand.agent());
    let said = ono_adopt_in_codex(&team.rig, &hand);
    assert_eq!(said.trim(), hand.id);
    assert_eq!(get(&team, &hand.agent())["name"], "Mine");
}

#[test]
#[ignore = "needs rex, node and codex"]
fn codex_on_a_shared_daemon_is_told_that_onod_cannot_tell_which_tab_it_is() {
    let team = Team::of(Rig::start(Harness::Codex));
    let tabs = [(); 2].map(|()| codex_by_hand(&team.rig, ""));
    for hand in &tabs {
        until_adoptable(&team, &hand.agent());
    }
    // The first tab has started the daemon, so an ancestor of the second one's tools is there.
    let said = ono_adopt_in_codex(&team.rig, &tabs[1]);
    assert!(said.contains("a daemon that all its tabs share"), "{said}");
    for hand in &tabs {
        assert!(!team.rig.session(&hand.id, |s| s.is_managed()));
    }
}
